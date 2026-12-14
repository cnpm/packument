import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'

import { Package as NativePackage } from '../../index.js'
import { Package as Raw } from '../../js/index.js'
import { run } from './bench.mjs'

export { Raw }

// Keep the borrowed input alive just as the public wrapper does.
class Baseline extends NativePackage {
  #data

  constructor(data) {
    super(data)
    this.#data = data
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  run(
    { napi: Baseline, raw: Raw },
    (data) => assert.ok(Array.isArray(new Baseline(data).__rawDiffV1([])), 'Expected a raw full diff'),
    (data) => assert.ok(Array.isArray(new Baseline(data).__rawVersionsV1()), 'Expected raw versions'),
  )
}
