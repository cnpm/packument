import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { performance } from 'node:perf_hooks'

function sample(run) {
  const start = performance.now()
  let count = 0
  let elapsed
  do {
    run()
    count++
    elapsed = performance.now() - start
  } while (elapsed < 40)
  return elapsed / count
}

function median(samples) {
  samples.sort((a, b) => a - b)
  const mid = Math.floor(samples.length / 2)
  return samples.length % 2 ? samples[mid] : (samples[mid - 1] + samples[mid]) / 2
}

function benchmark(implementations, data, read, cold) {
  const tasks = implementations.map(([name, Package]) => {
    const pkg = cold ? null : new Package(data)
    const run = cold ? () => read(new Package(data)) : () => read(pkg)
    return { name, run, samples: [] }
  })
  globalThis.gc?.()
  // Rotate through complete cycles after two warmups. With four variants
  // the order 0, 1, 3, 2 also balances which variant runs just before each one.
  const n = tasks.length
  const order = tasks.map((_, i) => (i % 2 ? (i + 1) / 2 : n - i / 2))
  const rounds = Math.ceil(8 / n) * n
  for (let round = 0; round < rounds + 2; round++) {
    for (const offset of order) {
      const task = tasks[(round + offset) % n]
      const ms = sample(task.run)
      if (round >= 2) task.samples.push(ms)
    }
  }
  const medians = tasks.map(({ samples }) => median(samples))
  return Object.fromEntries(
    tasks.map(({ name }, i) => [name, `${medians[i].toFixed(4)} ms (${(medians[0] / medians[i]).toFixed(2)}×)`]),
  )
}

function checkDiff(implementations, data, inputs) {
  // Keep earlier results alive across subsequent calls and a full GC.
  const results = implementations.map(([, Package]) => {
    const pkg = new Package(data)
    return inputs.map((keys) => pkg.diff(keys))
  })
  globalThis.gc?.()
  for (const result of results.slice(1)) assert.deepEqual(result, results[0])
}

function checkDiffEdges(implementations) {
  const check = (data, inputs) => checkDiff(implementations, data, inputs)
  check(Buffer.from('{}'), [[], ['gone']])
  check(Buffer.from('{"versions":{}}'), [[], ['gone', 'gone']])
  check(Buffer.from('{"versions":null}'), [['gone']])
  check(Buffer.from('{"versions":{"a":1,"b":2,"a":3},"versions":{"c":4}}'), [[], ['a', 'b'], ['b', 'gone', 'gone']])
  check(Buffer.from(String.raw`{"before":"雪","ver\u0073ions":{"\u0031.0.0":{},"é":{},"雪🚀":{},"a\"b":{},"":{}}}`), [
    [],
    ['1.0.0', 'é', 'missing', 'missing'],
    ['雪🚀', 'a"b', '', '已移除'],
  ])

  // Check key lengths, string hashing and ordinary array writes.
  const names = Array.from({ length: 258 }, (_, i) => 'v'.repeat(i))
  names.push('a\0b', '1.0.0-雪', '1.0.0-🚀')
  const input = Buffer.from(JSON.stringify({ versions: Object.fromEntries(names.map((name) => [name, {}])) }))
  check(input, [[], names.slice(1)])
  const byName = new Map(names.map((name, i) => [name, i]))
  for (const [, Package] of implementations.slice(1)) {
    const { addedVersions } = new Package(input).diff([])
    globalThis.gc?.()
    for (const [i, [name, position]] of addedVersions.entries()) {
      assert.equal(byName.get(name), i)
      position.push(name)
      assert.equal(position[2], names[i])
    }
  }
}

function checkVersions(implementations, data, mutate) {
  const [, Baseline] = implementations[0]
  const expected = new Baseline(data).versions
  // Compare one variant at a time to limit live memory for @primer/react.
  for (const [name, Package] of implementations.slice(1)) {
    const pkg = new Package(data)
    const actual = pkg.versions
    globalThis.gc?.()
    assert.deepEqual(actual, expected, `${name}: versions`)
    if (mutate) {
      const changed = structuredClone(expected)
      mutate(changed)
      mutate(actual)
      const fresh = pkg.versions
      globalThis.gc?.()
      assert.deepEqual(actual, changed, `${name}: mutations`)
      assert.deepEqual(fresh, expected, `${name}: fresh versions after mutation`)
    }
  }
}

