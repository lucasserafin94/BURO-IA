//! SKILL.md, the skill format of Claude Code and Codex: a folder with a
//! `SKILL.md` (a YAML header with `name` and `description`, then a guide in
//! Markdown) and, if it wants, more files beside it.
//!
//! These files are written by other people. Nothing here runs or trusts
//! them: this module finds, reads and copies them, always inside the folder
//! they were found in. Links that leave it are refused, not followed.

use buro_capability_router::normalize;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const SKILL_FILE: &str = "SKILL.md";
const MAX_SKILL_BYTES: u64 = 256 * 1024;
/// Largest text file beside a SKILL.md the model can read.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;
const MAX_NAME: usize = 64;
/// Folders between a skills folder and a SKILL.md: some programs keep them
/// in groups (`skills/<source>/<skill>`).
const MAX_SEARCH_DEPTH: usize = 3;
const MAX_SEARCH_FOLDERS: usize = 500;
const MAX_LISTED_FILES: usize = 100;
const MAX_IMPORT_FILES: usize = 300;
const MAX_IMPORT_BYTES: u64 = 20 * 1024 * 1024;
const MAX_IMPORT_DEPTH: usize = 8;
/// What systems and tools leave in a folder, never part of a skill.
const NOT_CONTENT: &[&str] = &[".git", "__MACOSX", ".DS_Store", "node_modules"];

#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    #[error("o SKILL.md não começa com um cabeçalho entre linhas ---")]
    NoHeader,
    #[error("não dá para entender esta parte do cabeçalho: {0}")]
    BadHeader(String),
    #[error("falta \"{0}\" no cabeçalho do SKILL.md")]
    Missing(&'static str),
    #[error("\"{0}\" aparece mais de uma vez no cabeçalho do SKILL.md")]
    Repeated(&'static str),
    #[error("o nome da skill precisa ter até 64 caracteres: letras, números, espaço, - e _")]
    BadName,
    #[error("o SKILL.md não tem instruções depois do cabeçalho")]
    NoBody,
    #[error("o arquivo não é um texto UTF-8")]
    NotText,
    #[error("o arquivo é grande demais")]
    TooBig,
    #[error("caminho não permitido: {0}")]
    UnsafePath(String),
    #[error("há um link para outro lugar: {0}")]
    Link(String),
    #[error("arquivo não encontrado na skill: {0}")]
    NotFound(String),
    #[error("não achei um SKILL.md na raiz nem em uma pasta logo dentro")]
    NoSkill,
    #[error("há mais de uma skill aí; escolha a pasta de uma só")]
    SeveralSkills,
    #[error("é grande demais para uma skill (o limite é 300 arquivos e 20 MB)")]
    TooMuch,
    #[error("já existe uma skill importada com o nome \"{0}\"; apague a antiga antes")]
    AlreadyImported(String),
    #[error("o .zip não pôde ser lido: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("não foi possível ler ou gravar: {0}")]
    Io(#[from] std::io::Error),
}

/// What a SKILL.md says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDoc {
    pub name: String,
    /// One line.
    pub description: String,
    pub body: String,
}

/// Reads a SKILL.md. Of the header only `name` and `description` are used;
/// other fields are skipped whatever they hold.
pub fn parse(text: &str) -> Result<SkillDoc, SkillError> {
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace(hidden, "");
    let (first, rest) = text.split_once('\n').ok_or(SkillError::NoHeader)?;
    if first.trim_end() != "---" {
        return Err(SkillError::NoHeader);
    }
    let mut header: Vec<&str> = Vec::new();
    let mut body = None;
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        at += line.len();
        if line.trim_end() == "---" {
            body = Some(rest[at..].trim());
            break;
        }
        header.push(line.trim_end());
    }
    let body = body.ok_or(SkillError::NoHeader)?;
    let (name, description) = fields(&header)?;
    let name = name.ok_or(SkillError::Missing("name"))?;
    let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_');
    if name.chars().count() > MAX_NAME || !name.chars().all(plain) {
        return Err(SkillError::BadName);
    }
    let description = description.ok_or(SkillError::Missing("description"))?;
    if body.is_empty() {
        return Err(SkillError::NoBody);
    }
    Ok(SkillDoc {
        name,
        description,
        body: body.to_string(),
    })
}

