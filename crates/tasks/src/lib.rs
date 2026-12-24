//! Tasks: reminders and scheduled requests ("me lembre amanhã às 9h de…",
//! "todo dia às 8h me dê as notícias"). Parsed by rules, word by word, so
//! they work with any model, even a 3B one; the model is only used later
//! to carry out a scheduled request.

mod folder;
pub use folder::FileKind;

use buro_capability_router::normalize;
use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Weekday};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Schedule {
    Once {
        at: DateTime<Local>,
    },
    Daily {
        hour: u32,
        minute: u32,
    },
    /// `weekday`: 0 = Monday … 6 = Sunday.
    Weekly {
        weekday: u32,
        hour: u32,
        minute: u32,
    },
    Weekdays {
        hour: u32,
        minute: u32,
    },
    Every {
        minutes: u32,
    },
    /// When a file arrives in a folder.
    Folder {
        path: String,
        #[serde(default)]
        only: FileKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    /// Just tell the user.
    Reminder,
    /// Run the request through BURO (chat, skills…) and deliver the answer.
    Prompt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDraft {
    pub kind: TaskKind,
    /// What to remind / what to do, in the user's words.
    pub body: String,
    pub schedule: Schedule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Task(TaskDraft),
    /// A task request without a time ("me lembre de comprar pão").
    NeedsTime {
        kind: TaskKind,
        body: String,
    },
}

pub const MIN_EVERY_MINUTES: u32 = 5;

const REMINDER_MARKERS: &[&[&str]] = &[
    &["me", "lembre"],
    &["me", "lembra"],
    &["lembre-me"],
    &["me", "lembrar"],
    &["me", "avise"],
    &["me", "avisa"],
    &["lembrete"],
    &["remind", "me"],
];
const PROMPT_MARKERS: &[&[&str]] = &[
    &["crie", "uma", "tarefa"],
    &["cria", "uma", "tarefa"],
    &["criar", "uma", "tarefa"],
    &["agende"],
    &["agenda"],
    &["programe"],
    &["schedule"],
];
/// First words of an instruction (when there is no "me lembre"/"agende").
const IMPERATIVES: &[&str] = &[
    "me",
    "faca",
    "faz",
    "mande",
    "manda",
    "envie",
    "envia",
    "resuma",
    "resume",
    "pesquise",
    "pesquisa",
    "busque",
    "busca",
    "verifique",
    "verifica",
    "crie",
    "cria",
    "gere",
    "gera",
    "escreva",
    "escreve",
    "liste",
    "lista",
    "mostre",
    "mostra",
    "diga",
    "diz",
    "de",
    "traga",
    "traz",
    "abra",
    "abre",
    "leia",
    "check",
    "send",
    "give",
    "tell",
    "summarize",
    "search",
    "create",
    "write",
    "show",
    "open",
    "read",
];
const MARKER_WORDS: &[&str] = &[
    "lembre",
    "lembra",
    "lembre-me",
    "lembrar",
    "avise",
    "avisa",
    "lembrete",
    "remind",
    "tarefa",
    "agende",
    "agenda",
    "programe",
    "schedule",
];
const CONNECTORS: &[&str] = &[
    "de", "do", "da", "para", "pra", "que", "a", "o", "to", "e", "sobre", ",",
];

fn weekday_of(w: &str) -> Option<u32> {
    let w = w.trim_end_matches("-feira");
    Some(match w {
        "segunda" | "monday" => 0,
        "terca" | "tuesday" => 1,
        "quarta" | "wednesday" => 2,
        "quinta" | "thursday" => 3,
        "sexta" | "friday" => 4,
        "sabado" | "saturday" => 5,
        "domingo" | "sunday" => 6,
        _ => return None,
    })
}

fn weekday_enum(n: u32) -> Weekday {
    match n {
        0 => Weekday::Mon,
        1 => Weekday::Tue,
        2 => Weekday::Wed,
        3 => Weekday::Thu,
        4 => Weekday::Fri,
        5 => Weekday::Sat,
        _ => Weekday::Sun,
    }
}

/// "15h", "15h30", "15:30", "9" → (h, m).
fn time_token(w: &str) -> Option<(u32, u32)> {
    let w = w.trim_end_matches("hs").trim_end_matches("min");
    let (h, m) = if let Some((h, m)) = w.split_once(':') {
        (h, m)
    } else if let Some((h, m)) = w.split_once('h') {
        (h, if m.is_empty() { "0" } else { m })
    } else {
        (w, "0")
    };
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    (h < 24 && m < 60).then_some((h, m))
}

fn number(w: &str) -> Option<u32> {
    Some(match w {
        "um" | "uma" | "a" | "an" | "one" => 1,
        "dois" | "duas" | "two" => 2,
        "tres" | "three" => 3,
        "quatro" | "four" => 4,
        "cinco" | "five" => 5,
        "dez" | "ten" => 10,
        "quinze" => 15,
        "vinte" => 20,
        "trinta" => 30,
        _ => return w.parse().ok(),
    })
}

/// Compact durations: "2h", "2hs", "1h30", "30min", "30m" → minutes. Only
/// after "em"/"daqui a"/"a cada", where a clock time makes no sense.
fn duration_token(w: &str) -> Option<u32> {
    let split = w.find(|c: char| !c.is_ascii_digit()).filter(|&k| k > 0)?;
    let n: u32 = w[..split].parse().ok()?;
    match &w[split..] {
        "m" | "min" | "mins" | "minuto" | "minutos" => Some(n),
        "h" | "hs" | "hr" | "hrs" | "hora" | "horas" => n.checked_mul(60),
        rest => {
            let m = rest.strip_prefix('h')?;
            let m: u32 = m.strip_suffix("min").unwrap_or(m).parse().ok()?;
            (m < 60).then_some(n.checked_mul(60)?.checked_add(m)?)
        }
    }
}

/// "as 3" is a clock time only when it reads like one: written "às", or
/// followed by "da noite", "horas", a connector or the end ("às 9 de
/// pagar"), never "pagar as 3 contas".
fn bare_number_is_time(original: &str, w: &str, after: Option<&str>) -> bool {
    let lower = original.to_lowercase();
    if lower.starts_with("às") || lower.starts_with("ás") || w == "at" || w == "pelas" {
        return true;
    }
    match after {
        None => true,
        Some(a) => matches!(
            a,
            "da" | "hora" | "horas" | "h" | "pm" | "am" | "de" | "para" | "pra" | "e" | ""
        ),
    }
}

fn unit_minutes(w: &str) -> Option<u32> {
    if w.starts_with("min") {
        Some(1)
    } else if w.starts_with("hora") || w == "h" || w.starts_with("hour") {
        Some(60)
    } else if w == "dia" || w == "dias" || w.starts_with("day") {
        Some(24 * 60)
    } else {
        None
    }
}

fn starts_with_at(words: &[String], i: usize, pat: &[&str]) -> bool {
    pat.iter()
        .enumerate()
        .all(|(k, p)| words.get(i + k).is_some_and(|w| w == p))
}

fn at_time(date: chrono::NaiveDate, h: u32, m: u32) -> Option<DateTime<Local>> {
    let t = NaiveTime::from_hms_opt(h, m, 0)?;
    Local.from_local_datetime(&date.and_time(t)).earliest()
}

/// Recognizes a task request. `None` when the message is not one.
pub fn parse(text: &str, now: DateTime<Local>) -> Option<Parsed> {
    if let Some(task) = folder::parse(text) {
        return Some(task);
    }
    let original: Vec<&str> = text.split_whitespace().collect();
    if original.is_empty() || original.len() > 80 {
        return None;
    }
    let words: Vec<String> = original
        .iter()
        .map(|w| {
            normalize(w)
                .trim_matches(|c: char| matches!(c, ',' | '.' | '!' | '?' | ';' | '"' | '(' | ')'))
                .to_string()
        })
        .collect();
    let mut used = vec![false; words.len()];
    let mark = |used: &mut Vec<bool>, from: usize, n: usize| {
        for u in used.iter_mut().skip(from).take(n) {
            *u = true;
        }
    };

    // Intent marker in the first words.
    let mut kind = None;
    'outer: for i in 0..words.len().min(5) {
        for (markers, k) in [
            (REMINDER_MARKERS, TaskKind::Reminder),
            (PROMPT_MARKERS, TaskKind::Prompt),
        ] {
            for m in markers {
                if starts_with_at(&words, i, m) {
                    kind = Some(k);
                    mark(&mut used, i, m.len());
                    break 'outer;
                }
            }
        }
    }

    let mut recurrence: Option<Schedule> = None;
    let mut date: Option<chrono::NaiveDate> = None;
    let mut time: Option<(u32, u32)> = None;
    let mut relative: Option<u32> = None;
    let mut starts_with_schedule = false;

    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let next = words.get(i + 1).map(String::as_str).unwrap_or("");
        let next2 = words.get(i + 2).map(String::as_str).unwrap_or("");
        let begin = i;
        let mut consumed = 0;
        if (w == "todo" && next == "dia") || (w == "todos" && next == "os" && next2 == "dias") {
            recurrence = Some(Schedule::Daily { hour: 9, minute: 0 });
            consumed = if w == "todo" { 2 } else { 3 };
        } else if w == "diariamente" || (w == "every" && next == "day") || w == "daily" {
            recurrence = Some(Schedule::Daily { hour: 9, minute: 0 });
            consumed = if w == "every" { 2 } else { 1 };
        } else if (w == "toda" || w == "todo" || w == "todas" || w == "todos" || w == "every")
            && weekday_of(next).is_some()
        {
            recurrence = Some(Schedule::Weekly {
                weekday: weekday_of(next).unwrap_or(0),
                hour: 9,
                minute: 0,
            });
            consumed = 2;
        } else if (w == "dias" && next == "uteis")
            || (w == "de"
                && next == "segunda"
                && next2 == "a"
                && words.get(i + 3).is_some_and(|x| x.starts_with("sexta")))
        {
            recurrence = Some(Schedule::Weekdays { hour: 9, minute: 0 });
            consumed = if w == "dias" { 2 } else { 4 };
        } else if (w == "a" && next == "cada") || w == "every" {
            let off = if w == "a" { 2 } else { 1 };
            let n_word = words.get(i + off).map(String::as_str).unwrap_or("");
            let (n, unit_at) = match number(n_word) {
                Some(n) => (n, i + off + 1),
                None => (1, i + off),
            };
            if let Some(mins) = duration_token(n_word) {
                recurrence = Some(Schedule::Every {
                    minutes: mins.max(MIN_EVERY_MINUTES),
                });
                consumed = off + 1;
            } else if let Some(u) = words.get(unit_at).and_then(|x| unit_minutes(x)) {
                recurrence = Some(Schedule::Every {
                    minutes: (n * u).max(MIN_EVERY_MINUTES),
                });
                consumed = unit_at + 1 - i;
            }
        } else if w == "daqui" || w == "em" || w == "in" {
            let mut j = i + 1;
            if words.get(j).is_some_and(|x| x == "a") && w == "daqui" {
                j += 1;
            }
            if words.get(j).is_some_and(|x| x == "meia")
                && words.get(j + 1).is_some_and(|x| x == "hora")
            {
                relative = Some(30);
                consumed = j + 2 - i;
            } else if let Some(mins) = words.get(j).and_then(|x| duration_token(x)) {
                relative = Some(mins);
                consumed = j + 1 - i;
            } else if let Some(n) = words.get(j).and_then(|x| number(x)) {
                if let Some(u) = words.get(j + 1).and_then(|x| unit_minutes(x)) {
                    relative = Some(n * u);
                    consumed = j + 2 - i;
                }
            }
        } else if w == "hoje" || w == "today" {
            date = Some(now.date_naive());
            consumed = 1;
        } else if w == "depois" && next == "de" && next2 == "amanha" {
            date = Some(now.date_naive() + Duration::days(2));
            consumed = 3;
        } else if w == "amanha" || w == "tomorrow" {
            date = Some(now.date_naive() + Duration::days(1));
            consumed = 1;
        } else if let Some(wd) = weekday_of(w) {
            let today = now.weekday().num_days_from_monday();
            let mut ahead = (wd + 7 - today) % 7;
            if ahead == 0 {
                ahead = 7;
            }
            date = Some(now.date_naive() + Duration::days(i64::from(ahead)));
            consumed = 1;
            // "na segunda" / "on monday".
            if i > 0 && matches!(words[i - 1].as_str(), "na" | "no" | "on") {
                used[i - 1] = true;
            }
        } else if w == "meio" && (next == "dia" || next == "dia,") || w == "meio-dia" || w == "noon"
        {
            time = Some((12, 0));
            consumed = if w == "meio" { 2 } else { 1 };
            if i > 0 && matches!(words[i - 1].as_str(), "ao" | "as" | "at") {
                used[i - 1] = true;
            }
        } else if (w == "meia" && next == "noite") || w == "meia-noite" || w == "midnight" {
            time = Some((0, 0));
            consumed = if w == "meia" { 2 } else { 1 };
            if i > 0 && matches!(words[i - 1].as_str(), "a" | "as" | "at") {
                used[i - 1] = true;
            }
        } else if (w == "as" || w == "a" || w == "at" || w == "pelas")
            && time_token(next).is_some()
            && (!next.chars().all(|c| c.is_ascii_digit())
                || bare_number_is_time(original[i], w, words.get(i + 2).map(String::as_str)))
        {
            time = time_token(next);
            consumed = 2;
        } else if (w.ends_with('h') || w.contains(':') || w.contains('h'))
            && w.chars().next().is_some_and(|c| c.is_ascii_digit())
            && time_token(w).is_some()
        {
            time = time_token(w);
            consumed = 1;
        }
        if consumed > 0 {
            if begin <= 1 {
                starts_with_schedule = true;
            }
            mark(&mut used, begin, consumed);
            // "da manhã / da tarde / da noite" after a time.
            let after = begin + consumed;
            if let Some((h, m)) = time {
                if words.get(after).is_some_and(|x| x == "da") {
                    match words.get(after + 1).map(String::as_str) {
                        Some("manha") => mark(&mut used, after, 2),
                        Some("tarde") | Some("noite") => {
                            if h < 12 {
                                time = Some((h + 12, m));
                            }
                            mark(&mut used, after, 2);
                        }
                        _ => {}
                    }
                } else if words.get(after).is_some_and(|x| x == "pm") && h < 12 {
                    time = Some((h + 12, m));
                    mark(&mut used, after, 1);
                }
            }
            i = after;
        } else {
            i += 1;
        }
    }

    let has_schedule =
        recurrence.is_some() || date.is_some() || time.is_some() || relative.is_some();
    let kind = match kind {
        Some(k) => k,
        // No marker: only an instruction that starts with its schedule
        // ("todo dia às 8h me dê as notícias") is a task.
        None if starts_with_schedule
            && (recurrence.is_some() || relative.is_some() || date.is_some()) =>
        {
            TaskKind::Prompt
        }
        None => return None,
    };

    let mut body: Vec<&str> = original
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(w, _)| *w)
        .collect();
    while body
        .first()
        .is_some_and(|w| CONNECTORS.contains(&normalize(w).trim_matches(',')))
    {
        body.remove(0);
    }
    while body
        .last()
        .is_some_and(|w| CONNECTORS.contains(&normalize(w).trim_matches(',')))
    {
        body.pop();
    }
    let body = body
        .join(" ")
        .trim_matches(|c: char| c == ',' || c == '.' || c.is_whitespace())
        .to_string();
    if body.is_empty() {
        return None;
    }
    // Without an explicit marker, only an instruction counts, never a
    // question or a statement ("todo dia eu acordo cansado, por quê?").
    if !words
        .iter()
        .take(6)
        .any(|w| MARKER_WORDS.contains(&w.as_str()))
    {
        let first = normalize(body.split_whitespace().next().unwrap_or(""));
        if text.contains('?') || !IMPERATIVES.contains(&first.trim_matches(',')) {
            return None;
        }
    }
    if !has_schedule {
        return Some(Parsed::NeedsTime { kind, body });
    }

    let (h, m) = time.unwrap_or((9, 0));
    let schedule = if let Some(r) = recurrence {
        match r {
            Schedule::Daily { .. } => Schedule::Daily { hour: h, minute: m },
            Schedule::Weekly { weekday, .. } => Schedule::Weekly {
                weekday,
                hour: h,
                minute: m,
            },
            Schedule::Weekdays { .. } => Schedule::Weekdays { hour: h, minute: m },
            other => other,
        }
    } else if let Some(mins) = relative {
        Schedule::Once {
            at: now + Duration::minutes(i64::from(mins)),
        }
    } else {
        let day = date.unwrap_or_else(|| now.date_naive());
        let mut at = at_time(day, h, m)?;
        // A time already past today means the next one.
        if date.is_none() && at <= now {
            at = at_time(day + Duration::days(1), h, m)?;
        }
        if at <= now {
            return Some(Parsed::NeedsTime { kind, body });
        }
        Schedule::Once { at }
    };
    Some(Parsed::Task(TaskDraft {
        kind,
        body,
        schedule,
    }))
}

