//! Tool selection per request.
//!
//! Small models (3B–8B) call the wrong tool, or none, when the prompt lists
//! dozens of them. So the agent never sees every tool: for each request
//! BURO picks the few that matter (at most [`MAX_TOOLS`]) by rules — words
//! of the request against each family's keywords and each tool's name and
//! description. No model is involved, so it works the same with any model.

use crate::{any, normalize};

/// Upper bound of tools offered to the model in one request.
pub const MAX_TOOLS: usize = 10;

/// What kind of work the tools are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolProfile {
    /// The words of the request decide.
    #[default]
    Auto,
    /// Writing code (the Code agent, or a conversation with a project): the
    /// tools of [`CODE_TOOLS`] are always there, whatever the words.
    /// "Corrija o erro de compilação" names no file and no terminal, and
    /// without `fs_edit` and `shell_run` it cannot be done.
    Code,
}

/// Always offered under [`ToolProfile::Code`]: read, change, search, run and
/// check (`project_check` exists only in a conversation with a project).
pub const CODE_TOOLS: [&str; 8] = [
    "fs_read",
    "fs_edit",
    "fs_write",
    "fs_grep",
    "fs_search",
    "fs_list",
    "shell_run",
    "project_check",
];

/// Family of `skill_read`, which exists only while the person has a skill
/// enabled. Its description lists the skills, so the model must always see
/// it: it takes one of the places, and no words are matched against it.
pub const SKILLS_GROUP: &str = "skills";

/// A tool the router may offer.
#[derive(Debug, Clone, Copy)]
pub struct ToolCandidate<'a> {
    pub name: &'a str,
    pub description: &'a str,
    /// Family: "files", "shell", "apps", "web", "browser" for BURO's tools,
    /// "mcp:<server>" for a server's.
    pub group: &'a str,
    /// Extra words for the family (an MCP server's catalog keywords and
    /// name). BURO's own families have theirs below.
    pub keywords: &'a [String],
}

/// Words that point at BURO's own tool families (normalized, no accents).
fn builtin_keywords(group: &str) -> &'static [&'static str] {
    match group {
        "files" => &[
            "arquivo",
            "arquivos",
            "pasta",
            "pastas",
            "documento",
            "documentos",
            "planilha",
            ".txt",
            ".csv",
            ".pdf",
            ".docx",
            "salve",
            "salvar",
            "apague",
            "apagar",
            "exclua",
            "excluir",
            "lixeira",
            "renomeie",
            "renomeia",
            "renomear",
            "mova",
            "mover",
            // Copy, create folder (fs_copy, fs_mkdir).
            "copie",
            "copiar",
            "duplique",
            "crie a pasta",
            "crie uma pasta",
            "criar a pasta",
            "criar uma pasta",
            "nova pasta",
            // Search inside files (fs_grep).
            "dentro dos arquivos",
            "dentro do arquivo",
            "dentro de arquivos",
            "conteudo dos arquivos",
            "procure o texto",
            "procure a palavra",
            "busque o texto",
            "busque a palavra",
            // Documents on disk (fs_read).
            "pdf",
            // Documents BURO makes (fs_document).
            "planilhas",
            "apresentacao",
            "slides",
            "em word",
            "em excel",
            "em powerpoint",
            "documento do word",
            "arquivo do word",
            ".xlsx",
            ".pptx",
            ".odt",
            ".ods",
            ".odp",
            "area de trabalho",
            "downloads",
            "desktop",
            "file",
            "files",
            "folder",
        ],
        "shell" => &[
            "comando",
            "terminal",
            "powershell",
            "cmd",
            "script",
            "ipconfig",
            "processo",
            "processos",
            "command",
        ],
        // Installing and opening programs ("abra o Spotify", "abre o
        // bloco de notas" → app_open).
        "apps" => &[
            "instale",
            "instalar",
            "instala",
            "desinstale",
            "programa",
            "aplicativo",
            "winget",
            "install",
            "abra o",
            "abra a",
            "abre o",
            "abre a",
            "abrir o",
            "abrir a",
            "inicie o",
            "inicia o",
            "execute o",
            "open",
            "launch",
        ],
        "web" => &[
            "pesquise",
            "pesquisa",
            "pesquisar",
            "busque na internet",
            "procure na internet",
            "na internet",
            "na web",
            "noticia",
            "noticias",
            "search the web",
        ],
        // clipboard_read, clipboard_write.
        "clipboard" => &[
            "area de transferencia",
            "copie para a area",
            "copia para a area",
            "copiar para a area",
            "o que eu copiei",
            "o que copiei",
            "copiei",
            "texto copiado",
            "clipboard",
            "ctrl+c",
            "ctrl+v",
        ],
        // chat_search, chat_read.
        "history" => crate::OTHER_CHATS,
        // explore.
        "explore" => &[
            "explore",
            "explorar",
            "entenda o projeto",
            "entender o projeto",
            "analise o projeto",
            "analise a pasta",
            "onde fica",
            "onde e feito",
            "como funciona o projeto",
        ],
        // screenshot.
        "screen" => &[
            "captura de tela",
            "captura da tela",
            "capture a tela",
            "capturar a tela",
            "print da tela",
            "print de tela",
            "printscreen",
            "print screen",
            "tire um print",
            "tira um print",
            "veja minha tela",
            "veja a minha tela",
            "olhe minha tela",
            "olhe a minha tela",
            "na minha tela",
            "screenshot",
        ],
        // window_list, window_action, type_text, press_keys.
        "windows" => &[
            "janela",
            "janelas",
            "minimize",
            "minimizar",
            "maximize",
            "maximizar",
            "restaure a janela",
            "feche a janela",
            "fechar a janela",
            "digite",
            "digitar",
            "escreva no bloco de notas",
            "escreve no bloco de notas",
            "escreva no notepad",
            "aperte enter",
            "aperta enter",
            "pressione enter",
            "aperte a tecla",
            "pressione a tecla",
            "ctrl+s",
        ],
        "browser" => &[
            "site",
            "navegador",
            "pagina",
            "http",
            "www",
            ".com",
            "clique",
            "formulario",
            "youtube",
            "website",
            "browser",
        ],
        _ => &[],
    }
}

