# `@cnpmjs/packument`

[![CI](https://github.com/cnpm/packument/actions/workflows/CI.yml/badge.svg)](https://github.com/cnpm/packument/actions/workflows/CI.yml)
[![CodSpeed](https://img.shields.io/endpoint?url=https://codspeed.io/badge.json)](https://codspeed.io/cnpm/packument?utm_source=badge)
[![Node.js Version](https://img.shields.io/node/v/@cnpmjs/packument.svg?style=flat)](https://nodejs.org/en/download/)
[![PRs Welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg?style=flat-square)](https://makeapullrequest.com)
![CodeRabbit Pull Request Reviews](https://img.shields.io/coderabbit/prs/github/cnpm/packument)
[![NPM Version](https://img.shields.io/npm/v/@cnpmjs/packument)](https://www.npmjs.com/package/@cnpmjs/packument)
[![NPM Downloads](https://img.shields.io/npm/dm/@cnpmjs/packument)](https://www.npmjs.com/package/@cnpmjs/packument)
[![NPM License](https://img.shields.io/npm/l/@cnpmjs/packument)](https://github.com/cnpm/packument/blob/master/LICENSE)

`@cnpmjs/packument` is a package metadata helper for Node.js.
It provides a way to parse package metadata from buffer and diff versions between local and remote.

Based on [sonic-rs](https://github.com/cloudwego/sonic-rs) to parse JSON efficiently.

`Package` and `JSONBuilder` split the validation of large documents across a [rayon](https://github.com/rayon-rs/rayon) thread pool with one thread per CPU core. Set `RAYON_NUM_THREADS` to cap the pool size. With `RAYON_NUM_THREADS=1`, `Package` validates each document in one sonic-rs pass, which uses the least CPU time in total.

## Features

- [x] Parse package metadata from buffer
- [x] Single-pass metadata extraction (`getMetaInfo`)
- [x] Diff versions between local and remote
- [x] Extract version metadata using position
- [x] Set property without parsing
- [x] Delete property without parsing
- [ ] Add value to Array property without parsing

## Install

```bash
yarn add @cnpmjs/packument
```

## Usage

### Basic Usage

```javascript
import { Package } from '@cnpmjs/packument'
import { readFileSync } from 'fs'

// Load package metadata from buffer
const buffer = readFileSync('path/to/packument.json')
const pkg = new Package(buffer)

// Get package information
console.log(pkg.name) // Package name
console.log(pkg.description) // Package description
console.log(pkg.readme) // Package readme
console.log(pkg.distTags) // { latest: '1.0.0', next: '2.0.0-beta.1' }
console.log(pkg.maintainers) // [{ name: 'foo', email: 'foo@example.com' }]
console.log(pkg.repository) // { type: 'git', url: 'https://github.com/...' }
console.log(pkg.time) // { created: '2020-01-01T00:00:00.000Z', modified: '2020-01-02T00:00:00.000Z', '1.0.0': '...' }
console.log(pkg.isUnpublished) // false

// Get latest version
const latestVersion = pkg.getLatestVersion()
console.log(latestVersion)

// Get all versions
const versions = pkg.versions
console.log(versions)
```

`Package` reads `buffer` in place and caches byte offsets into it, so do not modify `buffer` while the `Package` is in use.

### Single-Pass Metadata Extraction (`getMetaInfo`)

When you need multiple top-level fields at once, `getMetaInfo()` extracts them all in a single pass through the JSON document. It avoids a separate top-level lookup for each field. The performance benefit depends on the fields and document size.

```javascript
import { Package } from '@cnpmjs/packument'
import { readFileSync } from 'fs'

const buffer = readFileSync('path/to/packument.json')
const pkg = new Package(buffer)

// One call, one traversal — extracts all common fields at once
const meta = pkg.getMetaInfo()

console.log(meta.name) // Package name
console.log(meta.description) // Package description
console.log(meta.readme) // Package readme
console.log(meta.distTags) // { latest: '1.0.0', ... }
console.log(meta.maintainers) // [{ name: 'foo', email: '...' }]
console.log(meta.repository) // { type: 'git', url: '...' } or string
console.log(meta.time) // { '1.0.0': '2020-01-01T...', ... }
console.log(meta.isUnpublished) // false
console.log(meta.versionKeys) // ['1.0.0', '1.0.1', '1.1.0'] (keys only, no manifests)
```

The `versionKeys` field extracts only version strings, skipping over the (potentially huge) version manifest objects entirely.

### Diff Versions Between Local and Remote

The `diff` method helps you find the difference between local package versions and remote package versions. This is useful for package synchronization scenarios.

```javascript
import { Package } from '@cnpmjs/packument'
import { readFileSync } from 'fs'

// Prepare local and remote package data
const localVersions = ['1.0.0', '1.0.1', '1.0.2']
const remoteBuffer = readFileSync('path/to/remote-packument.json')

// Create remote package instance
const remotePkg = new Package(remoteBuffer)

// Find the diff
const diff = remotePkg.diff(localVersions)

console.log(diff.addedVersions) // Versions in remote but not in local
console.log(diff.removedVersions) // Versions in local but not in remote

// Example output:
// {
//   addedVersions: [
//     ['1.1.0', [100992, 119796]],  // [version, [startPos, endPos]]
//     ['1.2.0', [119797, 138592]],
//   ],
//   removedVersions: [
//     '1.0.1',  // This version exists in local but not in remote
//   ]
// }
```

### Extract Version Metadata Using Position

The `addedVersions` array includes position information `(startPos, endPos)` which allows you to extract the raw JSON metadata for each version directly from the buffer without parsing the entire package:

Positions are 32-bit, so `diff`, `readmePosition`, `getInPosition` and the `JSONBuilder` methods that return positions throw for documents larger than 4 GiB.

```javascript
const diff = remotePkg.diff(localVersions)

// Extract version metadata from buffer using position
for (const [version, [start, end]] of diff.addedVersions) {
  const versionMetadata = remoteBuffer.subarray(start, end)
  const versionData = JSON.parse(versionMetadata)

  console.log(`Version ${version}:`, versionData)
  // versionData contains: name, version, dist, dependencies, etc.
}
```

This approach is much more efficient than parsing the entire package JSON when you only need specific version metadata.

### Modify JSON Without Full Parsing (JSONBuilder)

The `JSONBuilder` class allows you to set or delete properties in a JSON buffer without parsing the entire document. This is useful for modifying large packument files efficiently.

```javascript
import { JSONBuilder } from '@cnpmjs/packument'
import { readFileSync, writeFileSync } from 'fs'

const buffer = readFileSync('path/to/packument.json')
const builder = new JSONBuilder(buffer)

// Set a property using path array
builder.setIn(['dist-tags', 'latest'], '2.0.0')

// Add a new version
builder.setIn(['versions', '2.0.0'], {
  name: 'my-package',
  version: '2.0.0',
  dist: {
    shasum: 'abc123',
    tarball: 'https://registry.npmjs.org/my-package/-/my-package-2.0.0.tgz',
  },
})

// Delete a property
builder.deleteIn(['versions', '1.0.0-deprecated'])

// Delete with auto-cleanup of empty parent
builder.deleteIn(['versions', '0.0.1'], { autoDeleteParentIfEmpty: true })

// Get the modified buffer
const modifiedBuffer = builder.build()
writeFileSync('path/to/packument.json', modifiedBuffer)
```

Supported value types for `setIn`:

- `string`
- `number`
- `boolean`
- `Date` (serialized to ISO string)
- `object` (serialized to JSON)

## Benchmark

These results use a [release build](https://github.com/cnpm/packument/commit/bcff38415f6fe371fa3b0cf2ae27d4b3c33c12ca) on an Apple M4 Max (macOS arm64) with Node.js 26.15.0.
Times are medians in milliseconds per call. The timed operations start with a buffer in memory.

### Version manifests and diffs

Raw transfer sends large results from Rust to JavaScript in batches.
When reusing a `Package` for the 12,073 versions of `@primer/react`, `pkg.versions` took **81.43 ms**, down from **168.89 ms**.
A full diff was **4.98× faster**. A diff with one new version took about the same time.

Both the [original binding](https://github.com/cnpm/packument/commit/7a58a268068bc57b3dfb9e7719e58589545ead15) and the current package reuse a `Package` for these measurements.
The `versions` getter still parses the manifests on every read.
`pkg.diff([])` lists all versions as additions. Passing all but the last version to `pkg.diff()` leaves one addition and uses the original conversion.

| Fixture              | Versions | Operation      | Original (ms) | Current (ms) | Speedup |
| -------------------- | -------: | -------------- | ------------: | -----------: | ------: |
| `a.json`             |       69 | `pkg.versions` |        0.2571 |       0.1062 |   2.42× |
| `a.json`             |       69 | `pkg.diff([])` |        0.0204 |       0.0044 |   4.64× |
| `a.json`             |       69 | One addition   |        0.0066 |       0.0066 |   1.00× |
| `npm.json`           |      573 | `pkg.versions` |        5.8927 |       3.6431 |   1.62× |
| `npm.json`           |      573 | `pkg.diff([])` |        0.1696 |       0.0321 |   5.28× |
| `npm.json`           |      573 | One addition   |        0.0558 |       0.0564 |   0.99× |
| `@primer/react.json` |   12,073 | `pkg.versions` |      168.8859 |      81.4313 |   2.07× |
| `@primer/react.json` |   12,073 | `pkg.diff([])` |        3.6459 |       0.7323 |   4.98× |
| `@primer/react.json` |   12,073 | One addition   |        1.4577 |       1.4510 |   1.00× |

Including `new Package(data)`, a full diff on `@primer/react.json` took 6.90 ms, down from 9.82 ms (1.42×).
See the [cold and warm results and measurement method](benchmark/transfer/raw.md#results) for all three fixtures.

### Reading metadata

The following tests compare the current package with the built-in JSON methods in Node.js.
Each timed call to packument includes construction of a new `Package` or `JSONBuilder`.
The input sizes are 117 KiB for `a.json`, 275 KiB for `swagger-spec-express.json`, 22.3 MiB for `npm.json` and 89.2 MiB for `@primer/react.json`.

The last two columns use `pkg.readmePosition` to locate the field. Parsing the slice returns a string.
Taking only the buffer slice keeps the JSON quotes and escapes. The size column gives the UTF-8 size of the decoded string.

| Fixture                     | Readme size | `JSON.parse` (ms) | `pkg.readme` (ms) | Parse slice (ms) | Buffer slice (ms) |
| --------------------------- | ----------: | ----------------: | ----------------: | ---------------: | ----------------: |
| `a.json`                    |    16.8 KiB |             0.220 |             0.086 |            0.097 |             0.076 |
| `swagger-spec-express.json` |      64 KiB |             0.291 |             0.144 |            0.174 |             0.126 |
| `npm.json`                  |       Empty |            55.158 |             1.682 |            1.705 |             1.694 |
| `@primer/react.json`        |       Empty |           142.573 |             5.960 |            6.070 |             6.156 |

For package synchronization, all three methods read the same top-level fields and version keys.
The second approach combines individual getters with `pkg.diff([])` for the keys. `getMetaInfo()` reads the fields and keys in one pass.

| Fixture              | `JSON.parse` (ms) | Getters and `diff([])` (ms) | `getMetaInfo()` (ms) |
| -------------------- | ----------------: | --------------------------: | -------------------: |
| `a.json`             |             0.223 |                       0.118 |                0.117 |
| `npm.json`           |            55.272 |                       1.955 |                1.974 |
| `@primer/react.json` |           143.274 |                      13.815 |               15.112 |

### Adding a version

Both paths produce an updated buffer. The built-in path parses the document, adds a manifest and serializes the result.
`JSONBuilder` inserts the manifest with `setIn()` and returns the buffer with `build()`.

| Fixture              | `JSON.parse` and `JSON.stringify` (ms) | `JSONBuilder` (ms) |
| -------------------- | -------------------------------------: | -----------------: |
| `npm.json`           |                                107.663 |              2.209 |
| `@primer/react.json` |                                245.891 |              7.752 |

### Peak memory

GNU time measures peak resident memory for the entire process, including the input buffer.
Each value is the mean of five processes. Each process repeats the operation five times.

| Operation                          | Fixture              | Built-in JSON (MiB) | packument (MiB) |
| ---------------------------------- | -------------------- | ------------------: | --------------: |
| Read `description`                 | `npm.json`           |               358.6 |            97.2 |
| Read `description`                 | `@primer/react.json` |               548.7 |           170.9 |
| Read metadata with `getMetaInfo()` | `npm.json`           |               358.6 |            99.3 |
| Read metadata with `getMetaInfo()` | `@primer/react.json` |               548.4 |           202.8 |
| Add a version                      | `npm.json`           |               448.7 |           189.4 |
| Add a version                      | `@primer/react.json` |               828.8 |           529.5 |

### Reproduce the results

Run the following commands from the repository root. The [transfer benchmark](benchmark/transfer/raw.md#run-the-benchmark) needs a separate build of the original addon.
Install GNU time for the memory measurements.

```sh
yarn build
yarn bench:raw-transfer --baseline /absolute/path/baseline.node
node benchmark/bench.ts
node benchmark/bench_real_case.ts
node benchmark/bench_memory.ts
```

Run `yarn bench` for the full suite of lookup, mutation, synchronization, memory and garbage collection benchmarks.
Run `yarn bench:hot` to measure individual lookups, diffs and mutations. To compare builds, save the results as JSON.

```sh
node benchmark/bench_hot_paths.ts current.json
NAPI_RS_NATIVE_LIBRARY_PATH=/absolute/path/baseline.node node benchmark/bench_hot_paths.ts baseline.json
```

`benches/index.rs` measures the Rust scanner and index without Node.js, on one thread. On CI, [Seabed](https://github.com/oxc-project/seabed) counts their instructions and estimated cycles and compares each pull request with its base.

```sh
cargo bench --bench index
```

[Earlier results for Node.js 20, 22 and 24](https://github.com/cnpm/packument/blob/7a58a268068bc57b3dfb9e7719e58589545ead15/README.md#benchmark) are available for reference.

## Ability

### Build

Run `yarn build` (or `vp run build`) to compile the JavaScript wrapper with `tsrs` and build the native addon with `napi`.
The wrapper and its declarations stay in `js/`. The `packument.[darwin|win32|linux].node` file in the project root is built from [lib.rs](./src/lib.rs).
Cross-compilation flags still work, for example `yarn build --target aarch64-apple-darwin`.

### Test

After building, run `yarn test` to test the native addon with [Vite+](https://viteplus.dev/guide/test).
Run `yarn test:consumer` to check the public package entry. `vp check` checks the library source types.

### CI

GitHub Actions builds and tests native bindings on macOS, Linux, and Windows.
Pull requests run only the Linux targets. Every push to `master` runs all platforms, and a release needs all of them to pass.
To test a branch on all platforms before merging it, run the CI workflow on that branch from the Actions tab.
`setup-vp` reads the Vite+ version from the project catalog and the Node.js version from `.node-version`.
Vitest, package consumer checks, and Linux Docker images use that Node.js version.
The published library continues to support Node.js 20 and later.

### Release

Release native package is very difficult in old days. Native packages may ask developers who use it to install `build toolchain` like `gcc/llvm`, `node-gyp` or something more.

With `GitHub actions`, we can easily prebuild a `binary` for major platforms. And with `N-API`, we should never be afraid of **ABI Compatible**.

The other problem is how to deliver prebuild `binary` to users. Downloading it in `postinstall` script is a common way that most packages do it right now. The problem with this solution is it introduced many other packages to download binary that has not been used by `runtime codes`. The other problem is some users may not easily download the binary from `GitHub/CDN` if they are behind a private network (But in most cases, they have a private NPM mirror).

In this package, we choose a better way to solve this problem. We release different `npm packages` for different platforms. And add it to `optionalDependencies` before releasing the `Major` package to npm.

`NPM` will choose which native package should download from `registry` automatically. You can see [npm](./npm) dir for details. And you can also run `yarn add @napi-rs/package-template` to see how it works.

## Develop requirements

- Install stable Rust.
- Use the Node.js version in [`.node-version`](.node-version) for development. The Vite+ toolchain requires Node.js `^22.18.0 || ^24.11.0 || >=26.0.0`.
- Use the Yarn version specified by `packageManager` in [`package.json`](package.json).
- Install GNU time (`brew install gnu-time` on macOS) to run the memory benchmarks.

Builds use `scripts/tsrs.js` to compile TypeScript before building the Rust bindings. The script uses native `tsrs` where available and WebAssembly on other platforms, including Windows.

## Test in local

```bash
yarn install
yarn build
yarn check
yarn test
yarn test:consumer
yarn vp run bench
```

The local CLI is available through `yarn vp`; a global installation is optional.
With a global CLI, `vp install` uses the declared Yarn version, and `vp check`, `vp test`, and `vp pack` use the project's Vite+ version.
`vp pack` provides an alternative build for the JavaScript wrapper and its declarations. Use `vp run build` for the complete native library build.

Use `vp run <task>` for project scripts, such as `vp run bench` or `vp run format`.
`vp test` runs the built-in test runner, while `vp run test` runs the package's test script.
`vp dev` starts Vite's web development server; this native library has no web application or dev-server task.

Formatting and lint configuration lives in `vite.config.ts`. `yarn format` runs Oxfmt, `cargo fmt`, and Taplo.
`vp hooks` runs `vp staged` with the existing JavaScript, Rust, and TOML checks. JSON fixtures retain their original bytes.
For an existing clone that uses Husky, run `git config --unset core.hooksPath`, then `vp hooks enable` to switch its hook dispatcher.

## Release package

When you want to release the package:

```bash
npm version [<newversion> | major | minor | patch | premajor | preminor | prepatch | prerelease [--preid=<prerelease-id>] | from-git]

git push origin master --tags
```

GitHub actions will do the rest job for you.

> WARN: Don't run `npm publish` manually.

## License

[MIT](LICENSE)

## Contributors

[![Contributors](https://contrib.rocks/image?repo=cnpm/packument)](https://github.com/cnpm/packument/graphs/contributors)

Made with [contributors-img](https://contrib.rocks).
