//! Engine versions beyond the pinned one: a newer llama.cpp release (from
//! the GitHub release API, with the sha256 GitHub publishes for every file)
//! or another variant (CUDA, Vulkan, CPU) of the same release.
//!
//! The files of a newer release are found from the pinned names: the tag
//! changes and the CUDA minor version may change (`cuda-13.4` → `cuda-13.6`),
//! nothing else. A release that lacks a file, or a file without a published
//! digest, is not offered: nothing is downloaded that cannot be checked.

use crate::release::{Archive, LlamaBackend, Package, LLAMA_CPP_TAG};
use serde::{Deserialize, Serialize};

/// A file of a build, owned (the pinned ones are `&'static`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildArchive {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

impl From<&Archive> for BuildArchive {
    fn from(a: &Archive) -> Self {
        Self {
            name: a.name.to_string(),
            size: a.size,
            sha256: a.sha256.to_string(),
        }
    }
}

/// One installable engine: a release tag and a variant of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub tag: String,
    /// The variant (`win-cuda13`, `win-vulkan`…), as in [`crate::release::PACKAGES`].
    pub package: &'static Package,
    pub archives: Vec<BuildArchive>,
}

impl Build {
    /// The pinned build of a variant.
    pub fn pinned(package: &'static Package) -> Self {
        Self {
            tag: LLAMA_CPP_TAG.to_string(),
            package,
            archives: package.archives.iter().map(BuildArchive::from).collect(),
        }
    }

    pub fn download_size(&self) -> u64 {
        self.archives.iter().map(|a| a.size).sum()
    }

    pub fn backend(&self) -> LlamaBackend {
        self.package.backend
    }

    /// Folder under `runtime/`: `<tag>-<variant>` (`b12345-win-vulkan`).
    /// The first install keeps its historical folder (`runtime/b12007`).
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.tag, self.package.id)
    }
}

/// A file of a GitHub release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    /// sha256 published by GitHub (`digest: "sha256:…"`), lowercase hex.
    pub sha256: Option<String>,
}

/// The newest engine release in a GitHub release list (`/releases`). Since
/// late 2026 llama.cpp publishes its builds (`b12668`) as pre-releases and
/// "latest" is a marker without files (`v1.0.0`), so the list is read and
/// the first `bNNNNN` release with files wins. A single release object is
/// read too.
pub fn parse_latest(v: &serde_json::Value) -> Option<(String, Vec<ReleaseAsset>)> {
    parse_releases(v).into_iter().next()
}

/// Every engine release with files in a GitHub answer, newest first.
pub fn parse_releases(v: &serde_json::Value) -> Vec<(String, Vec<ReleaseAsset>)> {
    let one = std::slice::from_ref(v);
    v.as_array()
        .map_or(one, Vec::as_slice)
        .iter()
        .filter_map(parse_release)
        .filter(|(tag, assets)| valid_tag(tag) && !assets.is_empty())
        .collect()
}

/// The newest release that already has every file of `package`: the files
/// of a release go up one by one, so the very newest may still miss some.
pub fn newest_build(
    package: &'static Package,
    releases: &[(String, Vec<ReleaseAsset>)],
) -> Result<Build, String> {
    let mut first_problem = None;
    for (tag, assets) in releases {
        match build_from_release(package, tag, assets) {
            Ok(b) => return Ok(b),
            Err(e) => {
                first_problem.get_or_insert(e);
            }
        }
    }
    Err(first_problem.unwrap_or_else(|| "nenhuma versão do motor com arquivos".into()))
}

/// The last answer of GitHub, kept in `runtime/` (see
/// `LlamaEngine::releases`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseCache {
    /// Seconds since 1970.
    pub fetched_at: u64,
    pub releases: Vec<(String, Vec<ReleaseAsset>)>,
}

