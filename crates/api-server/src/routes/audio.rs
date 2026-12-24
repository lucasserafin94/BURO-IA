//! OpenAI's audio routes over BURO's own voice engines: a recording to text
//! (`/v1/audio/transcriptions`) and text to a voice (`/v1/audio/speech`).
//! What BURO cannot do is refused with the reason, never ignored.

use crate::error::{parse, ApiError, Style};
use crate::guard::check;
use crate::{AudioKind, Ctx, Shared, SpeechFormat, SpeechRequest, TranscribeRequest};
use axum::body::Bytes;
use axum::extract::multipart::{MultipartError, MultipartRejection};
use axum::extract::{Multipart, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

const TRANSCRIPTIONS: &str = "/v1/audio/transcriptions";
const SPEECH: &str = "/v1/audio/speech";
/// OpenAI's own limit for `input`.
const MAX_INPUT_CHARS: usize = 4096;
/// The engine reads only the end of a long prompt.
const MAX_PROMPT_CHARS: usize = 1000;

/// Names clients made for OpenAI send: the person's own choice in BURO.
const OPENAI_TRANSCRIBERS: [&str; 4] = [
    "whisper-1",
    "gpt-4o-transcribe",
    "gpt-4o-mini-transcribe",
    "whisper",
];
const OPENAI_SPEAKERS: [&str; 4] = ["tts-1", "tts-1-hd", "gpt-4o-mini-tts", "tts"];
const OPENAI_VOICES: [&str; 13] = [
    "alloy", "ash", "ballad", "cedar", "coral", "echo", "fable", "marin", "nova", "onyx", "sage",
    "shimmer", "verse",
];

impl AudioKind {
    /// The format, from the first bytes: file names and types are often
    /// wrong.
    pub fn of(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
            return Some(Self::Wav);
        }
        if bytes.starts_with(b"fLaC") {
            return Some(Self::Flac);
        }
        if bytes.starts_with(b"OggS") {
            let head = &bytes[..bytes.len().min(256)];
            let opus = head.windows(8).any(|w| w == b"OpusHead");
            return Some(if opus { Self::OggOpus } else { Self::Ogg });
        }
        // A tag, or a frame header whose layer is not the 0 of AAC.
        let frame = matches!(bytes, [0xFF, b, ..] if b & 0xE0 == 0xE0 && b & 0x06 != 0);
        (bytes.starts_with(b"ID3") || frame).then_some(Self::Mp3)
    }

    /// The file extension the engine expects.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
            Self::Ogg | Self::OggOpus => "ogg",
        }
    }
}

impl SpeechFormat {
    fn content_type(self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::Pcm => "audio/pcm",
            Self::Opus => "audio/ogg",
        }
    }
}

/// `name` among the installed ids: itself, its family, or the first one
/// (the person's choice) for no name or one of `aliases`.
fn pick(installed: &[String], name: &str, aliases: &[&str]) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || aliases.contains(&name) {
        return installed.first().cloned();
    }
    installed
        .iter()
        .find(|id| *id == name)
        .or_else(|| {
            installed
                .iter()
                .find(|id| id.split('/').next() == Some(name))
        })
        .cloned()
}

fn missing(what: &str) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("{what} não está instalado no BURO"),
    )
}

fn unreadable(e: &MultipartError) -> ApiError {
    ApiError::new(
        e.status(),
        format!("formulário inválido: {}", e.body_text()),
    )
}

/// The form of a transcription.
#[derive(Default)]
struct Form {
    audio: Option<Bytes>,
    model: String,
    language: Option<String>,
    prompt: Option<String>,
    plain: bool,
}

