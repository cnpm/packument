//! Structural JSON scanner.
//!
//! These functions locate strings, containers and object entries without
//! validating them. They are memory safe for any input, but on malformed JSON
//! they may return wrong boundaries. Every caller validates the pieces the
//! scanner returns (see `crate::index`), and falls back to sonic-rs when the
//! scanner or the validation rejects the input.

use sonic_simd::{u8x64, Mask, Simd};

#[inline(always)]
pub(crate) fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

#[inline(always)]
pub(crate) fn skip_ws(data: &[u8], mut i: usize) -> usize {
    while i < data.len() && is_ws(data[i]) {
        i += 1;
    }
    i
}

#[inline(always)]
fn prefix_xor(mut x: u64) -> u64 {
    x ^= x << 1;
    x ^= x << 2;
    x ^= x << 4;
    x ^= x << 8;
    x ^= x << 16;
    x ^= x << 32;
    x
}

/// Mark the characters escaped by a backslash, carrying odd backslash runs
/// across 64-byte blocks (simdjson's algorithm).
#[inline(always)]
fn escaped_bits(prev_escaped: &mut u64, backslash: u64) -> u64 {
    const EVEN_BITS: u64 = 0x5555_5555_5555_5555;
    let backslash = backslash & !*prev_escaped;
    let follows_escape = (backslash << 1) | *prev_escaped;
    let odd_sequence_starts = backslash & !EVEN_BITS & !follows_escape;
    let (sequences_starting_on_even_bits, overflow) =
        odd_sequence_starts.overflowing_add(backslash);
    *prev_escaped = overflow as u64;
    let invert_mask = sequences_starting_on_even_bits << 1;
    (EVEN_BITS ^ invert_mask) & follows_escape
}

/// Offset of the first unescaped quote in a 64-byte block.
#[inline(always)]
fn string_block(block: &[u8], prev_escaped: &mut u64) -> Option<usize> {
    debug_assert!(block.len() >= 64);
    // SAFETY: callers pass at least 64 bytes.
    let v = unsafe { u8x64::from_slice_unaligned_unchecked(block) };
    let backslash = v.eq(&u8x64::splat(b'\\')).bitmask();
    let escaped = if backslash != 0 {
        escaped_bits(prev_escaped, backslash)
    } else {
        std::mem::take(prev_escaped)
    };
    let quote = v.eq(&u8x64::splat(b'"')).bitmask() & !escaped;
    (quote != 0).then(|| quote.trailing_zeros() as usize)
}

/// `i` points at an opening quote. Returns the index after the closing quote.
#[inline]
pub(crate) fn skip_string(data: &[u8], i: usize) -> Option<usize> {
    let mut prev_escaped = 0;
    let mut pos = i + 1;
    while pos + 64 <= data.len() {
        if let Some(n) = string_block(&data[pos..pos + 64], &mut prev_escaped) {
            return Some(pos + n + 1);
        }
        pos += 64;
    }
    let mut tail = [0u8; 64];
    let n = data.len() - pos;
    tail[..n].copy_from_slice(&data[pos..]);
    match string_block(&tail, &mut prev_escaped) {
        Some(end) if end < n => Some(pos + end + 1),
        _ => None,
    }
}

struct ContainerState {
    prev_instring: u64,
    prev_escaped: u64,
    opened: usize,
    closed: usize,
}

