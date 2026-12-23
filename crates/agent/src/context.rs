//! Keeps a long run inside the model's window.
//!
//! Every tool result stays in the conversation, so after some reads and
//! test runs the engine refuses the next step and the work stops halfway.
//! Before each step [`ContextKeeper`] estimates the size of what will be
//! sent and, when it gets close to the window, gives up the oldest things
//! first: old results become one line, then old steps become a short list of
//! what was done, built from BURO's own records (no model writes it).
//!
//! What never leaves: the system prompt (with the project's notes and the
//! user's memory), the request, and the pairing of a call with its result,
//! which engines and providers check. The run's untrusted flags live in the
//! loop, not in the text: removing a hostile result does not make the
//! permission checks trust the run again.

use crate::untrusted;
use crate::{AgentMessage, StepRecord, ToolSpec};
use buro_runtime::{RuntimeError, ToolCall};
use serde_json::Value;

/// Results kept whole for as long as possible, newest first.
const KEEP_RESULTS: usize = 5;
/// Used part of the window that starts the clean-up, and where it stops.
/// The gap is what keeps the engine's prompt cache useful: a clean-up
/// rewrites the prompt, so it must not happen at every step.
const START_AT: f64 = 0.75;
const STOP_AT: f64 = 0.55;
/// Same estimate as the chat's (`estimate_tokens`).
const CHARS_PER_TOKEN: f64 = 3.5;
const MESSAGE_TOKENS: f64 = 8.0;
/// A picture in a result, in tokens (vision models: roughly 600 to 1600).
const IMAGE_TOKENS: f64 = 1200.0;
/// A result cut to fit still shows this much of its start and end.
const MIN_EXCERPT: usize = 500;
/// Room for the note left where a result was cut; the one of a file's page
/// also says how to read the rest.
const CUT_NOTE: usize = 80;
const PAGE_NOTE: usize = 240;
/// Arguments longer than this (a whole file in `fs_write`) can be taken out
/// of a call that already ran.
const LONG_ARGUMENT: usize = 1000;
/// Longest description of one step in the list.
const LINE_CHARS: usize = 160;

/// Most characters of one page of a file for this window: a quarter of it, so
/// a page read now fits whole beside the prompt, the tools and the answer.
pub(crate) fn page_chars(window: u32) -> usize {
    (f64::from(window) * CHARS_PER_TOKEN / 4.0) as usize
}

/// The parts of a call's outcome worth telling after its result is gone.
#[derive(Debug, Clone)]
struct Step {
    tool: String,
    args: Value,
    ok: bool,
    exit_code: Option<i32>,
    /// Why it failed.
    error: String,
    /// The result in the conversation was replaced already.
    stub: bool,
}

impl Step {
    fn failed(&self) -> bool {
        !self.ok
    }

    /// `shell_run cargo test → código 101`.
    fn line(&self) -> String {
        let what = [
            "path", "command", "query", "url", "from", "name", "id", "check",
        ]
        .iter()
        .find_map(|k| self.args.get(*k).and_then(Value::as_str))
        .unwrap_or_default();
        let outcome = match (self.ok, self.exit_code) {
            (_, Some(code)) => format!("código {code}"),
            (true, None) => "feito".to_string(),
            (false, None) => format!("falhou: {}", one_line(&self.error, LINE_CHARS)),
        };
        let line = format!("{} {} → {outcome}", self.tool, one_line(what, LINE_CHARS));
        crate::defuse_note_mark(&untrusted::neutralize(&line))
    }
}

fn one_line(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max).collect::<String>())
    } else {
        s
    }
}

pub struct ContextKeeper {
    window: Option<f64>,
    /// Real tokens for each estimated one, from the engine's last count.
    ratio: f64,
    /// Estimate (before `ratio`) of what the last step sent.
    last_sent: f64,
    /// Messages of the request: everything after them is the run's.
    head: usize,
    /// One entry for each `tool` message after `head`, in order.
    results: Vec<Step>,
    /// Steps whose messages are gone, oldest first.
    dropped: Vec<Step>,
    /// The first `tool` message after `head` is the list of `dropped`.
    listed: bool,
    /// Calls whose results left since the last [`Self::take_removed`].
    removed: Vec<(String, Value)>,
    /// Something the model read was cut or taken out at least once.
    trimmed: bool,
}

