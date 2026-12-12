#!/usr/bin/env node
// Prepares docs/mockups/: copies (refreshes) the kit, the mermaid file for the screen map, and
// the starter index.html only if there is none yet. Usage: node setup.mjs [docsDir=docs] [--variants <screen>]
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const args = process.argv.slice(2)
const docs = path.resolve(args.find((a) => !a.startsWith('--') && args[args.indexOf(a) - 1] !== '--variants') || 'docs')
const out = path.join(docs, 'mockups')
fs.mkdirSync(path.join(out, 'kit'), { recursive: true })
for (const f of fs.readdirSync(path.join(here, 'kit'))) fs.copyFileSync(path.join(here, 'kit', f), path.join(out, 'kit', f))

const mermaidDst = path.join(docs, 'assets', 'mermaid.min.js')
const mermaidSrc = [path.join(here, '..', 'architecture', 'vendor', 'mermaid.min.js'), path.join(here, 'vendor', 'mermaid.min.js')].find((p) => fs.existsSync(p))
if (!fs.existsSync(mermaidDst) && mermaidSrc) {
  fs.mkdirSync(path.dirname(mermaidDst), { recursive: true })
  fs.copyFileSync(mermaidSrc, mermaidDst)
}

const made = []
const index = path.join(out, 'index.html')
if (!fs.existsSync(index)) {
  fs.copyFileSync(path.join(here, 'templates', 'index.html'), index)
  made.push('index.html')
}
const vi = args.indexOf('--variants')
if (vi >= 0) {
  const name = (args[vi + 1] || 'ekran').replace(/[^\w-]/g, '')
  const file = path.join(out, `variants-${name}.html`)
  if (!fs.existsSync(file)) {
    fs.copyFileSync(path.join(here, 'templates', 'variants.html'), file)
    made.push(path.basename(file))
  }
}
console.log(`kit -> ${path.join(out, 'kit')}; mermaid ${fs.existsSync(mermaidDst) ? 'ok' : 'missing (screen map falls back to a table)'}; new: ${made.join(', ') || 'none'}`)
