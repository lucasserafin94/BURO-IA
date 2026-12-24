//! Tasks that start when a file arrives in a folder: "quando chegar um PDF
//! em Downloads, faça um resumo", "vigie a pasta Notas e me avise". Read by
//! rules, like the times. A sentence that is not clearly such a request is
//! left alone: it goes on as a normal message.

use crate::{Parsed, Schedule, TaskDraft, TaskKind};
use buro_capability_router::normalize;
use serde::{Deserialize, Serialize};

/// The files a folder task is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    #[default]
    Any,
    Pdf,
    Image,
    Sheet,
    Document,
    Audio,
    Video,
    Zip,
}

impl FileKind {
    fn extensions(self) -> &'static [&'static str] {
        match self {
            FileKind::Any => &[],
            FileKind::Pdf => &["pdf"],
            FileKind::Image => &["jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "tiff"],
            FileKind::Sheet => &["xlsx", "xls", "xlsm", "csv", "ods", "tsv"],
            FileKind::Document => &["pdf", "docx", "doc", "odt", "rtf", "txt", "md"],
            FileKind::Audio => &["mp3", "wav", "m4a", "ogg", "opus", "flac", "aac"],
            FileKind::Video => &["mp4", "mkv", "mov", "avi", "webm", "m4v"],
            FileKind::Zip => &["zip", "rar", "7z"],
        }
    }

    /// Whether a file with this name is of the kind asked for.
    pub fn accepts(self, name: &str) -> bool {
        if self == FileKind::Any {
            return true;
        }
        name.rsplit_once('.').is_some_and(|(_, ext)| {
            self.extensions()
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
    }

    /// "um PDF", "uma imagem"…
    pub fn describe(self) -> &'static str {
        match self {
            FileKind::Any => "um arquivo",
            FileKind::Pdf => "um PDF",
            FileKind::Image => "uma imagem",
            FileKind::Sheet => "uma planilha",
            FileKind::Document => "um documento",
            FileKind::Audio => "um áudio",
            FileKind::Video => "um vídeo",
            FileKind::Zip => "um arquivo compactado",
        }
    }
}

const WATCH: &[&str] = &[
    "vigie",
    "vigia",
    "vigiar",
    "monitore",
    "monitora",
    "monitorar",
    "observe",
    "observa",
    "acompanhe",
    "acompanha",
    "watch",
    "monitor",
];
/// What opens the "when a file arrives" part.
const WHENEVER: &[&[&str]] = &[
    &["sempre", "que"],
    &["toda", "vez", "que"],
    &["cada", "vez", "que"],
    &["assim", "que"],
    &["quando"],
    &["every", "time"],
    &["whenever"],
    &["when"],
];
const ARRIVES: &[&str] = &[
    "chegar",
    "chegarem",
    "chega",
    "chegam",
    "aparecer",
    "aparecerem",
    "aparece",
    "cair",
    "cairem",
    "cai",
    "entrar",
    "entrarem",
    "entra",
    "surgir",
    "surgirem",
    "tiver",
    "arrives",
    "arrive",
    "appears",
    "appear",
    "lands",
    "shows",
];
const FOLDER_WORDS: &[&str] = &["pasta", "diretorio", "folder", "directory"];
const LOCATORS: &[&str] = &[
    "na", "no", "em", "nessa", "nesta", "in", "into", "to", "dentro",
];
/// Words between the locator and the name.
const BEFORE_NAME: &[&str] = &[
    "a", "o", "the", "minha", "meu", "my", "de", "do", "da", "dos", "das", "of", "chamada",
    "called",
];
/// System folders, as people say them (longest first).
const KNOWN: &[&[&str]] = &[
    &["area", "de", "trabalho"],
    &["meus", "documentos"],
    &["downloads"],
    &["documentos"],
    &["documents"],
    &["desktop"],
    &["imagens"],
    &["pictures"],
    &["videos"],
    &["musicas"],
];
/// Words that ask for something to be done with the files.
const ACTIONS: &[&str] = &[
    "analise",
    "analisa",
    "anote",
    "anota",
    "avalie",
    "compare",
    "confira",
    "confere",
    "conte",
    "converta",
    "converte",
    "copie",
    "copia",
    "corrija",
    "corrige",
    "crie",
    "cria",
    "descreva",
    "descreve",
    "diga",
    "diz",
    "escreva",
    "escreve",
    "explique",
    "explica",
    "extraia",
    "extrai",
    "faca",
    "faz",
    "gere",
    "gera",
    "guarde",
    "guarda",
    "leia",
    "le",
    "liste",
    "lista",
    "mande",
    "manda",
    "mostre",
    "mostra",
    "mova",
    "move",
    "organize",
    "organiza",
    "passe",
    "procure",
    "procura",
    "renomeie",
    "renomeia",
    "resuma",
    "resume",
    "salve",
    "salva",
    "separe",
    "separa",
    "some",
    "traduza",
    "traduz",
    "transcreva",
    "transcreve",
    "transforme",
    "transforma",
    "verifique",
    "verifica",
    "analyze",
    "check",
    "convert",
    "copy",
    "describe",
    "extract",
    "list",
    "make",
    "read",
    "rename",
    "summarize",
    "translate",
    "write",
];
const TELL_ME: &[&[&str]] = &[
    &["me", "avise"],
    &["me", "avisa"],
    &["me", "avisar"],
    &["me", "notifique"],
    &["me", "notifica"],
    &["me", "lembre"],
    &["me", "lembra"],
    &["avise-me"],
    &["lembre-me"],
    &["avise"],
    &["notify", "me"],
    &["tell", "me"],
    &["remind", "me"],
];
const MAKE_TASK: &[&[&str]] = &[
    &["crie", "uma", "tarefa"],
    &["cria", "uma", "tarefa"],
    &["criar", "uma", "tarefa"],
];
/// Left at the edges of what is asked once the other parts are taken out.
const GLUE: &[&str] = &[
    "e", "and", "de", "para", "pra", "to", "que", "entao", "then", "por", "favor",
];

fn file_word(w: &str) -> Option<FileKind> {
    Some(match w {
        "arquivo" | "arquivos" | "file" | "files" => FileKind::Any,
        "pdf" | "pdfs" => FileKind::Pdf,
        "imagem" | "imagens" | "foto" | "fotos" | "image" | "images" | "photo" | "photos" => {
            FileKind::Image
        }
        "planilha" | "planilhas" | "spreadsheet" | "spreadsheets" => FileKind::Sheet,
        "documento" | "documentos" | "document" | "documents" => FileKind::Document,
        "audio" | "audios" => FileKind::Audio,
        "video" | "videos" => FileKind::Video,
        "zip" | "zips" => FileKind::Zip,
        _ => return None,
    })
}

struct Words<'a> {
    original: Vec<&'a str>,
    plain: Vec<String>,
    used: Vec<bool>,
}

