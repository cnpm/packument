import { type DiffResult, Package as NativePackage, type Version } from '../index.js'
import { decodeDiff, decodeVersions } from './raw-transfer.js'

export * from '../index.js'

export class Package extends NativePackage {
  #data: Buffer

  constructor(data: Buffer) {
    super(data)
    this.#data = data
  }

  override get versions(): Record<string, Version> {
    return decodeVersions(super.versions)
  }

  /**
   * Compare local versions with the package. Each added version includes
   * the start and end byte offsets of its manifest in the input buffer.
   */
  override diff(existsVersions: string[]): DiffResult {
    return decodeDiff(super.diff(existsVersions))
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