/// BURO's families, offered when nothing in the request points anywhere
/// (the agent was chosen by the router, so something on the computer is
/// wanted): files and the terminal, the most common.
const FALLBACK_GROUPS: &[&str] = &["files", "shell"];

const STOPWORDS: &[&str] = &[
    "que", "para", "com", "uma", "por", "dos", "das", "nos", "nas", "meu", "minha", "meus",
    "minhas", "esse", "essa", "este", "esta", "isso", "isto", "the", "and", "for", "with", "you",
    "your", "from", "this", "that", "como", "qual", "quais", "tem", "ter", "sao", "foi", "ser",
    "mais", "sobre", "quero", "pode", "voce",
];

fn words(text: &str) -> Vec<String> {
    normalize(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOPWORDS.contains(w))
        .map(str::to_string)
        .collect()
}

/// How strongly the request points at a family: 3 per keyword found.
fn group_score(text: &str, group: &str, extra: &[String]) -> u32 {
    let builtin = builtin_keywords(group)
        .iter()
        .filter(|k| any(text, &[k]))
        .count();
    let extra = extra
        .iter()
        .map(|k| normalize(k))
        .filter(|k| !k.trim().is_empty() && any(text, &[k.as_str()]))
        .count();
    3 * (builtin + extra) as u32
}

/// Most servers describe their tools in English: Portuguese words of the
/// request also count as their English counterparts.
const PT_EN: &[(&str, &str)] = &[
    ("tabela", "table"),
    ("tabelas", "tables"),
    ("arquivo", "file"),
    ("arquivos", "files"),
    ("pasta", "directory"),
    ("pastas", "directories"),
    ("leia", "read"),
    ("ler", "read"),
    ("liste", "list"),
    ("listar", "list"),
    ("quais", "list"),
    ("crie", "create"),
    ("criar", "create"),
    ("apague", "delete"),
    ("exclua", "delete"),
    ("consulta", "query"),
    ("consulte", "query"),
    ("hora", "time"),
    ("horas", "time"),
    ("horario", "time"),
    ("fuso", "timezone"),
    ("converta", "convert"),
    ("procure", "search"),
    ("busque", "search"),
    ("escreva", "write"),
    ("salve", "write"),
    ("pagina", "page"),
    ("paginas", "pages"),
    ("banco", "database"),
    ("estrutura", "schema"),
    ("colunas", "schema"),
    ("edite", "edit"),
    ("mova", "move"),
    ("mover", "move"),
    ("copie", "copy"),
    ("copiar", "copy"),
    ("renomeie", "rename"),
];

