//! Benchmarks for the napi-free core: the SIMD scanner and the document index
//! behind `Package`. Seabed counts their instructions and cycles on CI.
//!
//! The crate builds only a cdylib, so this bench compiles `scan.rs` and
//! `index.rs` from `src/` as its own modules.
//!
//! Seabed counts only the thread that runs a routine, so `main` limits rayon
//! to one thread and every routine takes the sequential path.

#[allow(dead_code)]
#[path = "../src/scan.rs"]
mod scan;

#[allow(dead_code)]
#[path = "../src/index.rs"]
mod index;

use std::{fs, path::Path, sync::OnceLock};

use criterion::{black_box, criterion_group, BenchmarkId, Criterion};

use index::Doc;

/// The same documents as `benchmark/bench_hot_paths.ts`.
const FIXTURES: [&str; 3] = ["a.json", "npm.json", "@primer/react.json"];

/// Reads a fixture once, when the first benchmark that needs it runs, so that
/// a process filtered to one benchmark reads only its input.
fn fixture(index: usize) -> &'static [u8] {
    static DATA: [OnceLock<Vec<u8>>; FIXTURES.len()] = [const { OnceLock::new() }; FIXTURES.len()];
    DATA[index].get_or_init(|| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("__test__/fixtures")
            .join(FIXTURES[index]);
        fs::read(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
    })
}

fn bench_scan(c: &mut Criterion) {
    let mut group = c.benchmark_group("skip_value");
    for (i, name) in FIXTURES.iter().enumerate() {
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            let data = fixture(i);
            b.iter(|| scan::skip_value(black_box(data), 0));
        });
    }
    group.finish();
}

fn bench_index(c: &mut Criterion) {
    // `Package::new` with one thread: sonic-rs validates, and the index is
    // built on first use.
    let mut group = c.benchmark_group("index_validated");
    for (i, name) in FIXTURES.iter().enumerate() {
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            let data = fixture(i);
            b.iter_with_large_drop(|| Doc::index_validated(black_box(data)));
        });
    }
    group.finish();

    // The scan plus span validation that `Package::new` runs with more threads.
    let mut group = c.benchmark_group("build");
    for (i, name) in FIXTURES.iter().enumerate() {
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            let data = fixture(i);
            b.iter_with_large_drop(|| Doc::build(black_box(data)).unwrap());
        });
    }
    group.finish();
}

criterion_group!(benches, bench_scan, bench_index);

fn main() {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build_global()
        .expect("configure the rayon pool");
    benches();
    Criterion::default().configure_from_args().final_summary();
}
