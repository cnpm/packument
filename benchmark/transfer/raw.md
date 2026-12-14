# Raw transfer for `Package.diff()`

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
```

To check the results without timing them, run this command.

```sh
node --expose-gc benchmark/transfer/raw.mjs --check
```

A full diff starts with an empty list of local versions. An incremental diff adds one version.
Cold measurements include `new Package(data)`. Warm measurements reuse an indexed package.

## Example results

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