impl<'a> Words<'a> {
    fn new(text: &'a str) -> Self {
        let original: Vec<&str> = text.split_whitespace().collect();
        let plain: Vec<String> = original
            .iter()
            .map(|w| {
                normalize(w)
                    .trim_matches(|c: char| ",.!?;:\"'()“”".contains(c))
                    .to_string()
            })
            .collect();
        Self {
            used: vec![false; plain.len()],
            original,
            plain,
        }
    }

    fn at(&self, i: usize) -> &str {
        self.plain.get(i).map_or("", String::as_str)
    }

    /// The length of the first of `phrases` found at `i`.
    fn phrase(&self, i: usize, phrases: &[&[&str]]) -> Option<usize> {
        phrases
            .iter()
            .find(|p| p.iter().enumerate().all(|(k, w)| self.at(i + k) == *w))
            .map(|p| p.len())
    }

    fn take(&mut self, from: usize, to: usize) {
        for u in self.used.iter_mut().take(to).skip(from) {
            *u = true;
        }
    }

    /// Takes every one of `phrases` out; whether there was any.
    fn take_all(&mut self, phrases: &[&[&str]]) -> bool {
        let mut found = false;
        for i in 0..self.plain.len() {
            if let Some(n) = self.phrase(i, phrases).filter(|_| !self.used[i]) {
                self.take(i, i + n);
                found = true;
            }
        }
        found
    }

