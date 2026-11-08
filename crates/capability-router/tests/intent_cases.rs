//! Intent suite: real phrasings (pt-BR, a few in English) and what the
//! router must do with them. `High`: a short direct media request (the
//! confirmation card is direct). `Ask`: an ambiguous media request (the card
//! asks). `Chat`: never an action. `Keep`: a non-media intent that must not
//! change.

use buro_capability_router::{
    classify_scored, AttachmentKind, Intent, CHECK_BELOW, HIGH_CONFIDENCE,
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Band {
    High,
    Ask,
    Chat,
    Keep,
}

use Band::*;
use Intent::*;

const IMG: &[AttachmentKind] = &[AttachmentKind::Image];
const NONE: &[AttachmentKind] = &[];

/// The voice message that started a video by itself (a description of the
/// app, not a request).
const INCIDENT: &str = "Então, deixa eu te explicar: o BURO pode criar imagens, vídeos, \
conversar, rodar modelos locais e na nuvem, ele tem várias funções. Você não vai programar \
nada agora, só analisar como ele funciona e me dizer o que você acha das limitações.";

const CASES: &[(&str, &[AttachmentKind], Intent, Band)] = &[
    // The incident and other descriptions of the app.
    (INCIDENT, NONE, Conversation, Chat),
    ("o app consegue gerar vídeos?", NONE, Conversation, Chat),
    (
        "a ideia é que o BURO gere vídeos no futuro",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "o BURO consegue criar imagens e vídeos com modelos locais",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "ele cria imagens, vídeos e também conversa com você",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "o aplicativo vai gerar vídeos curtos quando tiver o modelo",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "Estou escrevendo a documentação. O BURO tem chat, gera imagens, cria vídeos, \
         programa em várias linguagens e pesquisa na internet. Me ajude a resumir isso em \
         um parágrafo curto para o site.",
        NONE,
        Conversation,
        Chat,
    ),
    // Negated.
    (
        "não crie nenhuma imagem, só me explique",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "você não vai criar um vídeo agora, só responda",
        NONE,
        Conversation,
        Chat,
    ),
    ("nunca gere imagens sem eu pedir", NONE, Conversation, Chat),
    (
        "não quero que você gere um vídeo, quero entender como funciona",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "don't generate an image, just explain it",
        NONE,
        Conversation,
        Chat,
    ),
    // How-to and ability questions.
    ("como faço para criar uma imagem?", NONE, Conversation, Chat),
    ("dá para criar vídeo?", NONE, Conversation, Chat),
    ("como gerar um vídeo com o BURO?", NONE, Conversation, Chat),
    ("você consegue criar vídeos?", NONE, Conversation, Chat),
    ("how do i create an image here?", NONE, Conversation, Chat),
    // Short direct requests.
    ("crie um vídeo de um gato", NONE, VideoGeneration, High),
    (
        "quero gerar uma imagem de um gato",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "crie um vídeo sem som de uma praia",
        NONE,
        VideoGeneration,
        High,
    ),
    ("gera uma imagem de praia", NONE, ImageGeneration, High),
    (
        "Gere uma imagem de um carro futurista.",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "crie uma ilustração de um gato",
        NONE,
        ImageGeneration,
        High,
    ),
    ("gere videio de um cachorrinh", NONE, VideoGeneration, High),
    (
        "quero um video de um carro na chuva",
        NONE,
        VideoGeneration,
        High,
    ),
    (
        "BURO, crie uma imagem de um dragão azul",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "não sei desenhar, crie uma imagem de um gato",
        NONE,
        ImageGeneration,
        High,
    ),
    ("Generate an image of a dog", NONE, ImageGeneration, High),
    ("make a video of a dog", NONE, VideoGeneration, High),
    // Edits of an attached photo.
    (
        "edite esta foto deixando o céu azul",
        IMG,
        ImageEditing,
        High,
    ),
    ("coloque uma capa vermelha nele", IMG, ImageEditing, High),
    ("make it look like winter", IMG, ImageEditing, High),
    // Ambiguous: the card asks.
    (
        "pode criar um vídeo de um gato?",
        NONE,
        VideoGeneration,
        Ask,
    ),
    (
        "você poderia gerar uma imagem do mar?",
        NONE,
        ImageGeneration,
        Ask,
    ),
    (
        "se der, cria um vídeo do pôr do sol",
        NONE,
        VideoGeneration,
        Ask,
    ),
    (
        "talvez crie uma imagem de uma montanha",
        NONE,
        ImageGeneration,
        Ask,
    ),
    ("crie um vídeo", NONE, VideoGeneration, Ask),
    (
        "Oi! Tudo bem? Hoje eu estava pensando no fim de semana. Crie um vídeo de um cachorro \
         correndo na praia.",
        NONE,
        VideoGeneration,
        Ask,
    ),
    (
        "can you make an image of a red car?",
        NONE,
        ImageGeneration,
        Ask,
    ),
    // Review findings: requests that must not become conversation.
    (
        "Buro gera uma imagem de um gato",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "crie uma imagem do sistema solar e dos planetas",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "gera uma imagem pro meu app que vai ser o ícone",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "o BURO pode gerar um vídeo de um gato pra mim?",
        NONE,
        VideoGeneration,
        Ask,
    ),
    (
        "crie uma imagem de um gato como se fosse um desenho animado",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "crie uma imagem de um gato como se fosse um quadro de Van Gogh",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "crie um vídeo mostrando como fazer pão",
        NONE,
        VideoGeneration,
        High,
    ),
    (
        "make a video showing how to tie a tie",
        NONE,
        VideoGeneration,
        High,
    ),
    (
        "você não pode criar uma imagem de um gato pra mim?",
        NONE,
        ImageGeneration,
        Ask,
    ),
    (
        "não gostei gera outra imagem de praia",
        NONE,
        ImageGeneration,
        High,
    ),
    (
        "crie um vídeo de uma bailarina enquanto ela faz um giro",
        NONE,
        VideoGeneration,
        High,
    ),
    (
        "quero sem falta que você crie um vídeo de um gato",
        NONE,
        VideoGeneration,
        High,
    ),
    (
        "Oi BURO. Crie um vídeo de um gato tocando piano. Coloque música suave.",
        NONE,
        VideoGeneration,
        Ask,
    ),
    (
        "Bom dia. Tudo certo? Gera uma imagem de uma modelo num local bonito.",
        NONE,
        ImageGeneration,
        Ask,
    ),
    // About a video or image, not asking for one.
    (
        "Escreva um roteiro para um vídeo de YouTube sobre café",
        NONE,
        Conversation,
        Chat,
    ),
    (
        "crie uma função em Python que gera uma imagem com Pillow",
        NONE,
        Coding,
        Keep,
    ),
    ("eu vi um vídeo de um gato ontem", NONE, Conversation, Chat),
    // Turned down media, other intents kept.
    (
        "não gere imagem, liste os arquivos da pasta Downloads",
        NONE,
        ComputerTask,
        Keep,
    ),
    (
        "não crie imagem, escreva um código Python que lê um CSV",
        NONE,
        Coding,
        Keep,
    ),
    (
        "o app consegue gerar vídeos? pesquise na internet",
        NONE,
        CurrentInformation,
        Keep,
    ),
    // Not media: unchanged.
    (
        "liste os arquivos da pasta Downloads",
        NONE,
        ComputerTask,
        Keep,
    ),
    (
        "crie uma pasta chamada Projetos na área de trabalho",
        NONE,
        ComputerTask,
        Keep,
    ),
    ("rode o comando ipconfig", NONE, ComputerTask, Keep),
    (
        "Abra esse site e faça isso por mim",
        NONE,
        BrowserTask,
        Keep,
    ),
    (
        "qual a previsão do tempo para amanhã em São Paulo?",
        NONE,
        CurrentInformation,
        Keep,
    ),
    (
        "Pesquise quanto custa uma RTX 6090 atualmente",
        NONE,
        CurrentInformation,
        Keep,
    ),
    (
        "Escreva uma função em Python que ordena uma lista",
        NONE,
        Coding,
        Keep,
    ),
    (
        "Qual a diferença entre imagem raster e vetorial?",
        NONE,
        Conversation,
        Keep,
    ),
    ("qual o melhor editor de video?", NONE, Conversation, Keep),
    ("o que tem nesta imagem?", IMG, ImageUnderstanding, Keep),
    ("oi, tudo bem?", NONE, Conversation, Keep),
];

#[test]
fn intent_suite() {
    assert!(CASES.len() >= 35);
    let mut failures = Vec::new();
    for (text, attachments, intent, band) in CASES {
        let c = classify_scored(text, attachments);
        let band_ok = match band {
            High => c.confidence >= HIGH_CONFIDENCE,
            Ask => (0.5..CHECK_BELOW).contains(&c.confidence),
            Chat | Keep => true,
        };
        if c.intent != *intent || !band_ok {
            failures.push(format!(
                "{text:?}: expected {intent:?}/{band:?}, got {:?} ({:.2})",
                c.intent, c.confidence
            ));
        }
        if *band == High || *band == Ask {
            assert!(
                c.extracted_prompt.as_deref().is_some_and(|p| !p.is_empty()),
                "{text:?}: a media request always has a prompt"
            );
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn the_incident_is_never_a_video() {
    let c = classify_scored(INCIDENT, &[]);
    assert_eq!(c.intent, Conversation);
    assert!(!buro_capability_router::needs_arbitration(INCIDENT, &[]));
}

#[test]
fn prompts_are_the_subject_of_the_request() {
    let p = |m: &str| classify_scored(m, &[]).extracted_prompt.unwrap_or_default();
    assert_eq!(p("crie um vídeo de um gato"), "um gato");
    assert_eq!(p("quero gerar uma imagem de um gato"), "um gato");
    assert_eq!(p("crie um vídeo de um gato pulando"), "um gato pulando");
    assert_eq!(p("se der, cria um vídeo do pôr do sol"), "o pôr do sol");
    // Later sentences (style, details) are kept; "foto " does not eat the
    // next word.
    assert_eq!(
        p("Gere uma imagem de um gato. Estilo aquarela, cores pastel."),
        "um gato. Estilo aquarela, cores pastel"
    );
    assert_eq!(
        p("Crie um vídeo de 10 segundos. Um gato pulando no sofá."),
        "10 segundos. Um gato pulando no sofá"
    );
    assert_eq!(
        p("gere uma foto realista de um gato"),
        "realista de um gato"
    );
    // An edit is the whole instruction.
    let edit = |m: &str| classify_scored(m, IMG).extracted_prompt.unwrap_or_default();
    assert_eq!(
        edit("remova o fundo desta foto e coloque uma praia"),
        "remova o fundo desta foto e coloque uma praia"
    );
    assert_eq!(
        edit("edite esta foto removendo o fundo"),
        "edite esta foto removendo o fundo"
    );
}

#[test]
fn turned_down_on_purpose_is_not_asked_again_unsure_is() {
    use buro_capability_router::needs_arbitration;
    assert!(!needs_arbitration(
        "não crie nenhuma imagem, só me explique",
        &[]
    ));
    assert!(!needs_arbitration("como faço para criar uma imagem?", &[]));
    // Text about a video, a video someone saw, a long message: the loaded
    // model may still find a request in it (even past 400 chars).
    assert!(needs_arbitration(
        "Escreva um roteiro para um vídeo de YouTube sobre café",
        &[]
    ));
    assert!(needs_arbitration("eu vi um vídeo de um gato ontem", &[]));
    let long = format!(
        "Oi. {} Tenho pensado em música, modelos locais e em criar vídeos de gatos.",
        "Hoje o dia foi longo e cheio de coisas. ".repeat(12)
    );
    assert!(long.chars().count() > 400);
    assert!(needs_arbitration(&long, &[]));
}

/// The puzzle that reached the agent: the MCP "time" server's "que horas"
/// matched "a que horas… terminam", so a cloud model showed the "Rodar no
/// modelo local?" card and never answered.
const FENCE_PUZZLE: &str = "Três amigos (Ana, Bruno e Carla) pintaram cercas. Ana pinta uma \
cerca em 3 horas, Bruno em 4 horas e Carla em 6 horas. Eles começam juntos às 8h00. Às 9h00 \
Bruno sai e só volta às 10h30; Carla para por 20 minutos às 9h40. A que horas, exatamente, eles \
terminam UMA cerca? Mostre o raciocínio passo a passo e confira o resultado no final.";

/// Word problems whose story verbs ("pinta", "sai", "volta", "abre",
/// "fecha", "roda") and times are not actions.
const WORD_PROBLEMS: &[&str] = &[
    FENCE_PUZZLE,
    "Uma padaria abre às 6h30 e fecha às 19h00. Quantas horas ela fica aberta em 6 dias?",
    "Um ônibus sai da rodoviária às 7h15 e volta às 11h45. Quanto tempo durou a viagem?",
    "João pinta 2 paredes por hora e Maria pinta 3. Juntos, quantas horas levam para pintar 15 \
     paredes?",
    "Uma máquina roda 40 peças por hora. Se ela para 15 minutos a cada 2 horas, quantas peças \
     faz em 8 horas?",
    "A loja abre às 9h, fecha para almoço das 12h às 13h e fecha de vez às 18h. A que horas um \
     cliente que chega às 12h30 é atendido?",
    "Pedro sai de casa às 8h20, anda 3 km a 6 km/h e volta pelo mesmo caminho. A que horas ele \
     chega de volta?",
    "Uma torneira enche um tanque em 4 horas e outra em 6 horas. Abrindo as duas às 10h00, em \
     que horário o tanque fica cheio?",
    "Um carro roda 12 km com 1 litro. Quantos litros gasta para ir e voltar de uma cidade a 90 \
     km?",
    "O portão da escola abre às 7h00 e fecha às 7h20. Se Lia sai de casa às 6h50 e leva 25 \
     minutos, ela entra? Explique passo a passo.",
    "Ana é mais velha que Bruno, que é mais novo que Carla. Carla tem 30 anos e Ana 25. Quem é \
     o mais novo? Mostre o raciocínio.",
    "Um trem sai às 8h e chega às 11h30. Qual o horário de chegada se atrasar 20 minutos?",
    "Um poema tem 3 estrofes de 4 linhas. Quantas linhas tem?",
];

/// Real computer tasks, some with times or numbers: still the agent.
const COMPUTER_TASKS: &[&str] = &[
    "liste os arquivos da pasta Downloads",
    "rode o comando ipconfig no terminal",
    "apague os arquivos da pasta Temp criados antes das 8h00",
    "crie uma pasta chamada Relatórios 2026 na área de trabalho",
    "mova os arquivos de 3 em 3 para a pasta Documentos",
];

/// The servers of the real catalog with the words `mcp::route` gives them
/// (their keywords and their name).
fn catalog_servers() -> Vec<(String, Vec<String>)> {
    let registry: serde_json::Value =
        serde_json::from_str(include_str!("../../../registry/mcp-servers.json"))
            .unwrap_or(serde_json::Value::Null);
    let servers = registry["servers"].as_array().cloned().unwrap_or_default();
    servers
        .iter()
        .map(|s| {
            let mut words: Vec<String> = s["keywords"]
                .as_array()
                .map(|k| {
                    k.iter()
                        .filter_map(|w| w.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            words.extend(s["name"].as_str().map(str::to_string));
            (format!("mcp:{}", s["id"].as_str().unwrap_or("")), words)
        })
        .collect()
}

/// Which catalog servers a message points at.
fn servers_for(m: &str, catalog: &[(String, Vec<String>)]) -> Vec<String> {
    use buro_capability_router::tools::{points_at, ToolCandidate};
    catalog
        .iter()
        .filter(|(group, words)| {
            points_at(
                m,
                &[ToolCandidate {
                    name: "",
                    description: "",
                    group,
                    keywords: words,
                }],
            )
        })
        .map(|(group, _)| group.clone())
        .collect()
}

#[test]
fn word_problems_are_reasoning_not_actions() {
    use buro_capability_router::{needs_arbitration, word_problem};
    let catalog = catalog_servers();
    assert!(catalog.len() >= 5, "catalog not loaded");
    assert!(WORD_PROBLEMS.len() >= 11);
    for m in WORD_PROBLEMS {
        let intent = classify_scored(m, NONE).intent;
        assert!(
            matches!(intent, Reasoning | Conversation),
            "{m:?}: got {intent:?}"
        );
        assert!(!needs_arbitration(m, NONE), "{m:?}: sent to the arbiter");
        assert!(
            servers_for(m, &catalog).is_empty(),
            "{m:?}: sent to {:?}",
            servers_for(m, &catalog)
        );
        assert!(
            buro_capability_router::arithmetic(m).is_none(),
            "{m:?}: answered as plain arithmetic"
        );
    }
    assert_eq!(classify_scored(FENCE_PUZZLE, NONE).intent, Reasoning);
    assert!(word_problem(FENCE_PUZZLE));
    for m in COMPUTER_TASKS {
        assert_eq!(classify_scored(m, NONE).intent, ComputerTask, "{m:?}");
        assert!(!word_problem(m), "{m:?}");
    }
}

#[test]
fn server_requests_with_dates_and_times_keep_their_server() {
    let catalog = catalog_servers();
    for (m, server) in [
        ("que horas são em Tóquio?", "mcp:time"),
        (
            "converta 15h de Brasília para o horário de Lisboa",
            "mcp:time",
        ),
        (
            "Se em Brasília são 14h30 do dia 5, que horas são em Tóquio?",
            "mcp:time",
        ),
        (
            "Que horas são em Lisboa quando aqui forem 9h30 do dia 10/11/2026? Explique passo a \
             passo.",
            "mcp:time",
        ),
        (
            "quantas issues foram abertas entre 01/10/2026 e 05/10/2026?",
            "mcp:github",
        ),
        (
            "Revise sua resposta e crie a issue no GitHub com 3 tarefas e 2 prazos",
            "mcp:github",
        ),
        (
            "quantos arquivos de 2023 e 2024 tenho em Documentos com mais de 10 MB?",
            "mcp:filesystem",
        ),
        (
            "qual o status da tarefa 12 de 2026-11-05 no Notion?",
            "mcp:notion",
        ),
        (
            "Verifique se os clientes da tabela que você mandou já existem no banco clientes.db",
            "mcp:sqlite",
        ),
        (
            "quantas linhas tem a tabela clientes no banco?",
            "mcp:sqlite",
        ),
        (
            "Resolva passo a passo: quantas linhas da tabela vendas no banco passam de 100 e de \
             200?",
            "mcp:sqlite",
        ),
        // "a que horas" with a place or a zone is a time-zone question.
        ("Se aqui são 15h, a que horas é em Tóquio?", "mcp:time"),
        ("a que horas é em Tóquio quando aqui são 15h?", "mcp:time"),
        ("A que horas são agora em Nova York?", "mcp:time"),
        ("A que horas é o jogo em Lisboa?", "mcp:time"),
        // "prove" is not in "provedores"; a named table keeps SQLite.
        (
            "Quantos registros da tabela provedores têm mais de 100 e menos de 200?",
            "mcp:sqlite",
        ),
        (
            "Resolva passo a passo: quantas linhas da tabela vendas passam de 100 e de 200?",
            "mcp:sqlite",
        ),
        (
            "Quantas issues abertas têm mais de 3 comentários e 2 labels? Mostre o raciocínio.",
            "mcp:github",
        ),
        // A follow-up about the previous answer that asks for live data.
        (
            "Explique a resposta anterior sobre o fuso de Tóquio e diga que horas são lá agora",
            "mcp:time",
        ),
        (
            "Verifique na sua resposta anterior se a tabela clientes tem 3 registros duplicados",
            "mcp:sqlite",
        ),
    ] {
        let to = servers_for(m, &catalog);
        assert!(to.iter().any(|s| s == server), "{m:?}: got {to:?}");
    }
}

#[test]
fn short_stories_are_not_sent_to_the_arbiter() {
    use buro_capability_router::needs_arbitration;
    for m in [
        "Ana pinta a casa de manhã e Bruno sai às 9h. Quem termina primeiro?",
        "A loja abre às 9h e a padaria abre às 7h. Qual abre antes?",
        "Bruno pinta 2 quadros por dia. Quantos ele pinta numa semana?",
    ] {
        assert_eq!(classify_scored(m, NONE).intent, Conversation, "{m:?}");
        assert!(!needs_arbitration(m, NONE), "{m:?}");
    }
    // The same verbs said to the assistant still ask the model.
    for m in [
        "pinta um gato laranja pra mim",
        "você pinta 3 gatos pra mim?",
        "abre o arquivo do relatório 2024?",
        // After the assistant's name, an interjection or "e", an informal
        // imperative is still a request.
        "Buro, abre o Spotify e toca 2 músicas?",
        "Ei, abre o jogo 2 pra mim?",
        "Ana, abre o jogo 2 pra mim?",
        "Abre o Excel e roda a macro 3?",
        "Você pinta 3 gatos pra mim?",
    ] {
        assert!(needs_arbitration(m, NONE), "{m:?}");
    }
}

#[test]
fn agent_requests_with_reasoning_words_keep_their_route() {
    let catalog = catalog_servers();
    // Computer tasks that also ask for steps or carry numbers.
    for m in [
        "liste os arquivos da pasta Downloads passo a passo, de 2 em 2",
        "rode o comando ipconfig no terminal e explique passo a passo as 3 primeiras linhas",
    ] {
        assert_eq!(classify_scored(m, NONE).intent, ComputerTask, "{m:?}");
    }
    // Server requests with story-like numbers and reasoning words.
    for (m, server) in [
        (
            "Mostre o raciocínio: quantos commits do repo têm mais de 3 arquivos e 2 autores?",
            "mcp:github",
        ),
        (
            "Passo a passo: quantos arquivos de 2 MB e 3 MB há na pasta Documentos?",
            "mcp:filesystem",
        ),
        (
            "Quantas linhas tem a tabela clientes com mais de 3 e 4 pedidos?",
            "mcp:sqlite",
        ),
    ] {
        let to = servers_for(m, &catalog);
        assert!(to.iter().any(|s| s == server), "{m:?}: got {to:?}");
    }
}

#[test]
fn checking_the_previous_answer_stays_in_the_chat() {
    let catalog = catalog_servers();
    let m = "Agora (você é outro modelo, continuando a mesma conversa): confira a tabela de \
             orçamento da resposta anterior, refaça as somas e diga se o total fecha em \
             R$ 3.000. Se não fechar, corrija.";
    assert_eq!(classify_scored(m, NONE).intent, Reasoning);
    assert!(servers_for(m, &catalog).is_empty(), "{m:?}");
}
