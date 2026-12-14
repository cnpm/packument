// This module only runs in the benchmark's private copy of the addon.
use crate::Package;
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct RawDiff {
    pub names: String,
    pub positions: Uint32Array,
    pub removed_versions: Vec<String>,
}

#[napi]
impl<'a> Package<'a> {
    #[napi]
    pub fn diff_raw(&self, keys: Vec<String>) -> Result<RawDiff> {
        let diff = self.diff(keys)?;
        let name_bytes = diff.added_versions.iter().map(|(key, _)| key.len()).sum();
        let mut names = String::with_capacity(name_bytes);
        let mut positions = Vec::with_capacity(diff.added_versions.len() * 3);
        let mut name_end = 0;
        for (key, (start, end)) in diff.added_versions {
            // String.slice uses UTF-16 code units. Manifest positions stay in bytes.
            name_end += if key.is_ascii() {
                key.len()
            } else {
                key.encode_utf16().count()
            };
            names.push_str(&key);
            positions.extend([name_end as u32, start, end]);
        }
        Ok(RawDiff {
            names,
            positions: positions.into(),
            removed_versions: diff.removed_versions,
        })
    }
}
