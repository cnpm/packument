// Compiled only in the benchmark's private copy of the addon.
use crate::Package;
use napi::{bindgen_prelude::*, sys};
use napi_derive::napi;
use std::cell::Cell;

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

#[napi]
impl<'a> Package<'a> {
    #[napi]
    pub fn diff_v8<'env>(
        &self,
        env: &'env Env,
        keys: Vec<String>,
        direct: bool,
    ) -> Result<Object<'env>> {
        let version = env.get_node_version()?;
        if (version.major, version.minor, version.patch) != (26, 15, 0) {
            return Err(Error::from_reason(
                "The transfer benchmark requires Node 26.15.0",
            ));
        }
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