async fn read_form(mut parts: Multipart) -> Result<Form, ApiError> {
    let mut form = Form::default();
    while let Some(part) = parts.next_field().await.map_err(|e| unreadable(&e))? {
        let name = part.name().unwrap_or_default().to_string();
        if name == "file" {
            form.audio = Some(part.bytes().await.map_err(|e| unreadable(&e))?);
            continue;
        }
        let value = part.text().await.map_err(|e| unreadable(&e))?;
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match name.as_str() {
            "model" => form.model = value.to_string(),
            "language" => form.language = Some(language(value)?),
            "prompt" => {
                let clean: Vec<char> = value.chars().filter(|c| !c.is_control()).collect();
                let from = clean.len().saturating_sub(MAX_PROMPT_CHARS);
                form.prompt = Some(clean[from..].iter().collect());
            }
            "response_format" => {
                form.plain = match value {
                    "json" => false,
                    "text" => true,
                    other => {
                        return Err(ApiError::unsupported(
                            "response_format",
                            format!(
                            "response_format {other:?} não é suportado: use \"json\" ou \"text\""
                        ),
                        ))
                    }
                }
            }
            "temperature" if value.parse::<f32>() != Ok(0.0) => {
                return Err(ApiError::unsupported(
                    "temperature",
                    "temperature não é suportada na transcrição: use 0 ou não envie",
                ))
            }
            "stream" if !value.eq_ignore_ascii_case("false") => {
                return Err(ApiError::unsupported(
                    "stream",
                    "a transcrição não é enviada aos poucos: não envie stream",
                ))
            }
            _ => {}
        }
    }
    Ok(form)
}

/// `pt`, or the `pt` of `pt-BR`.
fn language(value: &str) -> Result<String, ApiError> {
    let code = value
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if (2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_lowercase()) {
        return Ok(code);
    }
    Err(ApiError {
        param: Some("language"),
        ..ApiError::bad_request("language precisa ser um código como \"pt\" ou \"en\"")
    })
}

async fn transcribe(ctx: &Ctx, form: Form) -> Result<String, ApiError> {
    let audio = form.audio.filter(|a| !a.is_empty()).ok_or(ApiError {
        param: Some("file"),
        ..ApiError::bad_request("falta o áudio no campo file")
    })?;
    let kind = AudioKind::of(&audio).ok_or(ApiError {
        param: Some("file"),
        ..ApiError::bad_request(
            "formato de áudio não suportado: envie WAV, MP3, FLAC ou OGG (M4A, MP4 e WebM não funcionam)",
        )
    })?;
    let installed = ctx.backend.transcribers().await;
    if installed.is_empty() {
        return Err(missing("o reconhecimento de voz"));
    }
    let model = pick(&installed, &form.model, &OPENAI_TRANSCRIBERS).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            format!(
                "o modelo de voz {:?} não está instalado (instalados: {})",
                form.model,
                installed.join(", ")
            ),
        )
    })?;
    let done = ctx
        .backend
        .transcribe(TranscribeRequest {
            model: model.clone(),
            audio,
            kind,
            language: form.language,
            prompt: form.prompt,
        })
        .await;
    ctx.backend.record(TRANSCRIPTIONS, &model, done.is_ok());
    Ok(done?)
}

pub(crate) async fn openai_transcriptions(
    State(ctx): Shared,
    headers: HeaderMap,
    parts: Result<Multipart, MultipartRejection>,
) -> Response {
    // Before the recording is read.
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::OpenAi);
    }
    let form = match parts {
        Ok(parts) => read_form(parts).await,
        Err(e) => Err(ApiError::bad_request(format!(
            "envie o áudio como formulário (multipart/form-data): {}",
            e.body_text()
        ))),
    };
    let form = match form {
        Ok(form) => form,
        Err(e) => return e.response(Style::OpenAi),
    };
    let plain = form.plain;
    match transcribe(&ctx, form).await {
        Ok(text) if plain => format!("{text}\n").into_response(),
        Ok(text) => axum::Json(json!({ "text": text })).into_response(),
        Err(e) => e.response(Style::OpenAi),
    }
}