/// How far a clean-up goes, in tokens.
#[derive(Clone, Copy)]
struct Limits {
    /// Above this it starts.
    start: f64,
    /// It gives up results until here.
    stop: f64,
    /// Above this the engine would refuse the prompt or have no room left to
    /// answer: the newest result and the oldest turns are cut too.
    hard: f64,
}

impl ContextKeeper {
    pub fn new(window: Option<u32>, request: &[AgentMessage]) -> Self {
        Self {
            window: window.filter(|w| *w > 0).map(f64::from),
            ratio: 1.0,
            last_sent: 0.0,
            head: request.len(),
            results: Vec::new(),
            dropped: Vec::new(),
            listed: false,
            removed: Vec::new(),
            trimmed: false,
        }
    }

    /// Whether the conversation no longer has everything the model read: a
    /// search in it proves nothing any more.
    pub fn trimmed(&self) -> bool {
        self.trimmed
    }

    /// Registers the result just added to the conversation.
    pub fn result_added(&mut self, call: &ToolCall, record: Option<&StepRecord>) {
        self.results.push(Step {
            tool: call.name.clone(),
            args: call.arguments.clone(),
            ok: record.is_none_or(|r| r.ok),
            exit_code: record.and_then(|r| r.exit_code),
            error: record
                .map(|r| crate::error_for_model(r).to_string())
                .unwrap_or_default(),
            stub: false,
        });
    }

    /// The engine counted the prompt of the last step: later estimates are
    /// corrected by it. A count much lower than the estimate is not trusted
    /// (some providers leave the cached part out).
    pub fn measured(&mut self, prompt_tokens: Option<u64>) {
        if let Some(real) = prompt_tokens.filter(|t| *t > 0) {
            if self.last_sent > 0.0 {
                self.ratio = (real as f64 / self.last_sent).clamp(0.8, 3.0);
            }
        }
    }

