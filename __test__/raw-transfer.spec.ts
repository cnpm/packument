import assert from 'node:assert/strict'

import { test } from 'vite-plus/test'

import { type DiffResult, Package as NativePackage } from '../index.js'
import { Package } from '../js/package.js'

test('versions preserves every combination of optional fields', () => {
  const fields = Object.entries({
    name: 'pkg',
    version: '1.0.0',
    maintainers: [{}, { name: '李', email: 'a@example.org' }],
    dist: {
      tarball: 'pkg.tgz',
      shasum: 'abc',
      integrity: 'sha512-...',
      fileCount: 0,
      unpackedSize: 0xffffffff,
      signatures: [{ sig: 'sig', keyid: 'key' }, {}],
      attestations: { url: 'url', provenance: { predicateType: 'type' } },
    },
    funding: [],
    scripts: { build: '', 'test:雪': 'a\tb' },
    _npmUser: { url: 'https://example.org' },
    description: 'é\0雪\n🚀',
    _hasShrinkwrap: false,
    os: ['darwin', 'linux'],
    cpu: ['arm64'],
    libc: ['musl'],
  })
  const names: Record<string, string> = { _npmUser: 'npmUser', _hasShrinkwrap: 'hasShrinkwrap' }
  const versions: Record<string, unknown> = {}
  const expected: Record<string, unknown> = {}
  for (let mask = 0; mask < 2 ** fields.length; mask++) {
    const present = fields.filter((_, bit) => mask & (1 << bit))
    versions[`v${mask}`] = Object.fromEntries(present)
    expected[`v${mask}`] = Object.fromEntries(present.map(([key, value]) => [names[key] ?? key, value]))
  }
  const data = Buffer.from(JSON.stringify({ versions }))
  assert.deepEqual(new Package(data).versions, expected)
})

test('versions preserves dynamic keys in version and script maps', () => {
  const keys = ['', 'a\0b', 'a"b', '雪🚀', '0', 'toString', 'constructor', 'hasOwnProperty']
  const scripts = Object.fromEntries(keys.map((key) => [key, `run ${key}`]))
  const versions = Object.fromEntries(keys.map((name) => [name, { name, scripts }]))
  const data = Buffer.from(JSON.stringify({ versions }))
  assert.ok(Array.isArray(new NativePackage(data).versions))
  assert.deepEqual(new Package(data).versions, versions)
})

test('versions preserves the native handling of __proto__ keys', () => {
  const keys = Array.from({ length: 8 }, (_, i) => `v${i}`)
  const scripts = { ['__proto__']: 'ignored', build: 'run' }
  const versions = Object.fromEntries(keys.map((name) => [name, { name, scripts }]))
  const expected = Object.fromEntries(keys.map((name) => [name, { name, scripts: { build: 'run' } }]))
  const data = Buffer.from(JSON.stringify({ versions }))
  assert.equal(Array.isArray(new NativePackage(data).versions), false)
  assert.deepEqual(new Package(data).versions, expected)

  // A version named __proto__ sets the prototype instead of adding an own property.
  const input = Buffer.from(JSON.stringify({ versions: { ...expected, ['__proto__']: { name: 'proto' } } }))
  assert.equal(Array.isArray(new NativePackage(input).versions), false)
  const actual = new Package(input).versions
  assert.deepEqual({ ...actual }, expected)
  assert.deepEqual(Object.getPrototypeOf(actual), { name: 'proto' })
})

test('versions returns fresh nested objects and keeps the last duplicate manifest', () => {
  const data = Buffer.from(String.raw`{"versions":{
    "v2":{},"v3":{},"v4":{},"v5":{},"v6":{},"v7":{},"v8":{},
    "v1":{"name":"old"},
    "v\u0031":{
      "name":null,"ignored":1,"scripts":null,"_hasShrinkwrap":true,
      "maintainers":[{"email":null}],
      "dist":{"fileCount":2147483647,"unpackedSize":2147483648,"signatures":[]}
    }
  }}`)
  const pkg = new Package(data)
  const expected: Package['versions'] = {
    ...Object.fromEntries(Array.from({ length: 7 }, (_, i) => [`v${i + 2}`, {}])),
    v1: {
      hasShrinkwrap: true,
      maintainers: [{}],
      dist: { fileCount: 2147483647, unpackedSize: 2147483648, signatures: [] },
    },
  }
  const first = pkg.versions
  assert.deepEqual(first, expected)
  first.v1.maintainers![0].name = 'updated'
  first.v1.dist!.signatures!.push({ sig: 'new' })
  delete first.v1.hasShrinkwrap
  assert.deepEqual(pkg.versions, expected)
})