/// Process one 64-byte block. Returns the offset after the closing bracket
/// when the container ends inside this block.
#[inline(always)]
fn container_block(block: &[u8], state: &mut ContainerState, left: u8, right: u8) -> Option<usize> {
    debug_assert!(block.len() >= 64);
    // SAFETY: callers pass at least 64 bytes.
    let v = unsafe { u8x64::from_slice_unaligned_unchecked(block) };
    let backslash = v.eq(&u8x64::splat(b'\\')).bitmask();
    let escaped = if backslash != 0 {
        escaped_bits(&mut state.prev_escaped, backslash)
    } else {
        std::mem::take(&mut state.prev_escaped)
    };
    let quote = v.eq(&u8x64::splat(b'"')).bitmask() & !escaped;
    let instring = prefix_xor(quote) ^ state.prev_instring;
    state.prev_instring = ((instring as i64) >> 63) as u64;
    let opens = v.eq(&u8x64::splat(left)).bitmask() & !instring;
    let mut closes = v.eq(&u8x64::splat(right)).bitmask() & !instring;
    let opened_before = state.opened;
    while closes != 0 {
        state.closed += 1;
        state.opened = opened_before + (opens & (closes - 1)).count_ones() as usize;
        if state.opened < state.closed {
            return Some(closes.trailing_zeros() as usize + 1);
        }
        closes &= closes - 1;
    }
    state.opened = opened_before + opens.count_ones() as usize;
    None
}

/// `i` points at `{` or `[`. Returns the index after the matching bracket.
pub(crate) fn skip_container(data: &[u8], i: usize) -> Option<usize> {
    let (left, right) = match data.get(i)? {
        b'{' => (b'{', b'}'),
        b'[' => (b'[', b']'),
        _ => return None,
    };
    let mut state = ContainerState {
        prev_instring: 0,
        prev_escaped: 0,
        opened: 0,
        closed: 0,
    };
    let mut pos = i + 1;
    while pos + 64 <= data.len() {
        if let Some(n) = container_block(&data[pos..pos + 64], &mut state, left, right) {
            return Some(pos + n);
        }
        pos += 64;
    }
    // Zero bytes are not structural, so padding the tail with them is safe.
    let mut tail = [0u8; 64];
    let n = data.len() - pos;
    tail[..n].copy_from_slice(&data[pos..]);
    match container_block(&tail, &mut state, left, right) {
        Some(end) if end <= n => Some(pos + end),
        _ => None,
    }
}

/// `i` points at the first byte of a value. Returns the index after it.
/// Numbers and literals end at the next delimiter or whitespace, so the
/// returned span never includes trailing whitespace.
#[inline]
pub(crate) fn skip_value(data: &[u8], i: usize) -> Option<usize> {
    match *data.get(i)? {
        b'"' => skip_string(data, i),
        b'{' | b'[' => skip_container(data, i),
        b',' | b':' | b'}' | b']' => None,
        _ => {
            let mut j = i + 1;
            while j < data.len()
                && !matches!(data[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                j += 1;
            }
            Some(j)
        }
    }
}

/// One `"key": value` pair of an object. The key span includes its quotes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawEntry {
    pub key_start: u32,
    pub key_end: u32,
    pub start: u32,
    pub end: u32,
}

#[cfg(test)]
impl RawEntry {
    fn key_inner<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.key_start as usize + 1..self.key_end as usize - 1]
    }

    fn value<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.start as usize..self.end as usize]
    }
}

/// Iterates the entries of the object that starts at `{`. The glue between
/// entries (`{`, `:`, `,`, `}` and whitespace) is checked strictly; keys and
/// values are only skipped.
pub(crate) struct ObjectScanner<'a> {
    data: &'a [u8],
    pos: usize,
    done: bool,
    /// Index after the closing `}` once the scan has finished.
    pub end: Option<usize>,
}

impl<'a> ObjectScanner<'a> {
    /// Returns `None` unless `data[start]` is `{`.
    pub(crate) fn new(data: &'a [u8], start: usize) -> Option<Self> {
        if data.get(start) != Some(&b'{') {
            return None;
        }
        let pos = skip_ws(data, start + 1);
        let mut scanner = ObjectScanner {
            data,
            pos,
            done: false,
            end: None,
        };
        if data.get(pos) == Some(&b'}') {
            scanner.done = true;
            scanner.end = Some(pos + 1);
        }
        Some(scanner)
    }

