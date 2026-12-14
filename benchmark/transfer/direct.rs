// Compiled only in the benchmark's private copy of the addon.

use crate::{Attestation, Dist, Human, Package, Provenance, Signature, Version};
use napi::{bindgen_prelude::*, sys};
use napi_derive::napi;
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};

// Pointers into DiffResult, borrowed synchronously by v8.cc.
#[repr(C)]
struct Row {
    name: *const u8,
    len: usize,
    start: u32,
    end: u32,
}

unsafe extern "C" {
    fn transfer_rows(
        rows: *const Row,
        len: usize,
        direct: bool,
        written: *mut u32,
    ) -> sys::napi_value;
}

thread_local! {
    static LAST_WRITTEN: Cell<u32> = const { Cell::new(0) };
}

#[napi]
pub fn direct_count() -> u32 {
    LAST_WRITTEN.get()
}

fn check_node(env: &Env) -> Result<()> {
    let version = env.get_node_version()?;
    if (version.major, version.minor, version.patch) != (26, 15, 0) {
        return Err(Error::from_reason(
            "The transfer benchmark requires Node 26.15.0",
        ));
    }
    Ok(())
}

#[napi]
impl<'a> Package<'a> {
    #[napi]
    pub fn diff_v8<'env>(
        &self,
        env: &'env Env,
        keys: Vec<String>,
        direct: bool,
    ) -> Result<Object<'env>> {
        check_node(env)?;
        let diff = self.diff(keys)?;
        let rows: Vec<Row> = diff
            .added_versions
            .iter()
            .map(|(name, (start, end))| Row {
                name: name.as_ptr(),
                len: name.len(),
                start: *start,
                end: *end,
            })
            .collect();
        let mut written = 0;
        // SAFETY: diff owns all strings until this synchronous call returns.
        let values = unsafe { transfer_rows(rows.as_ptr(), rows.len(), direct, &mut written) };
        if values.is_null() {
            return Err(Error::from_reason(
                "Unsupported V8 build or failed array allocation",
            ));
        }
        LAST_WRITTEN.set(written);
        let mut result = Object::new(env)?;
        // SAFETY: transfer_rows returns a local handle in the current Node scope.
        result.set_named_property("addedVersions", unsafe {
            Unknown::from_raw_unchecked(env.raw(), values)
        })?;
        result.set_named_property("removedVersions", diff.removed_versions)?;
        Ok(result)
    }
}

// Node 26.15.0 only. Never cache these addresses across a V8 allocation.
#[repr(C)]
struct Shapes {
    array_map: usize,
    properties: usize,
    fixed_map: usize,
    string_map: usize,
    empty_hash: usize,
}

// Write one [key, [start, end]] in fresh young-generation memory. No V8
// calls or GC until all objects are initialized and the caller roots the row.
// The two arrays each have four header words and a four-word FixedArray.
// The final sequential one-byte string has a two-word header and zero padding.
#[no_mangle]
unsafe extern "C" fn write_tuple(
    row: &Row,
    shapes: &Shapes,
    top: *mut usize,
    available: usize,
) -> usize {
    if !(2..=256).contains(&row.len) || row.end > i32::MAX as u32 {
        return 0;
    }
    let bytes = 18 * 8 + row.len.next_multiple_of(8);
    if bytes > available {
        return 0;
    }
    // SAFETY: the Row borrows a live Rust string. Non-ASCII needs UTF-8 decoding.
    let key = unsafe { std::slice::from_raw_parts(row.name, row.len) };
    if !key.is_ascii() {
        return 0;
    }

    let base = top as usize + 1; // tagged heap pointer
    let smi = |n: u32| (n as usize) << 32;
    let pair = |offset, first, second| {
        [
            shapes.array_map,
            shapes.properties,
            base + offset + 4 * 8,
            smi(2),
            shapes.fixed_map,
            smi(2),
            first,
            second,
        ]
    };
    // SAFETY: v8.cc supplies the aligned, unused [top, limit) range. The
    // size check covers both pairs, string header, payload and final padding.
    unsafe {
        top.cast::<[usize; 8]>()
            .write(pair(0, base + 16 * 8, base + 8 * 8));
        top.add(8)
            .cast::<[usize; 8]>()
            .write(pair(8 * 8, smi(row.start), smi(row.end)));
        top.add(16).write(shapes.string_map);
        top.add(17).write(shapes.empty_hash | smi(row.len as u32));
        top.add(bytes / 8 - 1).write(0);
        top.add(18)
            .cast::<u8>()
            .copy_from_nonoverlapping(key.as_ptr(), key.len());
    }
    bytes
}

// For versions, each intermediate value is a rooted local handle. A nested
// conversion may trigger GC before its containing object can be allocated.
type Handle = sys::napi_value;
type Writer = *mut c_void;

unsafe extern "C" {
    fn transfer_versions(data: *const c_void, direct: bool, counts: *mut u32) -> Handle;
    fn version_string(writer: Writer, bytes: *const u8, len: usize) -> Handle;
    fn version_number(n: u32) -> Handle;
    fn version_boolean(b: bool) -> Handle;
    fn version_array(writer: Writer, items: *const Handle, len: usize) -> Handle;
    fn version_record(
        writer: Writer,
        kind: u32,
        names: *const c_char,
        fields: *const Handle,
        len: usize,
    ) -> Handle;
    fn version_map() -> Handle;
    fn version_set(map: Handle, key: *const u8, len: usize, value: Handle) -> bool;
}

thread_local! {
    static VERSION_COUNTS: Cell<[u32; 6]> = const { Cell::new([0; 6]) };
}

#[napi]
pub fn version_counts() -> Vec<u32> {
    VERSION_COUNTS.get().to_vec()
}

