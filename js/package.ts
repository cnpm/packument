import { type DiffResult, Package as NativePackage, type Version } from '../index.js'
import { decodeDiff, decodeVersions, type RawDiff, type RawVersions } from './raw-transfer.js'

// Older native addons only implement the public methods. Only use a reader
// when the matching wire format is available on the native prototype.
const { __rawDiffV1, __rawVersionsV1 } = NativePackage.prototype as NativePackage & {
  __rawDiffV1?: (this: NativePackage, keys: string[]) => DiffResult | RawDiff
  __rawVersionsV1?: (this: NativePackage) => Record<string, Version> | RawVersions
}

export * from '../index.js'

export class Package extends NativePackage {
  #data: Buffer

  constructor(data: Buffer) {
    super(data)
    this.#data = data
  }

  override get versions(): Record<string, Version> {
    if (!__rawVersionsV1) return super.versions
    const result = __rawVersionsV1.call(this)
    return Array.isArray(result) ? decodeVersions(result) : result
  }

  override diff(existsVersions: string[]): DiffResult {
    if (!__rawDiffV1) return super.diff(existsVersions)
    const result = __rawDiffV1.call(this, existsVersions)
    return Array.isArray(result) ? decodeDiff(result) : result
  }

  getIn<T = unknown>(paths: string[]): T | undefined {
    const buffer = this.getBufferIn(paths)
    if (!buffer) {
      return undefined
    }
    // @ts-expect-error - JSON.parse can work with Uint8Array
    return JSON.parse(buffer) as T
  }

  getBufferIn(paths: string[]): Buffer | undefined {
    const position = this.getInPosition(paths)
    if (!position) {
      return undefined
    }
    return this.#data.subarray(position[0], position[1])
  }
}

// Keep the inherited Node-API properties visible to for...in.
Object.defineProperties(Package.prototype, {
  versions: { enumerable: true },
  diff: { enumerable: true },
})
