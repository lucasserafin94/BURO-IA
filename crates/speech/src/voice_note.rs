//! Voice notes from chat apps. WhatsApp and Telegram record voice notes as
//! Opus in an Ogg container; whisper reads 16 kHz mono WAV and Piper writes
//! WAV. Both directions run here in pure Rust (`opus-pure`: no C library,
//! no FFI, no build script), so nothing extra is installed on the computer.

use opus_pure::{
    Application, OggOpusReader, OggOpusWriter, OpusEncoder, OpusHead, Trim, MAX_PACKET_BYTES,
    MAX_PACKET_SAMPLES,
};

/// Speech models work at 16 kHz.
pub const WHISPER_RATE: u32 = 16_000;
/// Voice notes BURO sends are coded at 24 kHz (wideband speech).
pub const VOICE_NOTE_RATE: u32 = 24_000;
/// Bitrate of the voice notes BURO sends (WhatsApp records at about this).
const VOICE_NOTE_BITRATE: i32 = 32_000;
/// Bars in WhatsApp's voice-note waveform preview.
const WAVEFORM_BARS: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum VoiceNoteError {
    #[error("O áudio passa de {0} minutos.")]
    TooLong(u32),
    #[error("Áudio vazio.")]
    Empty,
    #[error("Não consegui ler este áudio ({0}).")]
    Decode(String),
    #[error("Não consegui gerar o áudio ({0}).")]
    Encode(String),
    #[error("O áudio precisa estar em WAV PCM de 16 bits.")]
    NotPcmWav,
}

/// Is this an Ogg stream (the first page's capture pattern)?
pub fn is_ogg(bytes: &[u8]) -> bool {
    bytes.starts_with(b"OggS")
}

/// Decodes an Ogg/Opus voice note into 16 kHz mono WAV bytes (PCM16).
/// Stops with [`VoiceNoteError::TooLong`] past `max_seconds`.
pub fn ogg_opus_to_wav16k(bytes: &[u8], max_seconds: u32) -> Result<Vec<u8>, VoiceNoteError> {
    let err = |e: opus_pure::Error| VoiceNoteError::Decode(e.to_string());
    let mut reader = OggOpusReader::new(std::io::Cursor::new(bytes)).map_err(err)?;
    let channels = usize::from(reader.head().channel_count.max(1));
    // Opus decodes straight to the rate asked for: no resampling needed.
    let rate = WHISPER_RATE as i32;
    let mut decoder = reader.head().decoder(rate).map_err(err)?;
    let mut trim = Trim::new(reader.head(), rate, channels).map_err(err)?;
    let limit = max_seconds as usize * WHISPER_RATE as usize;
    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut mono: Vec<f32> = Vec::new();
    for packet in reader.packets() {
        let packet = packet.map_err(err)?;
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(err)?;
        let kept = trim.keep(&packet, &block[..n * channels]);
        mono.extend(
            kept.chunks(channels)
                .map(|f| f.iter().sum::<f32>() / channels as f32),
        );
        if mono.len() > limit {
            return Err(VoiceNoteError::TooLong(max_seconds / 60));
        }
    }
    if mono.is_empty() {
        return Err(VoiceNoteError::Empty);
    }
    Ok(wav_bytes(&mono, WHISPER_RATE))
}