fn speech_request(req: &Value, installed: &[String]) -> Result<SpeechRequest, ApiError> {
    let text = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("").trim();
    let refused = |param: &'static str, message: String| ApiError {
        param: Some(param),
        ..ApiError::bad_request(message)
    };
    let input = text("input");
    if input.is_empty() {
        return Err(refused("input", "falta o texto em input".into()));
    }
    if input.chars().count() > MAX_INPUT_CHARS {
        return Err(refused(
            "input",
            format!("input passa de {MAX_INPUT_CHARS} caracteres: envie em partes"),
        ));
    }
    let format = match text("response_format") {
        // OpenAI's default is MP3, which BURO does not make: the answer's
        // Content-Type says it is a WAV.
        "" | "wav" => SpeechFormat::Wav,
        "pcm" => SpeechFormat::Pcm,
        "opus" => SpeechFormat::Opus,
        other => {
            return Err(ApiError::unsupported(
                "response_format",
                format!(
                    "response_format {other:?} não é suportado: use \"wav\", \"opus\" ou \"pcm\""
                ),
            ))
        }
    };
    if !matches!(text("stream_format"), "" | "audio") {
        return Err(ApiError::unsupported(
            "stream_format",
            "stream_format não é suportado: a voz é enviada inteira",
        ));
    }
    if !text("instructions").is_empty() {
        return Err(ApiError::unsupported(
            "instructions",
            "instructions não é suportado pelas vozes locais",
        ));
    }
    let speed = match req.get("speed").filter(|s| !s.is_null()) {
        None => 1.0,
        Some(s) => s
            .as_f64()
            .filter(|s| (0.25..=4.0).contains(s))
            .ok_or_else(|| refused("speed", "speed precisa estar entre 0.25 e 4".into()))?,
    };
    // A voice of BURO may come as the voice or as the model.
    let (voice, model) = (text("voice"), text("model"));
    let unknown = |param: &'static str, name: &str| {
        refused(
            param,
            format!(
                "a voz {name:?} não está instalada (instaladas: {})",
                installed.join(", ")
            ),
        )
    };
    let by_model =
        pick(installed, model, &OPENAI_SPEAKERS).ok_or_else(|| unknown("model", model))?;
    let voice = if voice.is_empty() || OPENAI_VOICES.contains(&voice) {
        by_model
    } else {
        pick(installed, voice, &[]).ok_or_else(|| unknown("voice", voice))?
    };
    Ok(SpeechRequest {
        voice,
        input: input.to_string(),
        speed,
        format,
    })
}

async fn speak(ctx: &Ctx, body: &Bytes) -> Result<(Vec<u8>, SpeechFormat), ApiError> {
    let req = parse(body)?;
    let installed = ctx.backend.voices().await;
    if installed.is_empty() {
        return Err(missing("a voz natural"));
    }
    let req = speech_request(&req, &installed)?;
    let (voice, format) = (req.voice.clone(), req.format);
    let done = ctx.backend.speak(req).await;
    ctx.backend.record(SPEECH, &voice, done.is_ok());
    Ok((done?, format))
}

pub(crate) async fn openai_speech(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::OpenAi);
    }
    match speak(&ctx, &body).await {
        Ok((audio, format)) => {
            ([(header::CONTENT_TYPE, format.content_type())], audio).into_response()
        }
        Err(e) => e.response(Style::OpenAi),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_come_from_the_bytes() {
        let wav = [b"RIFF\0\0\0\0WAVE".as_slice(), b"fmt "].concat();
        assert_eq!(AudioKind::of(&wav), Some(AudioKind::Wav));
        assert_eq!(AudioKind::of(b"ID3\x04"), Some(AudioKind::Mp3));
        assert_eq!(AudioKind::of(&[0xFF, 0xFB, 0x90]), Some(AudioKind::Mp3));
        assert_eq!(AudioKind::of(b"fLaC\0"), Some(AudioKind::Flac));
        assert_eq!(AudioKind::of(b"OggS\0\0\x01vorbis"), Some(AudioKind::Ogg));
        assert_eq!(
            AudioKind::of(b"OggS\0\0OpusHead\x01"),
            Some(AudioKind::OggOpus)
        );
        // AAC, M4A, WebM, text, nothing.
        for other in [
            [0xFF, 0xF1, 0x50].as_slice(),
            b"\0\0\0\x20ftypM4A ",
            &[0x1A, 0x45, 0xDF, 0xA3],
            b"RIFF",
            b"",
        ] {
            assert_eq!(AudioKind::of(other), None, "{other:?}");
        }
    }

    #[test]
    fn names_find_the_installed_one() {
        let installed = ["small/q5".to_string(), "large/q5".to_string()];
        let found = |n: &str| pick(&installed, n, &["whisper-1"]);
        assert_eq!(found("").as_deref(), Some("small/q5"));
        assert_eq!(found("whisper-1").as_deref(), Some("small/q5"));
        assert_eq!(found("large").as_deref(), Some("large/q5"));
        assert_eq!(found("large/q5").as_deref(), Some("large/q5"));
        assert_eq!(found("medium"), None);
    }

    #[test]
    fn languages_are_codes() {
        assert_eq!(language("pt-BR").as_deref(), Ok("pt"));
        assert_eq!(language("EN").as_deref(), Ok("en"));
        assert!(language("portuguese").is_err());
        assert!(language("--help").is_err());
    }
}
