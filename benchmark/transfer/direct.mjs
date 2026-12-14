import './runtime.mjs'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync } from 'node:fs'
import path from 'node:path'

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

const { Package, directCount } = build('direct', ['-C', 'link-arg=' + object, '-C', 'link-arg=-lc++'])

class V8 extends Package {
  diff(keys) {
    return this.diffV8(keys, false)
  }
}

class Direct extends Package {
  diff(keys) {
    return this.diffV8(keys, true)
  }
}

run({ napi: Package, v8: V8, direct: Direct }, (data, keys) => {
  // Verify the fast path separately so a fallback cannot hide a regression.
  const { addedVersions } = new Direct(data).diff([])
  const written = directCount()
  assert.equal(addedVersions.length, keys.length)
  assert.ok(written > 0 && written <= keys.length, 'Expected direct writes for a full diff')
  console.log(`${written}/${keys.length} rows written directly`)
})