    /// Reads the next key and the start of its value. The caller must then
    /// call `finish_value` with the end of the value.
    #[inline]
    pub(crate) fn next_key(&mut self) -> Result<Option<(usize, usize, usize)>, ()> {
        if self.done {
            return Ok(None);
        }
        let data = self.data;
        let key_start = self.pos;
        if data.get(key_start) != Some(&b'"') {
            return Err(());
        }
        let key_end = skip_string(data, key_start).ok_or(())?;
        let colon = skip_ws(data, key_end);
        if data.get(colon) != Some(&b':') {
            return Err(());
        }
        let value_start = skip_ws(data, colon + 1);
        Ok(Some((key_start, key_end, value_start)))
    }

    /// Consumes the separator after a value that ends at `value_end`.
    #[inline]
    pub(crate) fn finish_value(&mut self, value_end: usize) -> Result<(), ()> {
        let data = self.data;
        let next = skip_ws(data, value_end);
        match data.get(next) {
            Some(b',') => {
                self.pos = skip_ws(data, next + 1);
                Ok(())
            }
            Some(b'}') => {
                self.done = true;
                self.end = Some(next + 1);
                Ok(())
            }
            _ => Err(()),
        }
    }

    /// Reads the next entry, skipping its value.
    #[inline]
    pub(crate) fn next_entry(&mut self) -> Result<Option<RawEntry>, ()> {
        let Some((key_start, key_end, start)) = self.next_key()? else {
            return Ok(None);
        };
        let end = skip_value(self.data, start).ok_or(())?;
        self.finish_value(end)?;
        Ok(Some(RawEntry {
            key_start: key_start as u32,
            key_end: key_end as u32,
            start: start as u32,
            end: end as u32,
        }))
    }
}

/// Scans every entry of the object at `start`. Returns the entries and the
/// index after the closing `}`.
pub(crate) fn scan_object(data: &[u8], start: usize) -> Option<(Vec<RawEntry>, usize)> {
    let mut scanner = ObjectScanner::new(data, start)?;
    let mut entries = Vec::new();
    while let Some(entry) = scanner.next_entry().ok()? {
        entries.push(entry);
    }
    Some((entries, scanner.end?))
}

/// Objects larger than this are split on the rayon pool.
pub(crate) const PARALLEL_SCAN_BYTES: usize = 4 * 1024 * 1024;
/// Bytes per chunk of the parallel scan.
const SCAN_CHUNK_BYTES: usize = 1024 * 1024;
/// Chunks per thread in one group of the parallel scan. The scan stops after
/// the group that holds the object's close, so a small object does not cost
/// a scan of the rest of the document.
const GROUP_CHUNKS_PER_THREAD: usize = 4;
/// `scan_object_auto` looks for the object's close in this many bytes before
/// it starts the parallel scan, whose first group can reach 64 MiB. A larger
/// object wastes a few microseconds on the search.
const PROBE_BYTES: usize = 64 * 1024;

/// Depth bookkeeping of one chunk, for one assumption about whether the chunk
/// starts inside a string. Depths are relative to the chunk start.
#[derive(Default)]
struct Track {
    depth: i64,
    min: i64,
    /// `,` and `:` seen at the running minimum depth: (position, depth, is comma).
    seps: Vec<(u32, i64, bool)>,
    /// Closing brackets that reached a new minimum: (position, depth after).
    lows: Vec<(u32, i64)>,
}

impl Track {
    #[inline(always)]
    fn block(&mut self, base: usize, open: u64, close: u64, sep: u64, comma: u64) {
        let closes = close.count_ones() as i64;
        // The depth cannot reach the minimum inside this block.
        if self.depth - closes > self.min {
            self.depth += open.count_ones() as i64 - closes;
            return;
        }
        let mut bits = open | close | sep;
        while bits != 0 {
            let k = bits.trailing_zeros();
            let bit = 1u64 << k;
            if open & bit != 0 {
                self.depth += 1;
            } else if close & bit != 0 {
                self.depth -= 1;
                if self.depth < self.min {
                    self.min = self.depth;
                    self.lows.push(((base + k as usize) as u32, self.depth));
                }
            } else if self.depth == self.min {
                self.seps
                    .push(((base + k as usize) as u32, self.depth, comma & bit != 0));
            }
            bits &= bits - 1;
        }
    }
}

