# Raw transfer for `Package.versions` and `Package.diff()`

The native `versions` getter and `diff()` method use the original parser and version index.
The JavaScript wrapper reads `super.versions` and `super.diff(existsVersions)` and decodes each batch.
The wrapper and the native addon ship together. Update the encoder and decoder together when the format changes.
For large results, Rust sends string chunks and a `Uint32Array` through Node-API.
JavaScript builds fresh objects and arrays from that data. Neither side needs a private V8 layout.

## Transfer format

[The encoder](../../src/raw_transfer.rs) and [the decoder](../../js/raw-transfer.ts) process values in the same order.

- Each string has a length in UTF-16 code units for `String.slice()`. Each chunk holds whole strings up to a total of 64 KiB of UTF-8.
  This limits how much text a retained substring can keep alive.
- Each version or nested object starts with a bit mask. Bit zero identifies the first field in the encoder.
  The decoder reads only the fields present in the mask. It preserves empty strings, zero, `false` and empty collections.
- Maps and arrays start with an element count. Maps include a string key for each value.
- Each added version in a diff uses three words. They give the name length and the start and end **byte offsets** in the original buffer.
  The decoder builds `[version, [start, end]]` tuples. Rust returns `removedVersions` unchanged.

The binding uses the original conversion for fewer than eight versions or fewer than eight additions.
This avoids the cost of a transfer buffer for small results, including most incremental diffs.
The same conversion handles individual strings over 64 KiB and version or script maps with a `__proto__` key.
Rust reuses the parsed result in each case.

## Run the benchmark

The benchmark loads a separate copy of the original addon for comparison.
Build the reference from [`7a58a26`](https://github.com/cnpm/packument/commit/7a58a268068bc57b3dfb9e7719e58589545ead15) with `yarn build` in a separate checkout.
Use the path to the resulting `.node` file for your platform.
Run these commands in the checkout with raw transfer.

```sh
yarn build
yarn bench:raw-transfer --baseline /absolute/path/baseline.node
```

The default baseline path is `target/pre-raw.node`.
Use `--versions` or `--diff` to select one operation.
Add `--check` to compare the results without timing them.
The checks cover all 4,096 combinations of the 12 optional version fields, mutations, invalid inputs and Unicode after garbage collection.
The benchmark also checks that the addon uses raw transfer for the full results on each fixture.

## Results

For the 12,073 versions in `@primer/react.json`, the wrapper takes 81.43 ms per warm read of `pkg.versions`, down from 168.89 ms.
A warm full diff takes 0.73 ms, down from 3.65 ms. Adding one version takes about the same time with either conversion.

Cold calls include `new Package(data)`. Warm calls reuse a package.
Each getter call still parses the manifests and creates the entire result.
A full diff starts with no local versions. An incremental diff adds one version.

| Fixture            | Operation        | Package | Node-API (ms) | Wrapper (ms) | Speedup |
| ------------------ | ---------------- | ------- | ------------: | -----------: | ------: |
| a.json             | full diff        | cold    |        0.0991 |       0.0825 |   1.20× |
| a.json             | full diff        | warm    |        0.0204 |       0.0044 |   4.64× |
| a.json             | incremental diff | cold    |        0.0834 |       0.0836 |   1.00× |
| a.json             | incremental diff | warm    |        0.0066 |       0.0066 |   1.00× |
| a.json             | versions         | cold    |        0.3376 |       0.1854 |   1.82× |
| a.json             | versions         | warm    |        0.2571 |       0.1062 |   2.42× |
| npm.json           | full diff        | cold    |        1.9144 |       1.7297 |   1.11× |
| npm.json           | full diff        | warm    |        0.1696 |       0.0321 |   5.28× |
| npm.json           | incremental diff | cold    |        1.7729 |       1.7572 |   1.01× |
| npm.json           | incremental diff | warm    |        0.0558 |       0.0564 |   0.99× |
| npm.json           | versions         | cold    |        7.6922 |       5.4975 |   1.40× |
| npm.json           | versions         | warm    |        5.8927 |       3.6431 |   1.62× |
| @primer/react.json | full diff        | cold    |        9.8228 |       6.8990 |   1.42× |
| @primer/react.json | full diff        | warm    |        3.6459 |       0.7323 |   4.98× |
| @primer/react.json | incremental diff | cold    |        7.7090 |       7.6266 |   1.01× |
| @primer/react.json | incremental diff | warm    |        1.4577 |       1.4510 |   1.00× |
| @primer/react.json | versions         | cold    |      172.2240 |      86.9161 |   1.98× |
| @primer/react.json | versions         | warm    |      168.8859 |      81.4313 |   2.07× |

These measurements use Node.js 26.15.0 on an Apple M4 Max.
Each cell shows the median of three separate processes. Each process alternates the two paths and discards two warmup rounds.
It reports the median of eight batches per path. Each batch runs for at least 40 ms.
Speedup divides the original time by the wrapper time. The measurements exclude file reads.

See the [earlier prototype comparison](https://github.com/cnpm/packument/blob/7687b8ba0d35690cace1aa3b30d04c4f32c5ba30/benchmark/transfer/raw.md) for the direct transfer experiment in [#185](https://github.com/cnpm/packument/pull/185).
The original raw prototype used a single string for all text.
