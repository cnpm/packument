# Direct transfer experiment for `Package.diff()`

This is an independent prototype for the nested arrays in `addedVersions`.
It builds a private addon in `target/direct-transfer`. The normal build, package exports and
default benchmark do not load the prototype.

## Run locally

Use the stock macOS arm64 Node 26.15.0 distribution with its matching headers,
a C++20 compiler and Rust. Run these commands from the repository root.

```sh
yarn bench:direct-transfer
node --expose-gc --verify-heap --stress-compaction --max-semi-space-size=2 benchmark/transfer/direct.mjs --check
```

Use this only in a disposable benchmark process with the supplied fixtures.
Writing V8 heap objects relies on private details of one engine build.
A layout or GC mismatch can corrupt the heap or crash Node. Version and layout
checks reduce that risk. They cannot establish compatibility with other builds.
The [Node-API ABI guarantee](https://nodejs.org/api/n-api.html#implications-of-abi-stability)
excludes V8.

## What crosses the boundary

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

## Measurement

A full diff passes an empty local list. An incremental diff passes all keys
except the last. Cold measurements include `new Package(data)`. Warm measurements
reuse an indexed package. The measurements exclude fixture loading and downstream work such
as parsing each added manifest or downloading packages.

## Example results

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
