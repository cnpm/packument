use serde::Deserialize;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use napi::bindgen_prelude::*;
use napi_derive::napi;
use rayon::prelude::*;
use sonic_rs::{from_slice, from_str, JsonValueTrait, LazyValue};

use crate::index::{self, Doc, Entry, Versions};
use crate::json;
use crate::raw_transfer;
use crate::view;

/// Parse version manifests on the rayon pool above this many bytes.
const PARALLEL_VERSIONS_BYTES: usize = 256 * 1024;

/// Package metadata document, sometimes informally called a "packument" or "doc.json".
///
/// `Package` reads `data` in place and caches byte offsets into it, so do not
/// modify `data` while the `Package` is in use.
/// @see <https://github.com/npm/registry/blob/main/docs/responses/package-metadata.md>
#[napi]
pub struct Package<'a> {
    data: &'a [u8],
    /// Index of the validated document, built on first use for small ones.
    doc: OnceCell<Doc>,
}

#[napi]
impl<'a> Package<'a> {
    #[napi(constructor)]
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let to_napi = |e: sonic_rs::Error| Error::new(Status::InvalidArg, e.to_string());
        let doc = OnceCell::new();
        if index::validate_in_parallel(data.len()) {
            let _ = doc.set(Doc::build(data).map_err(to_napi)?);
        } else {
            from_slice::<LazyValue>(data).map_err(to_napi)?;
        }
        Ok(Package { data, doc })
    }

    /// Find the diff versions between the local package and the remote package
    /// source implement from cnpmcore <https://github.com/cnpm/cnpmcore/blob/master/app/core/service/PackageSyncerService.ts#L682>
    /// return the diff versions from local to remote
    ///
    /// ### Parameters
    /// - `Vec<String>`: the exists versions of the local package
    /// ### Return
    /// - `DiffResult`: the diff versions
    /// - `String`: the version
    /// - `(u32, u32)`: the version meta data position
    /// ### Example
    /// ```ts
    /// const existsVersions = ['1.0.0', '1.0.1'];
    /// const remotePkg = new Package(remoteBuffer);
    /// const diff = remotePkg.diff(existsVersions);
    /// console.log(diff);
    ///
    /// // read version meta data from buffer
    /// const versionData = remoteBuffer.subarray(position[0], position[1]);
    /// const version = JSON.parse(versionData);
    /// ```
    /// ### Output
    /// ```ts
    /// {
    ///   added_versions: [
    ///     ["1.1.0", [100992, 119796]],
    ///     ["1.2.0", [119797, 138592]],
    ///   ],
    ///   removed_versions: [
    ///     ["1.0.1", [100992, 119796]],
    ///   ],
    /// }
    /// ```
    #[napi]
    pub fn diff(&self, exists_versions: Vec<String>) -> Result<DiffResult> {
        json::check_position_range(self.data.len())?;
        let data = self.data;
        let entries: &[Entry] = match &self.doc().versions {
            Versions::Absent => {
                return Ok(DiffResult {
                    added_versions: Vec::new(),
                    removed_versions: Vec::new(),
                })
            }
            Versions::NotObject => &[],
            Versions::Object(entries) => entries,
        };

        // A duplicated version key keeps the position of its last entry.
        let mut remote: HashMap<&[u8], usize> = HashMap::with_capacity(entries.len());
        let mut has_duplicates = false;
        for (i, entry) in entries.iter().enumerate() {
            has_duplicates |= remote.insert(entry.key(data), i).is_some();
        }

        // remove the versions that exist in the local package but not in the remote package
        let mut local: HashSet<&[u8]> = HashSet::with_capacity(exists_versions.len());
        let mut removed_versions = Vec::new();
        for version in &exists_versions {
            if local.insert(version.as_bytes()) && !remote.contains_key(version.as_bytes()) {
                removed_versions.push(version.clone());
            }
        }

        // add the versions that do not exist in the local package but in the remote package
        let mut added_versions = Vec::new();
        for (i, entry) in entries.iter().enumerate() {
            let key = entry.key(data);
            if (!has_duplicates || remote[key] == i) && !local.contains(key) {
                added_versions.push((entry.key_string(data), entry.position()));
            }
        }
        Ok(DiffResult {
            added_versions,
            removed_versions,
        })
    }

    #[napi(getter)]
    pub fn name(&self) -> Option<String> {
        self.top_str("name")
    }

    #[napi(getter)]
    pub fn description(&self) -> Option<String> {
        self.top_str("description")
    }

    #[napi(getter)]
    pub fn readme(&self) -> Option<String> {
        // max readme length is 64KB: 64 * 1024
        // https://github.com/npm/marky-markdown/issues/268
        // https://github.com/npm/npm-registry-couchapp/commit/ff64eac716a980aa446346d70ecc57d6b979948a#diff-12e8e4be37ef9a7734b14da361001597de99b907d2eee34e5980f949e551bf13R28
        self.top_str("readme")
    }

    #[napi(getter)]
    pub fn readme_position(&self) -> Result<Option<(u32, u32)>> {
        json::check_position_range(self.data.len())?;
        Ok(self.doc().get(self.data, "readme").map(Entry::position))
    }

    #[napi(getter)]
    pub fn repository(&self) -> Option<Either<String, Repository>> {
        let repo = self.top_value("repository")?;
        if repo.first() == Some(&b'"') {
            index::decode_str(repo).map(Either::A)
        } else {
            from_slice(repo).ok().map(Either::B)
        }
    }

    #[napi(getter)]
    pub fn time(&self) -> Option<HashMap<String, String>> {
        self.get_record_by_key("time")
    }

    #[napi(getter)]
    pub fn dist_tags(&self) -> Option<HashMap<String, String>> {
        self.get_record_by_key("dist-tags")
    }

    #[napi(getter)]
    pub fn maintainers(&self) -> Option<Vec<Human>> {
        let maintainers = self.top_value("maintainers")?;
        if maintainers == b"null" {
            return None;
        }
        Some(
            sonic_rs::to_array_iter(maintainers)
                .flatten()
                .filter_map(|value| from_str(value.as_raw_str()).ok())
                .collect(),
        )
    }

    #[napi(getter)]
    pub fn is_unpublished(&self) -> bool {
        let Some(time) = self.top_value("time") else {
            return false;
        };
        // Without the key bytes or an escape, no key can be `unpublished`.
        if memchr::memmem::find(time, b"unpublished").is_none()
            && memchr::memchr(b'\\', time).is_none()
        {
            return false;
        }
        for (key, value) in sonic_rs::to_object_iter(time).flatten() {
            // {"unpublished": "2022-01-14T12:34:23.941Z"}
            // {"unpublished": {"time": "2022-01-14T12:34:23.941Z", "versions": ["0.0.1"]}}
            if key == "unpublished" && (value.is_str() || value.is_object()) {
                return true;
            }
        }
        false
    }

    #[napi(getter)]
    pub fn versions(&self) -> Result<HashMap<String, Version>> {
        let Versions::Object(entries) = &self.doc().versions else {
            return Ok(HashMap::default());
        };
        let data = self.data;
        let parse = |entry: &Entry| from_slice::<Version>(entry.value(data));
        let bytes = entries.last().map_or(0, |e| e.end) - entries.first().map_or(0, |e| e.start);
        let parsed: Vec<_> = if bytes > PARALLEL_VERSIONS_BYTES {
            entries.par_iter().map(parse).collect()
        } else {
            entries.iter().map(parse).collect()
        };
        let mut out = HashMap::with_capacity(entries.len());
        for (entry, version) in entries.iter().zip(parsed) {
            let version = version.map_err(|e| Error::new(Status::InvalidArg, e.to_string()))?;
            out.insert(entry.key_string(data), version);
        }
        Ok(out)
    }

    #[napi]
    pub fn get_latest_version(&self) -> Option<Version> {
        let tags = self.top_value("dist-tags")?;
        if tags.first() != Some(&b'{') {
            return None;
        }
        let mut latest_version = None;
        for (key, value) in sonic_rs::to_object_iter(tags).flatten() {
            if key == "latest" {
                if let Some(version) = value.as_str() {
                    latest_version = Some(version.to_string());
                    break;
                }
            }
        }
        let latest_version = latest_version?;

        let Versions::Object(entries) = &self.doc().versions else {
            return None;
        };
        entries
            .iter()
            .filter(|entry| entry.key(self.data) == latest_version.as_bytes())
            .find_map(|entry| from_slice(entry.value(self.data)).ok())
    }

    /// Get the position of a value at the specified path in the package metadata.
    ///
    /// ### Parameters
    /// - `paths`: Array of strings representing the path to the value (e.g., `["versions", "1.0.0", "name"]`)
    ///
    /// ### Returns
    /// - `Option<(u32, u32)>`: Start and end byte positions of the value, or None if not found
    ///
    /// ### Example
    /// ```ts
    /// const pkg = new Package(buffer);
    /// const position = pkg.getInPosition(['versions', '1.0.0', 'name']);
    /// if (position) {
    ///   const value = buffer.subarray(position[0], position[1]);
    /// }
    /// ```
    #[napi]
    pub fn get_in_position(&self, paths: Vec<String>) -> Result<Option<(u32, u32)>> {
        json::check_paths(&paths)?;
        json::check_position_range(self.data.len())?;
        Ok(self.lookup(&paths))
    }

    /// Get all commonly-needed top-level metadata in a single pass.
    ///
    /// Extracts `name`, `description`, `readme`, `repository`, `maintainers`,
    /// `dist-tags`, `time`, `isUnpublished`, and version keys in one traversal.
    /// Avoids separate top-level lookups for each field.
    #[napi]
    pub fn get_meta_info(&self) -> Result<view::MetaInfo> {
        view::meta_info(self.data, self.doc())
    }

    // The JS wrapper decodes these private, versioned formats. Keep the public
    // methods above available for wrappers built against earlier addons.
    #[napi(skip_typescript, enumerable = false, js_name = "__rawDiffV1")]
    pub fn raw_diff(&self, keys: Vec<String>) -> Result<raw_transfer::DiffTransfer> {
        self.diff(keys).map(raw_transfer::diff)
    }

    #[napi(skip_typescript, enumerable = false, js_name = "__rawVersionsV1")]
    pub fn raw_versions(&self) -> Result<raw_transfer::VersionsTransfer> {
        self.versions().map(raw_transfer::versions)
    }

    fn doc(&self) -> &Doc {
        self.doc.get_or_init(|| Doc::index_validated(self.data))
    }

    /// The raw value of the first root entry with `key`.
    fn top_value(&self, key: &str) -> Option<&'a [u8]> {
        let data = self.data;
        self.doc().get(data, key).map(|entry| entry.value(data))
    }

    fn top_str(&self, key: &str) -> Option<String> {
        let value = self.top_value(key)?;
        if value.first() != Some(&b'"') {
            return None;
        }
        index::decode_str(value)
    }

    fn lookup(&self, paths: &[String]) -> Option<(u32, u32)> {
        let data = self.data;
        let doc = self.doc();
        let first = doc.get(data, &paths[0])?;
        let (entry, rest) = match (&doc.versions, paths.get(1)) {
            (Versions::Object(versions), Some(version)) if paths[0] == "versions" => {
                (index::find(versions, data, version)?, &paths[2..])
            }
            _ => (first, &paths[1..]),
        };
        if rest.is_empty() {
            return Some(entry.position());
        }
        // The checked `get` validates the bytes it walks, so a buffer changed
        // against the documented contract cannot break memory safety.
        let value = sonic_rs::get(entry.value(data), json::build_pointers(rest)).ok()?;
        Some(json::get_value_position(data, &value))
    }

    fn get_record_by_key(&self, key: &str) -> Option<HashMap<String, String>> {
        let value = self.top_value(key)?;
        if value == b"null" {
            return None;
        }
        Some(
            sonic_rs::to_object_iter(value)
                .flatten()
                .filter_map(|(key, value)| value.as_str().map(|s| (key.to_string(), s.to_string())))
                .collect(),
        )
    }
}

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct DiffResult {
    pub added_versions: Vec<(String, (u32, u32))>,
    pub removed_versions: Vec<String>,
}

