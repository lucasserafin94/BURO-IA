//! Makes an almost right tool call right, or says exactly what is wrong.
//!
//! Only the form is repaired: JSON punctuation, a well-known other name for
//! a parameter, `"true"` where `true` was asked. What the call does is never
//! guessed, and a call that was cut off never runs: half a file saved over a
//! whole one is worse than an error. Repair happens before the permission
//! check, so the approval card shows the arguments that will really be used.

use crate::tools::{ToolRegistry, ToolSource};
use buro_runtime::ToolSpec;
use serde_json::{Map, Value};

/// Other names models use for BURO's parameters. A name is only mapped when
/// the tool has the parameter on the left, does not have the one on the
/// right, and the call did not give the parameter itself.
const ALIASES: &[(&str, &[&str])] = &[
    (
        "path",
        &[
            "file_path",
            "filepath",
            "filename",
            "file_name",
            "file",
            "dir",
            "directory",
            "folder",
        ],
    ),
    ("command", &["cmd", "command_line"]),
    ("content", &["contents", "file_content", "text"]),
    ("old_text", &["old_string", "old_str"]),
    ("new_text", &["new_string", "new_str"]),
    ("query", &["q", "search", "search_query", "pattern"]),
    ("root", &["path", "dir", "directory", "folder"]),
    ("cwd", &["workdir", "working_dir", "working_directory"]),
    ("url", &["link", "href"]),
    ("from", &["source", "src"]),
    ("to", &["destination", "dest", "dst", "target"]),
    ("check", &["name", "command", "script"]),
];

/// What the model is told about a call cut off by the length limit.
pub const CUT: &str =
    "a chamada foi cortada pelo limite de tamanho da resposta e NÃO foi executada. \
     Mande menos conteúdo de cada vez: crie o arquivo com a primeira parte em fs_write e \
     acrescente as outras com append: true, ou altere só o trecho necessário com fs_edit";

/// The arguments a call will run with, or the error for the model.
///
/// `unread`: the arguments as the model wrote them, when the engine could
/// not read them. `cut`: the answer ended at the length limit inside this
/// call.
pub fn arguments(
    spec: &ToolSpec,
    source: &ToolSource,
    given: &Value,
    unread: Option<&str>,
    cut: bool,
) -> Result<Value, String> {
    if cut {
        return Err(CUT.into());
    }
    let args = match (unread, given) {
        (Some(raw), _) => read_json(raw)?,
        (None, Value::String(raw)) => read_json(raw)?,
        // Some engines send nothing at all for a call with no arguments.
        (None, Value::Null) => Map::new(),
        (None, Value::Object(m)) => m.clone(),
        (None, _) => return Err("os argumentos devem ser um objeto JSON".into()),
    };
    let Some(properties) = spec.parameters.get("properties").and_then(Value::as_object) else {
        return Ok(Value::Object(args));
    };
    let mut args = unwrapped(args, properties);
    // The names of an external server's parameters are its own business.
    let ours = *source == ToolSource::BuiltIn;
    fix_values(&mut args, properties, ours)?;
    let required: Vec<&str> = spec
        .parameters
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if ours {
        if let Some(missing) = required.iter().find(|r| !args.contains_key(**r)) {
            return Err(format!(
                "parâmetro obrigatório ausente: {missing}. {}",
                signature(spec)
            ));
        }
    }
    Ok(Value::Object(args))
}

/// Gives the values the names and the types of the schema. `ours`: a tool of
/// BURO, where a value that cannot be read is refused, and the objects of a
/// list (the `edits` of `fs_edit`) are repaired like the call itself.
fn fix_values(
    args: &mut Map<String, Value>,
    properties: &Map<String, Value>,
    ours: bool,
) -> Result<(), String> {
    if ours {
        map_aliases(args, properties);
    }
    for (name, schema) in properties {
        let Some(value) = args.get_mut(name) else {
            continue;
        };
        if value.is_null() && !accepts(schema, value) {
            args.remove(name);
            continue;
        }
        if !accepts(schema, value) {
            if let Some(v) = coerced(schema, value) {
                *value = v;
            } else if ours && types(schema).any(|t| t == "boolean") {
                // Read as "false" otherwise, which is not what was asked.
                return Err(format!("o parâmetro {name} precisa ser true ou false"));
            } else if ours
                && (value.is_object() || value.is_array())
                && types(schema).any(|t| t == "string")
            {
                // Read as "" otherwise: a JSON file sent as an object would
                // be saved empty.
                return Err(format!(
                    "o parâmetro {name} precisa ser texto, não um objeto nem uma lista"
                ));
            }
        }
        let of_items = schema
            .get("items")
            .and_then(|i| i.get("properties"))
            .and_then(Value::as_object);
        if let (true, Some(of_items), Some(items)) = (ours, of_items, value.as_array_mut()) {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                fix_values(item, of_items, ours)?;
            }
        }
    }
    Ok(())
}

