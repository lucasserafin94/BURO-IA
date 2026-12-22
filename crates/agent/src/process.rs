//! Running a terminal command: its output is read while it runs and kept
//! within a limit (the start and, mostly, the end), and when it is stopped
//! every program it started stops with it.

use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Bytes kept of each stream, from its start and from its end.
const HEAD_BYTES: usize = 64 * 1024;
const TAIL_BYTES: usize = 256 * 1024;
/// How long to wait for the output after the command ended: a program left
/// running in the background keeps the stream open.
const LAST_OUTPUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// `None`: ended by a signal.
    Exited(Option<i32>),
    TimedOut,
    Cancelled,
}

pub(crate) struct Finished {
    pub end: End,
    pub stdout: Output,
    pub stderr: Output,
}

/// Runs `cmd` for at most `limit`. Programs it leaves running when it ends
/// by itself (it opened Notepad) go on; stopped or out of time, they end.
pub(crate) async fn run(
    mut cmd: Command,
    limit: Duration,
    cancel: &CancellationToken,
) -> std::io::Result<Finished> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut tree = Tree::prepare(&mut cmd);
    let mut child = cmd.spawn()?;
    tree.hold(&child);
    let out = Arc::new(Mutex::new(Bounded::default()));
    let err = Arc::new(Mutex::new(Bounded::default()));
    let mut readers = tokio::task::JoinSet::new();
    if let Some(s) = child.stdout.take() {
        readers.spawn(collect(s, out.clone()));
    }
    if let Some(s) = child.stderr.take() {
        readers.spawn(collect(s, err.clone()));
    }
    let end = tokio::select! {
        () = cancel.cancelled() => End::Cancelled,
        r = tokio::time::timeout(limit, child.wait()) => match r {
            Ok(status) => End::Exited(status?.code()),
            Err(_) => End::TimedOut,
        },
    };
    if matches!(end, End::Exited(_)) {
        tree.release();
    } else {
        drop(tree);
        let _ = child.start_kill();
        let _ = tokio::time::timeout(LAST_OUTPUT, child.wait()).await;
    }
    let _ = tokio::time::timeout(LAST_OUTPUT, async {
        while readers.join_next().await.is_some() {}
    })
    .await;
    // Dropping the readers stops them.
    let take = |b: &Mutex<Bounded>| b.lock().map(|b| b.output()).unwrap_or_default();
    Ok(Finished {
        end,
        stdout: take(&out),
        stderr: take(&err),
    })
}

async fn collect(mut from: impl AsyncRead + Unpin, to: Arc<Mutex<Bounded>>) {
    let mut chunk = vec![0; 16 * 1024];
    while let Ok(n) = from.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        if let Ok(mut b) = to.lock() {
            b.push(&chunk[..n]);
        }
    }
}

/// The command and everything it starts, killed together on drop unless
/// released.
struct Tree {
    #[cfg(windows)]
    job: Option<win32job::Job>,
    #[cfg(unix)]
    group: Option<nix::unistd::Pid>,
}

impl Tree {
    #[cfg(windows)]
    fn prepare(_cmd: &mut Command) -> Self {
        let mut info = win32job::ExtendedLimitInfo::new();
        info.limit_kill_on_job_close();
        let job = win32job::Job::create_with_limit_info(&info)
            .inspect_err(|e| tracing::warn!(error = %e, "no job object for the command"))
            .ok();
        Self { job }
    }

    #[cfg(windows)]
    fn hold(&mut self, child: &tokio::process::Child) {
        if let (Some(job), Some(handle)) = (&self.job, child.raw_handle()) {
            if let Err(e) = job.assign_process(handle as isize) {
                tracing::warn!(error = %e, "command not tied to its job object");
            }
        }
    }

    /// The command ended: what it left running goes on.
    #[cfg(windows)]
    fn release(self) {
        if let Some(job) = &self.job {
            if let Err(e) = job.set_extended_limit_info(&win32job::ExtendedLimitInfo::new()) {
                tracing::warn!(error = %e, "programs left by the command end with it");
            }
        }
    }

    #[cfg(unix)]
    fn prepare(cmd: &mut Command) -> Self {
        cmd.process_group(0);
        Self { group: None }
    }

    #[cfg(unix)]
    fn hold(&mut self, child: &tokio::process::Child) {
        self.group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(nix::unistd::Pid::from_raw);
    }

    #[cfg(unix)]
    fn release(mut self) {
        self.group = None;
    }
}

