//! Validated index of a packument document.
//!
//! The constructor of `Package` validates the whole document, as it always
//! has. Instead of one sequential sonic-rs pass, the fast path:
//!
//! 1. scans the root object and the `versions` object with the SIMD
//!    structural scanner, checking the glue between entries strictly;
//! 2. validates every key and value span with sonic-rs, in parallel for
//!    large documents.
//!
//! A JSON document is valid exactly when its glue is valid and every key and
//! value inside it is valid, so the result matches a full validation. The
//! entry spans are kept as an index, which turns later lookups into slice
//! reads. When the fast path rejects the input, `Doc::build` reruns the
//! original sonic-rs code path, which also produces the original error.

use rayon::prelude::*;
use serde::de::IgnoredAny;
use sonic_rs::{JsonValueTrait, LazyValue};

use crate::scan::{self, ObjectScanner, RawEntry};

/// Waking the rayon pool costs more than it saves below a few hundred
/// kilobytes, and a single thread gains nothing from the split.
const PARALLEL_THRESHOLD: usize = 512 * 1024;

#[inline]
fn pays_to_parallelize(bytes: usize) -> bool {
    bytes >= PARALLEL_THRESHOLD && rayon::current_num_threads() > 1
}

/// Whether `Package::new` should validate through the index. Otherwise one
/// sonic-rs pass validates the document, and the index is built on first use.
pub(crate) fn validate_in_parallel(len: usize) -> bool {
    len <= scan::MAX_INDEXED_BYTES && pays_to_parallelize(len)
}
/// Bytes per rayon task.
const BATCH_BYTES: usize = 64 * 1024;

#[inline]
fn is_valid_json(bytes: &[u8]) -> bool {
    sonic_rs::from_slice::<IgnoredAny>(bytes).is_ok()
}

thread_local! {
    static OBJECT_BUFFER: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Validates `"k1": v1, "k2": v2` (consecutive object entries) by wrapping a
/// copy in braces, so that one sonic-rs call covers many small entries.
fn is_valid_entries(bytes: &[u8]) -> bool {
    OBJECT_BUFFER.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        buffer.clear();
        buffer.reserve(bytes.len() + 2);
        buffer.push(b'{');
        buffer.extend_from_slice(bytes);
        buffer.push(b'}');
        is_valid_json(&buffer)
    })
}

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    end: u32,
    /// The span holds consecutive object entries rather than one value.
    entries: bool,
}

impl Span {
    #[inline]
    fn is_valid(&self, data: &[u8]) -> bool {
        let bytes = &data[self.start as usize..self.end as usize];
        if self.entries {
            is_valid_entries(bytes)
        } else {
            is_valid_json(bytes)
        }
    }
}

/// Spans of the document that must all be valid JSON.
pub(crate) struct Spans {
    spans: Vec<Span>,
    bytes: usize,
    /// False when the document is already validated.
    enabled: bool,
}

impl Default for Spans {
    fn default() -> Self {
        Spans {
            spans: Vec::new(),
            bytes: 0,
            enabled: true,
        }
    }
}

impl Spans {
    fn disabled() -> Self {
        Spans {
            enabled: false,
            ..Spans::default()
        }
    }

    #[inline]
    fn push_span(&mut self, start: usize, end: usize, entries: bool) {
        if self.enabled {
            self.spans.push(Span {
                start: start as u32,
                end: end as u32,
                entries,
            });
            self.bytes += end - start;
        }
    }

    /// Adds one JSON value (or key).
    #[inline]
    pub(crate) fn push(&mut self, start: usize, end: usize) {
        self.push_span(start, end, false);
    }

    /// Skips the value at `start` and adds it. Returns the end of the value.
    /// Large objects are split into entries, so that both the scan and the
    /// validation run in parallel.
    pub(crate) fn skip_value(&mut self, data: &[u8], start: usize) -> Option<usize> {
        let end = match scan::extent(data, start) {
            scan::Extent::Large => {
                let (entries, end) = scan::scan_object_par(data, start)?;
                self.push_entries(&entries);
                return Some(end);
            }
            scan::Extent::Ends(end) => end,
            scan::Extent::Small => scan::skip_value(data, start)?,
        };
        self.push(start, end);
        Some(end)
    }