#[napi]
impl<'a> Package<'a> {
    #[napi]
    pub fn versions_v8<'env>(&self, env: &'env Env, direct: bool) -> Result<Unknown<'env>> {
        check_node(env)?;
        let versions = self.versions()?;
        let mut counts = [0; 6];
        // SAFETY: the C++ bridge runs synchronously inside this handle scope.
        // It borrows the map and the six counters only during the call.
        let result = unsafe {
            transfer_versions(
                std::ptr::from_ref(&versions).cast(),
                direct,
                counts.as_mut_ptr(),
            )
        };
        if result.is_null() {
            return Err(Error::from_reason(
                "V8 could not create the versions object",
            ));
        }
        VERSION_COUNTS.set(counts);
        Ok(unsafe { Unknown::from_raw_unchecked(env.raw(), result) })
    }
}

#[no_mangle]
unsafe extern "C" fn write_versions(writer: Writer, data: *const c_void) -> Handle {
    let versions = unsafe { &*data.cast::<HashMap<String, Version>>() };
    versions.emit(writer)
}

// No handle or writer escapes the call to write_versions. A null handle
// propagates allocation failure. Absent optional fields consume no JS slot.
trait Emit {
    fn emit(&self, writer: Writer) -> Handle;
}

impl Emit for String {
    fn emit(&self, writer: Writer) -> Handle {
        unsafe { version_string(writer, self.as_ptr(), self.len()) }
    }
}
impl Emit for u32 {
    fn emit(&self, _: Writer) -> Handle {
        unsafe { version_number(*self) }
    }
}
impl Emit for bool {
    fn emit(&self, _: Writer) -> Handle {
        unsafe { version_boolean(*self) }
    }
}
impl<T: Emit> Emit for Vec<T> {
    fn emit(&self, writer: Writer) -> Handle {
        let items: Vec<_> = self.iter().map(|v| v.emit(writer)).collect();
        unsafe { version_array(writer, items.as_ptr(), items.len()) }
    }
}
impl<T: Emit> Emit for HashMap<String, T> {
    fn emit(&self, writer: Writer) -> Handle {
        // Version names and script names are dynamic. V8 installs these
        // properties, including the normal write barriers.
        let map = unsafe { version_map() };
        for (key, value) in self {
            let item = value.emit(writer);
            if item.is_null() || !unsafe { version_set(map, key.as_ptr(), key.len(), item) } {
                return std::ptr::null_mut();
            }
        }
        map
    }
}

// Each record kind has a fixed set of possible property names. Only pass
// trusted, static names to the template builder, never user-provided keys.
macro_rules! record {
    ($kind:literal, $ty:ident { $($field:ident => $name:ident),+ $(,)? }) => {
        impl Emit for $ty {
            fn emit(&self, writer: Writer) -> Handle {
                let Self { $($field),+ } = self;
                let names = concat!($(stringify!($name), "\0",)+);
                let fields = [$(match $field {
                    None => std::ptr::null_mut(),
                    Some(value) => {
                        let item = value.emit(writer);
                        if item.is_null() { return item; }
                        item
                    }
                }),+];
                unsafe { version_record(writer, $kind, names.as_ptr().cast(), fields.as_ptr(), fields.len()) }
            }
        }
    };
}

record!(1, Version {
    name => name, version => version, maintainers => maintainers, dist => dist,
    funding => funding, scripts => scripts, npm_user => npmUser, description => description,
    has_shrinkwrap => hasShrinkwrap, os => os, cpu => cpu, libc => libc,
});
record!(2, Dist {
    tarball => tarball, shasum => shasum, integrity => integrity, file_count => fileCount,
    unpacked_size => unpackedSize, signatures => signatures, attestations => attestations,
});
record!(3, Human { name => name, email => email, url => url });
record!(4, Signature { sig => sig, keyid => keyid });
record!(5, Attestation { url => url, provenance => provenance });
record!(6, Provenance { predicate_type => predicateType });

// Each call gets fresh young-generation space and current handle values.
// Nothing in these functions allocates or enters V8 before publication.
#[no_mangle]
unsafe extern "C" fn write_ascii(
    top: *mut usize,
    shapes: &Shapes,
    bytes: *const u8,
    len: usize,
) -> bool {
    let text = unsafe { std::slice::from_raw_parts(bytes, len) };
    if !text.is_ascii() {
        return false;
    }
    // C++ reserves 2 header words and ceil(len / 8) payload words.
    unsafe {
        top.write(shapes.string_map);
        top.add(1).write(shapes.empty_hash | (len << 32));
        top.add(1 + len.div_ceil(8)).write(0);
        top.add(2).cast::<u8>().copy_from_nonoverlapping(bytes, len);
    }
    true
}

#[no_mangle]
unsafe extern "C" fn write_array(
    top: *mut usize,
    shapes: &Shapes,
    items: *const usize,
    len: usize,
) {
    let length = len << 32;
    let elements = top as usize + 4 * 8 + 1;
    // C++ reserves 4 JSArray words, 2 FixedArray words and len elements.
    unsafe {
        top.cast::<[usize; 6]>().write([
            shapes.array_map,
            shapes.properties,
            elements,
            length,
            shapes.fixed_map,
            length,
        ]);
        top.add(6).copy_from_nonoverlapping(items, len);
    }
}

#[no_mangle]
unsafe extern "C" fn write_record(
    top: *mut usize,
    header: *const usize,
    fields: *const usize,
    len: usize,
) {
    // Only a verified, fully in-object layout reaches here. The template
    // supplies the map and the canonical empty property and element stores.
    unsafe {
        top.copy_from_nonoverlapping(header, 3);
        top.add(3).copy_from_nonoverlapping(fields, len);
    }
}