// On Windows closing the job's last handle ends its processes.
#[cfg(unix)]
impl Drop for Tree {
    fn drop(&mut self) {
        if let Some(group) = self.group {
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

/// A stream's first and last bytes.
#[derive(Default)]
struct Bounded {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    dropped: bool,
    dropped_lines: usize,
}

impl Bounded {
    fn push(&mut self, bytes: &[u8]) {
        let (head, rest) = bytes.split_at(bytes.len().min(HEAD_BYTES - self.head.len()));
        self.head.extend_from_slice(head);
        self.tail.extend(rest);
        let over = self.tail.len().saturating_sub(TAIL_BYTES);
        if over > 0 {
            self.dropped = true;
            self.dropped_lines += self.tail.drain(..over).filter(|b| *b == b'\n').count();
        }
    }

    fn output(&self) -> Output {
        let tail: Vec<u8> = self.tail.iter().copied().collect();
        if !self.dropped {
            return Output {
                lines: clean_lines(&[&self.head[..], &tail].concat()),
                gap: None,
            };
        }
        // Whole lines on both sides of what was left out.
        let head = match self.head.iter().rposition(|b| *b == b'\n') {
            Some(end) => &self.head[..=end],
            None => &self.head[..],
        };
        let tail = match tail.iter().position(|b| *b == b'\n') {
            Some(end) if end + 1 < tail.len() => &tail[end + 1..],
            _ => &tail[..],
        };
        let mut lines = clean_lines(head);
        let gap = Some((lines.len(), self.dropped_lines.max(1)));
        lines.extend(clean_lines(tail));
        Output { lines, gap }
    }
}

/// A stream as lines of text.
#[derive(Debug, Default)]
pub(crate) struct Output {
    lines: Vec<String>,
    /// Lines left out: before which one, and how many.
    gap: Option<(usize, usize)>,
}

impl Output {
    pub(crate) fn is_blank(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }

    pub(crate) fn contains(&self, text: &str) -> bool {
        self.lines.iter().any(|l| l.contains(text))
    }

    pub(crate) fn chars(&self) -> usize {
        self.lines.iter().map(|l| l.chars().count() + 1).sum()
    }

    /// The text in about `max` characters: when it is longer, its first
    /// lines (30%) and its last ones, where a build says what went wrong.
    pub(crate) fn fit(&self, max: usize) -> String {
        if self.gap.is_none() && self.chars() <= max {
            return self.lines.join("\n");
        }
        let (gap_at, gap_lines) = self.gap.unwrap_or((self.lines.len(), 0));
        let head_max = max * 3 / 10;
        let mut used = 0;
        let mut head = 0;
        for l in &self.lines[..gap_at] {
            let n = l.chars().count() + 1;
            if used + n > head_max {
                break;
            }
            used += n;
            head += 1;
        }
        let mut left = max - used;
        let mut from = self.lines.len();
        let mut cut_line = None;
        for (i, l) in self.lines.iter().enumerate().skip(head).rev() {
            let n = l.chars().count() + 1;
            if n > left {
                // One line larger than the room: its end.
                if from == self.lines.len() {
                    cut_line = Some(l.chars().skip(n - left).collect::<String>());
                    from = i;
                }
                break;
            }
            left -= n;
            from = i;
        }
        let mut out = self.lines[..head].join("\n");
        if head > 0 {
            out.push('\n');
        }
        let omitted = from - head
            + if head <= gap_at && from >= gap_at {
                gap_lines
            } else {
                0
            };
        if omitted > 0 {
            out.push_str(&format!("[… {omitted} linha(s) omitida(s) …]\n"));
        }
        match cut_line {
            Some(end) => {
                out.push_str("[… início da linha omitido] ");
                out.push_str(&end);
            }
            None => out.push_str(&self.lines[from..].join("\n")),
        }
        out
    }
}

/// Output as the terminal would show it: without color codes, and only the
/// last state of a line rewritten in place (progress bars).
fn clean_lines(raw: &[u8]) -> Vec<String> {
    let text = crate::shell::decode_output(raw);
    let text = text.strip_suffix('\n').unwrap_or(&text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .map(|l| {
            let l = without_escapes(l);
            let l = l.trim_end_matches('\r');
            l.rsplit('\r').next().unwrap_or(l).to_string()
        })
        .collect()
}

/// `s` without terminal escape sequences (colors, cursor, window title).
fn without_escapes(s: &str) -> String {
    if !s.contains('\u{1b}') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: up to a final byte.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            // A character set: one more byte.
            Some('(' | ')') => {
                chars.next();
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(text: &str) -> Output {
        let mut b = Bounded::default();
        // In pieces, as it arrives.
        for c in text.as_bytes().chunks(1000) {
            b.push(c);
        }
        b.output()
    }

    #[test]
    fn long_output_keeps_its_start_and_its_end() {
        let text: String = (1..=5_000).map(|i| format!("linha {i}\n")).collect();
        let o = output(&text);
        let s = o.fit(2_000);
        assert!(s.chars().count() < 2_100, "{}", s.len());
        assert!(s.starts_with("linha 1\n") && s.ends_with("\nlinha 5000"));
        let omitted: usize = s
            .split_once("[… ")
            .and_then(|(_, r)| r.split_once(' '))
            .unwrap()
            .0
            .parse()
            .unwrap();
        assert_eq!(s.lines().count() - 1 + omitted, 5_000);
        assert_eq!(output("a\r\nb\n").fit(100), "a\nb");
    }

    #[test]
    fn output_past_what_is_kept_counts_what_is_missing() {
        let n = 100_000;
        let text: String = (1..=n).map(|i| format!("{i:06}\n")).collect();
        let o = output(&text);
        let (_, lines) = o.gap.unwrap();
        // The line cut at each side is not counted.
        let kept = o.lines.len() + lines;
        assert!((n - 2..=n).contains(&kept), "{kept}");
        let s = o.fit(1_000);
        assert!(s.starts_with("000001\n") && s.ends_with("\n100000"));
    }

    #[test]
    fn a_line_larger_than_the_room_keeps_its_end() {
        let o = output(&format!("começo\n{}FIM\n", "x".repeat(9_000)));
        let s = o.fit(1_000);
        assert!(s.starts_with("começo\n") && s.ends_with("xFIM"), "{s}");
        assert!(s.chars().count() < 1_100);
    }

    #[test]
    fn colors_and_progress_bars_are_left_out() {
        let o = output("\u{1b}[31merro\u{1b}[0m aqui\r\n 10%\r 50%\r100%\r\n\u{1b}]0;t\u{7}fim\n");
        assert_eq!(o.fit(1_000), "erro aqui\n100%\nfim");
    }
}
