import fs from 'node:fs'
import path from 'node:path'

import { test, expect } from 'vite-plus/test'

import { Package } from '../js/package.js'

const fixtures = path.join(import.meta.dirname, 'fixtures')

test('create package metadata instance from buffer', () => {
  const data = fs.readFileSync(path.join(fixtures, 'a.json'))
  const pkg = new Package(data)
  // console.log(pkg);
  expect(pkg.name).toBe('a')
  expect(pkg.description).toBe('Mocking framework')
  // t.is(pkg.readme, 'Mocking framework');
  // console.log(pkg.readme);
  expect(pkg.readme).toBeTruthy()
  expect(pkg.readme).toMatch(/The mocking framework can be used in any JavaScript testing framework/)
  const readmePosition = pkg.readmePosition
  // console.log(readmePosition);
  const readme = JSON.parse(data.subarray(readmePosition![0], readmePosition![1]).toString())
  expect(readme).toBe(pkg.readme)
  expect(readmePosition).toEqual([100992, 119796])
  expect(pkg.time).toBeTruthy()
  // console.log(pkg.time);
  expect(pkg.time?.modified).toBe('2025-07-31T11:36:55.508Z')
  expect(pkg.isUnpublished).toBe(false)

  // console.log(pkg.versions);
  expect(pkg.getLatestVersion()).matchSnapshot()
})

test('should detect unpublished package', () => {
  const data = fs.readFileSync(path.join(fixtures, 'unpublished.json'))
  let pkg = new Package(data)
  expect(pkg.isUnpublished).toBe(true)
  pkg = new Package(Buffer.from('{}'))
  expect(pkg.isUnpublished).toBe(false)
  pkg = new Package(Buffer.from('{"time": {}}'))
  expect(pkg.isUnpublished).toBe(false)
  pkg = new Package(Buffer.from('{"time": {"unpublished": "2022-01-14T12:34:23.941Z"}}'))
  expect(pkg.isUnpublished).toBe(true)
  pkg = new Package(
    Buffer.from('{"time": {"unpublished": {"time": "2022-01-14T12:34:23.941Z", "versions": ["0.0.1"]}}}'),
  )
  expect(pkg.isUnpublished).toBe(true)
  pkg = new Package(Buffer.from('{"time": {"unpublished": null}}'))
  expect(pkg.isUnpublished).toBe(false)
})

test('should throw error when data is not a valid package metadata', () => {
  expect(() => {
    new Package(Buffer.from('invalid'))
  }).toThrow(/Invalid JSON value at line 1 column 1/)
})

test('should get latest version', () => {
  const data = fs.readFileSync(path.join(fixtures, 'npm.json'))
  const pkg = new Package(data)
  expect(pkg.getLatestVersion()).matchSnapshot()
})

test('should get dist.attestations and dist.provenance', () => {
  const data = fs.readFileSync(path.join(fixtures, 'obug.json'))
  const pkg = new Package(data)
  expect(pkg.getLatestVersion()!.dist).matchSnapshot()
})

test('should get diff versions', () => {
  const data = fs.readFileSync(path.join(fixtures, 'obug.json'))
  const pkg = new Package(data)
  const diff = pkg.diff(['1.0.0', '1.0.1', '10000000.222.111'])
  // sort the diff by version, make sure snapshot is stable
  diff.addedVersions.sort((a, b) => a[0].localeCompare(b[0]))
  diff.removedVersions.sort()
  expect(diff).matchSnapshot()
  const [version, position] = diff.addedVersions[0]
  const firstVersionData = JSON.parse(data.subarray(position[0], position[1]).toString())
  expect(version).toBe(firstVersionData.version)
  expect(firstVersionData).matchSnapshot()
})

test('should get dist-tags', () => {
  const data = fs.readFileSync(path.join(fixtures, 'obug.json'))
  const pkg = new Package(data)
  expect(pkg.distTags).matchSnapshot()
})

test('should get dist-tags with invalid data', () => {
  let pkg = new Package(Buffer.from('{}'))
  expect(pkg.distTags).toBeNull()
  pkg = new Package(Buffer.from('{"dist-tags": null}'))
  expect(pkg.distTags).toBeNull()
  pkg = new Package(Buffer.from('{"dist-tags": {}}'))
  expect(pkg.distTags).toEqual({})
  pkg = new Package(Buffer.from('{"dist-tags": []}'))
  expect(pkg.distTags).toEqual({})
})

