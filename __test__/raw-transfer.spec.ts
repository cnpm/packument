import assert from 'node:assert/strict'

import { test } from 'vite-plus/test'

import { Package as NativePackage } from '../index.js'
import { Package } from '../js/package.js'

// Exercise both sides of the wire format, so an old addon cannot make
// an equivalence check pass by always taking the compatibility path.
type TransferPackage = NativePackage & {
  __rawVersionsV1(): unknown
  __rawDiffV1(keys: string[]): unknown
}

test('versions matches the native getter for every combination of optional fields', () => {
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
  const versions: Record<string, unknown> = {}
  for (let mask = 0; mask < 2 ** fields.length; mask++) {
    versions[`v${mask}`] = Object.fromEntries(fields.filter((_, bit) => mask & (1 << bit)))
  }
  const data = Buffer.from(JSON.stringify({ versions }))
  assert.deepEqual(new Package(data).versions, new NativePackage(data).versions)
})

test('versions preserves dynamic keys in version and script maps', () => {
  const keys = ['', 'a\0b', 'a"b', '雪🚀', '0', 'toString', 'constructor', 'hasOwnProperty']
  const scripts = Object.fromEntries(keys.map((key) => [key, `run ${key}`]))
  const versions = Object.fromEntries(keys.map((name) => [name, { name, scripts }]))
  const data = Buffer.from(JSON.stringify({ versions }))
  const native = new NativePackage(data) as TransferPackage
  assert.ok(Array.isArray(native.__rawVersionsV1()))
  assert.deepEqual(new Package(data).versions, native.versions)
})

test('versions preserves the native handling of __proto__ keys', () => {
  const keys = ['__proto__', ...Array.from({ length: 8 }, (_, i) => `v${i}`)]
  const scripts = Object.fromEntries(keys.map((key) => [key, `run ${key}`]))
  const versions = Object.fromEntries(keys.map((name) => [name, { name, scripts }]))
  const data = Buffer.from(JSON.stringify({ versions }))
  const actual = new Package(data).versions
  const expected = new NativePackage(data).versions
  // A version named __proto__ can give each result its own distinct prototype.
  assert.deepEqual({ ...actual }, { ...expected })
  assert.deepEqual(Object.getPrototypeOf(actual), Object.getPrototypeOf(expected))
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
  const expected = new NativePackage(data).versions
  const first = pkg.versions
  assert.deepEqual(first, expected)
  first.v1.maintainers![0].name = 'updated'
  first.v1.dist!.signatures!.push({ sig: 'new' })
  delete first.v1.hasShrinkwrap
  assert.deepEqual(pkg.versions, expected)
})

test.each(['{"dist":{"fileCount":-1}}', '{"dist":{"unpackedSize":4294967296}}', '{"maintainers":false}'])(
  'versions preserves the native error for %s',
  (manifest) => {
    const data = Buffer.from(`{"versions":{"ok":{},"bad":${manifest}}}`)
    function readError(pkg: NativePackage) {
      try {
        void pkg.versions
      } catch (error) {
        return error
      }
      assert.fail('Expected versions to throw')
    }
    assert.deepEqual(readError(new Package(data)), readError(new NativePackage(data)))
  },
)

test('diff keeps byte positions and fresh tuples for full, incremental and empty results', () => {
  const keys = ['', 'é', '雪🚀', 'a\0b', ...Array.from({ length: 256 }, (_, i) => `1.0.${i}`)]
  const versions = Object.fromEntries(keys.map((name) => [name, { name }]))
  const data = Buffer.from(JSON.stringify({ description: '🚀', versions }))
  const pkg = new Package(data)
  const native = new NativePackage(data)
  const full = pkg.diff([])
  assert.deepEqual(full, native.diff([]))
  for (const [name, [start, end]] of full.addedVersions) {
    assert.equal(data.toString('utf8', start, end), JSON.stringify({ name }))
  }
  full.addedVersions[0][1][0] = 0
  for (const local of [keys.slice(0, -1), keys, ['雪🚀', 'gone', 'gone', '已移除'], []]) {
    assert.deepEqual(pkg.diff(local), native.diff(local))
  }
})

test('raw batches keep whole strings, empty values and byte positions across chunk boundaries', () => {
  const keys = ['雪'.repeat(21844) + '🚀', '', '𐐷', 'a', 'b', 'c', 'd', 'e']
  const versions = Object.fromEntries(keys.map((key) => [key, { name: key, funding: ['', key, '🚀', ''] }]))
  const data = Buffer.from(JSON.stringify({ versions }))
  const pkg = new Package(data)
  const native = new NativePackage(data) as TransferPackage
  for (const transfer of [native.__rawDiffV1([]), native.__rawVersionsV1()]) {
    assert.ok(Array.isArray(transfer))
    assert.ok(transfer[0].length > 1)
    for (const chunk of transfer[0]) assert.ok(Buffer.byteLength(chunk) <= 64 * 1024)
  }
  assert.deepEqual(pkg.versions, native.versions)
  assert.deepEqual(pkg.diff([]), native.diff([]))
  assert.equal(Array.isArray(native.__rawDiffV1(['a'])), false)
  assert.deepEqual(pkg.diff(['a']), native.diff(['a']))
})

test('oversized strings fall back to the original conversion without truncation', () => {
  const keys = [...Array.from({ length: 8 }, (_, i) => `v${i}`), 'x'.repeat(65537)]
  const data = Buffer.from(JSON.stringify({ versions: Object.fromEntries(keys.map((key) => [key, {}])) }))
  const native = new NativePackage(data) as TransferPackage
  const pkg = new Package(data)
  assert.equal(Array.isArray(native.__rawVersionsV1()), false)
  assert.equal(Array.isArray(native.__rawDiffV1([])), false)
  assert.deepEqual(pkg.versions, native.versions)
  assert.deepEqual(pkg.diff([]), native.diff([]))
})
