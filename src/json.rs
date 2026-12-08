use napi::bindgen_prelude::*;
use napi_derive::napi;
use sonic_rs::{get, JsonValueTrait, LazyValue, PointerNode};

use crate::index::{self, Spans};
use crate::scan::{self, ObjectScanner, RawEntry};

#[derive(Debug)]
#[napi(string_enum)]
pub enum SetPropertyKind {
    Add,
    Update,
    /// the parent property is not found, should add the parent property first
    ParentNotFound,
    /// the parent property is not an object, can't add new property to it, need to remove it first
    ParentNotObject,
}

#[derive(Debug)]
#[napi(object)]
pub struct SetPropertyPositionResult {
    pub kind: SetPropertyKind,
    /// the previous property name if the property is `Add` kind
    /// if the parent object doesn't have any property, the previous property name is `None`
    pub previous: Option<String>,
    pub start: u32,
    pub end: u32,
}

/// Build pointers from string paths without cloning - returns references into the original strings
#[inline]
pub(crate) fn build_pointers(paths: &[String]) -> Vec<PointerNode> {
    paths.iter().map(|p| p.as_str().into()).collect()
}

/// Byte positions cross to JavaScript as `u32`, so the APIs that return them
/// reject longer documents instead of returning truncated offsets.
#[inline]
pub(crate) fn check_position_range(len: usize) -> Result<()> {
    if len > scan::MAX_INDEXED_BYTES {
        return Err(napi::Error::new(
            Status::InvalidArg,
            format!(
                "byte positions are 32-bit, so the document must not exceed {} bytes",
                scan::MAX_INDEXED_BYTES
            ),
        ));
    }
    Ok(())
}

#[inline]
pub(crate) fn check_paths(paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Err(napi::Error::new(
            Status::InvalidArg,
            "paths should not be empty array".to_string(),
        ));
    }
    Ok(())
}

#[napi]
pub fn detect_set_property_position(
    data: &[u8],
    paths: Vec<String>,
) -> Result<SetPropertyPositionResult> {
    check_paths(&paths)?;
    check_position_range(data.len())?;
    if let Some(result) = fast_set_property_position(data, &paths) {
        return Ok(result);
    }
    let pointers = build_pointers(&paths);

    // Try to get the property directly first
    match get(data, &pointers) {
        Ok(value) => {
            // update existing property
            let (start, end) = get_value_position(data, &value);
            return Ok(SetPropertyPositionResult {
                kind: SetPropertyKind::Update,
                previous: None,
                start,
                end,
            });
        }
        Err(e) if e.is_not_found() => {
            // Property not found, continue to find parent
        }
        Err(e) => return Err(napi::Error::new(Status::InvalidArg, e.to_string())),
    }

    // Property not found, try to find the parent
    let parent_pointers = build_pointers(&paths[..paths.len() - 1]);
    match get(data, &parent_pointers) {
        Ok(value) => {
            if !value.is_object() {
                return Ok(SetPropertyPositionResult {
                    kind: SetPropertyKind::ParentNotObject,
                    previous: None,
                    start: 0,
                    end: 0,
                });
            }

            // add property to the end of the parent
            let (_, parent_end) = get_value_position(data, &value);
            // the start position of the new property is the `end position - 1` of the parent ("}" character)
            let start = parent_end - 1;
            // try to find the last property of the parent
            let previous = value
                .into_object_iter()
                .into_iter()
                .flatten()
                .flatten()
                .last()
                .map(|(key, _)| key.to_string());

            Ok(SetPropertyPositionResult {
                kind: SetPropertyKind::Add,
                previous,
                start,
                end: start,
            })
        }
        Err(e) if e.is_not_found() => Ok(PARENT_NOT_FOUND_RESULT),
        Err(e) => Err(napi::Error::new(Status::InvalidArg, e.to_string())),
    }
}

const PARENT_NOT_FOUND_RESULT: SetPropertyPositionResult = SetPropertyPositionResult {
    kind: SetPropertyKind::ParentNotFound,
    previous: None,
    start: 0,
    end: 0,
};

#[derive(Debug)]
#[napi(string_enum)]
pub enum DeletePropertyKind {
    /// only one property in the object
    FoundAndOnlyOne,
    /// found at the start of the object
    FoundAtStart,
    /// found at the middle of the object
    FoundAtMiddle,
    NotFound,
}

#[derive(Debug)]
#[napi(object)]
pub struct DeletePropertyPositionResult {
    pub kind: DeletePropertyKind,
    pub start: u32,
    pub end: u32,
}

const NOT_FOUND_RESULT: DeletePropertyPositionResult = DeletePropertyPositionResult {
    kind: DeletePropertyKind::NotFound,
    start: 0,
    end: 0,
};