    fn ends_part(&self, i: usize) -> bool {
        self.original[i].ends_with([',', ';', '!', '?'])
    }
}

/// The arrival part starting at `i` ("quando chegar um PDF novo"): the kind
/// of file and where the part ends. It says what arrives, or it is not one.
fn arrival(w: &Words, i: usize) -> Option<(FileKind, usize)> {
    let mut at = i;
    let kind = if let Some(n) = w.phrase(i, WHENEVER) {
        at += n;
        None
    } else if w.at(i) == "que" {
        // "cada arquivo novo que chegar em X": the file comes before.
        let before = (i.saturating_sub(2)..i).rev();
        at += 1;
        Some(before.filter_map(|k| file_word(w.at(k))).next()?)
    } else {
        return None;
    };
    let (mut kind, mut arrives, mut last) = (kind, false, at);
    for k in at..(at + 7).min(w.plain.len()) {
        if ARRIVES.contains(&w.at(k)) {
            (arrives, last) = (true, k + 1);
        } else if let Some(found) = file_word(w.at(k)).filter(|_| kind.is_none()) {
            (kind, last) = (Some(found), k + 1);
        } else if last == k && matches!(w.at(k), "novo" | "novos" | "nova" | "novas") {
            last = k + 1;
        }
        if LOCATORS.contains(&w.at(k)) || w.ends_part(k) {
            break;
        }
    }
    arrives.then_some(())?;
    Some((kind?, last))
}

/// The folder named at `i`, as written, and where its name ends.
/// `said`: "pasta" was already said, so any name will do.
fn folder_name(w: &Words, i: usize, said: bool) -> Option<(String, usize)> {
    let mut at = i;
    let mut said = said;
    loop {
        if FOLDER_WORDS.contains(&w.at(at)) {
            said = true;
        } else if !BEFORE_NAME.contains(&w.at(at)) {
            break;
        }
        at += 1;
    }
    let first = *w.original.get(at)?;
    for (open, close) in [('"', '"'), ('“', '”'), ('\'', '\'')] {
        if first.starts_with(open) {
            let end = (at..w.original.len()).find(|k| {
                let word = w.original[*k].trim_end_matches([',', '.', ';']);
                word.ends_with(close) && (*k > at || word.chars().count() > 1)
            })?;
            let name = w.original[at..=end].join(" ");
            let name = name
                .trim_end_matches([',', '.', ';'])
                .trim_matches([open, close]);
            return (!name.trim().is_empty()).then(|| (name.trim().to_string(), end + 1));
        }
    }
    if let Some(n) = w.phrase(at, KNOWN) {
        let name = w.original[at..at + n].join(" ");
        return Some((trim_name(&name).to_string(), at + n));
    }
    let path = first.contains(['/', '\\']) || first.starts_with('~');
    if !said && !path {
        return None;
    }
    let mut end = at;
    while end < w.original.len() {
        if end > at {
            let (word, next) = (w.at(end), w.at(end + 1));
            let asks = |i: usize| {
                ACTIONS.contains(&w.at(i)) || w.phrase(i, TELL_ME).is_some() || w.at(i) == "me"
            };
            if matches!(word, "para" | "pra" | "quando" | "sempre" | "when")
                || asks(end)
                || (matches!(word, "e" | "and") && !next.is_empty() && asks(end + 1))
            {
                break;
            }
        }
        end += 1;
        if w.ends_part(end - 1) {
            break;
        }
    }
    let name = w.original[at..end].join(" ");
    let name = trim_name(&name);
    (!name.is_empty()).then(|| (name.to_string(), end))
}