/// Version metadata
/// @see <https://github.com/npm/registry/blob/main/docs/REGISTRY-API.md#version>
#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Version {
    pub name: Option<String>,
    pub version: Option<String>,
    // pub author: Option<Human>,
    // pub license: Option<String>,
    // pub _id: Option<String>,
    pub maintainers: Option<Vec<Human>>,
    // pub homepage: Option<String>,
    // pub bugs: Option<Bugs>,
    pub dist: Option<Dist>,
    // pub main: Option<String>,
    // pub r#type: Option<String>,
    // pub _from: Option<String>,
    // pub types: Option<String>,
    // pub unpkg: Option<String>,
    // pub module: Option<String>,
    // pub exports: Option<HashMap<String, ExportTarget>>,
    pub funding: Option<Vec<String>>,
    pub scripts: Option<HashMap<String, String>>,
    #[serde(rename = "_npmUser")]
    pub npm_user: Option<Human>,
    // pub jsdelivr: Option<String>,
    // pub prettier: Option<String>,
    // pub _resolved: Option<String>,
    // pub _integrity: Option<String>,
    // pub repository: Option<Repository>,
    // pub _npmVersion: Option<String>,
    pub description: Option<String>,
    // pub directories: Option<HashMap<String, String>>,
    // pub _nodeVersion: Option<String>,
    // pub publishConfig: Option<PublishConfig>,
    #[serde(rename = "_hasShrinkwrap")]
    pub has_shrinkwrap: Option<bool>,
    /// an array of operating systems supported by the package
    pub os: Option<Vec<String>>,
    /// an array of CPU architectures supported by the package
    pub cpu: Option<Vec<String>>,
    /// an array of libc supported by the package
    pub libc: Option<Vec<String>>,
    // pub devDependencies: Option<HashMap<String, String>>,
    // pub peerDependencies: Option<HashMap<String, String>>,
    // pub peerDependenciesMeta: Option<HashMap<String, PeerDependenciesMeta>>,
    // pub _npmOperationalInternal: Option<NpmOperationalInternal>,
}