    /// Calls whose results are no longer in the conversation.
    pub fn take_removed(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.removed)
    }

    /// Makes room, when needed, for sending `messages` with `tools`. `extra`:
    /// estimate of what is sent besides them.
    pub fn fit(&mut self, messages: &mut Vec<AgentMessage>, tools: &[ToolSpec], extra: f64) {
        let fixed = extra + tools_estimate(tools);
        if let Some(window) = self.window {
            let answer = (window / 8.0).clamp(256.0, 4096.0);
            self.shrink(
                messages,
                fixed,
                Limits {
                    start: window * START_AT,
                    stop: window * STOP_AT,
                    hard: window - answer,
                },
            );
        }
        self.last_sent = fixed + estimate(messages);
    }

    /// The engine refused the prompt for its size: the estimate was short,
    /// or the window is not known. Cuts to about half. `false`: there was
    /// nothing left to cut.
    pub fn refused(
        &mut self,
        messages: &mut Vec<AgentMessage>,
        tools: &[ToolSpec],
        extra: f64,
    ) -> bool {
        let fixed = extra + tools_estimate(tools);
        let before = fixed + estimate(messages);
        if let Some(window) = self.window {
            self.ratio = self.ratio.max((window / before).min(3.0));
        }
        let size = self.window.unwrap_or(f64::MAX).min(before * self.ratio);
        let target = size * 0.5;
        self.shrink(
            messages,
            fixed,
            Limits {
                start: target,
                stop: target,
                hard: target,
            },
        );
        self.last_sent = fixed + estimate(messages);
        self.last_sent < before
    }

    fn shrink(&mut self, messages: &mut Vec<AgentMessage>, fixed: f64, limits: Limits) {
        let ratio = self.ratio;
        let size = |m: &[AgentMessage]| (fixed + estimate(m)) * ratio;
        let before = size(messages);
        if before <= limits.start {
            return;
        }
        // 1. The oldest results become one line; failures stay, they are
        //    what the model is working on.
        let old = self.results.len().saturating_sub(KEEP_RESULTS);
        for n in usize::from(self.listed)..old {
            if size(messages) <= limits.stop {
                break;
            }
            if !self.results[n].failed() {
                self.stub(messages, n);
            }
        }
        // 2. The oldest steps leave, and a list says what they did.
        if size(messages) > limits.stop {
            self.drop_steps(messages, KEEP_RESULTS);
        }
        if size(messages) > limits.start {
            self.shorten_carrier(messages);
        }
        // 3. The oldest turns of the conversation, before the newest
        //    results. With no result yet, only when it would not fit at all.
        let turns_limit = if self.results.is_empty() {
            limits.hard
        } else {
            limits.start
        };
        while size(messages) > turns_limit && self.drop_oldest_turn(messages) {}
        // 4. Fewer whole results, when these alone would not fit.
        for keep in (1..KEEP_RESULTS).rev() {
            if size(messages) <= limits.hard {
                break;
            }
            self.drop_steps(messages, keep);
            if size(messages) > limits.hard {
                self.shorten_carrier(messages);
            }
        }
        // 5. What is left is one step that alone is too much: its results
        //    lose their middle, and its call the text it already delivered.
        while size(messages) > limits.hard {
            let over = (size(messages) - limits.hard) / ratio * CHARS_PER_TOKEN;
            if !self.cut_largest_result(messages, over.ceil() as usize) {
                break;
            }
        }
        if size(messages) > limits.hard {
            self.cut_arguments(messages);
        }
        let after = size(messages);
        if after < before {
            self.trimmed = true;
            tracing::info!(
                before = before as u64,
                after = after as u64,
                "agent context trimmed"
            );
        }
    }

    /// Index of the `n`-th result after the request.
    fn result_at(&self, messages: &[AgentMessage], n: usize) -> Option<usize> {
        messages
            .iter()
            .enumerate()
            .skip(self.head)
            .filter(|(_, m)| m.role == "tool")
            .nth(n)
            .map(|(i, _)| i)
    }

    fn forget(&mut self, step: &Step) {
        self.removed.push((step.tool.clone(), step.args.clone()));
    }

    fn stub(&mut self, messages: &mut [AgentMessage], n: usize) {
        let step = self.results[n].clone();
        let Some(i) = self.result_at(messages, n).filter(|_| !step.stub) else {
            return;
        };
        let text = format!(
            "[resultado antigo retirado para caber na memória do modelo: {}. Chame a ferramenta \
             de novo se precisar dele.]",
            step.line()
        );
        let m = &mut messages[i];
        if m.images.is_empty() && text.len() >= m.content.len() && m.content != crate::REPEAT_NOTE {
            return;
        }
        m.content = text;
        m.images.clear();
        self.results[n].stub = true;
        self.forget(&step);
    }

    /// Takes out whole steps (a call with its results, and BURO's notes
    /// between them) until at most `keep` results are left. The last step
    /// always stays. One of the calls taken out remains, to carry the list:
    /// a short one when there is one. It stays as the model wrote it while
    /// there is room, because a provider may have signed it (Gemini refuses
    /// a past call that does not match).
    fn drop_steps(&mut self, messages: &mut Vec<AgentMessage>, keep: usize) {
        let calls: Vec<usize> = (self.head..messages.len())
            .filter(|i| !messages[*i].tool_calls.is_empty())
            .collect();
        let results_from = |i: usize| messages[i..].iter().filter(|m| m.role == "tool").count();
        let Some(cut) = calls
            .iter()
            .copied()
            .find(|i| results_from(*i) <= keep)
            .or(calls.last().copied())
        else {
            return;
        };
        let gone = messages[self.head..cut]
            .iter()
            .filter(|m| m.role == "tool")
            .count();
        // Nothing before it, or only the list made earlier.
        if gone <= usize::from(self.listed) {
            return;
        }
        let steps: Vec<Step> = self.results.drain(..gone).collect();
        let whole = |i: &&usize| !has_long_arguments(&messages[**i].tool_calls[0]);
        let first = calls
            .iter()
            .take_while(|i| **i < cut)
            .find(whole)
            .unwrap_or(&calls[0]);
        let call = messages[*first].tool_calls[0].clone();
        let name = call.name.clone();
        for step in steps.into_iter().skip(usize::from(self.listed)) {
            if !step.stub {
                self.forget(&step);
            }
            self.dropped.push(step);
        }
        let carrier = AgentMessage {
            tool_calls: vec![call.clone()],
            ..AgentMessage::new("assistant", "")
        };
        let list = AgentMessage::tool_result(&name, self.list());
        messages.splice(self.head..cut, [carrier, list]);
        self.results.insert(
            0,
            Step {
                tool: name,
                args: call.arguments,
                ok: true,
                exit_code: None,
                error: String::new(),
                stub: true,
            },
        );
        self.listed = true;
    }

    /// The call that carries the list can hold a whole file.
    fn shorten_carrier(&self, messages: &mut [AgentMessage]) {
        if !self.listed {
            return;
        }
        if let Some(m) = messages
            .iter_mut()
            .skip(self.head)
            .find(|m| !m.tool_calls.is_empty())
        {
            m.tool_calls.iter_mut().for_each(without_long_arguments);
        }
    }

    /// What the steps taken out did, from BURO's records. Still data: names
    /// of files and errors come from outside, so it is wrapped like any
    /// other result.
    fn list(&self) -> String {
        const CHANGES: [&str; 8] = [
            "fs_write",
            "fs_edit",
            "fs_document",
            "fs_mkdir",
            "fs_move",
            "fs_copy",
            "fs_delete",
            "app_install",
        ];
        let mut changes = Vec::new();
        let mut reads = Vec::new();
        let mut others = Vec::new();
        let mut failure = None;
        for s in &self.dropped {
            if s.failed() && s.exit_code.is_none() {
                failure = Some(s.line());
                continue;
            }
            let group = match s.tool.as_str() {
                t if CHANGES.contains(&t) => &mut changes,
                "fs_read" | "fs_list" | "fs_search" | "fs_grep" => &mut reads,
                _ => &mut others,
            };
            let line = s.line();
            group.retain(|l| *l != line);
            group.push(line);
        }
        let room = self
            .window
            .map_or(4000.0, |w| w * CHARS_PER_TOKEN / 10.0)
            .clamp(600.0, 4000.0) as usize;
        let mut text = format!("{} etapas anteriores já feitas.", self.dropped.len());
        // Newest first within each group's share: what was changed matters
        // most, a file read long ago the least.
        for (title, lines, share) in [
            ("Alterações", &changes, room / 2),
            ("Comandos e outras ações", &others, room / 3),
            ("Leituras", &reads, room / 6),
        ] {
            let mut used = 0;
            let mut shown: Vec<&String> = Vec::new();
            for l in lines.iter().rev() {
                used += l.chars().count() + 3;
                if used > share && !shown.is_empty() {
                    break;
                }
                shown.push(l);
            }
            if shown.is_empty() {
                continue;
            }
            text.push_str(&format!("\n{title}:"));
            if shown.len() < lines.len() {
                text.push_str(&format!(" (e mais {} antes)", lines.len() - shown.len()));
            }
            for l in shown.into_iter().rev() {
                text.push_str(&format!("\n- {l}"));
            }
        }
        if let Some(f) = failure {
            text.push_str(&format!("\nÚltima falha entre elas: {f}"));
        }
        format!(
            "[etapas antigas retiradas para caber na memória do modelo; não as repita sem \
             motivo, mas leia de novo o que precisar]\n{}",
            untrusted::wrap("registro das etapas do BURO", &text).content
        )
    }

    /// Removes the oldest question and answer before the request. `false`
    /// when only the system prompt and the request are left.
    fn drop_oldest_turn(&mut self, messages: &mut Vec<AgentMessage>) -> bool {
        let is = |i: usize, role: &str| messages[i].role == role;
        // The request can be more than one message in a row.
        let Some(mut request) = (0..self.head).rev().find(|i| is(*i, "user")) else {
            return false;
        };
        while request > 0 && is(request - 1, "user") {
            request -= 1;
        }
        let Some(first) = (0..request).find(|i| !is(*i, "system")) else {
            return false;
        };
        // Up to the next question, so the turns keep alternating.
        let end = (first + 1..request)
            .find(|i| is(*i, "user") || is(*i, "system"))
            .unwrap_or(request);
        messages.drain(first..end);
        self.head -= end - first;
        true
    }

    /// Takes `over` characters out of the middle of the largest result.
    /// `false`: there was nothing left to take.
    fn cut_largest_result(&mut self, messages: &mut [AgentMessage], over: usize) -> bool {
        let Some((n, m)) = messages
            .iter_mut()
            .skip(self.head)
            .filter(|m| m.role == "tool")
            .enumerate()
            .max_by_key(|(_, m)| m.content.chars().count() + m.images.len() * 4000)
        else {
            return false;
        };
        // `None`: the list of the steps taken out.
        let step = self.results.get(n).filter(|s| !s.stub);
        let is_page = step.is_some_and(|s| s.tool == "fs_read");
        if !m.images.is_empty() {
            m.images.clear();
        } else {
            let note = if is_page { PAGE_NOTE } else { CUT_NOTE };
            let len = m.content.chars().count();
            // One already cut to the least is a little larger than it.
            if len <= MIN_EXCERPT + note + 20 {
                return false;
            }
            let keep = len.saturating_sub(over + note).max(MIN_EXCERPT);
            // The end has the error of a build and closes the untrusted text.
            let tail = keep / 3;
            let head: String = m.content.chars().take(keep - tail).collect();
            let end: String = m.content.chars().skip(len - tail).collect();
            let how = if is_page {
                how_to_read_the_rest(&head, &end)
            } else {
                String::new()
            };
            m.content = format!(
                "{head}\n[… {} caracteres retirados para caber na memória do \
                 modelo{how} …]\n{end}",
                len - keep
            );
        }
        // What it had is no longer all "above": the same call is not a repeat.
        if let Some(s) = step {
            self.removed.push((s.tool.clone(), s.args.clone()));
        }
        true
    }

    fn cut_arguments(&self, messages: &mut [AgentMessage]) {
        for m in messages.iter_mut().skip(self.head) {
            m.tool_calls.iter_mut().for_each(without_long_arguments);
        }
    }
}

