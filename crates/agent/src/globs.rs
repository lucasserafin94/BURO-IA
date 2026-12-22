//! File name patterns: the `glob` of `fs_grep` and the rules of
//! `.gitignore` files.

use regex::{Regex, RegexBuilder};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A `.gitignore` larger than this is not read.
const MAX_IGNORE_BYTES: u64 = 256 * 1024;

/// `path` relative to `base`, with `/`.
fn relative(path: &Path, base: &Path) -> Option<String> {
    let rel = path.strip_prefix(base).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Regular expression for a glob: `*` and `?` stay within a folder, `**`
/// crosses them, `[…]` is a set and, with `braces`, `{a,b}` is a choice.
fn to_regex(glob: &str, braces: bool) -> String {
    let g: Vec<char> = glob.chars().collect();
    let mut out = String::from("^");
    let mut open = 0;
    let mut i = 0;
    let literal = |out: &mut String, c: char| out.push_str(&regex::escape(&c.to_string()));
    while i < g.len() {
        match g[i] {
            '*' if g.get(i + 1) == Some(&'*') => {
                let starts = i == 0 || g[i - 1] == '/';
                i += 1;
                if starts && g.get(i + 1) == Some(&'/') {
                    i += 1;
                    out.push_str("(?:.*/)?");
                } else {
                    out.push_str(".*");
                }
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '[' => {
                let not = matches!(g.get(i + 1), Some('!' | '^'));
                let from = i + 1 + usize::from(not);
                // A `]` right at the start is part of the set.
                let end = (from + 1..g.len()).find(|j| g[*j] == ']');
                match end {
                    Some(end) => {
                        out.push_str(if not { "[^/" } else { "[" });
                        for (k, c) in g[from..end].iter().enumerate() {
                            let range = *c == '-' && k > 0 && from + k + 1 < end;
                            if !c.is_alphanumeric() && !range {
                                out.push('\\');
                            }
                            out.push(*c);
                        }
                        out.push(']');
                        i = end;
                    }
                    None => out.push_str("\\["),
                }
            }
            '\\' if i + 1 < g.len() => {
                i += 1;
                literal(&mut out, g[i]);
            }
            '{' if braces && g[i..].contains(&'}') => {
                open += 1;
                out.push_str("(?:");
            }
            ',' if open > 0 => out.push('|'),
            '}' if open > 0 => {
                open -= 1;
                out.push(')');
            }
            c => literal(&mut out, c),
        }
        i += 1;
    }
    for _ in 0..open {
        out.push(')');
    }
    out.push('$');
    out
}

fn compile(glob: &str, braces: bool, ignore_case: bool) -> Option<Regex> {
    RegexBuilder::new(&to_regex(glob, braces))
        .case_insensitive(ignore_case)
        .size_limit(1 << 20)
        .build()
        .ok()
}

/// Which files a search reads: `*.rs`, `src/**/*.{ts,tsx}`. Without a `/`
/// it is the file's name, in any folder.
#[derive(Debug, Clone)]
pub(crate) struct FileGlob {
    pattern: Regex,
    whole_path: bool,
}

impl FileGlob {
    pub(crate) fn new(glob: &str) -> Result<Self, String> {
        let glob = glob.trim().replace('\\', "/");
        let glob = glob.strip_prefix("./").unwrap_or(&glob);
        let whole_path = glob.contains('/');
        let glob = glob.strip_prefix('/').unwrap_or(glob);
        compile(glob, true, true)
            .map(|pattern| Self {
                pattern,
                whole_path,
            })
            .ok_or_else(|| format!("glob inválido: {glob}"))
    }

    pub(crate) fn matches(&self, path: &Path, root: &Path) -> bool {
        if self.whole_path {
            relative(path, root).is_some_and(|r| self.pattern.is_match(&r))
        } else {
            path.file_name()
                .is_some_and(|n| self.pattern.is_match(&n.to_string_lossy()))
        }
    }
}

#[derive(Debug)]
struct Rule {
    pattern: Regex,
    /// `!…`: takes it back.
    keep: bool,
    only_folders: bool,
    /// It has a `/`: compared with the path from the `.gitignore`'s folder,
    /// not with the name alone.
    whole_path: bool,
}

fn rule(line: &str) -> Option<Rule> {
    let mut l = line.trim_end_matches(['\r', '\n']);
    while l.ends_with(' ') && !l.ends_with("\\ ") {
        l = &l[..l.len() - 1];
    }
    if l.is_empty() || l.starts_with('#') {
        return None;
    }
    let (keep, l) = match l.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, l),
    };
    let (only_folders, l) = match l.strip_suffix('/') {
        Some(rest) => (true, rest),
        None => (false, l),
    };
    let whole_path = l.contains('/');
    let l = l.strip_prefix('/').unwrap_or(l);
    if l.is_empty() {
        return None;
    }
    Some(Rule {
        // Git on Windows ignores case in names.
        pattern: compile(l, false, cfg!(windows))?,
        keep,
        only_folders,
        whole_path,
    })
}

