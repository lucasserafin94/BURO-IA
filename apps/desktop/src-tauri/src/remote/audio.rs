//! Voice messages from phones. Android records AAC in an MP4 container
//! (`.m4a`) and the speech engine reads WAV, so the file is decoded here
//! (pure Rust, no external program) into 16 kHz mono WAV.

use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Speech models work at 16 kHz.
const RATE: u32 = 16_000;
/// Longest voice message accepted (10 minutes).
const MAX_SECONDS: usize = 600;

/// Extensions decoded to WAV before attaching.
pub fn needs_conversion(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".m4a", ".aac", ".mp4", ".3gp", ".caf"]
        .iter()
        .any(|e| n.ends_with(e))
}

pub fn to_wav(src: &Path, dst: &Path) -> Result<(), String> {
    let file = std::fs::File::open(src).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = src.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| "Formato de áudio não reconhecido.".to_string())?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "O arquivo não tem áudio.".to_string())?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| "Codec de áudio não suportado.".to_string())?;
    let mut mono: Vec<f32> = Vec::new();
    let mut in_rate = 0u32;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *decoded.spec();
        in_rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        for frame in buf.samples().chunks(channels) {
            mono.push(frame.iter().sum::<f32>() / channels as f32);
        }
        if in_rate > 0 && mono.len() > MAX_SECONDS * in_rate as usize {
            return Err("Áudio longo demais (máximo 10 minutos).".into());
        }
    }
    if mono.is_empty() || in_rate == 0 {
        return Err("Não foi possível ler o áudio.".into());
    }
    write_wav(dst, &resample(&mono, in_rate, RATE)).map_err(|e| e.to_string())
}

/// Linear resampling; enough for speech recognition.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let n = (input.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * ratio;
            let j = pos as usize;
            let frac = (pos - j as f64) as f32;
            let a = input.get(j).copied().unwrap_or(0.0);
            let b = input.get(j + 1).copied().unwrap_or(a);
            a + (b - a) * frac
        })
        .collect()
}

fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_wav_and_resamples_to_16k_mono() {
        let dir = tempfile::tempdir().unwrap();
        // 0.5 s stereo 44.1 kHz sine as input.
        let src = dir.path().join("in.wav");
        let rate = 44_100u32;
        let n = rate as usize / 2;
        let mut pcm = Vec::new();
        for i in 0..n {
            let v =
                ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 8000.0) as i16;
            pcm.extend_from_slice(&v.to_le_bytes());
            pcm.extend_from_slice(&v.to_le_bytes());
        }
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(&pcm);
        std::fs::write(&src, wav).unwrap();
        let dst = dir.path().join("out.wav");
        to_wav(&src, &dst).unwrap();
        let out = std::fs::read(&dst).unwrap();
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes([out[24], out[25], out[26], out[27]]),
            16_000
        );
        let samples = (out.len() - 44) / 2;
        assert!((7900..=8100).contains(&samples), "{samples}");
        assert!(needs_conversion("gravacao.M4A"));
        assert!(!needs_conversion("nota.wav"));
        assert!(to_wav(&dst.with_extension("nada"), &dst).is_err());
    }
}