fn trim_name(name: &str) -> &str {
    name.trim_matches(|c: char| ",.;!?\"'“”".contains(c) || c.is_whitespace())
}

/// Recognizes a folder task. `None`: the message is something else.
pub(crate) fn parse(text: &str) -> Option<Parsed> {
    let mut w = Words::new(text);
    if w.plain.is_empty() || w.plain.len() > 80 || text.contains('?') {
        return None;
    }
    let mut found = None;
    for i in 0..w.plain.len() {
        if WATCH.contains(&w.at(i)) && i < 5 {
            // "vigie a pasta X": "pasta" (or a known folder) right after.
            if let Some((name, end)) = folder_name(&w, i + 1, false) {
                found = Some((i, name, end, FileKind::Any));
                break;
            }
        }
        if let Some((kind, end)) = arrival(&w, i) {
            let mut at = end;
            while LOCATORS.contains(&w.at(at)) || w.at(at) == "de" {
                at += 1;
            }
            if at > end {
                if let Some((name, end)) = folder_name(&w, at, false) {
                    found = Some((i, name, end, kind));
                    break;
                }
            }
        }
    }
    let (from, path, to, mut only) = found?;
    w.take(from, to);
    // "vigie a pasta X e me avise quando chegar um PDF".
    for i in to..w.plain.len() {
        if let Some((kind, end)) = arrival(&w, i) {
            only = kind;
            w.take(i, end);
            break;
        }
    }
    let tell = w.take_all(TELL_ME);
    w.take_all(MAKE_TASK);

    let left: Vec<usize> = (0..w.plain.len()).filter(|i| !w.used[*i]).collect();
    let glue = |i: &usize| GLUE.contains(&w.at(*i)) || w.at(*i).is_empty();
    let start = left.iter().position(|i| !glue(i)).unwrap_or(left.len());
    let end = left.iter().rposition(|i| !glue(i)).map_or(start, |e| e + 1);
    let asked = &left[start..end.max(start)];
    let body = asked
        .iter()
        .map(|i| w.original[*i])
        .collect::<Vec<_>>()
        .join(" ");
    let body = body
        .trim_matches(|c: char| c == ',' || c == '.' || c.is_whitespace())
        .to_string();

    let schedule = Schedule::Folder { path, only };
    let kind = match asked.first() {
        None => TaskKind::Reminder,
        Some(i) => {
            let first = w.at(*i);
            // "para resumir": the verb as it follows "para".
            let after_para = start > 0 && matches!(w.at(left[start - 1]), "para" | "pra");
            let verb = ["ar", "er", "ir"].iter().any(|e| first.ends_with(e));
            if ACTIONS.contains(&first) || (after_para && verb) {
                TaskKind::Prompt
            } else if tell {
                TaskKind::Reminder
            } else {
                // A statement, not a request.
                return None;
            }
        }
    };
    let body = if body.is_empty() {
        "Arquivo novo na pasta".to_string()
    } else {
        body
    };
    Some(Parsed::Task(TaskDraft {
        kind,
        body,
        schedule,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{describe, next_run};
    use chrono::Local;

    /// (kind, body, path, only)
    fn task(text: &str) -> (TaskKind, String, String, FileKind) {
        match crate::parse(text, Local::now()) {
            Some(Parsed::Task(TaskDraft {
                kind,
                body,
                schedule: Schedule::Folder { path, only },
            })) => (kind, body, path, only),
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn a_request_for_each_file_that_arrives() {
        for (text, body, path, only) in [
            (
                "quando chegar um PDF em Downloads, faça um resumo",
                "faça um resumo",
                "Downloads",
                FileKind::Pdf,
            ),
            (
                "sempre que um arquivo aparecer na pasta Notas Fiscais, extraia o valor e a data",
                "extraia o valor e a data",
                "Notas Fiscais",
                FileKind::Any,
            ),
            (
                "resuma cada documento novo que chegar na pasta de downloads",
                "resuma cada documento novo",
                "downloads",
                FileKind::Document,
            ),
            (
                "vigie a pasta C:\\Users\\Ana\\Entrada e traduza para o português",
                "traduza para o português",
                "C:\\Users\\Ana\\Entrada",
                FileKind::Any,
            ),
            (
                "Crie uma tarefa: quando chegar foto na área de trabalho, descreva a imagem.",
                "descreva a imagem",
                "área de trabalho",
                FileKind::Image,
            ),
            (
                "vigie a pasta \"Contas e recibos, 2026\" para resumir os pdfs",
                "resumir os pdfs",
                "Contas e recibos, 2026",
                FileKind::Any,
            ),
            (
                "monitore ~/Entrada e resuma quando chegar uma planilha nova",
                "resuma",
                "~/Entrada",
                FileKind::Sheet,
            ),
            (
                "when a file arrives in the folder Inbox, summarize it",
                "summarize it",
                "Inbox",
                FileKind::Any,
            ),
        ] {
            assert_eq!(
                task(text),
                (TaskKind::Prompt, body.into(), path.into(), only),
                "{text}"
            );
        }
    }

    #[test]
    fn only_telling_needs_no_model() {
        for (text, path, only) in [
            (
                "me avise quando chegar um arquivo em Downloads",
                "Downloads",
                FileKind::Any,
            ),
            (
                "vigie a pasta Fotos e Vídeos e me avise",
                "Fotos e Vídeos",
                FileKind::Any,
            ),
            (
                "vigie a pasta Entrada e me avise quando chegar um PDF",
                "Entrada",
                FileKind::Pdf,
            ),
            ("monitore a pasta Entrada", "Entrada", FileKind::Any),
        ] {
            assert_eq!(
                task(text),
                (
                    TaskKind::Reminder,
                    "Arquivo novo na pasta".into(),
                    path.into(),
                    only
                ),
                "{text}"
            );
        }
        let (kind, body, ..) =
            task("me lembre de pagar a conta quando chegar um PDF na pasta Boletos");
        assert_eq!(kind, TaskKind::Reminder);
        assert_eq!(body, "pagar a conta");
    }

    #[test]
    fn other_messages_are_left_alone() {
        for text in [
            "o que acontece quando chega um arquivo na pasta System32?",
            "quando chegar a encomenda em casa, me avise",
            "quando chegar uma foto no whatsapp, descreva",
            "eu fico feliz quando aparece um arquivo na pasta Downloads",
            "observe a diferença entre os dois textos e resuma",
            "resuma o arquivo da pasta Downloads",
            "vigie o forno e me avise",
        ] {
            let parsed = crate::parse(text, Local::now());
            assert!(
                !matches!(
                    &parsed,
                    Some(Parsed::Task(TaskDraft {
                        schedule: Schedule::Folder { .. },
                        ..
                    }))
                ),
                "{text}: {parsed:?}"
            );
        }
    }

    #[test]
    fn kinds_and_words_for_the_screen() {
        assert!(FileKind::Pdf.accepts("Fatura.PDF"));
        assert!(!FileKind::Pdf.accepts("fatura.pdf.txt"));
        assert!(!FileKind::Pdf.accepts("pdf"));
        assert!(FileKind::Any.accepts("sem extensão"));
        let s = Schedule::Folder {
            path: "C:\\Entrada".into(),
            only: FileKind::Pdf,
        };
        assert_eq!(describe(&s), "quando chegar um PDF em C:\\Entrada");
        let now = Local::now();
        assert_eq!(next_run(&s, now), Some(now), "always on the lookout");
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"folder","path":"C:\\Entrada","only":"pdf"}"#
        );
        assert_eq!(serde_json::from_str::<Schedule>(&json).unwrap(), s);
    }
}