function checkVersionEdges(implementations, exhaustive) {
  for (const json of [
    '{}',
    '{"versions":null}',
    '{"versions":[]}',
    '{"versions":{"a":{"name":"first"},"a":{"name":"last"}},"versions":{"ignored":{}}}',
  ]) {
    checkVersions(implementations, Buffer.from(json))
  }

  const versions = {
    empty: { name: null, dist: null, scripts: null, unknown: 'ignored' },
    '雪🚀': {
      name: 'é\0雪\n🚀',
      version: '1.0.0',
      description: 'quote " and backslash \\',
      maintainers: [{ name: 'a', email: 'a@example.org' }, {}],
      _npmUser: { name: '李', url: '' },
      _hasShrinkwrap: false,
      scripts: { 'test:雪': 'a\tb', build: '' },
      funding: [],
      os: ['darwin'],
      cpu: ['arm64'],
      libc: ['musl'],
      dist: {
        tarball: 'pkg.tgz',
        shasum: 'abc',
        integrity: 'sha512-...',
        fileCount: 0,
        unpackedSize: 0xffffffff,
        signatures: [{ sig: 'sig', keyid: 'key' }, {}],
        attestations: { url: 'url', provenance: { predicateType: 'type' } },
      },
    },
    other: { dist: { fileCount: 0x7fffffff, unpackedSize: 0x80000000 }, _hasShrinkwrap: true, funding: ['url'] },
  }
  checkVersions(implementations, Buffer.from(JSON.stringify({ versions })), (result) => {
    const item = result['雪🚀']
    item.dist.fileCount = 42
    item.dist.signatures[0].sig = 'updated'
    item.maintainers.push({ name: 'new' })
    item.scripts.test = 'run'
    delete item.description
    result.extra = { version: '2' }
  })

  if (exhaustive) {
    // Exercise every combination of the 12 optional fields, including
    // the empty record. Keep these shapes out of the timed process.
    const fields = Object.entries(versions['雪🚀'])
    const records = {}
    for (let mask = 0; mask < 2 ** fields.length; mask++) {
      records['v' + mask] = Object.fromEntries(fields.filter((_, bit) => mask & (1 << bit)))
    }
    for (const size of [1, 2, 64, 65, 4096, 4097]) {
      records['edge' + size] = { name: 'a'.repeat(size), cpu: Array(size).fill('arm64') }
    }
    checkVersions(implementations, Buffer.from(JSON.stringify({ versions: records })))
  }

  for (const json of [
    '{"versions":',
    '{"versions":{"a":null,"a":{}}}',
    '{"versions":{"a":{"dist":{"fileCount":-1}}}}',
    '{"versions":{"a":{"dist":{"unpackedSize":4294967296}}}}',
    '{"versions":{"a":{"maintainers":false}}}',
  ]) {
    const data = Buffer.from(json)
    const errors = implementations.map(([name, Package]) => {
      try {
        void new Package(data).versions
      } catch (error) {
        return { name: error.name, code: error.code, message: error.message }
      }
      assert.fail(`${name}: expected an error for ${json}`)
    })
    for (const error of errors.slice(1)) assert.deepEqual(error, errors[0])
  }
}

export function run(variants, onFixture, onVersions) {
  const implementations = Object.entries(variants)
  const checkOnly = process.argv.includes('--check')
  const diff = process.argv.includes('--diff') || !process.argv.includes('--versions')
  const versions = process.argv.includes('--versions') || !process.argv.includes('--diff')
  console.log(
    `${process.version} ${process.platform}/${process.arch}, V8 ${process.versions.v8}, explicit GC ${!!globalThis.gc}`,
  )
  if (diff) checkDiffEdges(implementations)
  if (versions) checkVersionEdges(implementations, checkOnly)

  const rows = []
  for (const file of ['a.json', 'npm.json', '@primer/react.json']) {
    const data = readFileSync(new URL(`../../__test__/fixtures/${file}`, import.meta.url))
    const keys = Object.keys(JSON.parse(data.toString()).versions)
    const operations = []
    if (diff) {
      const full = []
      const incremental = keys.slice(0, -1)
      checkDiff(implementations, data, [full, incremental, keys, [...keys, 'gone'], []])
      onFixture?.(data, keys)
      operations.push(['full diff', (pkg) => pkg.diff(full)], ['incremental diff', (pkg) => pkg.diff(incremental)])
    }
    if (versions) {
      checkVersions(implementations, data)
      onVersions?.(data, keys)
      operations.push(['versions', (pkg) => pkg.versions])
    }
    console.log(file, data.length, 'bytes,', keys.length, 'versions passed')
    if (checkOnly) continue
    for (const [operation, read] of operations) {
      for (const cold of [true, false]) {
        rows.push({ file, operation, cache: cold ? 'cold' : 'warm', ...benchmark(implementations, data, read, cold) })
      }
    }
  }

  if (!checkOnly) {
    console.log(`Median time per call (speedup vs ${implementations[0][0]}). Cold includes Package construction.`)
    console.table(rows)
  }
}