    /// Adds consecutive entries of one object, grouped into runs of less than
    /// `BATCH_BYTES`. The separators between runs are whitespace and one
    /// comma, and the separator between a key and its value is whitespace
    /// and one colon, which the scanners guarantee.
    pub(crate) fn push_entries(&mut self, entries: &[RawEntry]) {
        if !self.enabled {
            return;
        }
        let mut run: Option<(usize, usize)> = None;
        for entry in entries {
            let (key_start, start, end) = (
                entry.key_start as usize,
                entry.start as usize,
                entry.end as usize,
            );
            // A run is copied into `OBJECT_BUFFER`, which keeps its capacity,
            // so a run ends before it reaches `BATCH_BYTES`, separators
            // included, and a large entry is validated in place.
            if run.is_some_and(|(first, _)| end - first >= BATCH_BYTES) {
                let (first, last) = run.take().unwrap();
                self.push_span(first, last, true);
            }
            if end - key_start >= BATCH_BYTES {
                self.push(key_start, entry.key_end as usize);
                self.push(start, end);
                continue;
            }
            run = Some((run.map_or(key_start, |(first, _)| first), end));
        }
        if let Some((first, last)) = run {
            self.push_span(first, last, true);
        }
    }

    /// Returns true when every span is valid.
    pub(crate) fn validate(&self, data: &[u8]) -> bool {
        if !pays_to_parallelize(self.bytes) {
            return self.spans.iter().all(|span| span.is_valid(data));
        }
        let mut windows = Vec::new();
        let (mut first, mut acc) = (0, 0);
        for (i, span) in self.spans.iter().enumerate() {
            acc += (span.end - span.start) as usize;
            if acc >= BATCH_BYTES {
                windows.push((first, i + 1));
                (first, acc) = (i + 1, 0);
            }
        }
        if first < self.spans.len() {
            windows.push((first, self.spans.len()));
        }
        // Start the largest tasks first, so that a large span does not run
        // alone at the end.
        windows.sort_unstable_by_key(|&(a, b)| {
            std::cmp::Reverse(self.spans[b - 1].end - self.spans[a].start)
        });
        windows
            .par_iter()
            .all(|&(a, b)| self.spans[a..b].iter().all(|span| span.is_valid(data)))
    }
}

/// Decodes the key of a scanned entry: `Some(None)` when the raw bytes are
/// the key, `Some(Some(key))` when it had escapes, `None` when it is invalid.
#[inline]
pub(crate) fn decode_key(
    data: &[u8],
    key_start: usize,
    key_end: usize,
) -> Option<Option<Box<str>>> {
    let inner = &data[key_start + 1..key_end - 1];
    if memchr::memchr(b'\\', inner).is_none() {
        return Some(None);
    }
    let key: String = sonic_rs::from_slice(&data[key_start..key_end]).ok()?;
    Some(Some(key.into_boxed_str()))
}

/// Compares the key of a scanned entry with `key`. `None` when the key has
/// escapes that do not decode. Every compared key must be decoded: sonic-rs
/// skips escapes when it validates a span, so a lone surrogate in a key is
/// only caught here, as the sonic-rs path catches it while looking up keys.
#[inline]
pub(crate) fn key_matches(
    data: &[u8],
    key_start: usize,
    key_end: usize,
    key: &str,
) -> Option<bool> {
    Some(match decode_key(data, key_start, key_end)? {
        None => &data[key_start + 1..key_end - 1] == key.as_bytes(),
        Some(decoded) => *decoded == *key,
    })
}

/// An object entry of a validated document.
pub(crate) struct Entry {
    key_start: usize,
    key_end: usize,
    /// The decoded key when the raw key has escapes.
    decoded: Option<Box<str>>,
    pub start: usize,
    pub end: usize,
}

impl Entry {
    /// An entry whose key span includes its quotes.
    fn scanned(
        (key_start, key_end): (usize, usize),
        (start, end): (usize, usize),
        decoded: Option<Box<str>>,
    ) -> Self {
        Entry {
            key_start: key_start + 1,
            key_end: key_end - 1,
            decoded,
            start,
            end,
        }
    }