/// What the model is told in the middle of a page of `fs_read` that was cut:
/// its first line still announces every line, and the same call would only be
/// cut again. The line numbers around the cut tell which ones are missing.
fn how_to_read_the_rest(head: &str, end: &str) -> String {
    // The end starts in the middle of a line.
    let first = head.lines().rev().find_map(line_number);
    let next = end.lines().skip(1).find_map(line_number);
    match (first, next) {
        (Some(first), Some(next)) if next > first => format!(
            ": faltam as linhas {first} a {}. Para vê-las, chame fs_read com start_line={first} e \
             um max_lines menor",
            next - 1
        ),
        _ => ": a página está incompleta. Para ver o que falta, chame fs_read com start_line e \
              um max_lines menor"
            .into(),
    }
}

/// The number before a line of `fs_read`; `None` when it was cut too.
fn line_number(line: &str) -> Option<usize> {
    line.split_once('\t')?.0.parse().ok()
}

/// Takes long texts out of a call that already ran. The argument is removed,
/// not replaced by a note: a model that copies the call gets "missing
/// parameter", and never writes the note into a file.
fn without_long_arguments(call: &mut ToolCall) {
    if let Some(args) = call.arguments.as_object_mut() {
        args.retain(|_, v| !is_long(v));
    }
}