#[napi]
pub fn detect_delete_property_position(
    data: &[u8],
    paths: Vec<String>,
) -> Result<DeletePropertyPositionResult> {
    check_paths(&paths)?;
    check_position_range(data.len())?;
    if let Some(result) = fast_delete_property_position(data, &paths) {
        return Ok(result);
    }
    let pointers = build_pointers(&paths);

    // fast path: check if property exists
    if let Err(e) = get(data, &pointers) {
        return if e.is_not_found() {
            Ok(NOT_FOUND_RESULT)
        } else {
            Err(napi::Error::new(Status::InvalidArg, e.to_string()))
        };
    }

    // find parent
    let parent_pointers = build_pointers(&paths[..paths.len() - 1]);
    let delete_property = &paths[paths.len() - 1];

    let parent = match get(data, &parent_pointers) {
        Ok(p) => p,
        Err(e) if e.is_not_found() => return Ok(NOT_FOUND_RESULT),
        Err(e) => return Err(napi::Error::new(Status::InvalidArg, e.to_string())),
    };

    // Reuse the parent validation performed by get().
    let start = get_value_position(data, &parent).0 + 1;
    let entries = parent
        .into_object_iter()
        .into_iter()
        .flatten()
        .flatten()
        .map(|(key, value)| {
            let matches = key == delete_property.as_str();
            Some((matches, get_value_position(data, &value).1))
        });
    locate_delete(data, start, entries).ok_or_else(|| {
        napi::Error::new(
            Status::InvalidArg,
            "Invalid JSON format, trailing comma not found",
        )
    })
}

/// Locates the property to delete among the entries of one object, given in
/// order as `(key matches, value end)`, with `start` just after the `{`.
/// Returns `None` when an entry is `None`, or when no comma follows a
/// property deleted from the start.
fn locate_delete(
    data: &[u8],
    mut start: u32,
    entries: impl IntoIterator<Item = Option<(bool, u32)>>,
) -> Option<DeletePropertyPositionResult> {
    let mut has_previous = false;
    let mut has_next = false;
    let mut found_position: Option<(u32, u32)> = None;
    for entry in entries {
        let (matches, end) = entry?;
        if matches {
            // found the property
            // { "foo": "bar", "baz": "qux", "next": "next" }
            //               ^            ^
            //               start        end
            found_position = Some((start, end));
            if has_previous {
                break;
            }
        } else if found_position.is_none() {
            // { "foo": "bar", "baz": "qux", "next": "next" }
            //  ^           ^
            //  start,      end
            has_previous = true;
        } else {
            has_next = true;
            // { "baz": "qux", "next": "next" }
            //               ^              ^
            //               start          end
            break;
        }
        start = end;
    }

    let Some((start, end)) = found_position else {
        return Some(NOT_FOUND_RESULT);
    };
    let (kind, end) = if has_previous {
        // delete from the middle
        (DeletePropertyKind::FoundAtMiddle, end)
    } else if has_next {
        // delete from the start, through the trailing comma
        // { "baz": "qux"      , "next": "next" }
        //  ^           ^      ^
        //  start       end    new end
        let comma = memchr::memchr(b',', &data[end as usize..])?;
        (DeletePropertyKind::FoundAtStart, end + comma as u32 + 1)
    } else {
        (DeletePropertyKind::FoundAndOnlyOne, end)
    };
    Some(DeletePropertyPositionResult { kind, start, end })
}

#[napi]
pub fn has_in(data: &[u8], paths: Vec<String>) -> Result<bool> {
    check_paths(&paths)?;
    if let Some(found) = fast_get(data, &paths) {
        return Ok(found.is_some());
    }
    let pointers = build_pointers(&paths);
    match get(data, &pointers) {
        Ok(_) => Ok(true),
        Err(e) if e.is_not_found() => Ok(false),
        Err(e) => Err(napi::Error::new(Status::InvalidArg, e.to_string())),
    }
}

#[derive(Debug)]
#[napi(object)]
pub struct GetInResult {
    pub start: u32,
    pub end: u32,
}

#[napi]
pub fn get_in(data: &[u8], paths: Vec<String>) -> Result<Option<GetInResult>> {
    check_paths(&paths)?;
    check_position_range(data.len())?;
    if let Some(found) = fast_get(data, &paths) {
        return Ok(found.map(|(start, end)| GetInResult { start, end }));
    }
    let pointers = build_pointers(&paths);
    match get(data, &pointers) {
        Ok(value) => {
            let (start, end) = get_value_position(data, &value);
            Ok(Some(GetInResult { start, end }))
        }
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(napi::Error::new(Status::InvalidArg, e.to_string())),
    }
}

/// `index::lazy_position` for JavaScript. Callers check
/// `check_position_range` first, so the offsets fit in `u32`.
pub(crate) fn get_value_position(data: &[u8], value: &LazyValue) -> (u32, u32) {
    let (start, end) = index::lazy_position(data, value);
    (start as u32, end as u32)
}

// ─── Fast paths ──────────────────────────────────────────────────────
//
// sonic-rs `get` validates every entry it passes on the way to the target,
// one value at a time. The fast paths below locate the same entries with the
// structural scanner and validate them with `Spans`, in parallel for large
// documents. They validate at least what the sonic-rs path validates, and
// return `None` for anything unusual (a non-object on the path, invalid
// JSON), so the callers fall back to the sonic-rs path and its exact errors.

