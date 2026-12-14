import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { Package as NativePackage } from '../../index.js'
import { Package as Raw } from '../../js/index.js'
import { run } from './bench.mjs'

export { Raw }

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  // The current binding returns batches. Use an independent build of the
  // original binding as the reference for both correctness and timing.
  const index = process.argv.indexOf('--baseline')
  const path = index === -1 ? 'target/pre-raw.node' : process.argv[index + 1]
  assert.ok(path?.endsWith('.node') && existsSync(path), 'Use --baseline to specify the original .node file')
  const { Package } = createRequire(import.meta.url)(resolve(path))
  class Baseline extends Package {
    #data

    constructor(data) {
      super(data)
      this.#data = data
    }
  }

  run(
    { napi: Baseline, raw: Raw },
    (data) => assert.ok(Array.isArray(new NativePackage(data).diff([])), 'Expected a raw full diff'),
    (data) => assert.ok(Array.isArray(new NativePackage(data).versions), 'Expected raw versions'),
  )
}
