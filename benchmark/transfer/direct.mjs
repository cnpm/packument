import './runtime.mjs'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync } from 'node:fs'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

import { run } from './bench.mjs'
import { build } from './build.mjs'

const include = path.resolve(process.execPath, '../../include/node')
const object = path.resolve(import.meta.dirname, '../../target/direct-transfer.o')
mkdirSync(path.dirname(object), { recursive: true })
execFileSync(
  process.env.CXX ?? 'c++',
  [
    '-std=c++20',
    '-O3',
    '-fPIC',
    '-fno-exceptions',
    '-fno-rtti',
    '-I',
    include,
    '-c',
    path.join(import.meta.dirname, 'v8.cc'),
    '-o',
    object,
  ],
  { stdio: 'inherit' },
)

const { Package, directCount, versionCounts } = build('direct', ['-C', 'link-arg=' + object, '-C', 'link-arg=-lc++'])

class V8 extends Package {
  get versions() {
    return this.versionsV8(false)
  }

  diff(keys) {
    return this.diffV8(keys, false)
  }
}

class Direct extends Package {
  get versions() {
    return this.versionsV8(true)
  }

  diff(keys) {
    return this.diffV8(keys, true)
  }
}

const variants = { napi: Package }
const raw = process.argv.indexOf('--raw')
if (raw !== -1) {
  assert.ok(process.argv[raw + 1], 'Pass the path to raw.mjs after --raw')
  variants.raw = (await import(pathToFileURL(process.argv[raw + 1]).href)).Raw
}
run(
  { ...variants, v8: V8, direct: Direct },
  (data, keys) => {
    // Verify the fast path separately so a fallback cannot hide a regression.
    const { addedVersions } = new Direct(data).diff([])
    const written = directCount()
    assert.equal(addedVersions.length, keys.length)
    assert.ok(written > 0 && written <= keys.length, 'Expected direct writes for a full diff')
    console.log(`${written}/${keys.length} rows written directly`)
  },
  (data, keys) => {
    const versions = new Direct(data).versions
    assert.equal(Object.keys(versions).length, keys.length)
    const counts = versionCounts()
    for (const [i, kind] of ['strings', 'arrays', 'objects'].entries()) {
      const written = counts[2 * i]
      const total = counts[2 * i + 1]
      console.log(written + '/' + total, kind, 'written directly')
      assert.ok(written > 0 && written <= total, 'Expected direct writes for ' + kind)
    }
  },
)
