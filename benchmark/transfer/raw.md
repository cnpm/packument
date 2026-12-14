# Raw transfer for `Package.versions` and `Package.diff()`

The JavaScript wrapper uses the same Rust parser and version index as the original binding.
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

The wrapper uses the original conversion for fewer than eight versions or fewer than eight additions.
This avoids the cost of a transfer buffer for small results, including most incremental diffs.
The same conversion handles individual strings over 64 KiB and version or script maps with a `__proto__` key.
Rust reuses the parsed result in each case. Older native addons continue to work through the original methods.

If you change the format, update both sides and change the version suffix of the affected native method.
This keeps a wrapper from decoding a different format after a partial upgrade.

## Run the benchmark

```sh
yarn build
yarn bench:raw-transfer
```

Use `--versions` or `--diff` to select one operation.
Use `yarn bench:raw-transfer --check` to compare the results without timing them.
The checks cover all 4,096 combinations of the 12 optional version fields, mutations, invalid inputs and Unicode after garbage collection.
The benchmark also checks that the addon uses raw transfer for the full results on each fixture.

## Results

For the 12,073 versions in `@primer/react.json`, the wrapper takes 85.92 ms per warm read of `pkg.versions`, down from 175.14 ms.
A warm full diff takes 0.75 ms, down from 3.78 ms. Adding one version takes about the same time with either conversion.

Cold calls include `new Package(data)`. Warm calls reuse a package.
Each getter call still parses the manifests and creates the entire result.
A full diff starts with no local versions. An incremental diff adds one version.

| Fixture            | Operation        | Package | Node-API (ms) | Wrapper (ms) | Speedup |
| ------------------ | ---------------- | ------- | ------------: | -----------: | ------: |
| a.json             | full diff        | cold    |        0.0993 |       0.0827 |   1.20× |
| a.json             | full diff        | warm    |        0.0209 |       0.0044 |   4.75× |
| a.json             | incremental diff | cold    |        0.0849 |       0.0854 |   0.99× |
| a.json             | incremental diff | warm    |        0.0066 |       0.0066 |   1.00× |
| a.json             | versions         | cold    |        0.3368 |       0.1854 |   1.82× |
| a.json             | versions         | warm    |        0.2610 |       0.1080 |   2.42× |
| npm.json           | full diff        | cold    |        2.0231 |       1.8654 |   1.08× |
| npm.json           | full diff        | warm    |        0.1739 |       0.0331 |   5.25× |
| npm.json           | incremental diff | cold    |        1.8976 |       1.9346 |   0.98× |
| npm.json           | incremental diff | warm    |        0.0558 |       0.0562 |   0.99× |
| npm.json           | versions         | cold    |        7.7809 |       5.6843 |   1.37× |
| npm.json           | versions         | warm    |        5.9526 |       3.7094 |   1.60× |
| @primer/react.json | full diff        | cold    |       10.3797 |       7.4273 |   1.40× |
| @primer/react.json | full diff        | warm    |        3.7812 |       0.7458 |   5.07× |
| @primer/react.json | incremental diff | cold    |        7.7958 |       7.8450 |   0.99× |
| @primer/react.json | incremental diff | warm    |        1.4757 |       1.4790 |   1.00× |
| @primer/react.json | versions         | cold    |      178.8144 |      90.3492 |   1.98× |
| @primer/react.json | versions         | warm    |      175.1382 |      85.9171 |   2.04× |

These measurements use Node.js 26.15.0 on an Apple M4 Max.
Each cell shows the median of three separate processes. Each process alternates the two paths and discards two warmup rounds.
It reports the median of eight batches per path. Each batch runs for at least 40 ms.
Speedup divides the original time by the wrapper time. The measurements exclude file reads.

See the [earlier prototype comparison](https://github.com/cnpm/packument/blob/7687b8ba0d35690cace1aa3b30d04c4f32c5ba30/benchmark/transfer/raw.md) for the direct transfer experiment in [#185](https://github.com/cnpm/packument/pull/185).
The original raw prototype used a single string for all text.
