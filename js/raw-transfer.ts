import type { Attestation, DiffResult, Dist, Human, Package, Signature, Version } from '../index.js'

// Rust packs whole strings into each chunk. A length counts UTF-16 code units,
// so a non-ASCII string never changes the position of the next value.
function stringReader(chunks: string[]) {
  let chunk = 0
  let text = chunks[chunk]
  let offset = 0
  return (length: number) => {
    if (offset + length > text.length) {
      text = chunks[++chunk]
      offset = 0
    }
    const start = offset
    offset += length
    return text.slice(start, offset)
  }
}

export function decodeDiff(result: ReturnType<Package['diff']>): DiffResult {
  if (!Array.isArray(result)) return result
  const [chunks, words, removedVersions] = result
  const read = stringReader(chunks)
  const addedVersions: DiffResult['addedVersions'] = []
  for (let i = 0; i < words.length; i += 3) {
    addedVersions.push([read(words[i]), [words[i + 1], words[i + 2]]])
  }
  return { addedVersions, removedVersions }
}

export function decodeVersions(result: Package['versions']): Record<string, Version> {
  if (!Array.isArray(result)) return result
  const [chunks, words] = result
  const read = stringReader(chunks)
  let index = 0
  function string() {
    return read(words[index++])
  }

  function array<T>(read: () => T): T[] {
    const size = words[index++]
    const values: T[] = []
    for (let i = 0; i < size; i++) values.push(read())
    return values
  }

  function record<T>(read: () => T): Record<string, T> {
    const size = words[index++]
    const values: Record<string, T> = {}
    for (let i = 0; i < size; i++) values[string()] = read()
    return values
  }

  // Each mask follows the field order in src/raw_transfer.rs. A missing field has no
  // payload and must stay absent, even when its type permits a falsy value.
  function human(): Human {
    const mask = words[index++]
    const value: Human = {}
    if (mask & 1) value.name = string()
    if (mask & 2) value.email = string()
    if (mask & 4) value.url = string()
    return value
  }

  function signature(): Signature {
    const mask = words[index++]
    const value: Signature = {}
    if (mask & 1) value.sig = string()
    if (mask & 2) value.keyid = string()
    return value
  }

  function attestation(): Attestation {
    const mask = words[index++]
    const value: Attestation = {}
    if (mask & 1) value.url = string()
    if (mask & 2) value.provenance = words[index++] & 1 ? { predicateType: string() } : {}
    return value
  }

  function dist(): Dist {
    const mask = words[index++]
    const value: Dist = {}
    if (mask & 1) value.tarball = string()
    if (mask & 2) value.shasum = string()
    if (mask & 4) value.integrity = string()
    if (mask & 8) value.fileCount = words[index++]
    if (mask & 16) value.unpackedSize = words[index++]
    if (mask & 32) value.signatures = array(signature)
    if (mask & 64) value.attestations = attestation()
    return value
  }

  function version(): Version {
    const mask = words[index++]
    const value: Version = {}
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