/// Next time a schedule fires strictly after `after`. A folder has no time:
/// it is looked at from `after` on.
pub fn next_run(schedule: &Schedule, after: DateTime<Local>) -> Option<DateTime<Local>> {
    match *schedule {
        Schedule::Folder { .. } => Some(after),
        Schedule::Once { at } => (at > after).then_some(at),
        Schedule::Every { minutes } => {
            Some(after + Duration::minutes(i64::from(minutes.max(MIN_EVERY_MINUTES))))
        }
        Schedule::Daily { hour, minute } => (0..=1)
            .filter_map(|d| at_time(after.date_naive() + Duration::days(d), hour, minute))
            .find(|t| *t > after),
        Schedule::Weekly {
            weekday,
            hour,
            minute,
        } => (0..=7)
            .map(|d| after.date_naive() + Duration::days(d))
            .filter(|d| d.weekday() == weekday_enum(weekday))
            .filter_map(|d| at_time(d, hour, minute))
            .find(|t| *t > after),
        Schedule::Weekdays { hour, minute } => (0..=7)
            .map(|d| after.date_naive() + Duration::days(d))
            .filter(|d| d.weekday().num_days_from_monday() < 5)
            .filter_map(|d| at_time(d, hour, minute))
            .find(|t| *t > after),
    }
}

