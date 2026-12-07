/**
 * Print a Markdown report comparing the LLVM and Forge builds.
 *
 * node .github/forge-bench/report.ts <out dir>
 *
 * Reads <name>.time and <name>.node written by build.sh, and
 * hot-<variant>-<round>.json written by benchmark/bench_hot_paths.ts.
 */
import fs from 'node:fs'
import path from 'node:path'

const out = process.argv[2]
if (!out) throw new Error('usage: report.ts <out dir>')

const builds = [
  ['llvm-cold', 'LLVM, cold target/'],
  ['llvm-touch', 'LLVM, src/lib.rs edited'],
  ['forge-cold', 'Forge, cold target/ and store'],
  ['forge-touch', 'Forge, src/lib.rs edited'],
  ['forge-store', 'Forge, cold target/, warm store'],
]

const lines: string[] = []
const fmt = (n: number, digits = 2) => n.toFixed(digits)
const pct = (ratio: number) => `${ratio >= 1 ? '+' : ''}${fmt((ratio - 1) * 100, 1)}%`
const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b)
  const mid = sorted.length >> 1
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2
}

lines.push('#### Build time', '')
lines.push('| Build | Wall (s) | User (s) | Sys (s) | Addon size (bytes) |')
lines.push('| --- | ---: | ---: | ---: | ---: |')
for (const [name, label] of builds) {
  const timeFile = path.join(out, `${name}.time`)
  if (!fs.existsSync(timeFile)) {
    lines.push(`| ${label} | n/a | n/a | n/a | n/a |`)
    continue
  }
  const [real, user, sys] = fs.readFileSync(timeFile, 'utf8').trim().split(/\s+/).map(Number)
  const nodeFile = path.join(out, `${name}.node`)
  const size = fs.existsSync(nodeFile) ? fs.statSync(nodeFile).size : NaN
  lines.push(`| ${label} | ${fmt(real)} | ${fmt(user)} | ${fmt(sys)} | ${size} |`)
}

const runs = new Map<string, Map<string, number[]>>()
let cpu: string | undefined
for (const file of fs.readdirSync(out)) {
  const match = /^hot-(\w+)-\d+\.json$/.exec(file)
  if (!match) continue
  const variant = match[1]
  const report = JSON.parse(fs.readFileSync(path.join(out, file), 'utf8'))
  cpu ??= report.cpu
  const results: { name: string; medianMs: number }[] = report.results
  for (const { name, medianMs } of results) {
    let byVariant = runs.get(name)
    if (!byVariant) runs.set(name, (byVariant = new Map()))
    byVariant.set(variant, [...(byVariant.get(variant) ?? []), medianMs])
  }
}

if (runs.size > 0) {
  lines.push('', '#### Runtime (benchmark/bench_hot_paths.ts)', '')
  if (cpu) lines.push(`CPU: ${cpu}.`, '')
  lines.push('Median latency per task, median across rounds. Ratio below 1 means Forge is faster.', '')
  lines.push('| Task | LLVM (µs) | Forge (µs) | Forge / LLVM |')
  lines.push('| --- | ---: | ---: | ---: |')
  let logSum = 0
  let count = 0
  for (const [name, byVariant] of runs) {
    const llvm = byVariant.get('llvm')
    const forge = byVariant.get('forge')
    if (!llvm || !forge) continue
    const a = median(llvm)
    const b = median(forge)
    const ratio = b / a
    logSum += Math.log(ratio)
    count++
    lines.push(`| ${name} | ${fmt(a * 1000, 1)} | ${fmt(b * 1000, 1)} | ${fmt(ratio, 3)} (${pct(ratio)}) |`)
  }
  if (count > 0) {
    const geomean = Math.exp(logSum / count)
    lines.push(`| **Geometric mean** | | | **${fmt(geomean, 3)} (${pct(geomean)})** |`)
  }
}

console.log(lines.join('\n'))
