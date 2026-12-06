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
    if len > u32::MAX as usize {
        return Err(napi::Error::new(
            Status::InvalidArg,
            format!(
                "byte positions are 32-bit, so the document must not exceed {} bytes",
                u32::MAX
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
        Err(e) if e.is_not_found() => Ok(SetPropertyPositionResult {
            kind: SetPropertyKind::ParentNotFound,
            previous: None,
            start: 0,
            end: 0,
        }),
        Err(e) => Err(napi::Error::new(Status::InvalidArg, e.to_string())),
    }
}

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

    let mut has_previous = false;
    let mut has_next = false;
    let mut found_position: Option<(u32, u32)> = None;
    // { "foo": "bar" }
    //  ^
    //  start
    let mut start = get_value_position(data, &parent).0 + 1;

    // Reuse the parent validation performed by get().
    for (key, value) in parent.into_object_iter().into_iter().flatten().flatten() {
        let (_, end) = get_value_position(data, &value);

        if key == delete_property.as_str() {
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
        return Ok(NOT_FOUND_RESULT);
    };

    // has previous: delete from middle
    if has_previous {
        return Ok(DeletePropertyPositionResult {
            kind: DeletePropertyKind::FoundAtMiddle,
            start,
            end,
        });
    }

    // has next: delete from start, include trailing comma
    if has_next {
        // move end to the nearest position of the trailing comma
        // { "baz": "qux"      , "next": "next" }
        //  ^           ^
        //  start,      end
        //                     ^
        //                     new_end
        let new_end = data[end as usize..]
            .iter()
            .position(|&b| b == b',')
            .ok_or_else(|| {
                napi::Error::new(
                    Status::InvalidArg,
                    "Invalid JSON format, trailing comma not found",
                )
            })?;

        return Ok(DeletePropertyPositionResult {
            kind: DeletePropertyKind::FoundAtStart,
            start,
            end: end + new_end as u32 + 1,
        });
    }

    // only one property
    Ok(DeletePropertyPositionResult {
        kind: DeletePropertyKind::FoundAndOnlyOne,
        start,
        end,
    })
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

/// Callers check `check_position_range` first, so the offsets fit in `u32`.
pub(crate) fn get_value_position(data: &[u8], value: &LazyValue) -> (u32, u32) {
    // Lazy iterators can include trailing whitespace when skipping numbers.
    let raw = value.as_raw_str().trim_end_matches([' ', '\t', '\r', '\n']);
    let offset = raw.as_ptr() as usize - data.as_ptr() as usize;
    (offset as u32, (offset + raw.len()) as u32)
}

// ─── Fast paths ──────────────────────────────────────────────────────
//
// sonic-rs `get` validates every entry it passes on the way to the target,
// one value at a time. The fast paths below locate the same entries with the
// structural scanner and validate them with `Spans`, in parallel for large
// documents. They validate at least what the sonic-rs path validates, and
// return `None` for anything unusual (a non-object on the path, invalid
// JSON), so the callers fall back to the sonic-rs path and its exact errors.

/// Walks `keys` from the root object. Returns `Ok(start)` of the value at
/// the end of the path, or `Err(level)` when the key at `level` is missing.
/// Every entry passed on the way is added to `spans`.
fn walk(
    data: &[u8],
    keys: &[String],
    spans: &mut Spans,
) -> Option<std::result::Result<usize, usize>> {
    let mut pos = scan::skip_ws(data, 0);
    for (level, key) in keys.iter().enumerate() {
        let mut scanner = ObjectScanner::new(data, pos)?;
        loop {
            let Some((key_start, key_end, start)) = scanner.next_key().ok()? else {
                return Some(Err(level));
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
    Some(Ok(pos))
}

/// `Some(None)` when the path is missing, `Some(Some(span))` when found.
fn fast_get(data: &[u8], paths: &[String]) -> Option<Option<(u32, u32)>> {
    if data.len() > index::MAX_INDEXED_BYTES {
        return None;
    }
    let mut spans = Spans::default();
    match walk(data, paths, &mut spans)? {
        Err(_) => spans.validate(data).then_some(None),
        Ok(start) => {
            let end = spans.skip_value(data, start)?;
            spans
                .validate(data)
                .then_some(Some((start as u32, end as u32)))
        }
    }
}

fn fast_set_property_position(data: &[u8], paths: &[String]) -> Option<SetPropertyPositionResult> {
    if data.len() > index::MAX_INDEXED_BYTES {
        return None;
    }
    let (parents, property) = paths.split_at(paths.len() - 1);
    let property = &property[0];
    let mut spans = Spans::default();
    let parent = match walk(data, parents, &mut spans)? {
        Ok(parent) => parent,
        Err(_) => {
            return spans.validate(data).then_some(SetPropertyPositionResult {
                kind: SetPropertyKind::ParentNotFound,
                previous: None,
                start: 0,
                end: 0,
            })
        }
    };

    let (entries, matched, end) = scan_parent(data, parent, property)?;
    let prefix = matched.map_or(entries.len(), |i| i + 1);
    spans.push_entries(&entries[..prefix]);
    if !spans.validate(data) {
        return None;
    }
    if let Some(i) = matched {
        // update existing property
        return Some(SetPropertyPositionResult {
            kind: SetPropertyKind::Update,
            previous: None,
            start: entries[i].start,
            end: entries[i].end,
        });
    }

    // add property to the end of the parent, before its "}"
    let start = end? as u32 - 1;
    let previous = match entries.last() {
        Some(last) => {
            let (key_start, key_end) = (last.key_start as usize, last.key_end as usize);
            Some(match index::decode_key(data, key_start, key_end)? {
                Some(key) => key.into_string(),
                None => String::from_utf8(data[key_start + 1..key_end - 1].to_vec()).ok()?,
            })
        }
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

/// Scans the entries of the parent object at `parent` until the first entry
/// with `property`. Returns the scanned entries, the index of the match, and
/// the end of the object when it was scanned to its end.
fn scan_parent(
    data: &[u8],
    parent: usize,
    property: &str,
) -> Option<(Vec<RawEntry>, Option<usize>, Option<usize>)> {
    let mut scanner = ObjectScanner::new(data, parent)?;
    let mut entries = Vec::new();
    let large = data.len() - parent > scan::PARALLEL_SCAN_BYTES;
    while let Some(entry) = scanner.next_entry().ok()? {
        entries.push(entry);
        let (key_start, key_end) = (entry.key_start as usize, entry.key_end as usize);
        if index::key_matches(data, key_start, key_end, property)? {
            let matched = entries.len() - 1;
            return Some((entries, Some(matched), None));
        }
        if large && entry.end as usize - parent > SEQUENTIAL_PARENT_BYTES {
            let (entries, end) = scan::scan_object_par(data, parent)?;
            let mut matched = None;
            for (i, entry) in entries.iter().enumerate() {
                let (key_start, key_end) = (entry.key_start as usize, entry.key_end as usize);
                if index::key_matches(data, key_start, key_end, property)? {
                    matched = Some(i);
                    break;
                }
            }
            return Some((entries, matched, Some(end)));
        }
    }
    Some((entries, None, scanner.end))
}

fn fast_delete_property_position(
    data: &[u8],
    paths: &[String],
) -> Option<DeletePropertyPositionResult> {
    if data.len() > index::MAX_INDEXED_BYTES {
        return None;
    }
    let (parents, property) = paths.split_at(paths.len() - 1);
    let property = &property[0];
    let mut spans = Spans::default();
    let parent = match walk(data, parents, &mut spans)? {
        Ok(parent) => parent,
        Err(_) => return spans.validate(data).then_some(NOT_FOUND_RESULT),
    };

    let (entries, _) = scan::scan_object_auto(data, parent)?;
    spans.push_entries(&entries);
    if !spans.validate(data) {
        return None;
    }

    // Same walk as `detect_delete_property_position`.
    let mut has_previous = false;
    let mut has_next = false;
    let mut found_position: Option<(u32, u32)> = None;
    let mut start = parent as u32 + 1;
    for entry in &entries {
        let end = entry.end;
        if index::key_matches(
            data,
            entry.key_start as usize,
            entry.key_end as usize,
            property,
        )? {
            found_position = Some((start, end));
            if has_previous {
                break;
            }
        } else if found_position.is_none() {
            has_previous = true;
        } else {
            has_next = true;
            break;
        }
        start = end;
    }

    let Some((start, end)) = found_position else {
        return Some(NOT_FOUND_RESULT);
    };
    if has_previous {
        return Some(DeletePropertyPositionResult {
            kind: DeletePropertyKind::FoundAtMiddle,
            start,
            end,
        });
    }
    if has_next {
        let new_end = memchr::memchr(b',', &data[end as usize..])?;
        return Some(DeletePropertyPositionResult {
            kind: DeletePropertyKind::FoundAtStart,
            start,
            end: end + new_end as u32 + 1,
        });
    }
    Some(DeletePropertyPositionResult {
        kind: DeletePropertyKind::FoundAndOnlyOne,
        start,
        end,
    })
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