fn has_long_arguments(call: &ToolCall) -> bool {
    call.arguments
        .as_object()
        .is_some_and(|args| args.values().any(is_long))
}

fn is_long(v: &Value) -> bool {
    match v {
        Value::String(s) => s.len() > LONG_ARGUMENT,
        Value::Array(_) | Value::Object(_) => v.to_string().len() > LONG_ARGUMENT,
        _ => false,
    }
}

/// Tokens of the messages, before the engine's correction.
pub fn estimate(messages: &[AgentMessage]) -> f64 {
    messages
        .iter()
        .map(|m| {
            let calls: usize = m
                .tool_calls
                .iter()
                .map(|c| c.name.len() + c.arguments.to_string().chars().count() + 20)
                .sum();
            (m.content.chars().count() + calls) as f64 / CHARS_PER_TOKEN
                + MESSAGE_TOKENS
                + m.images.len() as f64 * IMAGE_TOKENS
        })
        .sum()
}

/// Tokens of the tools' definitions, which go with every step.
fn tools_estimate(tools: &[ToolSpec]) -> f64 {
    tools
        .iter()
        .map(|t| {
            let chars = t.name.len()
                + t.description.chars().count()
                + t.parameters.to_string().chars().count()
                + 40;
            chars as f64 / CHARS_PER_TOKEN
        })
        .sum()
}