/// PCM16 mono WAV bytes.
pub fn wav_bytes(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Reads a PCM16 WAV (what Piper writes) as mono samples and its rate.
pub fn read_pcm16_wav(bytes: &[u8]) -> Result<(Vec<f32>, u32), VoiceNoteError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(VoiceNoteError::NotPcmWav);
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at =
        |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let mut pos = 12;
    let mut format: Option<(u16, u32, u16)> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32_at(pos + 4) as usize;
        let body = pos + 8;
        let end = body.saturating_add(len).min(bytes.len());
        if id == b"fmt " && len >= 16 && body + 16 <= bytes.len() {
            let kind = u16_at(body);
            let channels = u16_at(body + 2);
            let rate = u32_at(body + 4);
            let bits = u16_at(body + 14);
            if kind != 1 || bits != 16 || channels == 0 || rate == 0 {
                return Err(VoiceNoteError::NotPcmWav);
            }
            format = Some((channels, rate, bits));
        } else if id == b"data" {
            let (channels, rate, _) = format.ok_or(VoiceNoteError::NotPcmWav)?;
            let channels = usize::from(channels);
            let mono = bytes[body..end]
                .chunks_exact(2 * channels)
                .map(|frame| {
                    frame
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            return Ok((mono, rate));
        }
        // Chunks are padded to an even length.
        pos = body.saturating_add(len + (len & 1));
    }
    Err(VoiceNoteError::NotPcmWav)
}

/// Linear resampling; enough for speech.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let len = (input.len() as f64 / ratio).floor() as usize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;
            let a = input[idx.min(input.len() - 1)];
            let b = input[(idx + 1).min(input.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

/// A voice note ready to send.
#[derive(Debug, Clone)]
pub struct VoiceNote {
    /// Ogg/Opus bytes (`audio/ogg; codecs=opus`).
    pub ogg: Vec<u8>,
    pub seconds: u32,
    /// WhatsApp's preview bars (0–100).
    pub waveform: Vec<u8>,
}

/// Encodes a PCM16 WAV (Piper's output) as an Ogg/Opus voice note.
pub fn wav_to_voice_note(wav: &[u8]) -> Result<VoiceNote, VoiceNoteError> {
    let (samples, rate) = read_pcm16_wav(wav)?;
    if samples.is_empty() {
        return Err(VoiceNoteError::Empty);
    }
    let pcm = resample(&samples, rate, VOICE_NOTE_RATE);
    let ogg = encode_ogg_opus(&pcm, VOICE_NOTE_RATE)?;
    Ok(VoiceNote {
        ogg,
        seconds: (pcm.len() as u32).div_ceil(VOICE_NOTE_RATE).max(1),
        waveform: waveform(&pcm),
    })
}

/// Mono samples at `rate` (8/12/16/24/48 kHz) → Ogg/Opus, ending exactly
/// where the audio ends (RFC 7845 end trim).
pub fn encode_ogg_opus(pcm: &[f32], rate: u32) -> Result<Vec<u8>, VoiceNoteError> {
    let err = |e: opus_pure::Error| VoiceNoteError::Encode(e.to_string());
    let frame = (rate / 50) as usize; // 20 ms
    let mut encoder = OpusEncoder::new(rate as i32, 1, Application::Voip).map_err(err)?;
    encoder.bitrate_bps = VOICE_NOTE_BITRATE;
    let head = OpusHead::for_encoder(&encoder, rate);
    let ticks = (48_000 / rate) as usize;
    let total = pcm.len();
    let frames = (total + usize::from(head.pre_skip).div_ceil(ticks)).div_ceil(frame);
    let final_granule = u64::from(head.pre_skip) + (total * ticks) as u64;
    let mut writer = OggOpusWriter::new(Vec::new(), head).map_err(err)?;
    let mut packet = vec![0u8; MAX_PACKET_BYTES];
    let mut block = vec![0.0f32; frame];
    for i in 0..frames {
        let start = (i * frame).min(total);
        let end = (start + frame).min(total);
        block[..end - start].copy_from_slice(&pcm[start..end]);
        block[end - start..].fill(0.0);
        let n = encoder.encode(&block, frame, &mut packet).map_err(err)?;
        if i + 1 == frames {
            let done = u64::try_from(writer.granule()).unwrap_or(0);
            let duration = u32::try_from(final_granule.saturating_sub(done)).unwrap_or(0);
            writer
                .write_packet_with_duration(&packet[..n], duration)
                .map_err(err)?;
        } else {
            writer.write_packet(&packet[..n]).map_err(err)?;
        }
    }
    writer.finish().map_err(err)
}

/// Peak level per bar, 0–100.
fn waveform(pcm: &[f32]) -> Vec<u8> {
    let per = pcm.len().div_ceil(WAVEFORM_BARS).max(1);
    let peaks: Vec<f32> = pcm
        .chunks(per)
        .map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs())))
        .collect();
    let top = peaks.iter().fold(0.0f32, |m, p| m.max(*p)).max(1e-6);
    peaks
        .iter()
        .map(|p| ((p / top) * 100.0).round().clamp(0.0, 100.0) as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, seconds: f32) -> Vec<f32> {
        let n = (rate as f32 * seconds) as usize;
        (0..n)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5)
            .collect()
    }

    #[test]
    fn wav_round_trips() {
        let wav = wav_bytes(&[0.0, 0.5, -0.5], 22_050);
        let (s, rate) = read_pcm16_wav(&wav).unwrap();
        assert_eq!(rate, 22_050);
        assert_eq!(s.len(), 3);
        assert!((s[1] - 0.5).abs() < 0.001);
        assert!(read_pcm16_wav(b"not a wav").is_err());
    }

    #[test]
    fn a_voice_note_decodes_to_16k_mono_wav() {
        // A tiny generated fixture: 1 s of tone, coded like a voice note.
        let pcm = tone(VOICE_NOTE_RATE, 1.0);
        let ogg = encode_ogg_opus(&pcm, VOICE_NOTE_RATE).unwrap();
        assert!(is_ogg(&ogg));
        let wav = ogg_opus_to_wav16k(&ogg, 300).unwrap();
        let (s, rate) = read_pcm16_wav(&wav).unwrap();
        assert_eq!(rate, WHISPER_RATE);
        // Exactly the audio's length (pre-skip and end trim applied).
        assert_eq!(s.len(), WHISPER_RATE as usize);
        let energy = s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32;
        assert!(energy > 0.01, "the tone survived: {energy}");
    }

    #[test]
    fn long_voice_notes_are_refused() {
        let ogg = encode_ogg_opus(&tone(VOICE_NOTE_RATE, 2.5), VOICE_NOTE_RATE).unwrap();
        assert!(matches!(
            ogg_opus_to_wav16k(&ogg, 1),
            Err(VoiceNoteError::TooLong(_))
        ));
        assert!(ogg_opus_to_wav16k(b"OggS garbage", 300).is_err());
    }

    #[test]
    fn piper_wav_becomes_a_voice_note() {
        let wav = wav_bytes(&tone(22_050, 1.5), 22_050);
        let note = wav_to_voice_note(&wav).unwrap();
        assert!(is_ogg(&note.ogg));
        assert_eq!(note.seconds, 2);
        assert_eq!(note.waveform.len(), WAVEFORM_BARS);
        assert!(note.waveform.iter().all(|b| *b <= 100));
        // It plays back as speech-length audio.
        let back = ogg_opus_to_wav16k(&note.ogg, 300).unwrap();
        let (s, _) = read_pcm16_wav(&back).unwrap();
        assert!((s.len() as i64 - 24_000).abs() < 400, "{}", s.len());
        assert!(matches!(
            wav_to_voice_note(&wav_bytes(&[], 22_050)),
            Err(VoiceNoteError::Empty)
        ));
    }

    #[test]
    fn resampling_keeps_duration() {
        assert_eq!(resample(&vec![0.0; 22_050], 22_050, 24_000).len(), 24_000);
        assert_eq!(resample(&[1.0, 2.0], 16_000, 16_000), vec![1.0, 2.0]);
    }
}