/// Characters that show nothing (or reorder the line) on the screen but that
/// a model reads: with them, the person would approve one text and the model
/// would get another. Unicode tags, extra variation selectors, bidi controls.
fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{E0000}'..='\u{E0FFF}'
    )
}

type Field = Option<String>;

/// `name` and `description` of the header; `None` for one that is absent or
/// empty.
fn fields(header: &[&str]) -> Result<(Field, Field), SkillError> {
    let mut name: Field = None;
    let mut description: Field = None;
    let mut i = 0;
    while i < header.len() {
        let line = header[i];
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .filter(|(k, v)| is_key(k) && (v.is_empty() || v.starts_with([' ', '\t'])))
            .ok_or_else(|| SkillError::BadHeader(line.chars().take(60).collect()))?;
        // Everything up to the next key belongs to this one.
        let from = i;
        while i < header.len() && continues(header[i]) {
            i += 1;
        }
        let (slot, key) = match key {
            "name" => (&mut name, "name"),
            "description" => (&mut description, "description"),
            _ => continue,
        };
        if slot.is_some() {
            return Err(SkillError::Repeated(key));
        }
        *slot = Some(one_line(&scalar(key, value.trim(), &header[from..i])?));
    }
    Ok((
        name.filter(|n| !n.is_empty()),
        description.filter(|d| !d.is_empty()),
    ))
}

fn is_key(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn continues(line: &str) -> bool {
    line.is_empty() || line.starts_with([' ', '\t', '#']) || line == "-" || line.starts_with("- ")
}

/// One line, without control characters.
fn one_line(s: &str) -> String {
    s.split_whitespace()
        .map(|w| w.chars().filter(|c| !c.is_control() && !hidden(*c)).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A text value: plain, quoted, or a block (`|`, `>`). Lists, maps, anchors
/// and tags are refused, not guessed.
fn scalar(key: &str, value: &str, more: &[&str]) -> Result<String, SkillError> {
    let bad = || SkillError::BadHeader(key.to_string());
    if value.starts_with(['|', '>']) {
        let marks = without_comment(&value[1..]);
        if !marks
            .chars()
            .all(|c| matches!(c, '+' | '-') || c.is_ascii_digit())
        {
            return Err(bad());
        }
        let lines: Vec<&str> = more
            .iter()
            .take_while(|l| l.is_empty() || l.starts_with([' ', '\t']))
            .map(|l| l.trim())
            .collect();
        return Ok(lines.join("\n"));
    }
    let quoted = value.starts_with(['"', '\'']);
    let text = std::iter::once(value)
        .chain(more.iter().map(|l| l.trim()))
        .map(|l| if quoted { l } else { without_comment(l) })
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if quoted {
        return unquote(&text).ok_or_else(bad);
    }
    if text.starts_with(['[', '{', '&', '*', '!', '%', '@', '`']) || text.starts_with("- ") {
        return Err(bad());
    }
    Ok(text)
}

fn without_comment(l: &str) -> &str {
    if l.starts_with('#') {
        return "";
    }
    l.find(" #").map_or(l, |i| &l[..i]).trim_end()
}

/// The text between quotes; `None` when they do not close or an escape is
/// unknown.
fn unquote(s: &str) -> Option<String> {
    let mut chars = s.chars();
    let quote = chars.next()?;
    let mut out = String::new();
    loop {
        let c = chars.next()?;
        if c == quote {
            // In single quotes, '' is one quote.
            if quote == '\'' && chars.as_str().starts_with('\'') {
                chars.next();
                out.push(c);
                continue;
            }
            break;
        }
        if c != '\\' || quote == '\'' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            'n' => '\n',
            't' => '\t',
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)?
            }
            c @ ('"' | '\\' | '/' | ' ') => c,
            _ => return None,
        });
    }
    let after = chars.as_str().trim();
    (after.is_empty() || after.starts_with('#')).then_some(out)
}

/// Where a skill was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// BURO's own folder: the person imported it.
    Imported,
    /// `~/.claude/skills` (Claude Code).
    Claude,
    /// `~/.agents/skills` (Codex and others).
    Agents,
    /// The open project's `.claude/skills` or `.agents/skills`.
    Project,
}