    fn from_raw(raw: &RawEntry, decoded: Option<Box<str>>) -> Self {
        let key = (raw.key_start as usize, raw.key_end as usize);
        Self::scanned(key, (raw.start as usize, raw.end as usize), decoded)
    }

    fn owned(key: &str, (start, end): (usize, usize)) -> Self {
        Entry {
            key_start: 0,
            key_end: 0,
            decoded: Some(key.into()),
            start,
            end,
        }
    }

    /// The decoded key bytes.
    #[inline]
    pub(crate) fn key<'a>(&'a self, data: &'a [u8]) -> &'a [u8] {
        match &self.decoded {
            Some(key) => key.as_bytes(),
            None => &data[self.key_start..self.key_end],
        }
    }

    #[inline]
    pub(crate) fn key_string(&self, data: &[u8]) -> String {
        String::from_utf8_lossy(self.key(data)).into_owned()
    }

    #[inline]
    pub(crate) fn value<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.start..self.end]
    }

    /// The value span as returned to JavaScript. Callers check
    /// `json::check_position_range` first, so the offsets fit in `u32`.
    #[inline]
    pub(crate) fn position(&self) -> (u32, u32) {
        (self.start as u32, self.end as u32)
    }
}

/// The value of the first `versions` key.
pub(crate) enum Versions {
    Absent,
    NotObject,
    Object(Vec<Entry>),
}

pub(crate) struct Doc {
    /// The root value span, without surrounding whitespace.
    pub root: (usize, usize),
    /// True when the root is an object and every key decoded, so `entries`
    /// and the version entries list every entry.
    pub complete: bool,
    /// Root entries in document order, duplicates included.
    pub entries: Vec<Entry>,
    pub versions: Versions,
}

impl Doc {
    /// Validates `data` and indexes it.
    pub(crate) fn build(data: &[u8]) -> sonic_rs::Result<Doc> {
        match Self::build_fast(data) {
            Some(doc) => Ok(doc),
            None => Self::build_slow(data),
        }
    }

    /// Indexes a document that has passed `sonic_rs::from_slice`.
    pub(crate) fn index_validated(data: &[u8]) -> Doc {
        Self::scan(data, &mut Spans::disabled())
            .or_else(|| Self::build_slow(data).ok())
            .unwrap_or(Doc {
                root: (0, 0),
                complete: false,
                entries: Vec::new(),
                versions: Versions::Absent,
            })
    }

    /// The first root entry with `key`.
    #[inline]
    pub(crate) fn get(&self, data: &[u8], key: &str) -> Option<&Entry> {
        find(&self.entries, data, key)
    }

    fn build_fast(data: &[u8]) -> Option<Doc> {
        let mut spans = Spans::default();
        let doc = Self::scan(data, &mut spans)?;
        spans.validate(data).then_some(doc)
    }

    /// Scans the root object and the `versions` object, adding every key and
    /// value to `spans`. Returns `None` when the structure is not a JSON
    /// object.
    fn scan(data: &[u8], spans: &mut Spans) -> Option<Doc> {
        let root_start = scan::skip_ws(data, 0);
        let mut scanner = ObjectScanner::new(data, root_start)?;
        let mut entries = Vec::with_capacity(32);
        let mut versions = Versions::Absent;
        while let Some((key_start, key_end, start)) = scanner.next_key().ok()? {
            let decoded = decode_key(data, key_start, key_end)?;
            let key = decoded
                .as_deref()
                .map_or(&data[key_start + 1..key_end - 1], str::as_bytes);
            spans.push(key_start, key_end);
            let end = if matches!(versions, Versions::Absent) && key == b"versions" {
                if data.get(start) == Some(&b'{') {
                    let (version_entries, end) = scan_versions(data, start, spans)?;
                    versions = Versions::Object(version_entries);
                    end
                } else {
                    versions = Versions::NotObject;
                    spans.skip_value(data, start)?
                }
            } else {
                spans.skip_value(data, start)?
            };
            scanner.finish_value(end).ok()?;
            entries.push(Entry::scanned((key_start, key_end), (start, end), decoded));
        }
        let root_end = scanner.end?;
        if scan::skip_ws(data, root_end) != data.len() {
            return None;
        }
        Some(Doc {
            root: (root_start, root_end),
            complete: true,
            entries,
            versions,
        })
    }

