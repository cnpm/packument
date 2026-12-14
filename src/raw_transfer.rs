//! Private wire format shared with js/raw-transfer.ts. Change both method
//! names if the layout changes so mixed addon and wrapper versions fall back.
use crate::{Attestation, DiffResult, Dist, Human, Provenance, Signature, Version};
use napi::bindgen_prelude::*;
use std::collections::HashMap;

pub(crate) type DiffTransfer = Either<DiffResult, (Vec<String>, Uint32Array, Vec<String>)>;
pub(crate) type VersionsTransfer = Either<HashMap<String, Version>, (Vec<String>, Uint32Array)>;

// Small diffs often add only one version. Avoid allocating a transfer buffer
// when converting the result directly costs less.
const MIN_BATCH: usize = 8;
// A retained JS substring can keep its entire source string alive.
const CHUNK_BYTES: usize = 64 * 1024;

pub(crate) fn diff(diff: DiffResult) -> DiffTransfer {
    if diff.added_versions.len() < MIN_BATCH {
        return Either::A(diff);
    }
    let mut out = Encoder::default();
    out.words.reserve(diff.added_versions.len() * 3);
    for (key, (start, end)) in &diff.added_versions {
        if key.encode(&mut out).is_none() {
            return Either::A(diff);
        }
        // Positions are byte offsets into the original JSON buffer.
        out.words.extend([*start, *end]);
    }
    Either::B((out.chunks, out.words.into(), diff.removed_versions))
}

pub(crate) fn versions(versions: HashMap<String, Version>) -> VersionsTransfer {
    let mut out = Encoder::default();
    if versions.len() < MIN_BATCH || versions.encode(&mut out).is_none() {
        return Either::A(versions);
    }
    Either::B((out.chunks, out.words.into()))
}

// Encode the already parsed result. None selects the original Node-API
// conversion without parsing the document a second time.
#[derive(Default)]
struct Encoder {
    chunks: Vec<String>,
    words: Vec<u32>,
}

trait Encode {
    fn encode(&self, out: &mut Encoder) -> Option<()>;
}

impl Encode for String {
    fn encode(&self, out: &mut Encoder) -> Option<()> {
        if self.len() > CHUNK_BYTES {
            return None;
        }
        // Never split a value across chunks. String.slice counts UTF-16 units.
        if out
            .chunks
            .last()
            .is_none_or(|s| s.len() + self.len() > CHUNK_BYTES)
        {
            out.chunks.push(String::new());
        }
        out.chunks.last_mut()?.push_str(self);
        let len = if self.is_ascii() {
            self.len()
        } else {
            self.encode_utf16().count()
        };
        out.words.push(len as u32);
        Some(())
    }
}

impl Encode for u32 {
    fn encode(&self, out: &mut Encoder) -> Option<()> {
        out.words.push(*self);
        Some(())
    }
}

impl Encode for bool {
    fn encode(&self, out: &mut Encoder) -> Option<()> {
        u32::from(*self).encode(out)
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, out: &mut Encoder) -> Option<()> {
        out.words.push(u32::try_from(self.len()).ok()?);
        for value in self {
            value.encode(out)?;
        }
        Some(())
    }
}

impl<T: Encode> Encode for HashMap<String, T> {
    fn encode(&self, out: &mut Encoder) -> Option<()> {
        out.words.push(u32::try_from(self.len()).ok()?);
        for (key, value) in self {
            // Preserve the binding's handling of special JS property names.
            if key == "__proto__" {
                return None;
            }
            key.encode(out)?;
            value.encode(out)?;
        }
        Some(())
    }
}

// The first field uses bit 0. Exhaustive destructuring ensures that a new
// field also requires an update here and in js/raw-transfer.ts.
macro_rules! object {
    ($ty:ident { $($field:ident),+ $(,)? }) => {
        impl Encode for $ty {
            fn encode(&self, out: &mut Encoder) -> Option<()> {
                let Self { $($field),+ } = self;
                let mask = [$($field.is_some()),+]
                    .into_iter()
                    .rev()
                    .fold(0, |bits, present| (bits << 1) | u32::from(present));
                out.words.push(mask);
                $(if let Some(value) = $field {
                    value.encode(out)?;
                })+
                Some(())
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
