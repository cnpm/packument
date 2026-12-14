import { fileURLToPath } from 'node:url'

import { run } from './bench.mjs'
import { build } from './build.mjs'

const { Package } = build('raw')

function decodeVersions({ text, words }) {
  let index = 0
  let start = 0

  function string() {
    const end = words[index++]
    const value = text.slice(start, end)
    start = end
    return value
  }

  function array(read) {
    const values = new Array(words[index++])
    for (let i = 0; i < values.length; i++) values[i] = read()
    return values
  }

  function record(read) {
    const size = words[index++]
    const values = {}
    for (let i = 0; i < size; i++) values[string()] = read()
    return values
  }

  // Each mask follows the field order in raw.rs. A missing field has no
  // payload and must stay absent, even when its type permits a falsy value.
  function human() {
    const mask = words[index++]
    const value = {}
    if (mask & 1) value.name = string()
    if (mask & 2) value.email = string()
    if (mask & 4) value.url = string()
    return value
  }

  function signature() {
    const mask = words[index++]
    const value = {}
    if (mask & 1) value.sig = string()
    if (mask & 2) value.keyid = string()
    return value
  }

  function attestation() {
    const mask = words[index++]
    const value = {}
    if (mask & 1) value.url = string()
    if (mask & 2) value.provenance = words[index++] & 1 ? { predicateType: string() } : {}
    return value
  }

  function dist() {
    const mask = words[index++]
    const value = {}
    if (mask & 1) value.tarball = string()
    if (mask & 2) value.shasum = string()
    if (mask & 4) value.integrity = string()
    if (mask & 8) value.fileCount = words[index++]
    if (mask & 16) value.unpackedSize = words[index++]
    if (mask & 32) value.signatures = array(signature)
    if (mask & 64) value.attestations = attestation()
    return value
  }

  function version() {
    const mask = words[index++]
    const value = {}
    if (mask & 1) value.name = string()
    if (mask & 2) value.version = string()
    if (mask & 4) value.maintainers = array(human)
    if (mask & 8) value.dist = dist()
    if (mask & 16) value.funding = array(string)
    if (mask & 32) value.scripts = record(string)
    if (mask & 64) value.npmUser = human()
    if (mask & 128) value.description = string()
    if (mask & 256) value.hasShrinkwrap = words[index++] !== 0
    if (mask & 512) value.os = array(string)
    if (mask & 1024) value.cpu = array(string)
    if (mask & 2048) value.libc = array(string)
    return value
  }

  return record(version)
}

export class Raw extends Package {
  get versions() {
    return decodeVersions(this.versionsRaw())
  }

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

if (process.argv[1] === fileURLToPath(import.meta.url)) run({ napi: Package, raw: Raw })