/// `tag_name` and assets of one GitHub release.
pub fn parse_release(v: &serde_json::Value) -> Option<(String, Vec<ReleaseAsset>)> {
    let tag = v.get("tag_name")?.as_str()?.to_string();
    let assets = v
        .get("assets")?
        .as_array()?
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?.to_string();
            let size = a.get("size")?.as_u64()?;
            let sha256 = a
                .get("digest")
                .and_then(|d| d.as_str())
                .and_then(|d| d.strip_prefix("sha256:"))
                .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
                .map(str::to_ascii_lowercase);
            Some(ReleaseAsset { name, size, sha256 })
        })
        .collect();
    Some((tag, assets))
}

/// A llama.cpp release tag (`b12345`): what a folder name may hold.
pub fn valid_tag(tag: &str) -> bool {
    tag.len() >= 2
        && tag.len() <= 12
        && tag.starts_with('b')
        && tag[1..].chars().all(|c| c.is_ascii_digit())
}

/// The release number (`b12345` → 12345).
pub fn tag_number(tag: &str) -> Option<u64> {
    tag.strip_prefix('b')?.parse().ok()
}

/// Splits a pinned file name around its CUDA minor version:
/// `llama-b12007-bin-win-cuda-13.4-x64.zip` → (`…cuda-13.`, `-x64.zip`).
fn cuda_split(name: &str) -> Option<(&str, &str)> {
    let at = name.find("cuda-")? + "cuda-".len();
    let dot = at + name[at..].find('.')?;
    let major = &name[at..dot];
    if major.is_empty() || !major.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let after = &name[dot + 1..];
    let minor_len = after.chars().take_while(char::is_ascii_digit).count();
    if minor_len == 0 {
        return None;
    }
    Some((&name[..=dot], &after[minor_len..]))
}

/// The asset of `tag` that matches a pinned file, with its published
/// digest: the same name with the new tag (and any CUDA minor version of
/// the same major, the highest).
fn matching_asset<'a>(
    pinned: &Archive,
    tag: &str,
    assets: &'a [ReleaseAsset],
) -> Option<&'a ReleaseAsset> {
    let wanted = pinned.name.replace(LLAMA_CPP_TAG, tag);
    let found = match cuda_split(&wanted) {
        Some((prefix, suffix)) => assets
            .iter()
            .filter(|a| {
                a.name.len() > prefix.len() + suffix.len()
                    && a.name.starts_with(prefix)
                    && a.name.ends_with(suffix)
                    && a.name[prefix.len()..a.name.len() - suffix.len()]
                        .chars()
                        .all(|c| c.is_ascii_digit())
            })
            .max_by_key(|a| {
                a.name[prefix.len()..a.name.len() - suffix.len()]
                    .parse::<u32>()
                    .unwrap_or(0)
            }),
        None => assets.iter().find(|a| a.name == wanted),
    }?;
    found.sha256.as_ref().map(|_| found)
}

/// The build of `package` in a release, or why there is none.
pub fn build_from_release(
    package: &'static Package,
    tag: &str,
    assets: &[ReleaseAsset],
) -> Result<Build, String> {
    if !valid_tag(tag) {
        return Err(format!("versão do llama.cpp inesperada: {tag}"));
    }
    let mut archives = Vec::new();
    for pinned in package.archives {
        let Some(a) = matching_asset(pinned, tag, assets) else {
            return Err(format!(
                "a versão {tag} ainda não tem o pacote {} com verificação (sha256)",
                pinned.name.replace(LLAMA_CPP_TAG, tag)
            ));
        };
        archives.push(BuildArchive {
            name: a.name.clone(),
            size: a.size,
            sha256: a.sha256.clone().unwrap_or_default(),
        });
    }
    Ok(Build {
        tag: tag.to_string(),
        package,
        archives,
    })
}