/// "todo dia às 08:00", "qui., 30/10 às 09:00"…
pub fn describe(schedule: &Schedule) -> String {
    const DAYS: [&str; 7] = [
        "segunda", "terça", "quarta", "quinta", "sexta", "sábado", "domingo",
    ];
    match *schedule {
        Schedule::Folder { ref path, only } => {
            format!("quando chegar {} em {path}", only.describe())
        }
        Schedule::Once { at } => format!(
            "{} {} às {:02}:{:02}",
            DAYS[at.weekday().num_days_from_monday() as usize],
            at.format("%d/%m"),
            at.hour_u32(),
            at.minute_u32()
        ),
        Schedule::Daily { hour, minute } => format!("todo dia às {hour:02}:{minute:02}"),
        Schedule::Weekly {
            weekday,
            hour,
            minute,
        } => {
            let d = DAYS[weekday.min(6) as usize];
            let prefix = if weekday >= 5 { "todo" } else { "toda" };
            format!("{prefix} {d} às {hour:02}:{minute:02}")
        }
        Schedule::Weekdays { hour, minute } => {
            format!("de segunda a sexta às {hour:02}:{minute:02}")
        }
        Schedule::Every { minutes } if minutes % 60 == 0 => match minutes / 60 {
            1 => "a cada hora".into(),
            h => format!("a cada {h} horas"),
        },
        Schedule::Every { minutes } => format!("a cada {minutes} minutos"),
    }
}

