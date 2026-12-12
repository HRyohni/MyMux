// Writes a long stored conversation for measuring how the chat renders thousands of messages.
// node crates/app/tools/gen-long-chat.mjs <claude-config-dir> <cwd> [turns=1500]
// Then run mymux with CLAUDE_CONFIG_DIR=<claude-config-dir> MYMUX_CWD=<cwd> MYMUX_AUTORESUME=latest
// (and a temp MYMUX_USER_DATA). Every turn is a prompt and a reply, so 1500 turns are 3000 chat items;
// every fifth reply edits a file first, every seventh carries a code block.
import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { randomUUID } from 'node:crypto'

const [configDir, cwd, turnsArg] = process.argv.slice(2)
if (!configDir || !cwd) {
  console.error('usage: gen-long-chat.mjs <claude-config-dir> <cwd> [turns]')
  process.exit(1)
}
const turns = Number(turnsArg || 1500)
// Like the CLI: every UTF-16 unit that is not an ASCII letter or digit becomes '-'.
const dirName = [...cwd].map((c) => (/[A-Za-z0-9]/.test(c) ? c : '-'.repeat(c.length))).join('')
const dir = join(configDir, 'projects', dirName)
mkdirSync(dir, { recursive: true })
const sessionId = randomUUID()
const words = 'the parser reads each token and the renderer keeps a cache of measured heights so that scrolling stays smooth even when a reply is long'.split(' ')
const sentence = (n, seed) => Array.from({ length: n }, (_, i) => words[(seed * 7 + i * 3) % words.length]).join(' ')

let parent = null
let t = Date.parse('2026-12-01T09:00:00Z')
const lines = []
const push = (e) => {
  const uuid = randomUUID()
  t += 1500
  lines.push(JSON.stringify({ parentUuid: parent, isSidechain: false, userType: 'external', cwd, sessionId, version: '2.1.0', type: e.type, message: e.message, uuid, timestamp: new Date(t).toISOString() }))
  parent = uuid
}
for (let i = 0; i < turns; i++) {
  push({ type: 'user', message: { role: 'user', content: `Prompt ${i + 1}: ${sentence(6 + (i % 9), i)}` } })
  if (i % 5 === 0) {
    const id = `toolu_${String(i).padStart(6, '0')}`
    push({ type: 'assistant', message: { role: 'assistant', model: 'claude-haiku', content: [{ type: 'tool_use', id, name: 'Edit', input: { file_path: join(cwd, `src/file${i % 13}.rs`), old_string: `let a = ${i};`, new_string: `let a = ${i + 1};\nlet b = a * 2;` } }] } })
    push({ type: 'user', message: { role: 'user', content: [{ type: 'tool_result', tool_use_id: id, content: 'The file was updated.' }] } })
  }
  const paras = 1 + (i % 4)
  let text = Array.from({ length: paras }, (_, p) => `${p === 0 ? `**Reply ${i + 1}.** ` : ''}${sentence(18 + ((i + p) % 25), i + p)}.`).join('\n\n')
  if (i % 7 === 0) text += '\n\n```rust\nfn main() {\n    let v: Vec<u32> = (0..10).collect();\n    println!("{:?}", v);\n}\n```'
  if (i % 11 === 0) text += '\n\n- first point\n- second point\n- third point'
  push({ type: 'assistant', message: { role: 'assistant', model: 'claude-haiku', content: [{ type: 'text', text }] } })
}
writeFileSync(join(dir, `${sessionId}.jsonl`), lines.join('\n') + '\n')
console.log(`${join(dir, sessionId)}.jsonl: ${turns} turns, ${lines.length} transcript entries`)
