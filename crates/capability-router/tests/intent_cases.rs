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
