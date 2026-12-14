import { run } from './bench.mjs'
import { build } from './build.mjs'

const { Package } = build('raw')

class Raw extends Package {
  diff(keys) {
    const { names, positions, removedVersions } = this.diffRaw(keys)
    const addedVersions = new Array(positions.length / 3)
    let nameStart = 0
    for (let i = 0, j = 0; i < positions.length; i += 3, j++) {
      const nameEnd = positions[i]
      addedVersions[j] = [names.slice(nameStart, nameEnd), [positions[i + 1], positions[i + 2]]]
      nameStart = nameEnd
    }
    return { addedVersions, removedVersions }
  }
}

run({ napi: Package, raw: Raw })