#[derive(Debug, Clone)]
pub struct FoundSkill {
    /// Of the folder, so the same skill in two projects is two skills.
    pub id: String,
    pub origin: Origin,
    pub doc: SkillDoc,
    /// The real folder, links resolved.
    pub dir: PathBuf,
    /// Of the SKILL.md as it is now: what the person saw when enabling it.
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokenSkill {
    pub origin: Origin,
    pub dir: PathBuf,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Found {
    pub skills: Vec<FoundSkill>,
    pub broken: Vec<BrokenSkill>,
}

impl Found {
    /// Adds the skills under `base/sub`. `base` is a folder the person lets
    /// BURO look in; a `sub` that is a link out of it is not read.
    pub fn add(&mut self, base: &Path, sub: &[&str], origin: Origin) {
        let Ok(base) = base.canonicalize() else {
            return;
        };
        let Ok(root) = base.join(sub.iter().collect::<PathBuf>()).canonicalize() else {
            return;
        };
        if !root.starts_with(&base) {
            return;
        }
        // The home folder can also be the open project.
        let mut seen: HashSet<PathBuf> = self
            .skills
            .iter()
            .map(|s| s.dir.clone())
            .chain(self.broken.iter().map(|b| b.dir.clone()))
            .collect();
        let mut todo = vec![(root.clone(), 0)];
        let mut visited = 0;
        while let Some((dir, depth)) = todo.pop() {
            visited += 1;
            if visited > MAX_SEARCH_FOLDERS {
                break;
            }
            if !seen.insert(dir.clone()) {
                continue;
            }
            if depth > 0 && dir.join(SKILL_FILE).exists() {
                match load(&dir, origin) {
                    Ok(s) => self.skills.push(s),
                    Err(e) => self.broken.push(BrokenSkill {
                        origin,
                        dir,
                        reason: e.to_string(),
                    }),
                }
                continue;
            }
            if depth == MAX_SEARCH_DEPTH {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten().take(MAX_SEARCH_FOLDERS) {
                if e.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let Ok(real) = e.path().canonicalize() else {
                    continue;
                };
                if !real.is_dir() {
                    continue;
                }
                if real.starts_with(&root) {
                    todo.push((real, depth + 1));
                } else if seen.insert(e.path()) {
                    self.broken.push(BrokenSkill {
                        origin,
                        dir: e.path(),
                        reason: "é um atalho para fora da pasta de skills".into(),
                    });
                }
            }
        }
        // `read_dir` has no order; the list must not move between turns.
        self.skills.sort_by(|a, b| {
            (a.origin as u8, &a.doc.name, &a.dir).cmp(&(b.origin as u8, &b.doc.name, &b.dir))
        });
        self.broken.sort_by(|a, b| a.dir.cmp(&b.dir));
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The skill in `dir`, a real path (links resolved).
fn load(dir: &Path, origin: Origin) -> Result<FoundSkill, SkillError> {
    let bytes = read_inside(dir, SKILL_FILE, MAX_SKILL_BYTES)?;
    let doc = parse(std::str::from_utf8(&bytes).map_err(|_| SkillError::NotText)?)?;
    Ok(FoundSkill {
        id: hex_digest(dir.to_string_lossy().as_bytes()),
        origin,
        doc,
        dir: dir.to_path_buf(),
        hash: hex_digest(&bytes),
    })
}

/// A path made only of plain names, with either separator. Refuses what
/// leaves the folder and what Windows reads as something else (drives,
/// alternate streams, device names, names ending in a dot or a space).
pub fn relative(path: &str) -> Result<PathBuf, SkillError> {
    let unsafe_path = || SkillError::UnsafePath(path.chars().take(120).collect());
    let slashed = path.replace('\\', "/");
    if slashed.starts_with('/') {
        return Err(unsafe_path());
    }
    let mut out = PathBuf::new();
    for part in slashed.split('/').filter(|p| !p.is_empty() && *p != ".") {
        // `..` ends in a dot too.
        if part.ends_with(['.', ' '])
            || part.contains([':', '*', '?', '"', '<', '>', '|'])
            || part.chars().any(char::is_control)
            || is_device(part)
        {
            return Err(unsafe_path());
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return Err(unsafe_path());
    }
    Ok(out)
}

/// `NUL`, `con.txt`, `COM1`…
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
}

/// The bytes of `path` inside `dir`, only if it really is inside, links
/// resolved, and has at most `max` bytes.
fn read_inside(dir: &Path, path: &str, max: u64) -> Result<Vec<u8>, SkillError> {
    let not_found = || SkillError::NotFound(path.chars().take(120).collect());
    let inside = relative(path)?;
    let root = dir.canonicalize()?;
    let real = root.join(inside).canonicalize().map_err(|_| not_found())?;
    if !real.starts_with(&root) {
        return Err(SkillError::Link(path.to_string()));
    }
    if !real.is_file() {
        return Err(not_found());
    }
    read_limited(std::fs::File::open(real)?, max)?.ok_or(SkillError::TooBig)
}

/// Everything in `source`, `None` when it has more than `max` bytes. The
/// size a file or a .zip declares is not relied on.
fn read_limited(source: impl Read, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    source.take(max + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= max).then_some(bytes))
}

/// A text file of the skill in `dir`.
pub fn read_text(dir: &Path, path: &str) -> Result<String, SkillError> {
    let bytes = read_inside(dir, path, MAX_TEXT_BYTES)?;
    if bytes.contains(&0) {
        return Err(SkillError::NotText);
    }
    let text = String::from_utf8(bytes).map_err(|_| SkillError::NotText)?;
    Ok(text.replace(hidden, ""))
}

/// The files beside the SKILL.md, with `/`, in order. Links are left out.
pub fn files_beside(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut todo = vec![(dir.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            if out.len() >= MAX_LISTED_FILES {
                break;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if NOT_CONTENT.contains(&name.as_str()) {
                continue;
            }
            let path = format!("{prefix}{name}");
            if kind.is_dir() && depth < MAX_IMPORT_DEPTH {
                todo.push((e.path(), format!("{path}/"), depth + 1));
            } else if kind.is_file() && path != SKILL_FILE {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

type Files = Vec<(PathBuf, Vec<u8>)>;

/// Copies the skill in a folder or a .zip into `skills_dir`, whole or not at
/// all, and returns what was imported. Never replaces one already there.
pub fn import(source: &Path, skills_dir: &Path) -> Result<FoundSkill, SkillError> {
    let files = one_skill(if source.is_dir() {
        folder_files(source)?
    } else {
        zip_files(source)?
    })?;
    let (_, main) = files
        .iter()
        .find(|(p, _)| p.as_path() == Path::new(SKILL_FILE))
        .ok_or(SkillError::NoSkill)?;
    if main.len() as u64 > MAX_SKILL_BYTES {
        return Err(SkillError::TooBig);
    }
    let doc = parse(std::str::from_utf8(main).map_err(|_| SkillError::NotText)?)?;
    let folder = folder_name(&doc.name);
    std::fs::create_dir_all(skills_dir)?;
    let target = skills_dir.join(&folder);
    if target.exists() {
        return Err(SkillError::AlreadyImported(doc.name));
    }
    // The search skips names that start with a dot: a copy that stopped
    // halfway is never a skill.
    let staging = skills_dir.join(format!(".{folder}"));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    let copied = save_files(&staging, &files).and_then(|()| std::fs::rename(&staging, &target));
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e.into());
    }
    load(&target.canonicalize()?, Origin::Imported)
}

/// "Revisão de Contrato" → "skill-revisao-de-contrato". The prefix keeps a
/// device name ("con") from being the folder's.
fn folder_name(name: &str) -> String {
    let slug: Vec<String> = normalize(name)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    format!("skill-{}", slug.join("-"))
}

fn save_files(dir: &Path, files: &[(PathBuf, Vec<u8>)]) -> std::io::Result<()> {
    use std::io::Write;
    for (path, bytes) in files {
        let path = dir.join(path);
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        // Two names that are one file here ("a.md", "A.md") are an error,
        // never the second over the first.
        std::fs::File::create_new(path)?.write_all(bytes)?;
    }
    Ok(())
}

/// The files of the one skill in `files`, from its own folder: at the top or
/// in a folder right inside.
fn one_skill(files: Files) -> Result<Files, SkillError> {
    let mut tops: Vec<PathBuf> = files
        .iter()
        .filter(|(p, _)| p.file_name().is_some_and(|n| n == SKILL_FILE))
        .filter_map(|(p, _)| p.parent().map(Path::to_path_buf))
        .filter(|p| p.components().count() <= 1)
        .collect();
    let top = if tops.iter().any(|t| t.as_os_str().is_empty()) {
        PathBuf::new()
    } else if tops.len() > 1 {
        return Err(SkillError::SeveralSkills);
    } else {
        tops.pop().ok_or(SkillError::NoSkill)?
    };
    Ok(files
        .into_iter()
        .filter_map(|(p, bytes)| {
            let inside = p.strip_prefix(&top).ok()?.to_path_buf();
            Some((inside, bytes))
        })
        .collect())
}

/// Adds a file within the import limits.
fn keep(
    files: &mut Files,
    left: &mut u64,
    path: PathBuf,
    source: impl Read,
) -> Result<(), SkillError> {
    if files.len() >= MAX_IMPORT_FILES {
        return Err(SkillError::TooMuch);
    }
    let bytes = read_limited(source, *left)?.ok_or(SkillError::TooMuch)?;
    *left -= bytes.len() as u64;
    files.push((path, bytes));
    Ok(())
}

fn folder_files(source: &Path) -> Result<Files, SkillError> {
    let mut files = Files::new();
    let mut left = MAX_IMPORT_BYTES;
    let mut todo = vec![(source.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = todo.pop() {
        if depth > MAX_IMPORT_DEPTH || todo.len() > MAX_IMPORT_FILES {
            return Err(SkillError::TooMuch);
        }
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|n| SkillError::UnsafePath(n.to_string_lossy().into_owned()))?;
            if NOT_CONTENT.contains(&name.as_str()) {
                continue;
            }
            let path = format!("{prefix}{name}");
            // Of the entry itself: a link is seen as a link.
            let kind = e.file_type()?;
            if kind.is_symlink() {
                return Err(SkillError::Link(path));
            }
            if kind.is_dir() {
                todo.push((e.path(), format!("{path}/"), depth + 1));
            } else if kind.is_file() {
                let inside = relative(&path)?;
                let file = std::fs::File::open(e.path())?;
                keep(&mut files, &mut left, inside, file)?;
            }
        }
    }
    Ok(files)
}

fn zip_files(source: &Path) -> Result<Files, SkillError> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(source)?)?;
    // Folders and what is skipped count too, with room to spare.
    if zip.len() > 4 * MAX_IMPORT_FILES {
        return Err(SkillError::TooMuch);
    }
    let mut files = Files::new();
    let mut left = MAX_IMPORT_BYTES;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        if entry.is_symlink() {
            return Err(SkillError::Link(name));
        }
        // Checked for folders too: one bad name refuses the whole file.
        let path = relative(&name)?;
        let skipped = path
            .iter()
            .any(|p| p.to_str().is_some_and(|p| NOT_CONTENT.contains(&p)));
        if entry.is_dir() || skipped {
            continue;
        }
        if path.components().count() > MAX_IMPORT_DEPTH {
            return Err(SkillError::TooMuch);
        }
        keep(&mut files, &mut left, path, &mut entry)?;
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const GOOD: &str = "---\nname: contratos\ndescription: Revisa contratos.\n---\n\nLeia tudo.\n";

    fn skill(dir: &Path, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(SKILL_FILE), text).unwrap();
    }

    fn found(base: &Path) -> Found {
        let mut f = Found::default();
        f.add(base, &[".claude", "skills"], Origin::Project);
        f
    }

    fn zip_with(path: &Path, files: &[(&str, &str)], link: Option<(&str, &str)>) {
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, text) in files {
            w.start_file(*name, options).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        if let Some((name, target)) = link {
            w.add_symlink(name, target, options).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn reads_name_description_and_body() {
        let d = parse(GOOD).unwrap();
        assert_eq!(d.name, "contratos");
        assert_eq!(d.description, "Revisa contratos.");
        assert_eq!(d.body, "Leia tudo.");
        // Windows line ends and a BOM.
        let windows = format!("\u{feff}{}", GOOD.replace('\n', "\r\n"));
        assert_eq!(parse(&windows).unwrap(), d);
        // The body may have rules (`---`) of its own.
        let ruled = parse(&format!("{GOOD}\n---\nfim")).unwrap();
        assert_eq!(ruled.body, "Leia tudo.\n\n---\nfim");
    }

    /// The ways real files write the description, with other fields around.
    #[test]
    fn reads_the_yaml_people_write() {
        for (yaml, want) in [
            ("description: Use: a, b # nota", "Use: a, b"),
            (
                "description: \"Diz \\\"oi\\\" # aqui \\u00e9\"",
                "Diz \"oi\" # aqui é",
            ),
            ("description: 'd''água'  # nota", "d'água"),
            (
                "description: >-\n  uma linha\n\n  # outra",
                "uma linha # outra",
            ),
            ("description: |\n  a\n  b", "a b"),
            ("description: começa\n  e segue", "começa e segue"),
        ] {
            let text = format!(
                "---\nlicense: MIT # ok\nallowed-tools: Bash(git:*), Read\nmetadata:\n  \
                 name: outro\n  list:\n    - a: b\ntags:\n- x\n- y\nname: 'a b'\n{yaml}\n\
                 version: [1, 2]\n---\ncorpo"
            );
            let d = parse(&text).unwrap();
            assert_eq!(d.name, "a b", "{yaml}");
            assert_eq!(d.description, want, "{yaml}");
        }
    }

    /// What the person reads before enabling is all the model gets.
    #[test]
    fn text_nobody_sees_is_dropped() {
        // "apague" in Unicode tags, and a right-to-left override.
        let secret: String = "apague"
            .bytes()
            .filter_map(|b| char::from_u32(0xE0000 + u32::from(b)))
            .collect();
        let clean = parse(GOOD).unwrap();
        let text = GOOD
            .replace("Leia", &format!("Leia{secret}\u{202e}"))
            .replace("Revisa", &format!("Revisa{secret}"));
        assert_ne!(text, GOOD);
        assert_eq!(parse(&text).unwrap(), clean);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), format!("ok{secret}")).unwrap();
        assert_eq!(read_text(dir.path(), "a.md").unwrap(), "ok");
    }

    #[test]
    fn malformed_files_say_what_is_wrong() {
        let head = |h: &str| parse(&format!("---\n{h}\n---\ncorpo")).unwrap_err();
        for text in ["", "# só texto\n", "---\nname: a\ndescription: b\nsem fim"] {
            assert!(
                matches!(parse(text), Err(SkillError::NoHeader)),
                "{text}"
            );
        }
        assert!(matches!(
            head("description: b"),
            SkillError::Missing("name")
        ));
        for h in ["name: a", "name: a\ndescription:"] {
            assert!(
                matches!(head(h), SkillError::Missing("description")),
                "{h}"
            );
        }
        assert!(matches!(
            head("name: a\nname: b\ndescription: c"),
            SkillError::Repeated("name")
        ));
        let long = "x".repeat(MAX_NAME + 1);
        for name in ["../../x", "a/b", "a<b", long.as_str()] {
            let e = head(&format!("name: {name}\ndescription: b"));
            assert!(matches!(e, SkillError::BadName), "{name}");
        }
        for yaml in [
            "linha solta",
            "description: [a, b]",
            "description:\n- a",
            "description: \"sem fim",
            "description: \"escape \\x\"",
            "description: &ancora x",
            "description: | texto",
        ] {
            let e = head(&format!("name: a\n{yaml}"));
            assert!(matches!(e, SkillError::BadHeader(_)), "{yaml}");
        }
        assert!(matches!(
            parse("---\nname: a\ndescription: b\n---\n  \n"),
            Err(SkillError::NoBody)
        ));
    }

    #[test]
    fn finds_skills_and_names_the_broken_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".claude").join("skills");
        skill(&root.join("contratos"), GOOD);
        skill(&root.join("grupo").join("outra"), GOOD);
        skill(&root.join("ruim"), "sem cabeçalho");
        skill(&root.join(".escondida"), GOOD);
        std::fs::create_dir_all(root.join("vazia")).unwrap();
        std::fs::create_dir_all(root.join("latin")).unwrap();
        std::fs::write(root.join("latin").join(SKILL_FILE), b"---\nname: \xe9").unwrap();
        let mut f = found(dir.path());
        assert_eq!(f.skills.len(), 2, "{:?}", f.skills);
        assert_ne!(f.skills[0].id, f.skills[1].id);
        assert_eq!(f.skills[0].hash, f.skills[1].hash);
        assert_eq!(f.broken.len(), 2, "{:?}", f.broken);
        // The same folder again (the project is the home folder): once.
        f.add(dir.path(), &[".claude", "skills"], Origin::Claude);
        assert_eq!((f.skills.len(), f.broken.len()), (2, 2));
        // Changing the text changes the hash, not which skill it is.
        let before = f.skills[0].clone();
        skill(&before.dir, &GOOD.replace("tudo", "nada"));
        let now = found(dir.path());
        let now = now.skills.iter().find(|s| s.id == before.id).unwrap();
        assert_ne!(now.hash, before.hash);
    }

    #[test]
    fn a_huge_skill_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let big = format!("{GOOD}{}", "a".repeat(MAX_SKILL_BYTES as usize));
        let root = dir.path().join(".claude").join("skills");
        skill(&root.join("grande"), &big);
        let f = found(dir.path());
        assert!(f.skills.is_empty());
        assert_eq!(f.broken.len(), 1);
    }

    #[test]
    fn paths_that_leave_the_skill_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let s = dir.path().join("skill");
        skill(&s, GOOD);
        std::fs::create_dir_all(s.join("ref")).unwrap();
        std::fs::write(s.join("ref").join("a.md"), "ok").unwrap();
        std::fs::write(s.join("bin.dat"), [1u8, 0, 2]).unwrap();
        std::fs::write(dir.path().join("segredo.txt"), "senha").unwrap();
        assert_eq!(read_text(&s, "ref/a.md").unwrap(), "ok");
        assert_eq!(read_text(&s, "ref\\a.md").unwrap(), "ok");
        let whole = dir.path().join("segredo.txt").display().to_string();
        for bad in [
            "../segredo.txt",
            "ref/../../segredo.txt",
            "..\\segredo.txt",
            whole.as_str(),
            "/etc/passwd",
            "C:segredo.txt",
            "ref/a.md:oculto",
            ".. /segredo.txt",
            "NUL",
            "ref/con.txt",
            "",
            ".",
        ] {
            assert!(
                matches!(read_text(&s, bad), Err(SkillError::UnsafePath(_))),
                "{bad}"
            );
        }
        for missing in ["nao-existe.md", "ref"] {
            assert!(
                matches!(read_text(&s, missing), Err(SkillError::NotFound(_))),
                "{missing}"
            );
        }
        assert!(matches!(read_text(&s, "bin.dat"), Err(SkillError::NotText)));
        assert_eq!(files_beside(&s), ["bin.dat", "ref/a.md"]);
    }