/// The rules of the `.gitignore` files that reach a folder, the nearest
/// ones last.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ignored {
    files: Vec<Arc<(PathBuf, Vec<Rule>)>>,
}

impl Ignored {
    /// The rules reaching `root` from the folders above it, up to the one
    /// with the repository.
    pub(crate) fn above(root: &Path) -> Self {
        let mut folders = Vec::new();
        let mut here = Some(root);
        while let Some(f) = here {
            if f != root {
                folders.push(f);
            }
            if f.join(".git").exists() {
                return folders
                    .iter()
                    .rev()
                    .fold(Self::default(), |i, f| i.entering(f));
            }
            here = f.parent();
        }
        Self::default()
    }

    /// The same rules and those of the `.gitignore` in `folder`.
    pub(crate) fn entering(&self, folder: &Path) -> Self {
        let mut next = self.clone();
        let file = folder.join(".gitignore");
        let readable = std::fs::metadata(&file).is_ok_and(|m| {
            m.is_file() && m.len() <= MAX_IGNORE_BYTES && !crate::paths::is_cloud_only(&m)
        });
        if readable {
            if let Ok(bytes) = std::fs::read(&file) {
                let rules: Vec<Rule> = String::from_utf8_lossy(&bytes)
                    .trim_start_matches('\u{feff}')
                    .lines()
                    .filter_map(rule)
                    .collect();
                if !rules.is_empty() {
                    next.files.push(Arc::new((folder.to_path_buf(), rules)));
                }
            }
        }
        next
    }

    /// The last rule that matches decides, from the nearest file outwards.
    pub(crate) fn ignores(&self, path: &Path, is_folder: bool) -> bool {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        self.files
            .iter()
            .rev()
            .find_map(|f| {
                let (base, rules) = f.as_ref();
                let rel = relative(path, base)?;
                rules
                    .iter()
                    .rev()
                    .filter(|r| is_folder || !r.only_folders)
                    .find(|r| {
                        r.pattern
                            .is_match(if r.whole_path { &rel } else { name.as_ref() })
                    })
                    .map(|r| !r.keep)
            })
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_like_the_ones_people_write() {
        let root = Path::new("/r");
        for (glob, path, want) in [
            ("*.rs", "src/a/main.rs", true),
            ("*.rs", "main.rs.bak", false),
            ("*.{ts,tsx}", "a/b.tsx", true),
            ("*.{ts,tsx}", "a/b.js", false),
            ("src/*.rs", "src/main.rs", true),
            ("src/*.rs", "src/a/main.rs", false),
            ("src/**/*.rs", "src/main.rs", true),
            ("src/**/*.rs", "src/a/b/main.rs", true),
            ("./src/**", "src/a/b.txt", true),
            ("**/tests/*", "a/tests/b.py", true),
            ("a?c.[tx]*", "abc.txt", true),
            ("a[!b]c", "abc", false),
            ("a.b", "axb", false),
            ("README*", "readme.md", true),
        ] {
            let g = FileGlob::new(glob).unwrap();
            assert_eq!(g.matches(&root.join(path), root), want, "{glob} {path}");
        }
    }

    #[test]
    fn gitignore_rules_follow_git() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        std::fs::create_dir_all(r.join("sub")).unwrap();
        std::fs::create_dir(r.join(".git")).unwrap();
        std::fs::write(
            r.join(".gitignore"),
            "# comment\n*.log\n!keep.log\n/out/\ndocs/*.txt\n**/gen/**\n\\#a\n\nspace \n",
        )
        .unwrap();
        std::fs::write(r.join("sub").join(".gitignore"), "!b.log\nlocal\n").unwrap();
        let top = Ignored::default().entering(r);
        for (path, folder, want) in [
            ("a.log", false, true),
            ("x/y/a.log", false, true),
            ("keep.log", false, false),
            ("out", true, true),
            ("out", false, false),
            ("x/out", true, false),
            ("docs/a.txt", false, true),
            ("docs/b/a.txt", false, false),
            ("x/gen/a.c", false, true),
            ("#a", false, true),
            ("space", false, true),
            ("a.rs", false, false),
        ] {
            assert_eq!(top.ignores(&r.join(path), folder), want, "{path}");
        }
        // The nearest file wins, and one above reaches a search below it.
        let sub = Ignored::above(&r.join("sub")).entering(&r.join("sub"));
        assert!(!sub.ignores(&r.join("sub").join("b.log"), false));
        assert!(sub.ignores(&r.join("sub").join("c.log"), false));
        assert!(sub.ignores(&r.join("sub").join("local"), false));
    }
}