/// Which build runs, saved in `runtime/official.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub tag: String,
    pub package: String,
    /// Folder under `runtime/`.
    pub dir: String,
    /// The build before this one ("Voltar para a anterior").
    #[serde(default)]
    pub previous: Option<Box<Selection>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::package_by_id;

    fn asset(name: &str, sha: bool) -> ReleaseAsset {
        ReleaseAsset {
            name: name.into(),
            size: 100,
            sha256: sha.then(|| "a".repeat(64)),
        }
    }

    #[test]
    fn newer_releases_are_matched_with_their_digests() {
        let pkg = package_by_id("win-cuda13").expect("pinned");
        let assets = vec![
            asset("llama-b12345-bin-win-cuda-13.4-x64.zip", true),
            asset("llama-b12345-bin-win-cuda-13.6-x64.zip", true),
            asset("cudart-llama-bin-win-cuda-13.6-x64.zip", true),
            asset("llama-b12345-bin-win-vulkan-x64.zip", true),
            asset("llama-b12345-bin-win-cuda-13.6-x64.zip.sig", true),
        ];
        let b = build_from_release(pkg, "b12345", &assets).expect("build");
        // The newest CUDA 13 minor version.
        assert_eq!(b.archives[0].name, "llama-b12345-bin-win-cuda-13.6-x64.zip");
        assert_eq!(b.archives[1].name, "cudart-llama-bin-win-cuda-13.6-x64.zip");
        assert_eq!(b.dir_name(), "b12345-win-cuda13");

        let vulkan = package_by_id("win-vulkan").expect("pinned");
        let v = build_from_release(vulkan, "b12345", &assets).expect("vulkan");
        assert_eq!(v.archives.len(), 1);
    }

    #[test]
    fn missing_files_or_digests_are_not_offered() {
        let pkg = package_by_id("win-cuda13").expect("pinned");
        let no_runtime = vec![asset("llama-b12345-bin-win-cuda-13.6-x64.zip", true)];
        assert!(build_from_release(pkg, "b12345", &no_runtime)
            .unwrap_err()
            .contains("cudart"));
        let no_digest = vec![
            asset("llama-b12345-bin-win-cuda-13.6-x64.zip", false),
            asset("cudart-llama-bin-win-cuda-13.6-x64.zip", true),
        ];
        assert!(build_from_release(pkg, "b12345", &no_digest).is_err());
        assert!(build_from_release(pkg, "../x", &no_runtime).is_err());
    }

    #[test]
    fn github_release_json_is_read() {
        let v = serde_json::json!({ "tag_name": "b12345", "assets": [
            { "name": "a.zip", "size": 10, "digest": format!("sha256:{}", "AB".repeat(32)) },
            { "name": "b.zip", "size": 20, "digest": null },
            { "name": "c.zip" }
        ]});
        let (tag, assets) = parse_release(&v).expect("release");
        assert_eq!(tag, "b12345");
        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].sha256.as_deref(), Some("ab".repeat(32).as_str()));
        assert_eq!(assets[1].sha256, None);
        assert_eq!(tag_number("b12345"), Some(12345));
        // The newest release is still uploading: the one before is offered.
        let vulkan = package_by_id("win-vulkan").expect("pinned");
        let releases = vec![
            (
                "b13043".to_string(),
                vec![asset("llama-b13043-bin-win-cpu-x64.zip", true)],
            ),
            (
                "b13042".to_string(),
                vec![asset("llama-b13042-bin-win-vulkan-x64.zip", true)],
            ),
        ];
        assert_eq!(
            newest_build(vulkan, &releases).map(|b| b.tag),
            Ok("b13042".into())
        );
        assert!(newest_build(vulkan, &releases[..1]).is_err());
        // The list as llama.cpp publishes it now: a "v1.0.0" marker without
        // engine files, then the builds.
        let list = serde_json::json!([
            { "tag_name": "v1.0.0", "assets": [{ "name": "nightly-tag.txt", "size": 7 }] },
            { "tag_name": "b12668", "assets": [{ "name": "x.zip", "size": 1 }] },
            { "tag_name": "b12667", "assets": [{ "name": "y.zip", "size": 1 }] }
        ]);
        assert_eq!(
            parse_latest(&list).map(|(t, _)| t).as_deref(),
            Some("b12668")
        );
        assert!(!valid_tag("b12a"));
    }
}