struct Chunk {
    tracks: [Track; 2],
    /// In-string state at the chunk end when the chunk starts outside a string.
    ends_in_string: bool,
}

fn scan_chunk(data: &[u8], from: usize, to: usize) -> Chunk {
    // An odd run of backslashes before the chunk escapes its first byte.
    let backslashes = data[..from]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    let mut prev_escaped = (backslashes & 1) as u64;
    let mut prev_instring = 0u64;
    let mut tracks = [Track::default(), Track::default()];
    let mut tail = [0u8; 64];
    let mut pos = from;
    while pos < to {
        let block = if pos + 64 <= to {
            &data[pos..pos + 64]
        } else {
            // Zero padding is not structural and keeps the string state.
            tail[..to - pos].copy_from_slice(&data[pos..to]);
            &tail[..]
        };
        // SAFETY: `block` has 64 bytes.
        let v = unsafe { u8x64::from_slice_unaligned_unchecked(block) };
        let backslash = v.eq(&u8x64::splat(b'\\')).bitmask();
        let escaped = if backslash != 0 {
            escaped_bits(&mut prev_escaped, backslash)
        } else {
            std::mem::take(&mut prev_escaped)
        };
        let quote = v.eq(&u8x64::splat(b'"')).bitmask() & !escaped;
        let instring = prefix_xor(quote) ^ prev_instring;
        prev_instring = ((instring as i64) >> 63) as u64;
        let open = v.eq(&u8x64::splat(b'{')).bitmask() | v.eq(&u8x64::splat(b'[')).bitmask();
        let close = v.eq(&u8x64::splat(b'}')).bitmask() | v.eq(&u8x64::splat(b']')).bitmask();
        let comma = v.eq(&u8x64::splat(b',')).bitmask();
        let sep = comma | v.eq(&u8x64::splat(b':')).bitmask();
        for (track, outside) in tracks.iter_mut().zip([!instring, instring]) {
            track.block(pos, open & outside, close & outside, sep & outside, comma);
        }
        pos += 64;
    }
    Chunk {
        tracks,
        ends_in_string: prev_instring != 0,
    }
}

/// Like `scan_object`, for large objects: chunks are scanned on the rayon
/// pool and stitched together. Only the separators are located; the caller
/// must validate every key and value span, which also proves the glue.
pub(crate) fn scan_object_par(data: &[u8], start: usize) -> Option<(Vec<RawEntry>, usize)> {
    let threads = rayon::current_num_threads();
    // The two-track chunk scan does more work than the sequential scanner.
    if threads <= 1 {
        return scan_object(data, start);
    }
    scan_object_chunks(
        data,
        start,
        SCAN_CHUNK_BYTES,
        threads * GROUP_CHUNKS_PER_THREAD,
    )
}