test('should get maintainers', () => {
  const data = fs.readFileSync(path.join(fixtures, 'obug.json'))
  const pkg = new Package(data)
  expect(pkg.maintainers).matchSnapshot()
})

test('should get maintainers with invalid data', () => {
  let pkg = new Package(Buffer.from('{}'))
  expect(pkg.maintainers).toBeNull()
  pkg = new Package(Buffer.from('{"maintainers": null}'))
  expect(pkg.maintainers).toBeNull()
  pkg = new Package(Buffer.from('{"maintainers": {"name": "test"}}'))
  expect(pkg.maintainers).toEqual([])
  pkg = new Package(Buffer.from('{"maintainers": {}}'))
  expect(pkg.maintainers).toEqual([])
  pkg = new Package(Buffer.from('{"maintainers": []}'))
  expect(pkg.maintainers).toEqual([])
})

test('should get repository from fixture', () => {
  const data = fs.readFileSync(path.join(fixtures, 'obug.json'))
  const pkg = new Package(data)
  expect(pkg.repository).matchSnapshot()
})

test('should get repository from string', () => {
  const pkg = new Package(Buffer.from('{"repository": "https://github.com/sxzz/obug.git"}'))
  expect(pkg.repository).matchSnapshot()
})

test('should get repository from object', () => {
  const pkg = new Package(Buffer.from('{"repository": {"type": "git", "url": "https://github.com/sxzz/obug.git"}}'))
  expect(pkg.repository).matchSnapshot()
})

test('should get repository with invalid data', () => {
  let pkg = new Package(Buffer.from('{}'))
  expect(pkg.repository).toBeNull()
  pkg = new Package(Buffer.from('{"repository": null}'))
  expect(pkg.repository).toBeNull()
  pkg = new Package(Buffer.from('{"repository": {}}'))
  expect(pkg.repository).toEqual({})
  pkg = new Package(Buffer.from('{"repository": []}'))
  expect(pkg.repository).toBeNull()
  pkg = new Package(Buffer.from('{"repository": 1}'))
  expect(pkg.repository).toBeNull()
})

test('should getIn work correctly', () => {
  const data = fs.readFileSync(path.join(fixtures, 'obug.json'))
  const pkg = new Package(data)
  expect(pkg.getIn(['versions', '1.0.0', 'name'])).toEqual('obug')
  expect(pkg.getIn(['versions', '1.0.0'])).toMatchSnapshot()
})

test('should throw error when get in with invalid paths', () => {
  expect(() => new Package(Buffer.from('{}')).getIn([])).toThrow(/paths should not be empty array/)
})

test('should get _npmUser from version', () => {
  const data = fs.readFileSync(path.join(fixtures, 'a.json'))
  const pkg = new Package(data)
  // getIn returns raw JSON, so the field name is _npmUser (as in JSON)
  // When accessing through typed Version object, it's npmUser (TypeScript convention)
  const version = pkg.getIn<any>(['versions', '0.0.1'])
  expect(version._npmUser).toBeTruthy()
  expect(version._npmUser.name).toBe('adlanelm')
  expect(version._npmUser.email).toBe('adlan.elm@gmail.com')

  // Also test via the typed interface
  const latestVersion = pkg.getLatestVersion()
  if (latestVersion && latestVersion.npmUser) {
    expect(latestVersion.npmUser.name).toBeTruthy()
    expect(latestVersion.npmUser.email).toBeTruthy()
  }
})

test('should handle missing _npmUser field', () => {
  // Test with package that has no _npmUser field at all
  const pkgWithoutNpmUser = new Package(
    Buffer.from(
      JSON.stringify({
        name: 'test-pkg',
        'dist-tags': { latest: '1.0.0' },
        versions: {
          '1.0.0': {
            name: 'test-pkg',
            version: '1.0.0',
            dist: { tarball: 'https://example.com/test.tgz' },
          },
        },
      }),
    ),
  )
  const latestVersion = pkgWithoutNpmUser.getLatestVersion()
  expect(latestVersion).toBeTruthy()
  expect(latestVersion!.npmUser).toBeUndefined()

  // Also test via raw JSON access
  const version = pkgWithoutNpmUser.getIn<any>(['versions', '1.0.0'])
  expect(version._npmUser).toBeUndefined()
})