    /// The original code path: one sonic-rs validation pass, then lazy
    /// iteration. Used when the fast path rejects the input, so errors keep
    /// their original messages.
    fn build_slow(data: &[u8]) -> sonic_rs::Result<Doc> {
        let root: LazyValue = sonic_rs::from_slice(data)?;
        // A root string with escapes is copied out of `data`, so the span
        // comes from `data`, where only whitespace surrounds a valid root.
        let start = scan::skip_ws(data, 0);
        let end = data
            .iter()
            .rposition(|&b| !scan::is_ws(b))
            .map_or(start, |i| i + 1);
        let mut doc = Doc {
            root: (start, end),
            complete: root.is_object(),
            entries: Vec::new(),
            versions: Versions::Absent,
        };
        // Validation skips escapes, so a key can still fail to decode here.
        // The entries end at such a key, as lookups on the sonic-rs path do,
        // and `complete` records it.
        for item in root.into_object_iter().into_iter().flatten() {
            let Ok((key, value)) = item else {
                doc.complete = false;
                break;
            };
            doc.entries
                .push(Entry::owned(&key, lazy_position(data, &value)));
            if matches!(doc.versions, Versions::Absent) && key == "versions" {
                doc.versions = if value.is_object() {
                    let mut entries = Vec::new();
                    for item in value.into_object_iter().into_iter().flatten() {
                        let Ok((key, value)) = item else {
                            doc.complete = false;
                            break;
                        };
                        entries.push(Entry::owned(&key, lazy_position(data, &value)));
                    }
                    Versions::Object(entries)
                } else {
                    Versions::NotObject
                };
            }
        }
        Ok(doc)
    }
}

fn scan_versions(data: &[u8], start: usize, spans: &mut Spans) -> Option<(Vec<Entry>, usize)> {
    let (raw_entries, end) = scan::scan_object_auto(data, start)?;
    let mut entries = Vec::with_capacity(raw_entries.len());
    for raw in &raw_entries {
        let decoded = decode_key(data, raw.key_start as usize, raw.key_end as usize)?;
        entries.push(Entry::from_raw(raw, decoded));
    }
    spans.push_entries(&raw_entries);
    Some((entries, end))
}

/// The first entry with `key`.
#[inline]
pub(crate) fn find<'e>(entries: &'e [Entry], data: &[u8], key: &str) -> Option<&'e Entry> {
    entries.iter().find(|e| e.key(data) == key.as_bytes())
}

/// Byte span of a lazy value that borrows from `data`, without the trailing
/// whitespace that lazy iterators keep after numbers.
pub(crate) fn lazy_position(data: &[u8], value: &LazyValue) -> (usize, usize) {
    let raw = value.as_raw_str().trim_end_matches([' ', '\t', '\r', '\n']);
    let offset = raw.as_ptr() as usize - data.as_ptr() as usize;
    (offset, offset + raw.len())
}