    /// A link inside a skill that leads out of it is not read, listed or
    /// imported; a skills folder that is itself a link out is not searched.
    #[cfg(unix)]
    #[test]
    fn links_that_leave_the_skill_are_refused() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("segredo.txt"), "senha").unwrap();
        skill(&outside.path().join("fora"), GOOD);

        let root = dir.path().join(".claude").join("skills");
        let s = root.join("contratos");
        skill(&s, GOOD);
        symlink(outside.path().join("segredo.txt"), s.join("dica.txt")).unwrap();
        symlink(outside.path(), s.join("pasta")).unwrap();
        symlink(outside.path().join("fora"), root.join("atalho")).unwrap();
        for path in ["dica.txt", "pasta/segredo.txt"] {
            assert!(
                matches!(read_text(&s, path), Err(SkillError::Link(_))),
                "{path}"
            );
        }
        assert!(files_beside(&s).is_empty());
        let f = found(dir.path());
        assert_eq!((f.skills.len(), f.broken.len()), (1, 1));
        let to = dir.path().join("buro");
        assert!(matches!(import(&s, &to), Err(SkillError::Link(_))));
        assert!(!to.exists());

        // The SKILL.md itself is a link out.
        let bait = root.join("isca");
        std::fs::create_dir_all(&bait).unwrap();
        let real = outside.path().join("fora").join(SKILL_FILE);
        symlink(real, bait.join(SKILL_FILE)).unwrap();
        let f = found(dir.path());
        assert_eq!((f.skills.len(), f.broken.len()), (1, 2));

        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join(".claude")).unwrap();
        symlink(outside.path(), other.path().join(".claude").join("skills")).unwrap();
        assert!(found(other.path()).skills.is_empty());
    }

    #[test]
    fn imports_a_folder_or_a_zip_whole() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("buro").join("skills");
        let from = dir.path().join("minha");
        skill(&from, GOOD);
        std::fs::create_dir_all(from.join("ref")).unwrap();
        std::fs::write(from.join("ref").join("a.md"), "ok").unwrap();
        std::fs::create_dir_all(from.join(".git")).unwrap();
        std::fs::write(from.join(".git").join("config"), "x").unwrap();
        let s = import(&from, &to).unwrap();
        assert_eq!(s.doc.name, "contratos");
        assert_eq!(files_beside(&s.dir), ["ref/a.md"]);
        assert!(from.join(SKILL_FILE).exists(), "the original stays");
        // Found again as the same skill, and never replaced.
        let mut f = Found::default();
        f.add(&dir.path().join("buro"), &["skills"], Origin::Imported);
        assert_eq!(f.skills.len(), 1);
        assert_eq!(f.skills[0].id, s.id);
        assert!(matches!(
            import(&from, &to),
            Err(SkillError::AlreadyImported(_))
        ));

        // A .zip with the skill inside one folder.
        let zip = dir.path().join("s.zip");
        let text = GOOD.replace("contratos", "Revisão rápida");
        zip_with(
            &zip,
            &[
                ("pacote/SKILL.md", text.as_str()),
                ("pacote/dicas.md", "d"),
                ("__MACOSX/pacote/._SKILL.md", "x"),
            ],
            None,
        );
        let s = import(&zip, &to).unwrap();
        assert!(s.dir.ends_with("skill-revisao-rapida"), "{:?}", s.dir);
        assert_eq!(files_beside(&s.dir), ["dicas.md"]);
    }

    #[test]
    fn a_zip_cannot_write_outside_or_bring_links() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("skills");
        let zip = dir.path().join("s.zip");
        for bad in [
            "../fora.txt",
            "a/../../fora.txt",
            "/fora.txt",
            "C:/fora.txt",
            "..\\fora.txt",
        ] {
            zip_with(&zip, &[("SKILL.md", GOOD), (bad, "x")], None);
            assert!(
                matches!(import(&zip, &to), Err(SkillError::UnsafePath(_))),
                "{bad}"
            );
        }
        let link = Some(("dica.txt", "../../segredo.txt"));
        zip_with(&zip, &[("SKILL.md", GOOD)], link);
        assert!(matches!(import(&zip, &to), Err(SkillError::Link(_))));
        assert!(!to.exists());
        assert!(!dir.path().join("fora.txt").exists());
    }

    #[test]
    fn imports_have_limits() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("skills");
        let zip = dir.path().join("s.zip");
        // A small .zip that opens into more than the limit.
        let big = "0".repeat(MAX_IMPORT_BYTES as usize + 1);
        zip_with(&zip, &[("SKILL.md", GOOD), ("a.txt", big.as_str())], None);
        assert!(std::fs::metadata(&zip).unwrap().len() < MAX_IMPORT_BYTES / 10);
        assert!(matches!(import(&zip, &to), Err(SkillError::TooMuch)));

        let many: Vec<String> = (0..=MAX_IMPORT_FILES).map(|i| format!("{i}.txt")).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|n| (n.as_str(), "x")).collect();
        zip_with(&zip, &many, None);
        assert!(matches!(import(&zip, &to), Err(SkillError::TooMuch)));

        zip_with(&zip, &[("a/SKILL.md", GOOD), ("b/SKILL.md", GOOD)], None);
        assert!(matches!(
            import(&zip, &to),
            Err(SkillError::SeveralSkills)
        ));
        zip_with(&zip, &[("leia.md", "x")], None);
        assert!(matches!(import(&zip, &to), Err(SkillError::NoSkill)));
        std::fs::write(&zip, "não é um zip").unwrap();
        assert!(matches!(import(&zip, &to), Err(SkillError::Zip(_))));
        assert!(!to.exists());
    }
}
