import { execFileSync } from 'node:child_process'
import { appendFileSync, copyFileSync, cpSync, mkdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const root = path.resolve(here, '../..')

// Build a private addon with the same Rust sources and locked dependencies.
// The package build never includes the experimental module.
export function build(name, extraFlags = []) {
  const work = path.join(root, 'target', name + '-transfer')
  const addon = path.join(work, 'transfer.node')
  mkdirSync(work, { recursive: true })
  for (const file of ['Cargo.toml', 'Cargo.lock', 'build.rs']) {
    copyFileSync(path.join(root, file), path.join(work, file))
  }
  cpSync(path.join(root, 'src'), path.join(work, 'src'), { recursive: true })
  copyFileSync(path.join(here, name + '.rs'), path.join(work, 'src/transfer.rs'))
  appendFileSync(path.join(work, 'src/lib.rs'), '\nmod transfer;\n')

  execFileSync('cargo', ['rustc', '--locked', '--release', '--lib', '--', ...extraFlags], {
    cwd: work,
    stdio: 'inherit',
    env: { ...process.env, CARGO_TARGET_DIR: path.join(work, 'target') },
  })
  const library = { darwin: 'libpackument.dylib', win32: 'packument.dll' }[process.platform] ?? 'libpackument.so'
  copyFileSync(path.join(work, 'target/release', library), addon)
  const { Package: NativePackage, ...bindings } = createRequire(import.meta.url)(addon)

  // Keep the input alive while Rust borrows it, as in js/package.ts.
  class Package extends NativePackage {
    #data

    constructor(data) {
      super(data)
      this.#data = data
    }
  }
  return { Package, ...bindings }
}
