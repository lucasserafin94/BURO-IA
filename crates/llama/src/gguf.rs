//! Minimal GGUF metadata reader: the scalar key/values of the header,
//! enough to know the layer count and the KV-cache cost of a model before
//! loading it. Tensor data is never read; large arrays (the tokenizer
//! vocabulary) are skipped.

use crate::release::Flavor;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;

const MAGIC: &[u8; 4] = b"GGUF";
/// Longest string kept (chat templates are a few KB).
const MAX_STRING: u64 = 1 << 20;
/// Arrays up to this length are kept (per-layer values); longer ones skipped.
const MAX_KEPT_ARRAY: u64 = 4096;
const MAX_KEYS: u64 = 1 << 16;
const MAX_TENSORS: u64 = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum GgufError {
    #[error("erro ao ler o GGUF: {0}")]
    Io(#[from] std::io::Error),
    #[error("arquivo GGUF inválido: {0}")]
    Invalid(String),
}

/// Highest ggml tensor type id upstream llama.cpp defines (MXFP4 is 39, a
/// few more may follow). Forks with their own quantizations use far higher
/// ids (seen: 143 in a "Ternary Bonsai" PTQ1_0 file), which llama.cpp
/// refuses with "model loading error".
pub const MAX_GGML_TYPE: u32 = 63;

/// Tensor types only PrismML's fork loads (PQ2_0, PTQ1_0).
const PRISM_TENSOR_TYPES: &[u32] = &[142, 143];
/// Their `general.file_type` ids (`llama_ftype`: PQ2_0, its legacy id, PTQ1_0).
const PRISM_FILE_TYPES: &[u64] = &[141, 142, 143];

/// The llama.cpp build that loads tensors of these unknown types (`None`:
/// no build BURO knows).
pub fn flavor_for_tensor_types(unknown: &[u32]) -> Option<Flavor> {
    if unknown.is_empty() {
        Some(Flavor::Official)
    } else if unknown.iter().all(|t| PRISM_TENSOR_TYPES.contains(t)) {
        Some(Flavor::Prism)
    } else {
        None
    }
}

/// The same from `general.file_type`, read before download (1024 = guessed).
pub fn flavor_for_file_type(meta: &serde_json::Map<String, serde_json::Value>) -> Option<Flavor> {
    match meta.get("general.file_type").and_then(|v| v.as_u64()) {
        Some(t) if PRISM_FILE_TYPES.contains(&t) => Some(Flavor::Prism),
        Some(t) if t > u64::from(MAX_GGML_TYPE) && t != 1024 => None,
        _ => Some(Flavor::Official),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GgufInfo {
    pub architecture: String,
    /// Transformer blocks (without the output layer).
    pub block_count: Option<u32>,
    pub context_length: Option<u32>,
    /// f16 KV cache per token of context.
    pub kv_bytes_per_token: Option<u64>,
    /// Multi-token-prediction layers (`nextn_predict_layers`): the model
    /// drafts its own next tokens (`--spec-type draft-mtp`).
    pub mtp_layers: u32,
    /// Bytes of Mixture-of-Experts weights in each block, by block index;
    /// empty for dense models. `--n-cpu-moe N` keeps the first N in RAM.
    pub expert_bytes: Vec<u64>,
    /// Tensor types (ggml ids) the pinned llama.cpp does not know: files
    /// from forks with their own quantizations, which it cannot load.
    pub unknown_tensor_types: Vec<u32>,
}

impl GgufInfo {
    /// Layers `-ngl` can offload: blocks plus the output layer.
    pub fn offloadable_layers(&self) -> Option<u32> {
        self.block_count.map(|b| b + 1)
    }

    pub fn is_moe(&self) -> bool {
        self.expert_bytes.iter().any(|b| *b > 0)
    }
}

/// Reads the metadata of a GGUF file into a JSON map.
pub fn read_metadata(path: &Path) -> Result<serde_json::Map<String, serde_json::Value>, GgufError> {
    let mut r = BufReader::new(std::fs::File::open(path)?);
    read_metadata_from(&mut r)
}

/// The three markers of "fill in the middle" (prefix, suffix, middle): the
/// metadata keys that name them, and the token texts llama.cpp looks for
/// when the keys are missing (`llama-vocab.cpp`).
const FIM: [(&[&str], &[&str]); 3] = [
    (
        &[
            "tokenizer.ggml.fim_pre_token_id",
            "tokenizer.ggml.prefix_token_id",
        ],
        &[
            "<|fim_prefix|>",
            "<fim-prefix>",
            "<fim_prefix>",
            "<｜fim▁begin｜>",
            "<PRE>",
            "▁<PRE>",
            "<|code_prefix|>",
            "<|prefix|>",
            "<|plamo:fim_prefix|>",
        ],
    ),
    (
        &[
            "tokenizer.ggml.fim_suf_token_id",
            "tokenizer.ggml.suffix_token_id",
        ],
        &[
            "<|fim_suffix|>",
            "<fim-suffix>",
            "<fim_suffix>",
            "<｜fim▁hole｜>",
            "<SUF>",
            "▁<SUF>",
            "<|code_suffix|>",
            "<|suffix|>",
            "<|plamo:fim_suffix|>",
        ],
    ),
    (
        &[
            "tokenizer.ggml.fim_mid_token_id",
            "tokenizer.ggml.middle_token_id",
        ],
        &[
            "<|fim_middle|>",
            "<fim-middle>",
            "<fim_middle>",
            "<｜fim▁end｜>",
            "<MID>",
            "▁<MID>",
            "<|code_middle|>",
            "<|middle|>",
            "<|plamo:fim_middle|>",
        ],
    ),
];

/// Whether llama-server can complete between a prefix and a suffix with
/// this model (`/infill`): it refuses models without the three markers.
pub fn supports_infill(path: &Path) -> Result<bool, GgufError> {
    let mut r = BufReader::new(std::fs::File::open(path)?);
    let keys = read_header(&mut r)?;
    let mut found = [false; 3];
    for _ in 0..keys {
        let key = read_string(&mut r)?;
        let ty = u32_le(&mut r)?;
        if key != "tokenizer.ggml.tokens" || ty != 9 {
            read_value(&mut r, ty)?;
            for (f, (names, _)) in found.iter_mut().zip(FIM) {
                *f |= names.contains(&key.as_str());
            }
            continue;
        }
        let elem = u32_le(&mut r)?;
        let n = u64_le(&mut r)?;
        if elem != 8 {
            return Err(GgufError::Invalid(format!("vocabulário do tipo {elem}")));
        }
        for _ in 0..n {
            let len = u64_le(&mut r)?;
            // The markers are short; most of the vocabulary is not read.
            if len > 32 {
                skip(&mut r, len)?;
                continue;
            }
            let mut token = [0u8; 32];
            let token = &mut token[..len as usize];
            r.read_exact(token)?;
            for (f, (_, texts)) in found.iter_mut().zip(FIM) {
                *f |= texts.iter().any(|t| t.as_bytes() == token);
            }
        }
    }
    Ok(found == [true; 3])
}

/// Metadata plus what the tensor table says (expert weights per layer).
pub fn read_info(path: &Path) -> Result<GgufInfo, GgufError> {
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut r = BufReader::new(file);
    let meta = read_metadata_from(&mut r)?;
    let mut info = info_from(&meta);
    let alignment = meta
        .get("general.alignment")
        .and_then(|v| v.as_u64())
        .filter(|a| *a > 0)
        .unwrap_or(32);
    let (tensors, unknown) = read_tensors(&mut r, alignment, len)?;
    info.expert_bytes = expert_bytes(&tensors);
    info.unknown_tensor_types = unknown;
    Ok(info)
}

pub fn info_from(meta: &serde_json::Map<String, serde_json::Value>) -> GgufInfo {
    let arch = meta
        .get("general.architecture")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let num = |k: &str| {
        meta.get(&format!("{arch}.{k}"))
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
    };
    GgufInfo {
        block_count: num("block_count"),
        context_length: num("context_length"),
        kv_bytes_per_token: buro_runtime::kv_bytes_from_info(meta),
        mtp_layers: num("nextn_predict_layers").unwrap_or(0),
        expert_bytes: Vec::new(),
        unknown_tensor_types: Vec::new(),
        architecture: arch,
    }
}

/// Tensor names with their byte sizes.
type Tensors = Vec<(String, u64)>;

/// Tensor names and byte sizes, from the tensor table that follows the
/// metadata (`r` positioned right after it). Sizes come from the offsets.
fn read_tensors<R: BufRead + Seek>(
    r: &mut R,
    alignment: u64,
    file_len: u64,
) -> Result<(Tensors, Vec<u32>), GgufError> {
    let table = r.stream_position()?;
    // The tensor count is in the header, after the magic and the version.
    r.seek(std::io::SeekFrom::Start(8))?;
    let count = u64_le(r)?;
    r.seek(std::io::SeekFrom::Start(table))?;
    if count > MAX_TENSORS {
        return Err(GgufError::Invalid(format!("{count} tensores")));
    }
    let mut tensors = Vec::with_capacity(count as usize);
    let mut unknown = Vec::new();
    for _ in 0..count {
        let name = read_string(r)?;
        let dims = u32_le(r)?;
        if dims > 8 {
            return Err(GgufError::Invalid(format!("tensor com {dims} dimensões")));
        }
        skip(r, u64::from(dims) * 8)?;
        let ty = u32_le(r)?;
        if ty > MAX_GGML_TYPE && !unknown.contains(&ty) {
            unknown.push(ty);
        }
        tensors.push((name, u64_le(r)?));
    }
    let data_start = r.stream_position()?.next_multiple_of(alignment);
    let data_len = file_len.saturating_sub(data_start);
    let mut ends: Vec<u64> = tensors.iter().map(|(_, o)| *o).collect();
    ends.sort_unstable();
    let sized = tensors
        .into_iter()
        .map(|(name, offset)| {
            let next = ends
                .get(ends.partition_point(|o| *o <= offset))
                .copied()
                .unwrap_or(data_len);
            (name, next.saturating_sub(offset))
        })
        .collect();
    Ok((sized, unknown))
}

/// Bytes of expert tensors (`blk.N.ffn_*_exps.*`) per block.
fn expert_bytes(tensors: &[(String, u64)]) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for (name, size) in tensors {
        let Some(rest) = name.strip_prefix("blk.") else {
            continue;
        };
        let Some((n, tensor)) = rest.split_once('.') else {
            continue;
        };
        let (Ok(n), true) = (n.parse::<usize>(), tensor.contains("_exps")) else {
            continue;
        };
        if n >= out.len() {
            out.resize(n + 1, 0);
        }
        out[n] += size;
    }
    out
}

/// Metadata from the first bytes of a GGUF (a ranged download of a remote
/// file): the keys read before the bytes ran out. The architecture and
/// sizes come first in every GGUF; the tokenizer, last, is cut.
pub fn metadata_from_prefix(
    bytes: &[u8],
) -> Result<serde_json::Map<String, serde_json::Value>, GgufError> {
    let mut r = std::io::Cursor::new(bytes);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(GgufError::Invalid("não é um arquivo GGUF".into()));
    }
    let _version = u32_le(&mut r)?;
    let _tensors = u64_le(&mut r)?;
    let keys = u64_le(&mut r)?.min(MAX_KEYS);
    let mut out = serde_json::Map::new();
    for _ in 0..keys {
        let entry = (|| -> Result<(String, Option<serde_json::Value>), GgufError> {
            let key = read_string(&mut r)?;
            let ty = u32_le(&mut r)?;
            Ok((key, read_value(&mut r, ty)?))
        })();
        match entry {
            Ok((key, Some(v))) => {
                out.insert(key, v);
            }
            Ok((_, None)) => {}
            Err(GgufError::Io(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        // A skipped array can seek past the end of the prefix.
        if r.position() > bytes.len() as u64 {
            break;
        }
    }
    if out.is_empty() {
        return Err(GgufError::Invalid("cabeçalho vazio".into()));
    }
    Ok(out)
}

/// Checks the header and returns how many metadata keys follow it.
fn read_header<R: Read>(r: &mut R) -> Result<u64, GgufError> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(GgufError::Invalid("assinatura ausente".into()));
    }
    let version = u32_le(r)?;
    if !(2..=3).contains(&version) {
        return Err(GgufError::Invalid(format!(
            "versão {version} não suportada"
        )));
    }
    let _tensors = u64_le(r)?;
    let keys = u64_le(r)?;
    if keys > MAX_KEYS {
        return Err(GgufError::Invalid(format!("{keys} chaves")));
    }
    Ok(keys)
}

fn read_metadata_from<R: BufRead + Seek>(
    r: &mut R,
) -> Result<serde_json::Map<String, serde_json::Value>, GgufError> {
    let keys = read_header(r)?;
    let mut out = serde_json::Map::new();
    for _ in 0..keys {
        let key = read_string(r)?;
        let ty = u32_le(r)?;
        if let Some(v) = read_value(r, ty)? {
            out.insert(key, v);
        }
    }
    Ok(out)
}

fn u32_le<R: Read>(r: &mut R) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn u64_le<R: Read>(r: &mut R) -> std::io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn read_string<R: Read>(r: &mut R) -> Result<String, GgufError> {
    let len = u64_le(r)?;
    if len > MAX_STRING {
        return Err(GgufError::Invalid(format!("texto de {len} bytes")));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn skip<R: Seek>(r: &mut R, n: u64) -> Result<(), GgufError> {
    let n = i64::try_from(n).map_err(|_| GgufError::Invalid("tamanho".into()))?;
    r.seek_relative(n)?;
    Ok(())
}

/// Byte size of a fixed-size scalar type, `None` for strings / arrays.
fn scalar_size(ty: u32) -> Option<u64> {
    Some(match ty {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4..=6 => 4,
        10..=12 => 8,
        _ => return None,
    })
}

fn read_scalar<R: Read>(r: &mut R, ty: u32) -> Result<serde_json::Value, GgufError> {
    let mut b = [0u8; 8];
    let n = scalar_size(ty).ok_or_else(|| GgufError::Invalid(format!("tipo {ty}")))? as usize;
    r.read_exact(&mut b[..n])?;
    Ok(match ty {
        0 => b[0].into(),
        1 => (b[0] as i8).into(),
        2 => u16::from_le_bytes([b[0], b[1]]).into(),
        3 => i16::from_le_bytes([b[0], b[1]]).into(),
        4 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]).into(),
        5 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]).into(),
        6 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])).into(),
        7 => (b[0] != 0).into(),
        10 => u64::from_le_bytes(b).into(),
        11 => i64::from_le_bytes(b).into(),
        _ => f64::from_le_bytes(b).into(),
    })
}