/// Decodes a JSON string token (with quotes).
#[inline]
pub(crate) fn decode_str(raw: &[u8]) -> Option<String> {
    if raw.len() >= 2 && raw[0] == b'"' {
        let inner = &raw[1..raw.len() - 1];
        if memchr::memchr(b'\\', inner).is_none() {
            return String::from_utf8(inner.to_vec()).ok();
        }
    }
    sonic_rs::from_slice(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(doc: &Doc, data: &[u8]) -> Vec<String> {
        doc.entries.iter().map(|e| e.key_string(data)).collect()
    }

    #[test]
    fn fast_and_slow_paths_agree() {
        let docs = [
            &br#"{"a":1,"versions":{"1.0.0":{"v":1},"2.0.0":null},"b":"x"}"#[..],
            br#" {"versions":{"1.0":[1, 2] , "x" : 1.5e+10 },"versions":1} "#,
            br#"{"versions":[],"versions":{}}"#,
            br#"{}"#,
        ];
        for data in docs {
            let fast = Doc::build_fast(data).expect("fast path");
            let slow = Doc::build_slow(data).unwrap();
            assert_eq!(fast.root, slow.root);
            assert_eq!(keys(&fast, data), keys(&slow, data));
            let spans = |doc: &Doc| doc.entries.iter().map(Entry::position).collect::<Vec<_>>();
            assert_eq!(spans(&fast), spans(&slow));
            match (&fast.versions, &slow.versions) {
                (Versions::Object(a), Versions::Object(b)) => {
                    let a: Vec<_> = a
                        .iter()
                        .map(|e| (e.key_string(data), e.position()))
                        .collect();
                    let b: Vec<_> = b
                        .iter()
                        .map(|e| (e.key_string(data), e.position()))
                        .collect();
                    assert_eq!(a, b);
                }
                (Versions::NotObject, Versions::NotObject)
                | (Versions::Absent, Versions::Absent) => {}
                _ => panic!("versions mismatch"),
            }
        }
    }

    #[test]
    fn fast_path_rejects_invalid_json() {
        for data in [
            &br#"{"versions":{"unused":{"bad":tru}}}"#[..],
            br#"{"versions":{"unused":{"bad":"\q"}}}"#,
            br#"{"versions":{"unused":{"bad":01}}}"#,
            br#"{"versions":{}} trailing"#,
            b"{\"a\":\"\x01\"}",
            b"{\"\xff\":1}",
            br#"{"a":1,}"#,
            br#"[1]"#,
        ] {
            assert!(
                Doc::build_fast(data).is_none(),
                "{}",
                String::from_utf8_lossy(data)
            );
        }
    }

    #[test]
    fn validates_large_documents_in_parallel() {
        let entry = format!(r#"{{"name":"x","readme":"{}"}}"#, "y".repeat(1000));
        let mut data = String::from(r#"{"versions":{"#);
        for i in 0..2000 {
            if i > 0 {
                data.push(',');
            }
            data.push_str(&format!(r#""{i}.0.0":{entry}"#));
        }
        data.push_str("}}");
        let doc = Doc::build_fast(data.as_bytes()).unwrap();
        let Versions::Object(entries) = &doc.versions else {
            panic!("versions should be an object")
        };
        assert_eq!(entries.len(), 2000);
        let invalid = data.replacen(r#""name":"x""#, r#""name":x"#, 1);
        assert!(Doc::build_fast(invalid.as_bytes()).is_none());
    }

    #[test]
    fn rejects_a_bracket_closing_a_large_object() {
        let value = "x".repeat(5 << 20);
        let valid = format!(r#"{{"versions":{{"a":"{value}" }}}}"#);
        assert!(Doc::build(valid.as_bytes()).is_ok());
        let invalid = format!(r#"{{"versions":{{"a":"{value}" ]}}"#);
        assert!(Doc::build_fast(invalid.as_bytes()).is_none());
        assert!(Doc::build(invalid.as_bytes()).is_err());
    }

    #[test]
    fn splits_objects_larger_than_the_scan_window() {
        let large = |n: usize| {
            let mut object = String::from("{");
            for i in 0..n {
                if i > 0 {
                    object.push(',');
                }
                object.push_str(&format!(r#""k{i}":"{}""#, "z".repeat(1000)));
            }
            object.push('}');
            object
        };
        // A small object followed by more than a window of data, then an
        // object that spans more than a window.
        let data = format!(
            r#"{{"dist-tags":{{"latest":"1.0.0"}},"a":{},"b":{},"c":1}}"#,
            large(4500),
            large(4500)
        );
        let doc = Doc::build_fast(data.as_bytes()).unwrap();
        let slow = Doc::build_slow(data.as_bytes()).unwrap();
        let spans = |doc: &Doc| doc.entries.iter().map(Entry::position).collect::<Vec<_>>();
        assert_eq!(spans(&doc), spans(&slow));
        assert_eq!(keys(&doc, data.as_bytes()), ["dist-tags", "a", "b", "c"]);
        for (from, to) in [
            (r#""latest":"1.0.0""#, r#""latest":1.0.0"#),
            (r#""k4499":"z"#, r#""k4499":z"#),
            (r#""c":1"#, r#""c":01"#),
        ] {
            let invalid = data.replacen(from, to, 1);
            assert!(Doc::build_fast(invalid.as_bytes()).is_none(), "{to}");
        }
    }

    #[test]
    fn validates_large_entries_in_place() {
        let data = format!(
            r#"{{"versions":{{"1.0.0":{{"readme":"{}"}},"2.0.0":{{}}}}}}"#,
            "r".repeat(100 * 1024)
        );
        let doc = Doc::build_fast(data.as_bytes()).unwrap();
        let Versions::Object(entries) = &doc.versions else {
            panic!("versions should be an object")
        };
        assert_eq!(entries.len(), 2);
        for invalid in [
            data.replacen("rrrr", "r\\qr", 1),
            data.replacen(r#""readme":"#, r#""readme"::"#, 1),
        ] {
            assert!(Doc::build_fast(invalid.as_bytes()).is_none());
        }
    }

    #[test]
    fn copies_no_run_with_a_large_gap() {
        let gap = " \n\t\r".repeat(256 * 1024);
        let data = format!(r#"{{"versions":{{"a":1,{gap}"b":2{gap},"c":3}}}}"#);
        let mut spans = Spans::default();
        let doc = Doc::scan(data.as_bytes(), &mut spans).unwrap();
        let Versions::Object(entries) = &doc.versions else {
            panic!("versions should be an object")
        };
        assert_eq!(entries.len(), 3);
        assert!(spans
            .spans
            .iter()
            .all(|span| !span.entries || ((span.end - span.start) as usize) < BATCH_BYTES));
        assert!(spans.validate(data.as_bytes()));
        for invalid in [
            data.replacen(" \n", " x", 1),
            data.replacen(&format!("{gap},"), &format!("{gap},,"), 1),
        ] {
            assert!(Doc::build_fast(invalid.as_bytes()).is_none());
        }
    }

    /// The fast path with every object split by the chunk scanner.
    fn accepts_with_chunks(data: &[u8], chunk_bytes: usize, group_chunks: usize) -> bool {
        let split = |start: usize| scan::scan_object_chunks(data, start, chunk_bytes, group_chunks);
        let Some((entries, end)) = split(scan::skip_ws(data, 0)) else {
            return false;
        };
        if scan::skip_ws(data, end) != data.len() {
            return false;
        }
        let mut spans = Spans::default();
        for entry in &entries {
            let (start, end) = (entry.start as usize, entry.end as usize);
            spans.push(entry.key_start as usize, entry.key_end as usize);
            if data[start] != b'{' {
                spans.push(start, end);
                continue;
            }
            match split(start) {
                Some((inner, inner_end)) if inner_end == end => spans.push_entries(&inner),
                _ => return false,
            }
        }
        spans.validate(data)
    }

    #[test]
    fn fast_path_accepts_only_valid_json() {
        let mut base = String::from(r#"{"name":"x","dist-tags":{"latest":"1.0.0"},"versions":{"#);
        for i in 0..40 {
            if i > 0 {
                base.push(',');
            }
            base.push_str(&format!(
                r#""{i}.0.0" : {{"name":"x","s":"a\"b\\c,:{{[","a":[1,{{"b":[]}},"]"],"n":-1.5e3}}"#
            ));
        }
        base.push_str(r#"},"time":{"1.0.0":"2020"}}"#);
        let base = base.into_bytes();
        assert!(Doc::build_fast(&base).is_some());
        assert!(accepts_with_chunks(&base, 7, 3));

        // Insert, delete or replace punctuation at random positions (xorshift,
        // fixed seed).
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        const PUNCTUATION: &[u8] = b"\"\\{}[]:, ";
        for _ in 0..3000 {
            let mut data = base.clone();
            for _ in 0..1 + next(3) {
                let at = next(data.len());
                let byte = PUNCTUATION[next(PUNCTUATION.len())];
                match next(3) {
                    0 => {
                        data.remove(at);
                    }
                    1 => data.insert(at, byte),
                    _ => data[at] = byte,
                }
            }
            let valid = sonic_rs::from_slice::<IgnoredAny>(&data).is_ok();
            let text = String::from_utf8_lossy(&data);
            if Doc::build_fast(&data).is_some() {
                assert!(valid, "{text}");
            }
            for (chunk_bytes, group_chunks) in [(7, 64), (64, 4), (1000, 1)] {
                if accepts_with_chunks(&data, chunk_bytes, group_chunks) {
                    assert!(valid, "chunk_bytes {chunk_bytes}: {text}");
                }
            }
        }
    }
}