test('should preserve escaped version keys and byte positions', () => {
  const data = Buffer.from(
    String.raw`{"before":{"text":"雪 } ] \\\""},"ver\u0073ions":{"1.0.0\u002d雪":{"name":"雪","version":"1.0.0-雪"},"2.0.0":{"version":"2.0.0"}},"dist-tags":{"latest":"1.0.0-雪"}}`,
  )
  const pkg = new Package(data)
  expect(pkg.getLatestVersion()).toEqual({ name: '雪', version: '1.0.0-雪' })
  expect(Object.keys(pkg.versions).sort()).toEqual(['1.0.0-雪', '2.0.0'])
  const diff = pkg.diff(['2.0.0', 'missing', 'missing'])
  expect(diff.removedVersions).toEqual(['missing'])
  expect(diff.addedVersions).toHaveLength(1)
  const [key, [start, end]] = diff.addedVersions[0]
  expect(key).toBe('1.0.0-雪')
  expect(data.subarray(start, end).toString()).toBe('{"name":"雪","version":"1.0.0-雪"}')
})

test('should preserve duplicate key behavior when scanning versions', () => {
  const data = Buffer.from(
    '{"versions":{"1.0.0":null,"1.0.0":{"version":"first"},"1.0.0":{"version":"last"}},"versions":{"2.0.0":{}},"dist-tags":{"latest":false,"latest":"1.0.0"}}',
  )
  const pkg = new Package(data)
  expect(pkg.getLatestVersion()).toEqual({ version: 'first' })
  const diff = pkg.diff([])
  expect(diff.addedVersions).toHaveLength(1)
  const [key, [start, end]] = diff.addedVersions[0]
  expect(key).toBe('1.0.0')
  expect(data.subarray(start, end).toString()).toBe('{"version":"last"}')
  expect(() => pkg.versions).toThrow()
})

test.each([null, [], 42, 'versions'])('should handle a non-object versions value: %j', (versions) => {
  const pkg = new Package(Buffer.from(JSON.stringify({ versions, 'dist-tags': { latest: '1.0.0' } })))
  expect(pkg.versions).toEqual({})
  expect(pkg.getLatestVersion()).toBeNull()
  expect(pkg.diff(['1.0.0'])).toEqual({ addedVersions: [], removedVersions: ['1.0.0'] })
})

test('should exclude whitespace from primitive version positions', () => {
  const data = Buffer.from('{"versions":{"number":1.5e+10 \r\n\t,"null":null ,"boolean":false }}')
  const pkg = new Package(data)
  const values = Object.fromEntries(
    pkg.diff([]).addedVersions.map(([key, [start, end]]) => [key, data.subarray(start, end).toString()]),
  )
  expect(values).toEqual({ number: '1.5e+10', null: 'null', boolean: 'false' })
})

test.each([
  '{"versions":{"unused":{"bad":tru}},"dist-tags":{"latest":"missing"}}',
  '{"versions":{"unused":{"bad":"\\q"}}}',
  '{"versions":{"unused":{"bad":01}}}',
  '{"versions":{}} trailing',
])('should still reject invalid JSON before accessing versions: %s', (raw) => {
  expect(() => new Package(Buffer.from(raw))).toThrow()
})

test('should throw from getMetaInfo when the root is a string with escapes', () => {
  const pkg = new Package(Buffer.from(' "hello\\nworld" '))
  expect(pkg.name).toBeNull()
  expect(() => pkg.getMetaInfo()).toThrow(/invalid type: string/)
})

test.each(['{"name":"x","\\uD800":0,"description":"y"}', '{"name":"x","versions":{"1.0.0":{},"\\uD800":{}}}'])(
  'should throw from getMetaInfo when a key does not decode: %s',
  (raw) => {
    const pkg = new Package(Buffer.from(raw))
    expect(pkg.name).toBe('x')
    expect(() => pkg.getMetaInfo()).toThrow(/Invalid surrogate/)
  },
)

test.each([
  '{"repository":"\\uDC00","name":"x"}',
  '{"repository":{"type":"git","url":"\\uD800"},"name":"x"}',
  '{"name":"x","repository":"\\uDC00"}',
])('should throw from getMetaInfo when a repository string does not decode: %s', (raw) => {
  const pkg = new Package(Buffer.from(raw))
  expect(pkg.name).toBe('x')
  expect(() => pkg.getMetaInfo()).toThrow(/Expected this character to be either a ',' or a '}'/)
})

test.each(['[]', '1', '{"url":1}', 'null'])(
  'should drop an unsupported repository in getMetaInfo: %s',
  (repository) => {
    const meta = new Package(Buffer.from(`{"repository":${repository},"name":"x"}`)).getMetaInfo()
    expect(meta.name).toBe('x')
    expect(meta.repository).toBeUndefined()
  },
)