pub(crate) fn scan_object_chunks(
    data: &[u8],
    start: usize,
    chunk_bytes: usize,
    group_chunks: usize,
) -> Option<(Vec<RawEntry>, usize)> {
    use rayon::prelude::*;

    if data.get(start) != Some(&b'{') {
        return None;
    }
    let from = start + 1;
    // Walk the chunks in order with the real start depth and string state.
    // Depth 1 is inside the object; the close returns to depth 0.
    let mut depth = 1i64;
    let mut in_string = false;
    let mut seps = Vec::new();
    let mut close = None;
    let mut group_start = from;
    while close.is_none() && group_start < data.len() {
        let group_end = data.len().min(group_start + chunk_bytes * group_chunks);
        let bounds: Vec<usize> = (group_start..group_end).step_by(chunk_bytes).collect();
        let chunks: Vec<Chunk> = bounds
            .par_iter()
            .map(|&b| scan_chunk(data, b, (b + chunk_bytes).min(group_end)))
            .collect();
        for chunk in &chunks {
            let track = &chunk.tracks[in_string as usize];
            let target = 1 - depth;
            let close_at = track
                .lows
                .iter()
                .find(|&&(_, d)| d == target - 1)
                .map(|&(p, _)| p);
            seps.extend(
                track
                    .seps
                    .iter()
                    .filter(|&&(p, d, _)| d == target && close_at.is_none_or(|c| p < c))
                    .map(|&(p, _, comma)| (p as usize, comma)),
            );
            if let Some(c) = close_at {
                close = Some(c as usize);
                break;
            }
            depth += track.depth;
            in_string ^= chunk.ends_in_string;
        }
        group_start = group_end;
    }
    let close = close?;
    // The chunks count `]` as a close too, and no span covers this byte.
    if data[close] != b'}' {
        return None;
    }

    // Separators alternate `:` `,` `:` ... `:` for non-empty objects.
    let trim = |mut a: usize, mut b: usize| {
        while a < b && is_ws(data[a]) {
            a += 1;
        }
        while b > a && is_ws(data[b - 1]) {
            b -= 1;
        }
        (a, b)
    };
    let mut entries = Vec::with_capacity(seps.len() / 2 + 1);
    if seps.is_empty() {
        let (a, b) = trim(from, close);
        return (a == b).then_some((entries, close + 1));
    }
    if seps.len() % 2 == 0 {
        return None;
    }
    let mut region = from;
    for (i, pair) in seps.chunks(2).enumerate() {
        let (colon, is_comma) = pair[0];
        if is_comma {
            return None;
        }
        let boundary = match pair.get(1) {
            Some(&(comma, true)) => comma,
            Some(_) => return None,
            None if i == seps.len() / 2 => close,
            None => return None,
        };
        let (key_start, key_end) = trim(region, colon);
        if key_end < key_start + 2 || data[key_start] != b'"' || data[key_end - 1] != b'"' {
            return None;
        }
        let (value_start, value_end) = trim(colon + 1, boundary);
        if value_start == value_end {
            return None;
        }
        entries.push(RawEntry {
            key_start: key_start as u32,
            key_end: key_end as u32,
            start: value_start as u32,
            end: value_end as u32,
        });
        region = boundary + 1;
    }
    Some((entries, close + 1))
}