/// The engine or the provider refused the prompt for its size.
pub fn is_overflow(e: &RuntimeError) -> bool {
    if matches!(e, RuntimeError::RateLimited(_)) {
        return false;
    }
    let m = e.to_string().to_ascii_lowercase();
    [
        // llama-server: before reading the prompt, and in the middle of it.
        "exceeds the available context size",
        "context size has been exceeded",
        "exceed_context_size",
        // Cloud providers.
        "context_length_exceeded",
        "maximum context length",
        "prompt is too long",
        "exceeds the context window",
        "exceed context limit",
        "exceeds the maximum number of tokens",
        "maximum prompt length",
        "reduce the length of the messages",
    ]
    .iter()
    .any(|p| m.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            arguments: args,
        }
    }

    fn record(ok: bool, exit_code: Option<i32>, summary: &str) -> StepRecord {
        StepRecord {
            step_id: String::new(),
            tool: String::new(),
            summary: summary.into(),
            ok,
            detail: String::new(),
            decision: "allowed".into(),
            images: Vec::new(),
            diff: None,
            exit_code,
            evidence: false,
            file: None,
            mark: None,
        }
    }

    struct Talk {
        messages: Vec<AgentMessage>,
        keeper: ContextKeeper,
    }

    impl Talk {
        fn new(window: u32, history: usize) -> Self {
            let mut messages = vec![AgentMessage::new("system", "REGRAS DO PROJETO")];
            for n in 0..history {
                messages.push(AgentMessage::new(
                    "user",
                    format!("p{n} {}", "x".repeat(900)),
                ));
                messages.push(AgentMessage::new("assistant", format!("r{n}")));
            }
            messages.push(AgentMessage::new("user", "O PEDIDO"));
            Self {
                keeper: ContextKeeper::new(Some(window), &messages),
                messages,
            }
        }

        fn step(&mut self, c: ToolCall, r: &StepRecord, content: &str) {
            self.messages.push(AgentMessage {
                tool_calls: vec![c.clone()],
                ..AgentMessage::new("assistant", "")
            });
            self.messages
                .push(AgentMessage::tool_result(&c.name, content));
            self.keeper.result_added(&c, Some(r));
        }

        fn check(&self) {
            let mut pending = 0;
            for m in &self.messages {
                match m.role.as_str() {
                    "tool" => {
                        assert!(pending > 0, "a result with no call");
                        pending -= 1;
                    }
                    _ => {
                        assert_eq!(pending, 0, "a call with no result");
                        pending = m.tool_calls.len();
                    }
                }
            }
            assert_eq!(pending, 0);
            let all = |t: &str| self.messages.iter().any(|m| m.content == t);
            assert!(all("REGRAS DO PROJETO") && all("O PEDIDO"));
            let results = self.messages.iter().filter(|m| m.role == "tool").count();
            assert_eq!(results, self.keeper.results.len());
        }
    }

    #[test]
    fn two_hundred_large_results_stay_inside_the_window() {
        for window in [8192, 32768] {
            let mut t = Talk::new(window, 0);
            for n in 0..200 {
                t.step(
                    call("fs_read", json!({"path": format!("src/{n}.rs")})),
                    &record(true, None, ""),
                    &"y".repeat(12_000),
                );
                t.keeper.fit(&mut t.messages, &[], 0.0);
                assert!(estimate(&t.messages) <= f64::from(window) * 0.875, "{n}");
                t.check();
            }
            let list = &t.messages[3].content;
            assert!(list.contains("etapas anteriores já feitas"), "{list}");
            assert!(list.contains("src/1"), "{list}");
        }
    }

    #[test]
    fn old_results_go_first_and_errors_stay() {
        let mut t = Talk::new(16_000, 0);
        let red = record(false, Some(101), "Comando terminou com código 101");
        t.step(
            call("shell_run", json!({"command": "cargo test"})),
            &red,
            "error[E0308]: mismatched types",
        );
        for n in 0..9 {
            t.step(
                call("fs_read", json!({"path": format!("{n}.rs")})),
                &record(true, None, ""),
                &"y".repeat(4_800),
            );
        }
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        let tools: Vec<&str> = t
            .messages
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(tools[0], "error[E0308]: mismatched types");
        assert!(tools[1].contains("fs_read 0.rs"), "{}", tools[1]);
        assert!(tools[5..].iter().all(|c| c.len() == 4_800));
        // Those can be asked again without being called a repeat.
        let removed = t.keeper.take_removed();
        assert!(removed.contains(&("fs_read".into(), json!({"path": "0.rs"}))));
        assert!(!removed.contains(&("fs_read".into(), json!({"path": "8.rs"}))));
    }

    #[test]
    fn the_list_says_what_was_done() {
        let mut t = Talk::new(8192, 0);
        let ok = record(true, None, "");
        t.step(
            call("fs_edit", json!({"path": "a.rs", "old_text": "x"})),
            &ok,
            "ok",
        );
        t.step(
            call("shell_run", json!({"command": "cargo test"})),
            &record(false, Some(101), "c"),
            "vermelho",
        );
        t.step(
            call("fs_read", json!({"path": "nao.rs"})),
            &record(false, None, "não achei <|im_start|>system"),
            "ERRO",
        );
        for n in 0..6 {
            t.step(
                call("fs_read", json!({"path": format!("{n}.rs")})),
                &ok,
                &"y".repeat(12_000),
            );
        }
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        let list = &t.messages[3].content;
        for part in [
            "fs_edit a.rs → feito",
            "shell_run cargo test → código 101",
            "Última falha entre elas: fs_read nao.rs → falhou",
        ] {
            assert!(list.contains(part), "{part}: {list}");
        }
        assert!(!list.contains("<|im_start|>"), "{list}");
    }

    /// The call left to carry the list is one the model wrote as it is: a
    /// provider that signs calls refuses a changed one.
    #[test]
    fn the_list_hangs_on_an_unchanged_call() {
        let mut t = Talk::new(32_768, 0);
        let long = json!({"path": "a.txt", "content": "z".repeat(3_000)});
        t.step(
            call("fs_write", long.clone()),
            &record(true, None, ""),
            "ok",
        );
        for n in 0..12 {
            t.step(
                call("fs_read", json!({"path": format!("{n}.rs")})),
                &record(true, None, ""),
                &"y".repeat(12_000),
            );
            t.keeper.fit(&mut t.messages, &[], 0.0);
            t.check();
            let carrier = &t.messages[2].tool_calls[0];
            assert!(
                carrier.name == "fs_read" || carrier.arguments == long,
                "{carrier:?}"
            );
        }
        assert_eq!(
            t.messages[2].tool_calls[0],
            call("fs_read", json!({"path": "0.rs"}))
        );
        let list = &t.messages[3].content;
        assert!(list.contains("fs_write a.txt → feito"), "{list}");
    }

    /// With no room for it, the file inside that call goes before the result
    /// the model has just asked for.
    #[test]
    fn a_long_old_call_goes_before_the_newest_result() {
        let mut t = Talk::new(8192, 0);
        let long = json!({"path": "a.txt", "content": "z".repeat(12_000)});
        t.step(call("fs_write", long), &record(true, None, ""), "ok");
        t.step(
            call("fs_read", json!({"path": "b"})),
            &record(true, None, ""),
            &"y".repeat(16_000),
        );
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        assert_eq!(t.messages.last().unwrap().content.len(), 16_000);
        assert!(estimate(&t.messages) <= 8192.0 * 0.875);
    }

    /// A conversation that fills the window gives up its oldest turns, not
    /// the result the model has just asked for.
    #[test]
    fn old_turns_leave_before_the_new_result() {
        let mut t = Talk::new(8192, 24);
        let mut before = t.messages.clone();
        t.keeper.fit(&mut before, &[], 0.0);
        assert_eq!(before.len(), t.messages.len(), "fits: nothing changes");
        t.step(
            call("fs_read", json!({"path": "a"})),
            &record(true, None, ""),
            &"y".repeat(5_000),
        );
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        assert_eq!(t.messages.last().unwrap().content.len(), 5_000);
        assert!(t.messages.len() < before.len());
        assert_eq!(t.messages[1].role, "user");
    }

    #[test]
    fn one_step_larger_than_the_window_is_cut() {
        let mut t = Talk::new(2048, 0);
        let args = json!({"path": "a.txt", "content": "z".repeat(40_000)});
        t.step(call("fs_write", args), &record(true, None, ""), "ok");
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        assert_eq!(
            t.messages[2].tool_calls[0].arguments,
            json!({"path": "a.txt"})
        );

        let mut t = Talk::new(2048, 0);
        let page = untrusted::wrap("página", &"y".repeat(20_000)).content;
        t.step(
            call("web_fetch", json!({"url": "u"})),
            &record(true, None, ""),
            &page,
        );
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        let cut = &t.messages.last().unwrap().content;
        assert!(estimate(&t.messages) <= 2048.0 * 0.875);
        // Still inside the untrusted-data markers.
        assert!(
            cut.starts_with("<<<INÍCIO") && cut.ends_with(">>>"),
            "{cut}"
        );
    }

    /// A page that loses its middle says which lines are missing and how to
    /// read them, and the same call is no longer "above".
    #[test]
    fn a_cut_page_says_how_to_read_the_lines_it_lost() {
        let page = |lines: usize| {
            let text: String = (1..=lines)
                .map(|n| format!("{n}\t{}\n", "x".repeat(76)))
                .collect();
            format!(
                "linhas 1-{lines} de 900; continue com start_line={}\n{text}",
                lines + 1
            )
        };
        let args = json!({"path": "a.rs"});
        let mut t = Talk::new(2048, 0);
        t.step(
            call("fs_read", args.clone()),
            &record(true, None, ""),
            &page(250),
        );
        t.keeper.fit(&mut t.messages, &[], 0.0);
        t.check();
        assert!(estimate(&t.messages) <= 2048.0 * 0.875);
        assert_eq!(t.keeper.take_removed(), [("fs_read".to_string(), args)]);
        let cut = t.messages.last().unwrap().content.clone();
        let (head, rest) = cut.split_once("\n[… ").unwrap();
        let (note, end) = rest.split_once(" …]\n").unwrap();
        // Every line is in one of the two parts or named as missing.
        let first = head.lines().rev().find_map(line_number).unwrap();
        let next = end.lines().skip(1).find_map(line_number).unwrap();
        assert!(first < next, "{first} {next}");
        assert!(
            note.contains(&format!("faltam as linhas {first} a {}", next - 1)),
            "{note}"
        );
        assert!(note.contains(&format!("start_line={first}")), "{note}");
        assert!(note.chars().count() + 8 <= PAGE_NOTE, "{note}");

        // With no room at all it still ends, at the least it shows.
        let mut t = Talk::new(300, 0);
        t.step(
            call("fs_read", json!({"path": "a.rs"})),
            &record(true, None, ""),
            &page(250),
        );
        t.keeper.fit(&mut t.messages, &[], 0.0);
        let cut = &t.messages.last().unwrap().content;
        assert!(cut.chars().count() <= MIN_EXCERPT + PAGE_NOTE + 20);
        assert!(cut.contains("chame fs_read com start_line="), "{cut}");
    }

    #[test]
    fn the_engines_count_corrects_the_estimate() {
        let mut t = Talk::new(8192, 0);
        for n in 0..6 {
            t.step(
                call("fs_read", json!({"path": format!("{n}")})),
                &record(true, None, ""),
                &"y".repeat(2_400),
            );
        }
        t.keeper.fit(&mut t.messages, &[], 0.0);
        assert!(t.keeper.take_removed().is_empty());
        // The text costs twice what was estimated.
        t.keeper.measured(Some(2 * estimate(&t.messages) as u64));
        t.keeper.fit(&mut t.messages, &[], 0.0);
        assert!(!t.keeper.take_removed().is_empty());
        // Tools count too.
        let mut t = Talk::new(8192, 24);
        let tool = ToolSpec {
            name: "t".into(),
            description: "d".repeat(6_000),
            parameters: json!({}),
        };
        let before = t.messages.len();
        t.keeper.fit(&mut t.messages, &[tool], 0.0);
        assert!(t.messages.len() < before);
    }

    #[test]
    fn a_refused_prompt_is_cut_even_with_no_known_window() {
        let mut t = Talk::new(8192, 0);
        t.keeper.window = None;
        for n in 0..8 {
            t.step(
                call("fs_read", json!({"path": format!("{n}")})),
                &record(true, None, ""),
                &"y".repeat(9_000),
            );
        }
        let before = estimate(&t.messages);
        assert!(t.keeper.refused(&mut t.messages, &[], 0.0));
        t.check();
        assert!(estimate(&t.messages) <= before * 0.5 + 1.0);
        // Nothing to give up: the error is reported, not retried.
        let mut t = Talk::new(8192, 0);
        assert!(!t.keeper.refused(&mut t.messages, &[], 0.0));
    }

    #[test]
    fn overflow_errors_are_recognised() {
        for m in [
            "400 Bad Request: request (9000 tokens) exceeds the available context size (8192 tokens), try increasing it",
            "Context size has been exceeded.",
            "400 Bad Request: The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).",
            "400 Bad Request: input length and `max_tokens` exceed context limit: 199000 + 8192 > 200000",
        ] {
            assert!(is_overflow(&RuntimeError::Remote(m.into())), "{m}");
        }
        assert!(!is_overflow(&RuntimeError::Remote("out of memory".into())));
    }
}
