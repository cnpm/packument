# Raw transfer for `Package.versions` and `Package.diff()`

## Reading `pkg.versions`

The original getter and the raw path both call Rust's `Package::versions`.
They parse the same fields and return a fresh object keyed by version name.
The raw path encodes the Rust result in a single string and a `Uint32Array`.
The decoder reads the fields in the same order as the encoder.

- A bit mask identifies the fields present in each record. Missing fields take no space in the payload.
- Each array or map starts with its length. Maps also include their dynamic keys.
- A string ends at the next UTF-16 offset. Counts and booleans use one word each.

JavaScript rebuilds the version records, including nested maintainers, distribution data and scripts.
The combined text must fit in one JavaScript string. Keeping a substring can retain that string.
This experiment uses Node-API and needs no V8 layout information.

## Reading `pkg.diff()`

For each added version, the default binding creates two JavaScript arrays through Node-API.
A full diff can return thousands of versions. This benchmark measures the cost of transferring
the additions in bulk and building the arrays in JavaScript.

Both paths call the same Rust `Package::diff`. The raw path joins the version names into one
string and sends a `Uint32Array` with three values per addition. The first value marks the end
of the name in UTF-16 code units for `String.slice()`. The next two values mark the start and
end of the manifest in bytes in the original buffer. JavaScript reconstructs each
`[version, [start, end]]` tuple. Both paths return `removedVersions` unchanged.

## Run the benchmark

Run the following command from the repository root. It builds a separate addon and checks
that both paths return the same results before timing them. The published addon stays unchanged.

```sh
yarn bench:raw-transfer
node --expose-gc benchmark/transfer/raw.mjs --versions
```

To check the results without timing them, run this command.

```sh
node --expose-gc benchmark/transfer/raw.mjs --check
```

The default command runs both operations. Use `--versions` or `--diff` to select one.
Cold measurements include `new Package(data)`. Warm measurements reuse the index.
Every read of `pkg.versions` still parses the manifests and constructs the full result.

## `pkg.versions` results

The largest fixture has 12,073 versions. With a reused package, raw transfer took
87.43 ms and direct transfer took 95.43 ms. The original binding took 180.61 ms.
Direct transfer took 4.3% to 9.6% longer than raw transfer across the three warm
runs on this fixture. On `npm.json`, direct transfer was faster in all three runs.
Neither path won on every workload.

The table shows milliseconds per getter call on an Apple M4 Max with Node.js
26.15.0. The last column shows the change in time from raw to direct transfer.
A negative value means direct transfer took less time.

| Fixture            | Package | Node-API |     Raw | Public V8 |   Direct | Direct vs raw |
| ------------------ | ------- | -------: | ------: | --------: | -------: | ------------: |
| a.json             | cold    |   0.3561 |  0.1956 |    0.2876 |   0.1971 |         +0.8% |
| a.json             | warm    |   0.2717 |  0.1120 |    0.2052 |   0.1135 |         +1.3% |
| npm.json           | cold    |   8.9953 |  6.5412 |    7.1395 |   6.0635 |         -7.3% |
| npm.json           | warm    |   6.6206 |  4.2300 |    5.2654 |   4.0292 |         -4.7% |
| @primer/react.json | cold    | 186.0997 | 99.1405 |  153.5009 | 102.2689 |         +3.2% |
| @primer/react.json | warm    | 180.6132 | 87.4337 |  138.9070 |  95.4269 |         +9.1% |

Each of three fresh processes ran all four paths together. The benchmark rotated
the order and discarded two warmup rounds. Each cell shows the median of the
three process medians. Each process measured eight batches of at least 40 ms
per path. The cold results for `@primer/react.json` changed order between runs.
The timings include all parsing and result construction for the getter. They
exclude reading the fixture from disk and processing the returned object.

To repeat the comparison, check out [#184](https://github.com/cnpm/packument/pull/184)
in a sibling directory named `raw-transfer`. Run this command from the root of
[#185](https://github.com/cnpm/packument/pull/185) on the supported macOS arm64 build.

```sh
node --expose-gc benchmark/transfer/direct.mjs --versions --raw ../raw-transfer/benchmark/transfer/raw.mjs
```

Use `--check` to skip timing and check all 4,096 combinations of the 12 optional
version fields. The checks also cover nested values, mutations, field omission,
invalid inputs and Unicode after garbage collection.

For `@primer/react.json`, the raw payload contains 17,137,686 UTF-16 code units
and 1,020,419 unsigned 32-bit words. The decoder creates the nested objects
in JavaScript. No field uses a private V8 layout.

## Earlier `diff()` measurements

A full diff starts with an empty list of local versions. An incremental diff adds one version.

The table shows milliseconds per call on an Apple M4 Max with Node.js 26.15.0.
Each value is the median of nine batches from one run. Each batch takes at least 40 ms.
The benchmark rotates the order of the implementations and discards two warmup rounds.

| Fixture            | Diff        | Package |    napi |    raw | napi / raw |
| ------------------ | ----------- | ------- | ------: | -----: | ---------: |
| a.json             | full        | cold    |  0.0989 | 0.0812 |      1.22× |
| a.json             | full        | warm    |  0.0215 | 0.0041 |      5.24× |
| a.json             | incremental | cold    |  0.0856 | 0.0870 |      0.98× |
| a.json             | incremental | warm    |  0.0067 | 0.0069 |      0.97× |
| npm.json           | full        | cold    |  2.8122 | 2.9955 |      0.94× |
| npm.json           | full        | warm    |  0.1868 | 0.0321 |      5.82× |
| npm.json           | incremental | cold    |  2.5902 | 2.4243 |      1.07× |
| npm.json           | incremental | warm    |  0.0557 | 0.0558 |      1.00× |
| @primer/react.json | full        | cold    | 10.2243 | 7.2745 |      1.41× |
| @primer/react.json | full        | warm    |  3.8442 | 0.7022 |      5.47× |
| @primer/react.json | incremental | cold    |  7.8425 | 7.7247 |      1.02× |
| @primer/react.json | incremental | warm    |  1.5535 | 1.5264 |      1.02× |

The largest fixture has 12,073 versions. A full diff creates two nested arrays per version.
The incremental diff returns only one new version, so the transfer takes a smaller share of the total time.