/// `scan_object_par` for an object that extends past `PROBE_BYTES` with more
/// than `PARALLEL_SCAN_BYTES` after it, `scan_object` otherwise.
pub(crate) fn scan_object_auto(data: &[u8], start: usize) -> Option<(Vec<RawEntry>, usize)> {
    if data.len() - start > PARALLEL_SCAN_BYTES
        && skip_container(&data[..start + PROBE_BYTES], start).is_none()
    {
        return scan_object_par(data, start);
    }
    scan_object(data, start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_strings_with_escapes() {
        let data = br#""a\"b\\" rest"#;
        assert_eq!(skip_string(data, 0), Some(8));
        let long = format!(r#""{}\"{}" x"#, "a".repeat(40), "b".repeat(40));
        assert_eq!(skip_string(long.as_bytes(), 0), Some(long.len() - 2));
        assert_eq!(skip_string(br#""abc"#, 0), None);
    }

    #[test]
    fn skips_containers() {
        let inner = format!(r#"{{"a":"}}{{\"","b":[1,{{"c":"{}"}}]}}"#, "x".repeat(100));
        let data = format!("{inner} ,");
        assert_eq!(skip_container(data.as_bytes(), 0), Some(inner.len()));
        assert_eq!(skip_container(b"[1,[2],3]", 0), Some(9));
        assert_eq!(skip_container(b"{\"a\":1", 0), None);
        assert_eq!(skip_container(b"{\"a\":\"}\"", 0), None);
    }

    #[test]
    fn scans_objects() {
        let data = br#" { "a" : 1.5e+10 , "b":{"c":[]},"d":"x" } "#;
        let (entries, end) = scan_object(data, 1).unwrap();
        assert_eq!(end, data.len() - 1);
        let values: Vec<_> = entries.iter().map(|e| e.value(data)).collect();
        assert_eq!(values, [&b"1.5e+10"[..], br#"{"c":[]}"#, br#""x""#]);
        assert_eq!(entries[1].key_inner(data), b"b");
        assert!(scan_object(b"{}", 0).unwrap().0.is_empty());
        assert!(scan_object(b"{,}", 0).is_none());
        assert!(scan_object(br#"{"a" 1}"#, 0).is_none());
        assert!(scan_object(br#"{"a":1,}"#, 0).is_none());
    }

    fn par_matches_sequential(data: &[u8], start: usize) {
        let seq = scan_object(data, start).map(|(e, end)| {
            (
                e.iter()
                    .map(|e| (e.key_start, e.key_end, e.start, e.end))
                    .collect::<Vec<_>>(),
                end,
            )
        });
        for chunk_bytes in [1, 7, 64, 100, 997, 1 << 20] {
            for group_chunks in [1, 3, 64] {
                let par =
                    scan_object_chunks(data, start, chunk_bytes, group_chunks).map(|(e, end)| {
                        (
                            e.iter()
                                .map(|e| (e.key_start, e.key_end, e.start, e.end))
                                .collect::<Vec<_>>(),
                            end,
                        )
                    });
                assert_eq!(
                    seq, par,
                    "chunk_bytes {chunk_bytes} group_chunks {group_chunks}"
                );
            }
        }
    }

    #[test]
    fn parallel_scan_matches_sequential() {
        // Small chunks force strings, escapes and nesting across boundaries.
        let mut doc = String::from("{ ");
        for i in 0..3000 {
            if i > 0 {
                doc.push_str(" ,\n");
            }
            let text = "q\\\"}],:{[".repeat(i % 7);
            doc.push_str(&format!(
                r#""{i}.0.0" : {{"name":"x","s":"{text}","a":[1,{{"b":[]}},"]"],"n":-1.5e3}}"#
            ));
        }
        doc.push_str(r#" },"after":{"x":1}}"#);
        let data = format!(r#"{{"versions":{doc}"#);
        par_matches_sequential(data.as_bytes(), 12);
        par_matches_sequential(br#"{ }"#, 0);
        par_matches_sequential(br#"{"a":"\\"}"#, 0);
        assert!(scan_object_par(br#"{"a"}"#, 0).is_none());
        assert!(scan_object_par(br#"{"a":1"#, 0).is_none());
    }

    #[test]
    fn parallel_scan_requires_a_closing_brace() {
        for data in [
            &br#"{"a":"x" ]"#[..],
            br#"{ ]"#,
            br#"{"a":{"b":1}]"#,
            br#"{"a":"x" ]}"#,
        ] {
            assert!(scan_object(data, 0).is_none());
            par_matches_sequential(data, 0);
        }
    }

    #[test]
    fn auto_scan_matches_sequential_past_the_probe() {
        type Scan = Option<(Vec<(u32, u32, u32, u32)>, usize)>;
        let spans = |scan: Option<(Vec<RawEntry>, usize)>| -> Scan {
            scan.map(|(entries, end)| {
                let entries = entries
                    .iter()
                    .map(|e| (e.key_start, e.key_end, e.start, e.end));
                (entries.collect(), end)
            })
        };
        let rest = format!(r#","rest":"{}"}}"#, "z".repeat(PARALLEL_SCAN_BYTES));
        // An object that ends in the probe window, then one that does not.
        let small = r#"{"a":1,"b":{"c":"}"},"d":[1,{"e":2}]}"#.to_string();
        let large = format!(
            r#"{{"a":"{}","b":{{"c":[]}},"d":2}}"#,
            "y".repeat(PROBE_BYTES)
        );
        for object in [small, large] {
            let data = format!(r#"{{"tags":{object}{rest}"#);
            let data = data.as_bytes();
            assert!(data.len() - 8 > PARALLEL_SCAN_BYTES);
            let auto = spans(scan_object_auto(data, 8));
            assert!(auto.is_some());
            assert_eq!(auto, spans(scan_object(data, 8)));
            assert_eq!(auto, spans(scan_object_par(data, 8)));
        }
    }
}