fn read_value<R: Read + Seek>(r: &mut R, ty: u32) -> Result<Option<serde_json::Value>, GgufError> {
    match ty {
        8 => Ok(Some(read_string(r)?.into())),
        9 => {
            let elem = u32_le(r)?;
            let n = u64_le(r)?;
            if elem == 8 {
                for _ in 0..n {
                    let len = u64_le(r)?;
                    skip(r, len)?;
                }
                return Ok(None);
            }
            let size = scalar_size(elem)
                .ok_or_else(|| GgufError::Invalid(format!("lista do tipo {elem}")))?;
            if n > MAX_KEPT_ARRAY {
                skip(r, n.saturating_mul(size))?;
                return Ok(None);
            }
            let items = (0..n)
                .map(|_| read_scalar(r, elem))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(serde_json::Value::Array(items)))
        }
        _ => read_scalar(r, ty).map(Some),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn prism_formats_need_the_prism_build_and_other_forks_none() {
        let meta = |t: u64| {
            let mut m = serde_json::Map::new();
            m.insert("general.file_type".into(), t.into());
            m
        };
        assert_eq!(flavor_for_file_type(&meta(15)), Some(Flavor::Official));
        assert_eq!(flavor_for_file_type(&meta(1024)), Some(Flavor::Official));
        assert_eq!(
            flavor_for_file_type(&serde_json::Map::new()),
            Some(Flavor::Official)
        );
        assert_eq!(flavor_for_file_type(&meta(143)), Some(Flavor::Prism));
        assert_eq!(flavor_for_file_type(&meta(200)), None);
        assert_eq!(flavor_for_tensor_types(&[]), Some(Flavor::Official));
        assert_eq!(flavor_for_tensor_types(&[143, 142]), Some(Flavor::Prism));
        assert_eq!(flavor_for_tensor_types(&[143, 150]), None);
    }

    /// Builds a GGUF v3 header with the given key/values (no tensors).
    pub(crate) fn build(kvs: &[(&str, serde_json::Value)]) -> Vec<u8> {
        build_with_tensors(kvs, &[])
    }

    /// A GGUF with key/values and tensors of the given byte sizes (zeros).
    pub(crate) fn build_with_tensors(
        kvs: &[(&str, serde_json::Value)],
        tensors: &[(&str, u64)],
    ) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&(tensors.len() as u64).to_le_bytes());
        b.extend_from_slice(&(kvs.len() as u64 + 1).to_le_bytes());
        let s = |b: &mut Vec<u8>, t: &str| {
            b.extend_from_slice(&(t.len() as u64).to_le_bytes());
            b.extend_from_slice(t.as_bytes());
        };
        for (k, v) in kvs {
            s(&mut b, k);
            match v {
                serde_json::Value::String(t) => {
                    b.extend_from_slice(&8u32.to_le_bytes());
                    s(&mut b, t);
                }
                serde_json::Value::Array(items) => {
                    b.extend_from_slice(&9u32.to_le_bytes());
                    b.extend_from_slice(&4u32.to_le_bytes());
                    b.extend_from_slice(&(items.len() as u64).to_le_bytes());
                    for i in items {
                        b.extend_from_slice(&(i.as_u64().unwrap_or(0) as u32).to_le_bytes());
                    }
                }
                other => {
                    b.extend_from_slice(&4u32.to_le_bytes());
                    b.extend_from_slice(&(other.as_u64().unwrap_or(0) as u32).to_le_bytes());
                }
            }
        }
        // A vocabulary-like string array, which must be skipped.
        s(&mut b, "tokenizer.ggml.tokens");
        b.extend_from_slice(&9u32.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&3u64.to_le_bytes());
        for t in ["<s>", "olá", "</s>"] {
            s(&mut b, t);
        }
        let mut offset = 0u64;
        for (name, size) in tensors {
            s(&mut b, name);
            b.extend_from_slice(&1u32.to_le_bytes());
            b.extend_from_slice(&size.to_le_bytes());
            b.extend_from_slice(&24u32.to_le_bytes()); // i8
            b.extend_from_slice(&offset.to_le_bytes());
            offset = (offset + size).next_multiple_of(32);
        }
        if !tensors.is_empty() {
            b.resize(b.len().next_multiple_of(32) + offset as usize, 0);
        }
        b
    }

    pub(crate) fn qwen3_8b() -> Vec<u8> {
        build(&[
            ("general.architecture", "qwen3".into()),
            ("qwen3.block_count", 36.into()),
            ("qwen3.context_length", 40960.into()),
            ("qwen3.embedding_length", 4096.into()),
            ("qwen3.attention.head_count", 32.into()),
            (
                "qwen3.attention.head_count_kv",
                serde_json::json!([8, 8, 8]),
            ),
            ("qwen3.attention.key_length", 128.into()),
            ("qwen3.attention.value_length", 128.into()),
        ])
    }

    #[test]
    fn a_cut_header_still_gives_the_architecture() {
        let full = qwen3_8b();
        // Cut inside the tokenizer list (the last key).
        let cut = &full[..full.len() - 6];
        let meta = metadata_from_prefix(cut).unwrap();
        assert_eq!(info_from(&meta).architecture, "qwen3");
        assert_eq!(info_from(&meta).context_length, Some(40960));
        assert!(metadata_from_prefix(b"PK\x03\x04 not a gguf").is_err());
    }

    #[test]
    fn reads_layers_and_kv_cost() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.gguf");
        std::fs::write(&p, qwen3_8b()).unwrap();
        let info = read_info(&p).unwrap();
        assert_eq!(info.architecture, "qwen3");
        assert_eq!(info.block_count, Some(36));
        assert_eq!(info.offloadable_layers(), Some(37));
        assert_eq!(info.context_length, Some(40960));
        assert_eq!(info.kv_bytes_per_token, Some(147_456));
        assert!(!read_metadata(&p)
            .unwrap()
            .contains_key("tokenizer.ggml.tokens"));
    }

    #[test]
    fn infill_needs_the_three_markers_by_key_or_by_token() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.gguf");
        let check = |bytes: &[u8]| {
            std::fs::write(&p, bytes).unwrap();
            supports_infill(&p).unwrap()
        };
        assert!(!check(&qwen3_8b()));
        let ids = [
            ("tokenizer.ggml.fim_pre_token_id", 1.into()),
            ("tokenizer.ggml.fim_suf_token_id", 2.into()),
            ("tokenizer.ggml.fim_mid_token_id", 3.into()),
        ];
        assert!(check(&build(&ids)));
        assert!(!check(&build(&ids[..2])));
        // Qwen's files have no ids: llama.cpp finds the tokens by text.
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&1u64.to_le_bytes());
        let s = |b: &mut Vec<u8>, t: &str| {
            b.extend_from_slice(&(t.len() as u64).to_le_bytes());
            b.extend_from_slice(t.as_bytes());
        };
        s(&mut b, "tokenizer.ggml.tokens");
        b.extend_from_slice(&9u32.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&4u64.to_le_bytes());
        for t in [
            "a token longer than any of the markers",
            "<|fim_prefix|>",
            "<|fim_middle|>",
            "<|fim_suffix|>",
        ] {
            s(&mut b, t);
        }
        assert!(check(&b));
    }

    #[test]
    fn finds_expert_weights_and_the_mtp_head() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("moe.gguf");
        let meta = [
            ("general.architecture", "qwen35moe".into()),
            ("qwen35moe.block_count", 3.into()),
            ("qwen35moe.nextn_predict_layers", 1.into()),
        ];
        std::fs::write(
            &p,
            build_with_tensors(
                &meta,
                &[
                    ("token_embd.weight", 64),
                    ("blk.0.attn_q.weight", 32),
                    ("blk.0.ffn_up_exps.weight", 256),
                    ("blk.0.ffn_down_exps.weight", 256),
                    ("blk.1.ffn_gate_up_exps.weight", 512),
                    ("blk.2.attn_q.weight", 40),
                    ("output.weight", 64),
                ],
            ),
        )
        .unwrap();
        let info = read_info(&p).unwrap();
        assert_eq!(info.mtp_layers, 1);
        assert!(info.is_moe());
        // Block 2 has no experts; its attention tensor (40 bytes, padded
        // to 64 by the alignment) is not counted.
        assert_eq!(info.expert_bytes, vec![512, 512]);
        let dense = dir.path().join("dense.gguf");
        std::fs::write(
            &dense,
            build_with_tensors(&meta[..2], &[("blk.0.ffn_up.weight", 128)]),
        )
        .unwrap();
        let info = read_info(&dense).unwrap();
        assert!(!info.is_moe());
        assert_eq!(info.mtp_layers, 0);
    }

    #[test]
    fn rejects_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.gguf");
        std::fs::write(&p, b"PK\x03\x04 not a gguf").unwrap();
        assert!(matches!(read_info(&p), Err(GgufError::Invalid(_))));
        std::fs::write(&p, &qwen3_8b()[..20]).unwrap();
        assert!(read_info(&p).is_err());
    }
}
