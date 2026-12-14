import assert from 'node:assert/strict'

// The experiment assumes the stock, uncompressed 64-bit Node build.
const { variables } = process.config
assert.equal(process.release.name, 'node')
assert.equal(process.version, 'v26.15.0')
assert.equal(process.versions.v8, '14.6.202.34-node.58')
assert.equal(process.arch, 'arm64')
assert.equal(process.platform, 'darwin')
assert.equal(variables.debug_node, false)
assert.equal(variables.v8_enable_pointer_compression, 0)
assert.equal(variables.v8_enable_sandbox, 0)
assert.equal(variables.v8_enable_31bit_smis_on_64bit_arch, 0)