/// `fs_write recebe path (texto, obrigatório), content (…)`: what a call must
/// have comes first.
pub fn signature(spec: &ToolSpec) -> String {
    let required = spec.parameters.get("required").and_then(Value::as_array);
    let must = |name: &str| required.is_some_and(|r| r.iter().any(|x| x == name));
    let fields: Vec<String> = spec
        .parameters
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| {
            let mut fields: Vec<_> = p.iter().collect();
            fields.sort_by_key(|(name, _)| !must(name));
            fields
                .into_iter()
                .map(|(name, schema)| {
                    let kind = match types(schema).next() {
                        Some("string") => "texto",
                        Some("boolean") => "true ou false",
                        Some("integer" | "number") => "número",
                        Some("array") => "lista",
                        Some("object") => "objeto",
                        _ => "valor",
                    };
                    format!(
                        "{name} ({kind}{})",
                        if must(name) { ", obrigatório" } else { "" }
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if fields.is_empty() {
        format!("{} não recebe parâmetros", spec.name)
    } else {
        format!("{} recebe {}", spec.name, fields.join(", "))
    }
}

/// The answer to a call for a tool that is not on offer.
pub fn unknown_tool(name: &str, tools: &ToolRegistry) -> String {
    let names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
    let mut text = format!("ferramenta {name} não existe.");
    if let Some(near) = closest(name, &names) {
        text.push_str(&format!(" Você quis dizer {near}?"));
    }
    if names.is_empty() {
        text.push_str(" Não há ferramentas disponíveis agora.");
    } else {
        text.push_str(&format!(" As disponíveis são: {}.", names.join(", ")));
    }
    text
}

fn closest<'a>(name: &str, names: &[&'a str]) -> Option<&'a str> {
    // "functions.fs_read", "fs-read".
    let asked = name
        .rsplit(['.', ':', '/'])
        .next()
        .unwrap_or(name)
        .to_lowercase()
        .replace('-', "_");
    names
        .iter()
        .map(|n| (distance(&asked, &n.to_lowercase()), *n))
        .min_by_key(|(d, _)| *d)
        .filter(|(d, n)| *d <= 1 + n.len() / 4)
        .map(|(_, n)| n)
}

/// Edits (insert, delete, replace) from `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().take(64).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().take(64).enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(ca != *cb);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

/// `{"arguments": {…}}`, as some models nest them.
fn unwrapped(mut args: Map<String, Value>, properties: &Map<String, Value>) -> Map<String, Value> {
    if args.len() == 1 {
        for key in ["arguments", "parameters", "args"] {
            if !properties.contains_key(key) && args.get(key).is_some_and(Value::is_object) {
                if let Some(Value::Object(inner)) = args.remove(key) {
                    return inner;
                }
            }
        }
    }
    args
}

fn map_aliases(args: &mut Map<String, Value>, properties: &Map<String, Value>) {
    for (name, others) in ALIASES {
        if !properties.contains_key(*name) || args.contains_key(*name) {
            continue;
        }
        let found: Vec<&str> = others
            .iter()
            .copied()
            .filter(|o| !properties.contains_key(*o) && args.contains_key(*o))
            .collect();
        // Two candidates: which one was meant is a guess.
        if let [only] = found[..] {
            if let Some(v) = args.remove(only) {
                args.insert((*name).to_string(), v);
            }
        }
    }
}

fn types(schema: &Value) -> impl Iterator<Item = &str> {
    let t = schema.get("type");
    t.and_then(Value::as_str).into_iter().chain(
        t.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    )
}

/// Whether the value already has (one of) the schema's types.
fn accepts(schema: &Value, value: &Value) -> bool {
    let mut any = false;
    for t in types(schema) {
        any = true;
        if match t {
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "array" => value.is_array(),
            "object" => value.is_object(),
            "null" => value.is_null(),
            _ => true,
        } {
            return true;
        }
    }
    !any
}

/// The same value written in the type the schema asks for: `"5"` as 5,
/// `"True"` as true, 5 as `"5"`. `None` when it is not the same value.
fn coerced(schema: &Value, value: &Value) -> Option<Value> {
    types(schema).find_map(|t| match (t, value) {
        ("boolean", Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        ("integer", Value::String(s)) => s.trim().parse::<i64>().ok().map(Value::from),
        ("integer", Value::Number(n)) => n
            .as_f64()
            .filter(|f| f.fract() == 0.0 && f.abs() < 9e15)
            .map(|f| Value::from(f as i64)),
        ("number", Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number),
        ("string", Value::Number(_) | Value::Bool(_)) => Some(Value::String(value.to_string())),
        ("array", Value::String(s)) => serde_json::from_str(s).ok().filter(Value::is_array),
        ("object", Value::String(s)) => serde_json::from_str(s).ok().filter(Value::is_object),
        _ => None,
    })
}

/// The object in `raw`, repairing punctuation only. What ends too early is
/// never closed: it was cut.
fn read_json(raw: &str) -> Result<Map<String, Value>, String> {
    let text = without_fence(raw.trim());
    if text.is_empty() {
        return Ok(Map::new());
    }
    let error = match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(m)) => return Ok(m),
        // The whole object inside a JSON string.
        Ok(Value::String(inner)) => {
            return match serde_json::from_str(&inner) {
                Ok(Value::Object(m)) => Ok(m),
                _ => Err("os argumentos devem ser um objeto JSON".into()),
            }
        }
        Ok(_) => return Err("os argumentos devem ser um objeto JSON".into()),
        Err(e) => e,
    };
    let repaired = repaired_syntax(text);
    match serde_json::from_str::<Value>(&repaired) {
        Ok(Value::Object(m)) => Ok(m),
        Err(e) if e.is_eof() => Err(CUT.into()),
        _ => Err(format!(
            "o JSON dos argumentos não pôde ser lido (linha {}, coluna {}) e a chamada NÃO foi \
             executada. Escreva de novo um objeto JSON válido; dentro de um texto, a barra \
             invertida se escreve \\\\ e as aspas \\\"",
            error.line(),
            error.column()
        )),
    }
}

