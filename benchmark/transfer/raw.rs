// This module only runs in the benchmark's private copy of the addon.
use crate::{Attestation, Dist, Human, Package, Provenance, Signature, Version};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use std::collections::HashMap;

#[napi(object)]
pub struct RawDiff {
    pub names: String,
    pub positions: Uint32Array,
    pub removed_versions: Vec<String>,
}

#[napi(object)]
pub struct RawVersions {
    pub text: String,
    pub words: Uint32Array,
}

fn utf16_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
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
            name_end += utf16_len(&key);
            names.push_str(&key);
            positions.extend([name_end as u32, start, end]);
        }
        Ok(RawDiff {
            names,
            positions: positions.into(),
            removed_versions: diff.removed_versions,
        })
    }

    #[napi]
    pub fn versions_raw(&self) -> Result<RawVersions> {
        let mut out = Encoder::default();
        self.versions()?.encode(&mut out);
        // The text must fit in a single JS string. Do not return truncated offsets.
        if out.text_end > u32::MAX as usize {
            return Err(Error::from_reason(
                "Version text exceeds the raw offset range",
            ));
        }
        Ok(RawVersions {
            text: out.text,
            words: out.words.into(),
        })
    }
}

// Write the values in traversal order. The reader knows the type of each
// field, so only map keys, collection lengths and optional fields need metadata.
#[derive(Default)]
struct Encoder {
    text: String,
    text_end: usize,
    words: Vec<u32>,
}

trait Encode {
    fn encode(&self, out: &mut Encoder);
}

impl Encode for String {
    fn encode(&self, out: &mut Encoder) {
        out.text.push_str(self);
        out.text_end += utf16_len(self);
        out.words.push(out.text_end as u32);
    }
}

impl Encode for u32 {
    fn encode(&self, out: &mut Encoder) {
        out.words.push(*self);
    }
}

impl Encode for bool {
    fn encode(&self, out: &mut Encoder) {
        out.words.push(u32::from(*self));
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, out: &mut Encoder) {
        out.words.push(self.len() as u32);
        for value in self {
            value.encode(out);
        }
    }
}

impl<T: Encode> Encode for HashMap<String, T> {
    fn encode(&self, out: &mut Encoder) {
        out.words.push(self.len() as u32);
        for (key, value) in self {
            key.encode(out);
            value.encode(out);
        }
    }
}

// The first field uses bit 0. Destructure all fields so a new field in the
// public result also requires an update here and in raw.mjs.
macro_rules! object {
    ($ty:ident { $($field:ident),+ $(,)? }) => {
        impl Encode for $ty {
            fn encode(&self, out: &mut Encoder) {
                let Self { $($field),+ } = self;
                let mask = [$($field.is_some()),+]
                    .into_iter()
                    .rev()
                    .fold(0, |bits, present| (bits << 1) | u32::from(present));
                out.words.push(mask);
                $(if let Some(value) = $field {
                    value.encode(out);
                })+
            }
        }
    };
}

object!(Version {
    name,
    version,
    maintainers,
    dist,
    funding,
    scripts,
    npm_user,
    description,
    has_shrinkwrap,
    os,
    cpu,
    libc,
});
object!(Dist {
    tarball,
    shasum,
    integrity,
    file_count,
    unpacked_size,
    signatures,
    attestations,
});
object!(Human { name, email, url });
object!(Signature { sig, keyid });
object!(Attestation { url, provenance });
object!(Provenance { predicate_type });
