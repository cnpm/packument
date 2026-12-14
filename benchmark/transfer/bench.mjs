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

function benchmark(implementations, data, keys, cold) {
  const tasks = implementations.map(([name, Package]) => {
    const pkg = new Package(data)
    const run = cold ? () => new Package(data).diff(keys) : () => pkg.diff(keys)
    return { name, run, samples: [] }
  })
  globalThis.gc?.()
  // Rotate the first implementation each round. Discard two warmup rounds.
  for (let round = 0; round < 11; round++) {
    for (let i = 0; i < tasks.length; i++) {
      const task = tasks[(i + round) % tasks.length]
      const ms = sample(task.run)
      if (round >= 2) task.samples.push(ms)
    }
  }
  const medians = tasks.map(({ samples }) => samples.sort((a, b) => a - b)[Math.floor(samples.length / 2)])
  return Object.fromEntries(
    tasks.map(({ name }, i) => [name, `${medians[i].toFixed(4)} ms (${(medians[0] / medians[i]).toFixed(2)}×)`]),
  )
}

export function run(variants, onFixture) {
  const implementations = Object.entries(variants)
  const checkOnly = process.argv.includes('--check')

  function check(data, inputs) {
    // Keep earlier results alive across subsequent calls and a full GC.
    const results = implementations.map(([, Package]) => {
      const pkg = new Package(data)
      return inputs.map((keys) => pkg.diff(keys))
    })
    globalThis.gc?.()
    for (const result of results.slice(1)) assert.deepEqual(result, results[0])
  }
  console.log(
    `${process.version} ${process.platform}/${process.arch}, V8 ${process.versions.v8}, explicit GC ${!!globalThis.gc}`,
  )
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
  const rows = []
  for (const file of ['a.json', 'npm.json', '@primer/react.json']) {
    const data = readFileSync(new URL(`../../__test__/fixtures/${file}`, import.meta.url))
    const keys = Object.keys(JSON.parse(data.toString()).versions)
    const incremental = keys.slice(0, -1)
    check(data, [[], incremental, keys, [...keys, 'gone'], []])
    console.log(file, data.length, 'bytes,', keys.length, 'versions passed')
    onFixture?.(data, keys)
    if (checkOnly) continue
    for (const [sync, local] of Object.entries({ full: [], incremental })) {
      for (const cold of [true, false]) {
        rows.push({ file, sync, cache: cold ? 'cold' : 'warm', ...benchmark(implementations, data, local, cold) })
      }
    }
  }

  if (!checkOnly) {
    console.log(`Median time per diff (speedup vs ${implementations[0][0]}). Cold includes Package construction.`)
    console.table(rows)
  }
}