/// Walks `keys` from the root object. Returns `Some(start)` of the value at
/// the end of the path, or `None` when a key is missing. Every entry passed
/// on the way is added to `spans`.
fn walk(data: &[u8], keys: &[String], spans: &mut Spans) -> Option<Option<usize>> {
    let mut pos = scan::skip_ws(data, 0);
    for key in keys {
        let mut scanner = ObjectScanner::new(data, pos)?;
        loop {
            let Some((key_start, key_end, start)) = scanner.next_key().ok()? else {
                return Some(None);
            };
            spans.push(key_start, key_end);
            if index::key_matches(data, key_start, key_end, key)? {
                pos = start;
                break;
            }
            let end = spans.skip_value(data, start)?;
            scanner.finish_value(end).ok()?;
        }
    }
    Some(Some(pos))
}

/// `Some(None)` when the path is missing, `Some(Some(span))` when found.
fn fast_get(data: &[u8], paths: &[String]) -> Option<Option<(u32, u32)>> {
    let mut spans = Spans::default();
    match walk(data, paths, &mut spans)? {
        None => spans.validate(data).then_some(None),
        Some(start) => {
            let end = spans.skip_value(data, start)?;
            spans
                .validate(data)
                .then_some(Some((start as u32, end as u32)))
        }
    }
}

fn fast_set_property_position(data: &[u8], paths: &[String]) -> Option<SetPropertyPositionResult> {
    let (property, parents) = paths.split_last()?;
    let mut spans = Spans::default();
    let Some(parent) = walk(data, parents, &mut spans)? else {
        return spans.validate(data).then_some(PARENT_NOT_FOUND_RESULT);
    };

    let (entries, scanned) = scan_parent(data, parent, property)?;
    spans.push_entries(&entries);
    if !spans.validate(data) {
        return None;
    }
    let end = match scanned {
        Scanned::Matched => {
            // update existing property
            let entry = entries.last()?;
            return Some(SetPropertyPositionResult {
                kind: SetPropertyKind::Update,
                previous: None,
                start: entry.start,
                end: entry.end,
            });
        }
        Scanned::Closed(end) => end,
    };

    // add property to the end of the parent, before its "}"
    let start = end as u32 - 1;
    let previous = match entries.last() {
        Some(last) => Some(index::decode_str(
            &data[last.key_start as usize..last.key_end as usize],
        )?),
        None => None,
    };
    Some(SetPropertyPositionResult {
        kind: SetPropertyKind::Add,
        previous,
        start,
        end: start,
    })
}

/// Bytes scanned sequentially in a parent object before switching to the
/// parallel scanner, so that an early match stays cheap.
const SEQUENTIAL_PARENT_BYTES: usize = 1024 * 1024;

/// How `scan_parent` stopped.
enum Scanned {
    /// The last entry has the property.
    Matched,
    /// No entry has it; holds the index after the `}`.
    Closed(usize),
}

#[inline]
fn entry_matches(data: &[u8], entry: &RawEntry, key: &str) -> Option<bool> {
    index::key_matches(data, entry.key_start as usize, entry.key_end as usize, key)
}

/// Scans the entries of the parent object at `parent` through the first
/// entry with `property`.
fn scan_parent(data: &[u8], parent: usize, property: &str) -> Option<(Vec<RawEntry>, Scanned)> {
    let mut scanner = ObjectScanner::new(data, parent)?;
    let mut entries = Vec::new();
    // With one thread, `scan_object_par` would rescan the parent to its end
    // without stopping at a match, so the scan continues here instead.
    let large = data.len() - parent > scan::PARALLEL_SCAN_BYTES && rayon::current_num_threads() > 1;
    while let Some(entry) = scanner.next_entry().ok()? {
        entries.push(entry);
        if entry_matches(data, &entry, property)? {
            return Some((entries, Scanned::Matched));
        }
        if large && entry.end as usize - parent > SEQUENTIAL_PARENT_BYTES {
            let (mut entries, end) = scan::scan_object_par(data, parent)?;
            for (i, entry) in entries.iter().enumerate() {
                if entry_matches(data, entry, property)? {
                    entries.truncate(i + 1);
                    return Some((entries, Scanned::Matched));
                }
            }
            return Some((entries, Scanned::Closed(end)));
        }
    }
    Some((entries, Scanned::Closed(scanner.end?)))
}

fn fast_delete_property_position(
    data: &[u8],
    paths: &[String],
) -> Option<DeletePropertyPositionResult> {
    let (property, parents) = paths.split_last()?;
    let mut spans = Spans::default();
    let Some(parent) = walk(data, parents, &mut spans)? else {
        return spans.validate(data).then_some(NOT_FOUND_RESULT);
    };

    let (entries, _) = scan::scan_object_auto(data, parent)?;
    spans.push_entries(&entries);
    if !spans.validate(data) {
        return None;
    }
    let entries = entries
        .iter()
        .map(|entry| Some((entry_matches(data, entry, property)?, entry.end)));
    locate_delete(data, parent as u32 + 1, entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_positions_past_u32() {
        assert!(check_position_range(u32::MAX as usize).is_ok());
        let error = check_position_range(u32::MAX as usize + 1).unwrap_err();
        assert_eq!(error.status, Status::InvalidArg);
    }
}