// #[derive(Debug, Deserialize)]
// #[serde(untagged)]
// pub enum ExportTarget {
//     /// "./package.json": "./package.json"
//     Path(String),
//     /// ".": { "browser": "...", "default": "..." }
//     Conditions(HashMap<String, String>),
// }

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct NpmOperationalInternal {
    pub tmp: Option<String>,
    pub host: Option<String>,
}

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct PublishConfig {
    pub registry: Option<String>,
    pub access: Option<String>,
}

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct PeerDependenciesMeta {
    pub optional: Option<bool>,
}

/// Distribution metadata
/// @see <https://github.com/npm/registry/blob/main/docs/responses/package-metadata.md#dist>
#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Dist {
    /// the url of the tarball containing the payload for this package
    pub tarball: Option<String>,
    /// the SHA-1 sum of the tarball
    pub shasum: Option<String>,
    /// since Apr 2017, string in the format <hashAlgorithm>-<base64-hash>,
    /// refer the [Subresource Integrity](https://en.wikipedia.org/wiki/Subresource_Integrity) and [cacache](https://github.com/npm/cacache#integrity) package for more details
    pub integrity: Option<String>,
    /// since Feb 2018, the number of files in the tarball, folder excluded
    #[serde(rename = "fileCount")]
    pub file_count: Option<u32>,
    /// since Feb 2018, the total byte of the unpacked files in the tarball
    #[serde(rename = "unpackedSize")]
    pub unpacked_size: Option<u32>,
    pub signatures: Option<Vec<Signature>>,
    pub attestations: Option<Attestation>,
}

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Signature {
    pub sig: Option<String>,
    pub keyid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Attestation {
    pub url: Option<String>,
    pub provenance: Option<Provenance>,
}

#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Provenance {
    #[serde(rename = "predicateType")]
    pub predicate_type: Option<String>,
}

/// Human metadata
/// @see <https://github.com/npm/registry/blob/main/docs/responses/package-metadata.md#human>
#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Human {
    /// a freeform string name
    pub name: Option<String>,
    /// an email address
    pub email: Option<String>,
    /// a url for a web page with more information about the author
    pub url: Option<String>,
}

/// Repository metadata
/// @see <https://github.com/npm/registry/blob/main/docs/responses/package-metadata.md#repository>
#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Repository {
    pub r#type: Option<String>,
    pub url: Option<String>,
}

/// Bugs metadata
#[derive(Debug, Deserialize)]
#[napi(object)]
pub struct Bugs {
    pub url: Option<String>,
}