fn with_english(words: Vec<String>) -> Vec<String> {
    let mut out = words.clone();
    for w in &words {
        out.extend(
            PT_EN
                .iter()
                .filter(|(pt, _)| pt == w)
                .map(|(_, en)| en.to_string()),
        );
    }
    out
}

/// Words of the request found in the tool's name or description.
fn tool_score(request: &[String], name: &str, description: &str) -> u32 {
    let own: Vec<String> = words(&format!("{} {description}", name.replace(['_', '-'], " ")));
    request
        .iter()
        .filter(|w| {
            own.iter()
                .any(|o| o == *w || (w.len() >= 5 && o.starts_with(w.as_str())))
        })
        .count() as u32
}

/// The families of [`FALLBACK_GROUPS`], at most `max` tools. Each family
/// keeps a place for its first tool: files alone fill the list, and the
/// terminal used to fall off its end.
fn fallback(candidates: &[ToolCandidate<'_>], max: usize) -> Vec<String> {
    let first = |group: &str| candidates.iter().find(|c| c.group == group);
    let mut names: Vec<&str> = FALLBACK_GROUPS
        .iter()
        .filter_map(|g| first(g))
        .map(|c| c.name)
        .collect();
    for c in candidates {
        if FALLBACK_GROUPS.contains(&c.group) && !names.contains(&c.name) {
            names.push(c.name);
        }
    }
    names.into_iter().take(max).map(str::to_string).collect()
}

/// Names of the tools to offer for `message` under `profile`, at most `max`.
/// The Code profile's own tools come first and take their places from `max`;
/// a tool of [`SKILLS_GROUP`] always has one.
pub fn select_tools_for(
    profile: ToolProfile,
    message: &str,
    candidates: &[ToolCandidate<'_>],
    max: usize,
) -> Vec<String> {
    let (skills, others): (Vec<ToolCandidate>, Vec<ToolCandidate>) = candidates
        .iter()
        .copied()
        .partition(|c| c.group == SKILLS_GROUP);
    let left = max.saturating_sub(skills.len());
    let mut names = select_by_profile(profile, message, &others, left);
    names.extend(skills.iter().map(|c| c.name.to_string()));
    names
}

fn select_by_profile(
    profile: ToolProfile,
    message: &str,
    candidates: &[ToolCandidate<'_>],
    max: usize,
) -> Vec<String> {
    match profile {
        ToolProfile::Auto => select_tools(message, candidates, max),
        ToolProfile::Code => {
            let (own, others): (Vec<&ToolCandidate>, Vec<&ToolCandidate>) = candidates
                .iter()
                .partition(|c| CODE_TOOLS.contains(&c.name));
            let mut names: Vec<String> = own.iter().map(|c| c.name.to_string()).collect();
            let others: Vec<ToolCandidate> = others.into_iter().copied().collect();
            names.extend(matching(message, &others));
            names.truncate(max);
            names
        }
    }
}

/// Names of the tools to offer for `message`, best first, at most `max`.
pub fn select_tools(message: &str, candidates: &[ToolCandidate<'_>], max: usize) -> Vec<String> {
    let mut names = matching(message, candidates);
    if names.is_empty() {
        return fallback(candidates, max);
    }
    names.truncate(max);
    names
}

/// The tools the words of `message` point at, best first.
fn matching(message: &str, candidates: &[ToolCandidate<'_>]) -> Vec<String> {
    let text = format!(" {} ", normalize(message));
    let request = with_english(words(message));
    let mut scored: Vec<(u32, u32, usize, &str)> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let g = group_score(&text, c.group, c.keywords);
            let t = tool_score(&request, c.name, c.description);
            (g, t, i, c.name)
        })
        .filter(|(g, t, _, _)| *g > 0 || *t >= 2)
        .collect();
    // Family first, then the tool's own match, then registry order.
    // On a tie, a connected server's tool comes before BURO's own: the
    // person added that server for exactly this kind of request.
    let is_mcp = |i: usize| candidates[i].group.starts_with("mcp:");
    scored.sort_by(|a, b| {
        (b.0 + b.1)
            .cmp(&(a.0 + a.1))
            .then(is_mcp(b.2).cmp(&is_mcp(a.2)))
            .then(a.2.cmp(&b.2))
    });
    scored
        .into_iter()
        .map(|(_, _, _, n)| n.to_string())
        .collect()
}

/// Server words that are also everyday words of a story or of the chat
/// ("a que horário o tanque enche?", "a tabela da resposta anterior",
/// "um poema de 4 linhas"). The others ("sqlite", "banco", "issue",
/// "fuso", "notion") always name their server.
const TIME_WORDS: &[&str] = &[
    "horario",
    "horarios",
    "que horas",
    "hora em",
    "horas em",
    "hora",
    "horas",
    "time in",
];
const TABLE_WORDS: &[&str] = &[
    "tabela",
    "tabelas",
    "linhas",
    "registros",
    "consulta",
    "table",
    "tables",
    "query",
];

/// Whether the request clearly points at one of the given (MCP) families:
/// such a request goes to the agent even if it reads like a question
/// ("quantos clientes tem no banco?").
///
/// In a story or a check of the previous answer ("Ana pinta uma cerca em 3
/// horas… a que horas terminam?", "confira a tabela da resposta
/// anterior") the generic words above are part of the text: they count
/// only with a cue that names the server ("agora", "fuso", "que horas são
/// em…", "a tabela clientes"). The distinctive words always count.
pub fn points_at(message: &str, candidates: &[ToolCandidate<'_>]) -> bool {
    let text = format!(" {} ", normalize(message));
    let story = crate::story_like(message);
    let zone = crate::zone_cue(&text);
    // "A que horas eles terminam?" asks about the story, not the clock,
    // unless a place or a zone follows ("a que horas é em Tóquio?").
    let time_text = if zone || crate::place_cue(message) {
        text.clone()
    } else {
        crate::without_story_times(&text)
    };
    let time_ok = zone || !story;
    let table_ok = !story || crate::names_a_table(&text);
    let counts = |k: &str| {
        if TIME_WORDS.contains(&k.trim()) {
            time_ok && any(&time_text, &[k])
        } else if TABLE_WORDS.contains(&k.trim()) {
            table_ok && any(&text, &[k])
        } else {
            any(&text, &[k])
        }
    };
    candidates.iter().any(|c| {
        builtin_keywords(c.group).iter().any(|k| counts(k))
            || c.keywords
                .iter()
                .map(|k| normalize(k))
                .any(|k| !k.trim().is_empty() && counts(&k))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builtins() -> Vec<ToolCandidate<'static>> {
        [
            (
                "fs_list",
                "Lista arquivos e pastas de um diretório.",
                "files",
            ),
            ("fs_read", "Lê um arquivo de texto.", "files"),
            ("fs_search", "Procura arquivos/pastas pelo nome.", "files"),
            (
                "fs_grep",
                "Procura um texto dentro do conteúdo dos arquivos.",
                "files",
            ),
            (
                "fs_write",
                "Cria ou substitui um arquivo de texto.",
                "files",
            ),
            (
                "fs_edit",
                "Troca um trecho de um arquivo de texto.",
                "files",
            ),
            (
                "fs_document",
                "Cria um documento do Word, Excel ou PowerPoint.",
                "files",
            ),
            ("fs_mkdir", "Cria uma pasta.", "files"),
            ("fs_move", "Move ou renomeia um arquivo ou pasta.", "files"),
            ("fs_copy", "Copia um arquivo ou pasta.", "files"),
            ("fs_delete", "Exclui um arquivo ou pasta.", "files"),
            ("shell_run", "Executa um comando no terminal.", "shell"),
            (
                "project_check",
                "Verifica o projeto depois de mudanças.",
                "other",
            ),
            (
                "app_search",
                "Procura programas no catálogo do Windows.",
                "apps",
            ),
            ("app_install", "Instala um programa pelo ID.", "apps"),
            ("app_open", "Abre um programa instalado pelo nome.", "apps"),
            ("web_search", "Pesquisa na internet.", "web"),
            (
                "web_fetch",
                "Abre uma página da web e devolve o texto.",
                "web",
            ),
            ("browser_open", "Abre um site no navegador.", "browser"),
            ("browser_read", "Lê a página aberta.", "browser"),
            ("browser_click", "Clica num elemento.", "browser"),
            ("browser_type", "Digita num campo.", "browser"),
            ("browser_scroll", "Rola a página.", "browser"),
            (
                "clipboard_read",
                "Lê o texto que está na área de transferência.",
                "clipboard",
            ),
            (
                "clipboard_write",
                "Coloca um texto na área de transferência.",
                "clipboard",
            ),
            (
                "screenshot",
                "Tira uma captura da tela inteira ou da janela ativa.",
                "screen",
            ),
            ("window_list", "Lista as janelas abertas.", "windows"),
            (
                "window_action",
                "Traz para a frente, minimiza, maximiza ou fecha uma janela.",
                "windows",
            ),
            ("type_text", "Digita um texto em outro programa.", "windows"),
            (
                "press_keys",
                "Aperta teclas ou atalhos em outro programa.",
                "windows",
            ),
        ]
        .into_iter()
        .map(|(name, description, group)| ToolCandidate {
            name,
            description,
            group,
            keywords: &[],
        })
        .collect()
    }

    fn with_sqlite(keywords: &[String]) -> Vec<ToolCandidate<'_>> {
        let mut all = builtins();
        for (name, description) in [
            (
                "mcp_sqlite_read_query",
                "[SQLite] Execute a SELECT query on the SQLite database",
            ),
            (
                "mcp_sqlite_write_query",
                "[SQLite] Execute an INSERT, UPDATE, or DELETE query",
            ),
            (
                "mcp_sqlite_create_table",
                "[SQLite] Create a new table in the SQLite database",
            ),
            (
                "mcp_sqlite_list_tables",
                "[SQLite] List all tables in the SQLite database",
            ),
            (
                "mcp_sqlite_describe_table",
                "[SQLite] Get the schema information for a specific table",
            ),
            (
                "mcp_sqlite_append_insight",
                "[SQLite] Add a business insight to the memo",
            ),
        ] {
            all.push(ToolCandidate {
                name,
                description,
                group: "mcp:sqlite",
                keywords,
            });
        }
        all
    }

    fn kw() -> Vec<String> {
        [
            "sqlite",
            "banco de dados",
            "banco",
            "tabela",
            "tabelas",
            "sql",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn database_request_gets_the_database_tools() {
        let k = kw();
        let c = with_sqlite(&k);
        let s = select_tools(
            "quais tabelas existem no meu banco de dados?",
            &c,
            MAX_TOOLS,
        );
        assert!(s.len() <= MAX_TOOLS);
        assert_eq!(
            s.iter().filter(|n| n.starts_with("mcp_sqlite")).count(),
            6,
            "{s:?}"
        );
        assert!(!s.iter().any(|n| n.starts_with("browser")), "{s:?}");
        assert_eq!(s[0], "mcp_sqlite_list_tables", "{s:?}");
    }

    #[test]
    fn file_request_does_not_get_the_database() {
        let k = kw();
        let c = with_sqlite(&k);
        let s = select_tools("liste os arquivos da pasta Downloads", &c, MAX_TOOLS);
        assert!(s.contains(&"fs_list".to_string()), "{s:?}");
        assert!(!s.iter().any(|n| n.starts_with("mcp_")), "{s:?}");
        assert!(s.len() <= MAX_TOOLS);
    }

    #[test]
    fn browser_request_gets_browser_tools() {
        let s = select_tools(
            "abra o site www.exemplo.com e clique em entrar",
            &builtins(),
            10,
        );
        assert!(s.contains(&"browser_open".to_string()), "{s:?}");
        assert!(s.contains(&"browser_click".to_string()), "{s:?}");
        assert!(!s.contains(&"fs_delete".to_string()), "{s:?}");
    }

    #[test]
    fn opening_a_program_gets_app_open() {
        for msg in [
            "abra o Spotify",
            "abre o bloco de notas",
            "por favor, abrir o Word",
            "open spotify",
        ] {
            let s = select_tools(msg, &builtins(), MAX_TOOLS);
            assert!(s.contains(&"app_open".to_string()), "{msg}: {s:?}");
        }
        // A site still gets the browser first.
        let s = select_tools("abra o site www.exemplo.com", &builtins(), MAX_TOOLS);
        assert_eq!(s[0], "browser_open", "{s:?}");
    }

    /// The computer tools come with the words a person uses for them, the
    /// asked one among the first.
    #[test]
    fn computer_requests_get_their_tools() {
        for (msg, tool) in [
            ("leia o que está na área de transferência", "clipboard_read"),
            ("o que eu copiei?", "clipboard_read"),
            (
                "copie para a área de transferência o endereço da reunião",
                "clipboard_write",
            ),
            ("tire um print da tela", "screenshot"),
            ("faça uma captura de tela", "screenshot"),
            ("veja minha tela e me diga o que está aberto", "screenshot"),
            ("quais janelas estão abertas?", "window_list"),
            ("minimize a janela do Word", "window_action"),
            ("feche a janela do bloco de notas", "window_action"),
            ("digite olá no bloco de notas", "type_text"),
            ("escreva no bloco de notas a lista de compras", "type_text"),
            ("aperte enter no Word", "press_keys"),
        ] {
            let s = select_tools(msg, &builtins(), MAX_TOOLS);
            assert!(s.contains(&tool.to_string()), "{msg}: {s:?}");
            assert!(
                s.iter().position(|n| n == tool).is_some_and(|i| i < 4),
                "{msg}: {s:?}"
            );
            assert!(!s.iter().any(|n| n.starts_with("browser")), "{msg}: {s:?}");
        }
        // Copying a file is still a file operation.
        let s = select_tools("copie o arquivo a.txt", &builtins(), MAX_TOOLS);
        assert_eq!(s[0], "fs_copy", "{s:?}");
        assert!(!s.contains(&"clipboard_write".to_string()), "{s:?}");
    }

    #[test]
    fn nothing_matches_falls_back_to_files_and_terminal() {
        let s = select_tools("faça aquilo de novo", &builtins(), 10);
        assert_eq!(s.len(), 10);
        assert!(s.iter().all(|n| n.starts_with("fs_") || n == "shell_run"));
        assert!(s.contains(&"shell_run".to_string()), "{s:?}");
    }

    /// The Code profile keeps its tools whatever the request says, inside the
    /// same limit, and still adds what the words ask for.
    #[test]
    fn code_keeps_its_tools_and_adds_the_asked_ones() {
        let k = kw();
        let c = with_sqlite(&k);
        for (msg, extra) in [
            ("continue", None),
            (
                "abra o site www.exemplo.com e clique em entrar",
                Some("browser_open"),
            ),
            (
                "quais tabelas existem no banco sqlite?",
                Some("mcp_sqlite_list_tables"),
            ),
            ("apague a pasta build", Some("fs_delete")),
        ] {
            let s = select_tools_for(ToolProfile::Code, msg, &c, MAX_TOOLS);
            for t in CODE_TOOLS {
                assert!(s.contains(&t.to_string()), "{msg}: {t} in {s:?}");
            }
            assert!(s.len() <= MAX_TOOLS, "{msg}: {s:?}");
            if let Some(t) = extra {
                assert!(s.contains(&t.to_string()), "{msg}: {s:?}");
            }
        }
    }

    /// `skill_read` takes one place when it exists, whatever the request
    /// says, and changes nothing about how the others are chosen.
    #[test]
    fn an_enabled_skill_takes_one_place() {
        let k = kw();
        let without = with_sqlite(&k);
        let mut with = without.clone();
        with.push(ToolCandidate {
            name: "skill_read",
            description: "- tabelas: consulta tabelas no banco de dados e apaga arquivos",
            group: SKILLS_GROUP,
            keywords: &[],
        });
        for profile in [ToolProfile::Auto, ToolProfile::Code] {
            for msg in ["continue", "quais tabelas existem no banco sqlite?"] {
                let s = select_tools_for(profile, msg, &with, MAX_TOOLS);
                assert!(s.len() <= MAX_TOOLS, "{msg}: {s:?}");
                assert_eq!(s.last().map(String::as_str), Some("skill_read"), "{msg}");
                let before = select_tools_for(profile, msg, &without, MAX_TOOLS - 1);
                assert_eq!(s[..s.len() - 1], before[..], "{msg}");
            }
        }
        let s = select_tools_for(ToolProfile::Auto, "continue", &without, MAX_TOOLS);
        assert!(!s.contains(&"skill_read".to_string()));
    }

    /// Moving, copying, creating folders, searching inside files and
    /// reading documents get the file tools, the asked one among them.
    #[test]
    fn file_operations_get_their_tools() {
        for (msg, tool) in [
            ("mova o relatório para a pasta Projetos", "fs_move"),
            ("renomeie foto1.jpg para praia.jpg", "fs_move"),
            ("copie a planilha para o pendrive", "fs_copy"),
            ("copiar notas.txt para backup", "fs_copy"),
            ("crie a pasta Viagem 2026 nos documentos", "fs_mkdir"),
            ("crie uma pasta chamada Fotos", "fs_mkdir"),
            (
                "procure o texto \"fatura vencida\" dentro dos arquivos da pasta Documentos",
                "fs_grep",
            ),
            ("quais arquivos têm a palavra contrato dentro?", "fs_grep"),
            ("leia o PDF do contrato", "fs_read"),
            ("resuma o relatorio.xlsx", "fs_read"),
        ] {
            let s = select_tools(msg, &builtins(), MAX_TOOLS);
            assert!(s.contains(&tool.to_string()), "{msg}: {s:?}");
            assert!(!s.iter().any(|n| n.starts_with("browser")), "{msg}: {s:?}");
        }
        // The asked operation comes before the others of the family.
        let s = select_tools("copie o arquivo a.txt", &builtins(), MAX_TOOLS);
        assert_eq!(s[0], "fs_copy", "{s:?}");
        let s = select_tools("mova o arquivo a.txt para b", &builtins(), MAX_TOOLS);
        assert_eq!(s[0], "fs_move", "{s:?}");
    }

    #[test]
    fn many_tools_are_capped() {
        let names: Vec<String> = (0..40).map(|i| format!("mcp_x_get_item_{i}")).collect();
        let k = vec!["github".to_string()];
        let c: Vec<ToolCandidate> = names
            .iter()
            .map(|n| ToolCandidate {
                name: n,
                description: "Gets an item",
                group: "mcp:github",
                keywords: &k,
            })
            .collect();
        assert_eq!(
            select_tools("liste minhas issues do github", &c, 8).len(),
            8
        );
    }

    #[test]
    fn points_at_needs_a_keyword_word() {
        let k = kw();
        let c = with_sqlite(&k);
        let mcp: Vec<ToolCandidate> = c
            .into_iter()
            .filter(|t| t.group.starts_with("mcp:"))
            .collect();
        assert!(points_at("quantos clientes tem no banco?", &mcp));
        // "bancos" is not "banco" followed by a word boundary in "embancado".
        assert!(!points_at("conte uma piada", &mcp));
        assert!(!points_at("o desembancado", &mcp));
    }

    /// The same requests reach the agent (and so these tools). "Leia o
    /// PDF" alone does not: it may be the attached one.
    #[test]
    fn file_operations_go_to_the_agent() {
        for m in [
            "mova o relatório para a pasta Projetos",
            "renomeie foto1.jpg para praia.jpg",
            "copie a planilha para o pendrive",
            "copie notas.txt para a pasta backup",
            "crie a pasta Viagem 2026 nos documentos",
            "procure o texto \"fatura vencida\" dentro dos arquivos da pasta Documentos",
            "leia o PDF contrato.pdf na minha área de trabalho",
            "resuma o relatorio.xlsx da pasta Downloads",
        ] {
            assert_eq!(crate::classify(m, &[]), crate::Intent::ComputerTask, "{m}");
        }
        assert_ne!(
            crate::classify("leia o PDF anexado", &[crate::AttachmentKind::Document]),
            crate::Intent::ComputerTask
        );
    }
}