fn without_fence(text: &str) -> &str {
    let Some(inner) = text.strip_prefix("```") else {
        return text;
    };
    let inner = inner
        .split_once('\n')
        .filter(|(language, _)| {
            language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '\r')
        })
        .map_or(inner, |(_, body)| body);
    inner.trim_end().trim_end_matches("```").trim()
}

/// Parameters that hold a path, by BURO's name or another one.
fn is_path_parameter(name: &str) -> bool {
    ["path", "root", "cwd", "from", "to"].contains(&name)
        || ALIASES.iter().any(|(ours, others)| {
            ["path", "root", "cwd", "from", "to"].contains(ours) && others.contains(&name)
        })
}

/// Raw line breaks inside a text, a comma before a closing bracket,
/// `True`/`False`/`None`, and the single backslashes of a Windows path.
fn repaired_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    // The text before this one: the name of the parameter it is the value of.
    let mut name = "";
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            let end = string_end(rest);
            let quoted = &rest[..end];
            out.push_str(&repaired_string(quoted, is_path_parameter(name)));
            name = quoted.trim_matches('"');
            rest = &rest[end..];
            continue;
        }
        if c == ',' && rest[1..].trim_start().starts_with(['}', ']']) {
            rest = &rest[1..];
            continue;
        }
        if let Some((python, json)) = [("True", "true"), ("False", "false"), ("None", "null")]
            .into_iter()
            .find(|(p, _)| rest.starts_with(p))
        {
            out.push_str(json);
            rest = &rest[python.len()..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Bytes of the JSON string at the start of `text`, quotes included (all
/// of it when the string never closes).
fn string_end(text: &str) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

fn repaired_string(quoted: &str, holds_path: bool) -> String {
    let drive = quoted.as_bytes();
    // `"C:\Users\nova"`: in a path every backslash is a separator, so none
    // of them may be read as `\n`. In any other text a wrong escape is not
    // guessed.
    let path = holds_path
        && drive.len() > 3
        && drive[1].is_ascii_alphabetic()
        && drive[2] == b':'
        && drive[3] == b'\\'
        && !quoted.contains('\n');
    let quoted = if path && !quoted[4..].starts_with('\\') {
        let body = quoted.trim_end_matches('"');
        let tail = &quoted[body.len()..];
        format!("{}{tail}", body.replace('\\', "\\\\"))
    } else {
        quoted.to_string()
    };
    let mut out = String::with_capacity(quoted.len());
    let mut escaped = false;
    for c in quoted.chars() {
        // A lone backslash before a real line break (a command continued on
        // the next line): escaping only the break would save `\n` as two
        // letters. Left as it is, it is reported as unreadable.
        if std::mem::take(&mut escaped) {
            out.push(c);
            continue;
        }
        match c {
            '\\' => {
                escaped = true;
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::default_tools;
    use serde_json::json;

    fn fix(tool: &str, given: Value) -> Result<Value, String> {
        let spec = default_tools().get(tool).unwrap().spec();
        arguments(&spec, &ToolSource::BuiltIn, &given, None, false)
    }

    fn read(tool: &str, raw: &str) -> Result<Value, String> {
        let spec = default_tools().get(tool).unwrap().spec();
        arguments(&spec, &ToolSource::BuiltIn, &json!({}), Some(raw), false)
    }

    #[test]
    fn other_names_and_types_are_understood() {
        for (tool, given, wanted) in [
            ("fs_read", json!({"file_path": "a"}), json!({"path": "a"})),
            (
                "shell_run",
                json!({"cmd": "dir"}),
                json!({"command": "dir"}),
            ),
            (
                "fs_edit",
                json!({"filename": "a", "old_string": "x", "new_string": "y", "replace_all": "True"}),
                json!({"path": "a", "old_text": "x", "new_text": "y", "replace_all": true}),
            ),
            (
                "fs_grep",
                json!({"pattern": "x", "path": "src"}),
                json!({"query": "x", "root": "src"}),
            ),
            (
                "fs_write",
                json!({"path": "a", "content": 5, "append": "false"}),
                json!({"path": "a", "content": "5", "append": false}),
            ),
            ("browser_click", json!({"ref": "5"}), json!({"ref": 5})),
            ("browser_click", json!({"ref": 5.0}), json!({"ref": 5})),
            // The tool reads this form itself.
            (
                "browser_click",
                json!({"ref": "[5]"}),
                json!({"ref": "[5]"}),
            ),
            (
                "fs_read",
                json!({"arguments": {"path": "a"}}),
                json!({"path": "a"}),
            ),
            (
                "shell_run",
                json!({"command": "x", "cwd": null}),
                json!({"command": "x"}),
            ),
            // Inside a list too.
            (
                "fs_edit",
                json!({"path": "a", "edits": [
                    {"old_string": "x", "new_string": "y", "replace_all": "true"},
                    {"old_text": "z", "new_str": ""},
                ]}),
                json!({"path": "a", "edits": [
                    {"old_text": "x", "new_text": "y", "replace_all": true},
                    {"old_text": "z", "new_text": ""},
                ]}),
            ),
        ] {
            assert_eq!(fix(tool, given.clone()).unwrap(), wanted, "{tool} {given}");
        }
    }

    #[test]
    fn what_was_meant_is_never_guessed() {
        // Two candidates for one parameter.
        let e = fix("fs_read", json!({"file": "a", "directory": "b"})).unwrap_err();
        assert!(e.contains("path (texto, obrigatório)"), "{e}");
        // The right name wins; the other one stays, unread.
        assert_eq!(
            fix("fs_read", json!({"path": "a", "file": "b"})).unwrap()["path"],
            "a"
        );
        let e = fix(
            "fs_write",
            json!({"path": "a", "content": "x", "append": "talvez"}),
        )
        .unwrap_err();
        assert!(e.contains("append precisa ser true ou false"), "{e}");
        // Writing with no content would empty the file.
        assert!(fix("fs_write", json!({"path": "a"})).is_err());
        // Another name for the new text is not guessed: it stays unread.
        let given = json!({"path": "a", "edits": [{"old_text": "x", "replacement": "y"}]});
        assert_eq!(fix("fs_edit", given.clone()).unwrap(), given);
    }

    /// A JSON file sent as an object, a text sent as its lines: read as "",
    /// they would empty the file or erase the passage.
    #[test]
    fn a_text_sent_as_an_object_or_a_list_is_refused() {
        for (tool, given, name) in [
            (
                "fs_write",
                json!({"path": "package.json", "content": {"name": "x"}}),
                "content",
            ),
            (
                "fs_write",
                json!({"path": "a", "content": ["um", "dois"]}),
                "content",
            ),
            (
                "fs_document",
                json!({"path": "a.docx", "content": {"title": "x"}}),
                "content",
            ),
            (
                "fs_edit",
                json!({"path": "a", "old_text": "x", "new_text": {}}),
                "new_text",
            ),
            (
                "fs_edit",
                json!({"path": "a", "edits": [{"old_text": "x", "new_text": ["y"]}]}),
                "new_text",
            ),
        ] {
            let e = fix(tool, given.clone()).unwrap_err();
            assert!(
                e.contains(&format!("{name} precisa ser texto")),
                "{given}: {e}"
            );
        }
    }

    #[test]
    fn an_external_servers_names_are_left_alone() {
        let spec = ToolSpec {
            name: "mcp_x".into(),
            description: String::new(),
            parameters: json!({"type":"object","properties":{"path":{"type":"string"},"n":{"type":"integer"}},"required":["path"]}),
        };
        let mcp = ToolSource::Mcp {
            server_id: "x".into(),
            server_name: "X".into(),
        };
        let given = json!({"file": "a", "n": "3"});
        assert_eq!(
            arguments(&spec, &mcp, &given, None, false).unwrap(),
            json!({"file": "a", "n": 3})
        );
    }

    #[test]
    fn broken_punctuation_is_repaired() {
        for (raw, wanted) in [
            ("```json\n{\"path\": \"a\"}\n```", json!({"path": "a"})),
            ("{\"path\": \"a\",}", json!({"path": "a"})),
            (
                "{\"path\": \"a\", \"content\": \"um,\n}dois\", \"append\": True}",
                json!({"path": "a", "content": "um,\n}dois", "append": true}),
            ),
            (
                r#"{"path": "C:\Users\nova\temp.txt", "content": "x"}"#,
                json!({"path": r"C:\Users\nova\temp.txt", "content": "x"}),
            ),
            (r#""{\"path\": \"a\"}""#, json!({"path": "a"})),
        ] {
            let tool = if wanted.get("content").is_some() {
                "fs_write"
            } else {
                "fs_read"
            };
            assert_eq!(read(tool, raw).unwrap(), wanted, "{raw}");
        }
        let e = read(
            "fs_write",
            r#"{"path": "a", "content": "C:\Users\nova linha"}"#,
        );
        assert!(e.is_err());
        // A wrong escape in a text could mean anything.
        let e = read("fs_write", r#"{"path": "a", "content": "\d+"}"#).unwrap_err();
        assert!(e.contains("coluna"), "{e}");
        // So could a single backslash at the end of a line.
        let e = read(
            "fs_write",
            "{\"path\": \"a\", \"content\": \"make \\\n  tudo\"}",
        )
        .unwrap_err();
        assert!(e.contains("coluna"), "{e}");
        assert_eq!(
            read(
                "fs_write",
                "{\"path\": \"a\", \"content\": \"make \\\\\n  tudo\"}"
            )
            .unwrap()["content"],
            "make \\\n  tudo"
        );
    }

    #[test]
    fn a_cut_call_is_never_completed() {
        for raw in [
            r#"{"path": "a", "content": "metade do arq"#,
            r#"{"path": "a", "content": "x""#,
            r#"{"path": "a", "content": "x","#,
            r#"{"path": "a", "content": "x\"#,
            "```json\n{\"path\": \"a\", \"content\": \"x",
        ] {
            let e = read("fs_write", raw).unwrap_err();
            assert!(e.contains("cortada"), "{raw}: {e}");
        }
        let spec = default_tools().get("fs_write").unwrap().spec();
        let whole = json!({"path": "a", "content": "x"});
        assert!(arguments(&spec, &ToolSource::BuiltIn, &whole, None, true).is_err());
    }

    #[test]
    fn an_unknown_tool_gets_the_names_that_exist() {
        let tools = default_tools().only(&["fs_read".to_string(), "fs_list".to_string()]);
        let e = unknown_tool("functions.fs-read", &tools);
        assert!(e.contains("Você quis dizer fs_read?"), "{e}");
        assert!(e.contains("fs_list"), "{e}");
        assert!(!unknown_tool("dançar", &tools).contains("quis dizer"));
    }
}
