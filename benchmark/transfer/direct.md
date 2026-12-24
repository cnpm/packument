# Direct transfer for `Package.versions` and `Package.diff()`

The experiment builds a private addon in `target/direct-transfer`. The normal build, package exports and
default benchmark do not load the prototype.

## Run locally

Use the stock macOS arm64 Node 26.15.0 distribution with its matching headers,
a C++20 compiler and Rust. Run these commands from the repository root.

```sh
yarn bench:direct-transfer
node --expose-gc benchmark/transfer/direct.mjs --versions
node --expose-gc --verify-heap --stress-compaction --max-semi-space-size=2 benchmark/transfer/direct.mjs --check
```

Use this only in a disposable benchmark process with the supplied fixtures.
Writing V8 heap objects relies on private details of one engine build.
A layout or GC mismatch can corrupt the heap or crash Node. Version and layout
checks reduce that risk. They cannot establish compatibility with other builds.
The [Node-API ABI guarantee](https://nodejs.org/api/n-api.html#implications-of-abi-stability)
excludes V8.

## Reading `pkg.versions`

All paths call Rust's `Package::versions` and return the same version records.
The public V8 control and the direct path use the same traversal. Both ask V8 to install
dynamic keys on the version map and each `scripts` object.

For records with a fixed set of possible fields, the bridge caches a template for each
combination of record type and present fields during one call. It uses only static field
names from the Rust schema. The bridge checks the instance size, property storage and
field positions. It keeps local handles to the templates and child values across allocations.

Rust writes eligible records, arrays and ASCII strings into young-generation memory.
The bridge uses the public V8 API for other layouts, empty arrays, arrays longer than
64 elements, strings outside 2–4,096 bytes, non-ASCII strings and allocations that do
not fit. The counters cover string values, arrays and fixed-schema records. They exclude
dynamic maps, property names, numbers and booleans.

The default command runs both operations. Use `--versions` or `--diff` to select one.
Cold measurements include `new Package(data)`. Warm measurements reuse the index.
Every read of `pkg.versions` still parses the manifests and constructs the full result.

## Reading `pkg.diff()`

All three paths call the same Rust `Package::diff` and return the same JS result.
They include converting the local version list to Rust and returning the removed
versions through Node-API. Only the added rows change.

| Path     | How it constructs `[version, [start, end]]`                                             |
| -------- | --------------------------------------------------------------------------------------- |
| `napi`   | The existing napi-rs conversion creates arrays and sets each element.                   |
| `v8`     | The public V8 constructors create each string and both arrays in C++.                   |
| `direct` | Rust writes the string, two arrays and their backing stores into V8's young generation. |

The direct path uses the [allocation area](https://github.com/nodejs/node/blob/v26.15.0/deps/v8/src/heap/linear-allocation-area.h)
of the current isolate. The C++ bridge gets the object layouts from a sample
array and string in the current realm. Rust initializes a complete row without
calling V8. The bridge advances the allocation cursor and roots the row.
V8 fills the outer array, including its normal GC write barriers. Each row
reloads the addresses from local handles because a collection can move objects.

The direct path handles ASCII keys of 2 to 256 bytes with offsets that fit
signed 32-bit integers. It uses the public V8 path for other rows and when
the allocation area runs out of room. The harness counts actual direct writes
and compares all outputs with the existing implementation after a forced GC.
It also checks repeated keys, escapes, Unicode, removals, string hashing and
array mutation.

A full diff passes an empty local list. An incremental diff passes all keys
except the last. The measurements exclude fixture loading and downstream work such
as parsing each added manifest or downloading packages.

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

In one full read of `@primer/react.json`, Rust wrote 206,014 of 206,053 fixed-schema
objects, 24,003 of 24,014 arrays and 582,587 of 582,690 string values directly.
The remaining values used the public V8 API. Available space changes those counts.

## Earlier `diff()` measurements

The table shows milliseconds per call on an Apple M4 Max with Node.js 26.15.0.
Each value is the median of nine batches from one run. Each batch takes at least 40 ms.
The benchmark rotates the order of the implementations and discards two warmup rounds.

| Fixture            | Diff        | Package |    napi |      v8 |  direct | napi / direct |
| ------------------ | ----------- | ------- | ------: | ------: | ------: | ------------: |
| a.json             | full        | cold    |  0.0998 |  0.0841 |  0.0810 |         1.23× |
| a.json             | full        | warm    |  0.0208 |  0.0058 |  0.0034 |         6.17× |
| a.json             | incremental | cold    |  0.0839 |  0.0842 |  0.0839 |         1.00× |
| a.json             | incremental | warm    |  0.0067 |  0.0066 |  0.0064 |         1.03× |
| npm.json           | full        | cold    |  2.0328 |  1.8421 |  1.9214 |         1.06× |
| npm.json           | full        | warm    |  0.1752 |  0.0502 |  0.0281 |         6.24× |
| npm.json           | incremental | cold    |  1.9986 |  1.8962 |  2.0362 |         0.98× |
| npm.json           | incremental | warm    |  0.0568 |  0.0567 |  0.0573 |         0.99× |
| @primer/react.json | full        | cold    | 11.2787 |  8.4973 |  8.5173 |         1.32× |
| @primer/react.json | full        | warm    |  4.7557 |  1.7133 |  0.8562 |         5.55× |
| @primer/react.json | incremental | cold    | 17.2789 | 19.4771 | 17.3600 |         1.00× |
| @primer/react.json | incremental | warm    |  2.2850 |  3.3635 |  2.3980 |         0.95× |

The largest fixture has 12,073 versions. A full diff creates two nested arrays per version.
The incremental diff returns only one new version, so the transfer takes a smaller share of the total time.