test.each([
  ['{"dist":{"fileCount":-1}}', /expected u32/],
  ['{"dist":{"unpackedSize":4294967296}}', /expected u32/],
  ['{"maintainers":false}', /expected a sequence/],
])('versions preserves the native error for %s', (manifest, message) => {
  const data = Buffer.from(`{"versions":{"ok":{},"bad":${manifest}}}`)
  const pkg = new Package(data)
  assert.throws(() => pkg.versions, { code: 'InvalidArg', message })
})

// Locate each serialized manifest in order, using byte offsets even for non-ASCII input.
function diffFixture(versions: Record<string, unknown>) {
  const data = Buffer.from(JSON.stringify({ description: '🚀', versions }))
  const addedVersions: DiffResult['addedVersions'] = []
  let offset = 0
  for (const [name, manifest] of Object.entries(versions)) {
    const bytes = Buffer.from(JSON.stringify(manifest))
    const start = data.indexOf(bytes, offset)
    assert.notEqual(start, -1)
    offset = start + bytes.length
    addedVersions.push([name, [start, offset]])
  }
  return { data, addedVersions }
}

test('diff keeps byte positions and fresh tuples for full, incremental and empty results', () => {
  const keys = ['', 'é', '雪🚀', 'a\0b', ...Array.from({ length: 256 }, (_, i) => `1.0.${i}`)]
  const versions = Object.fromEntries(keys.map((name) => [name, { name }]))
  const { data, addedVersions } = diffFixture(versions)
  const pkg = new Package(data)
  const full = pkg.diff([])
  assert.deepEqual(full, { addedVersions, removedVersions: [] })
  full.addedVersions[0][1][0] = 0
  assert.deepEqual(pkg.diff(keys.slice(0, -1)), { addedVersions: addedVersions.slice(-1), removedVersions: [] })
  assert.deepEqual(pkg.diff(keys), { addedVersions: [], removedVersions: [] })
  assert.deepEqual(pkg.diff(['雪🚀', 'gone', 'gone', '已移除']), {
    addedVersions: addedVersions.filter(([key]) => key !== '雪🚀'),
    removedVersions: ['gone', '已移除'],
  })
  assert.deepEqual(pkg.diff([]), { addedVersions, removedVersions: [] })
})

test('raw batches keep whole strings, empty values and byte positions across chunk boundaries', () => {
  const keys = ['雪'.repeat(21844) + '🚀', '', '𐐷', 'a', 'b', 'c', 'd', 'e']
  const versions = Object.fromEntries(keys.map((key) => [key, { name: key, funding: ['', key, '🚀', ''] }]))
  const { data, addedVersions } = diffFixture(versions)
  const pkg = new Package(data)
  const native = new NativePackage(data)
  for (const transfer of [native.diff([]), native.versions]) {
    assert.ok(Array.isArray(transfer))
    assert.ok(transfer[1] instanceof Uint32Array)
    assert.ok(transfer[0].length > 1)
    for (const chunk of transfer[0]) assert.ok(Buffer.byteLength(chunk) <= 64 * 1024)
  }
  assert.deepEqual(pkg.versions, versions)
  assert.deepEqual(pkg.diff([]), { addedVersions, removedVersions: [] })
  assert.equal(Array.isArray(native.diff(['a'])), false)
  assert.deepEqual(pkg.diff(['a']), {
    addedVersions: addedVersions.filter(([key]) => key !== 'a'),
    removedVersions: [],
  })
  delete versions.a
  const small = Buffer.from(JSON.stringify({ versions }))
  assert.equal(Array.isArray(new NativePackage(small).versions), false)
  assert.deepEqual(new Package(small).versions, versions)
})

test('oversized strings fall back to the original conversion without truncation', () => {
  const keys = [...Array.from({ length: 8 }, (_, i) => `v${i}`), 'x'.repeat(65537)]
  const versions = Object.fromEntries(keys.map((key) => [key, {}]))
  const { data, addedVersions } = diffFixture(versions)
  const native = new NativePackage(data)
  const pkg = new Package(data)
  assert.equal(Array.isArray(native.versions), false)
  assert.equal(Array.isArray(native.diff([])), false)
  assert.deepEqual(pkg.versions, versions)
  assert.deepEqual(pkg.diff([]), { addedVersions, removedVersions: [] })
})
