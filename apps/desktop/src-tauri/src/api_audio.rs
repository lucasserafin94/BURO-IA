//! The voice routes of the "Servidor local": recordings to text (Whisper)
//! and text to a voice (Piper), with what is installed in BURO. Nothing is
//! kept: the files are deleted when the answer is ready.

use crate::error::CommandError;
use crate::state::AppState;
use buro_api_server::{AudioKind, BackendError, SpeechFormat, SpeechRequest, TranscribeRequest};
use buro_model_registry::{PIPER_REF_PREFIX, WHISPER_REF_PREFIX};
use buro_speech::voice_note::{
    ogg_opus_to_wav16k, read_pcm16_wav, resample, wav_bytes, wav_to_voice_note, VoiceNoteError,
};
use tokio::sync::{Semaphore, SemaphorePermit};

/// Longest voice message decoded.
const MAX_SECONDS: u32 = 2 * 60 * 60;
/// OpenAI's `pcm`.
const PCM_RATE: u32 = 24_000;
/// The header [`wav_bytes`] writes.
const WAV_HEADER: usize = 44;

/// Each engine uses every core: requests of other programs take turns.
static TURN: Semaphore = Semaphore::const_new(1);

async fn turn() -> Result<SemaphorePermit<'static>, BackendError> {
    TURN.acquire()
        .await
        .map_err(|e| BackendError::Unavailable(e.to_string()))
}

fn failed(e: CommandError) -> BackendError {
    if e.code == "invalid" {
        BackendError::Invalid(e.message)
    } else {
        BackendError::Unavailable(e.message)
    }
}

fn unreadable(e: VoiceNoteError) -> BackendError {
    BackendError::Invalid(e.to_string())
}

fn without(prefix: &str, refs: Vec<String>) -> Vec<String> {
    refs.iter()
        .filter_map(|r| r.strip_prefix(prefix).map(str::to_string))
        .collect()
}

pub(crate) fn transcribers(state: &AppState) -> Vec<String> {
    without(WHISPER_REF_PREFIX, crate::speech::model_refs(state))
}

pub(crate) fn voices(state: &AppState) -> Vec<String> {
    without(PIPER_REF_PREFIX, crate::tts::voice_refs(state))
}

pub(crate) async fn transcribe(
    state: &AppState,
    req: TranscribeRequest,
) -> Result<String, BackendError> {
    let _turn = turn().await?;
    let (bytes, extension) = match req.kind {
        // The engine reads Ogg only with Vorbis.
        AudioKind::OggOpus => {
            let wav = tokio::task::block_in_place(|| ogg_opus_to_wav16k(&req.audio, MAX_SECONDS))
                .map_err(unreadable)?;
            (wav.into(), "wav")
        }
        kind => (req.audio, kind.extension()),
    };
    crate::speech::transcribe_bytes(
        state,
        &format!("{WHISPER_REF_PREFIX}{}", req.model),
        (&bytes, extension),
        req.language.as_deref(),
        req.prompt.as_deref(),
    )
    .await
    .map_err(failed)
}

pub(crate) async fn speak(state: &AppState, req: SpeechRequest) -> Result<Vec<u8>, BackendError> {
    let _turn = turn().await?;
    let wav = crate::tts::synthesize_bytes(
        state,
        &format!("{PIPER_REF_PREFIX}{}", req.voice),
        &req.input,
        req.speed,
    )
    .await
    .map_err(failed)?;
    tokio::task::block_in_place(|| encode(wav, req.format))
        .map_err(|e| BackendError::Unavailable(e.to_string()))
}

fn encode(wav: Vec<u8>, format: SpeechFormat) -> Result<Vec<u8>, VoiceNoteError> {
    match format {
        SpeechFormat::Wav => Ok(wav),
        SpeechFormat::Opus => Ok(wav_to_voice_note(&wav)?.ogg),
        SpeechFormat::Pcm => {
            let (samples, rate) = read_pcm16_wav(&wav)?;
            let mut out = wav_bytes(&resample(&samples, rate, PCM_RATE), PCM_RATE);
            Ok(out.split_off(WAV_HEADER))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_comes_in_each_format() {
        // Half a second at Piper's rate.
        let wav = wav_bytes(&vec![0.25; 11_025], 22_050);
        assert_eq!(encode(wav.clone(), SpeechFormat::Wav).unwrap(), wav);
        let pcm = encode(wav.clone(), SpeechFormat::Pcm).unwrap();
        assert_eq!(pcm.len(), 12_000 * 2);
        // A quarter of the full scale, rounded on the way in and out.
        let first = i16::from_le_bytes([pcm[0], pcm[1]]);
        assert!((8189..=8192).contains(&first), "{first}");
        let opus = encode(wav, SpeechFormat::Opus).unwrap();
        assert_eq!(AudioKind::of(&opus), Some(AudioKind::OggOpus));
        assert!(encode(b"nada".to_vec(), SpeechFormat::Pcm).is_err());
    }

    #[test]
    fn a_temporary_file_never_stays() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::agent::tests::state(dir.path());
        let file = crate::speech::TempAudio::new(&state, "wav").unwrap();
        let path = file.path().to_path_buf();
        std::fs::write(&path, b"x").unwrap();
        drop(file);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn without_voices_nothing_is_offered() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::agent::tests::state(dir.path());
        assert!(transcribers(&state).is_empty());
        assert!(voices(&state).is_empty());
    }
}