trait HourMinute {
    fn hour_u32(&self) -> u32;
    fn minute_u32(&self) -> u32;
}

impl HourMinute for DateTime<Local> {
    fn hour_u32(&self) -> u32 {
        chrono::Timelike::hour(self)
    }
    fn minute_u32(&self) -> u32 {
        chrono::Timelike::minute(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wednesday 2026-10-28 14:00 local.
    fn now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 10, 28, 14, 0, 0).unwrap()
    }

    fn task(t: &str) -> TaskDraft {
        match parse(t, now()) {
            Some(Parsed::Task(d)) => d,
            other => panic!("{t}: {other:?}"),
        }
    }

    #[test]
    fn reminders_with_day_and_time() {
        let d = task("me lembre amanhã às 9h de pagar a conta de luz");
        assert_eq!(d.kind, TaskKind::Reminder);
        assert_eq!(d.body, "pagar a conta de luz");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 29, 9, 0, 0).unwrap()
            }
        );

        let d = task("Me lembra de ligar pro João às 15:30");
        assert_eq!(d.body, "ligar pro João");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 28, 15, 30, 0).unwrap()
            }
        );

        // 10h already passed today → tomorrow.
        let d = task("me avise às 10h para tomar remédio");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 29, 10, 0, 0).unwrap()
            }
        );
        assert_eq!(d.body, "tomar remédio");

        // An article before a number is not "às".
        let d = task("me lembre amanhã de pagar as 3 contas");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 29, 9, 0, 0).unwrap()
            }
        );
        assert_eq!(d.body, "pagar as 3 contas");
        let d = task("me lembre amanhã as 9 de pagar a conta");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 29, 9, 0, 0).unwrap()
            }
        );
        assert_eq!(d.body, "pagar a conta");
        let d = task("me lembre amanhã às 10 de ligar");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 29, 10, 0, 0).unwrap()
            }
        );

        let d = task("me lembre às 8 da noite de regar as plantas");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 28, 20, 0, 0).unwrap()
            }
        );
    }

    #[test]
    fn relative_and_weekday() {
        let d = task("daqui a 30 minutos me lembre de tirar o bolo do forno");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: now() + Duration::minutes(30)
            }
        );
        assert_eq!(d.body, "tirar o bolo do forno");
        let d = task("me lembra em 2 horas de buscar as crianças");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: now() + Duration::hours(2)
            }
        );
        let d = task("me lembre em 2h de buscar as crianças");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: now() + Duration::hours(2)
            }
        );
        assert_eq!(d.body, "buscar as crianças");
        let d = task("daqui a 2h me lembre de ligar pra Ana");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: now() + Duration::hours(2)
            }
        );
        assert_eq!(d.body, "ligar pra Ana");
        let d = task("me lembra em 30min de tirar o bolo");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: now() + Duration::minutes(30)
            }
        );
        let d = task("me lembre em 1h30 de sair");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: now() + Duration::minutes(90)
            }
        );
        let d = task("a cada 2h me lembre de beber água");
        assert_eq!(d.schedule, Schedule::Every { minutes: 120 });
        assert_eq!(d.body, "beber água");
        let d = task("me lembre na sexta às 18h de comprar vinho");
        assert_eq!(
            d.schedule,
            Schedule::Once {
                at: Local.with_ymd_and_hms(2026, 10, 30, 18, 0, 0).unwrap()
            }
        );
        assert_eq!(d.body, "comprar vinho");
    }

    #[test]
    fn recurring_requests_are_prompts() {
        let d = task("todo dia às 8h me dê as principais notícias de tecnologia");
        assert_eq!(d.kind, TaskKind::Prompt);
        assert_eq!(d.schedule, Schedule::Daily { hour: 8, minute: 0 });
        assert_eq!(d.body, "me dê as principais notícias de tecnologia");
        let d = task("toda segunda às 10h me lembre da reunião de equipe");
        assert_eq!(d.kind, TaskKind::Reminder);
        assert_eq!(
            d.schedule,
            Schedule::Weekly {
                weekday: 0,
                hour: 10,
                minute: 0
            }
        );
        let d = task("a cada 2 horas me lembre de beber água");
        assert_eq!(d.schedule, Schedule::Every { minutes: 120 });
        assert_eq!(d.body, "beber água");
        let d = task("crie uma tarefa de segunda a sexta às 7h30 para resumir meus e-mails");
        assert_eq!(
            d.schedule,
            Schedule::Weekdays {
                hour: 7,
                minute: 30
            }
        );
        assert_eq!(d.body, "resumir meus e-mails");
    }

    #[test]
    fn not_tasks() {
        for t in [
            "o que é um lembrete?",
            "todo dia eu acordo cansado, por quê?",
            "qual a capital da França",
            "como funciona o agendamento no Linux às vezes",
        ] {
            assert!(!matches!(parse(t, now()), Some(Parsed::Task(_))), "{t}");
        }
        assert_eq!(
            parse("me lembre de comprar pão", now()),
            Some(Parsed::NeedsTime {
                kind: TaskKind::Reminder,
                body: "comprar pão".into()
            })
        );
    }

    #[test]
    fn next_runs() {
        let n = now();
        assert_eq!(
            next_run(&Schedule::Daily { hour: 8, minute: 0 }, n),
            Some(Local.with_ymd_and_hms(2026, 10, 29, 8, 0, 0).unwrap())
        );
        assert_eq!(
            next_run(
                &Schedule::Daily {
                    hour: 15,
                    minute: 0
                },
                n
            ),
            Some(Local.with_ymd_and_hms(2026, 10, 28, 15, 0, 0).unwrap())
        );
        // Wednesday → next Monday.
        assert_eq!(
            next_run(
                &Schedule::Weekly {
                    weekday: 0,
                    hour: 10,
                    minute: 0
                },
                n
            ),
            Some(Local.with_ymd_and_hms(2026, 11, 2, 10, 0, 0).unwrap())
        );
        // Friday 18h → next is Monday 7h for weekdays.
        let fri = Local.with_ymd_and_hms(2026, 10, 30, 18, 0, 0).unwrap();
        assert_eq!(
            next_run(&Schedule::Weekdays { hour: 7, minute: 0 }, fri),
            Some(Local.with_ymd_and_hms(2026, 11, 2, 7, 0, 0).unwrap())
        );
        assert_eq!(next_run(&Schedule::Once { at: n }, n), None);
        assert_eq!(
            next_run(&Schedule::Every { minutes: 1 }, n),
            Some(n + Duration::minutes(5))
        );
        assert_eq!(
            describe(&Schedule::Daily { hour: 8, minute: 5 }),
            "todo dia às 08:05"
        );
        assert_eq!(
            describe(&Schedule::Every { minutes: 120 }),
            "a cada 2 horas"
        );
    }
}
