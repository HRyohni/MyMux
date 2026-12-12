#!/usr/bin/env node
// Renders docs/architecture.md (+ docs/adr/*.md) into a self-contained docs/architecture.html
// that works offline: mermaid is copied next to it into docs/assets/mermaid.min.js.
// Usage: node render.mjs [docsDir=docs]
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const docs = path.resolve(process.argv[2] || 'docs')
const src = path.join(docs, 'architecture.md')
if (!fs.existsSync(src)) {
  console.error(`missing ${src}`)
  process.exit(1)
}

const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
const inline = (s) =>
  esc(s)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/(^|[^*])\*([^*\s][^*]*)\*/g, '$1<em>$2</em>')
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_, t, u) => `<a href="${u.replace(/\.md$/, '.md')}">${t}</a>`)

// Small Markdown subset: headings, paragraphs, lists, tables, fences, quotes, raw HTML lines.
function md(text) {
  const lines = text.replace(/\r\n/g, '\n').split('\n')
  const out = []
  let i = 0
  let diagrams = 0
  while (i < lines.length) {
    const l = lines[i]
    const fence = l.match(/^```\s*(\w*)/)
    if (fence) {
      const body = []
      i++
      while (i < lines.length && !lines[i].startsWith('```')) body.push(lines[i++])
      i++
      if (fence[1] === 'mermaid') {
        diagrams++
        out.push(`<div class="diagram"><pre class="mermaid">${esc(body.join('\n'))}</pre></div>`)
      } else out.push(`<pre class="code"><code>${esc(body.join('\n'))}</code></pre>`)
      continue
    }
    const h = l.match(/^(#{1,4})\s+(.*)/)
    if (h) {
      const lvl = h[1].length
      const id = h[2].toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-|-$/g, '')
      out.push(`<h${lvl} id="${id}">${inline(h[2])}</h${lvl}>`)
      i++
      continue
    }
    if (/^\s*\|/.test(l)) {
      const rows = []
      while (i < lines.length && /^\s*\|/.test(lines[i])) rows.push(lines[i++])
      const cells = (r) => r.trim().replace(/^\||\|$/g, '').split('|').map((c) => c.trim())
      const head = cells(rows[0])
      const body = rows.slice(1).filter((r) => !/^\s*\|?\s*:?-{2,}/.test(r))
      out.push(
        `<table><thead><tr>${head.map((c) => `<th>${inline(c)}</th>`).join('')}</tr></thead><tbody>` +
          body.map((r) => `<tr>${cells(r).map((c) => `<td>${inline(c)}</td>`).join('')}</tr>`).join('') +
          '</tbody></table>'
      )
      continue
    }
    if (/^\s*([-*]|\d+\.)\s+/.test(l)) {
      const ordered = /^\s*\d+\./.test(l)
      const items = []
      while (i < lines.length && /^\s*([-*]|\d+\.)\s+/.test(lines[i])) {
        let item = lines[i++].replace(/^\s*([-*]|\d+\.)\s+/, '')
        item = item.replace(/^\[ \]\s*/, '☐ ').replace(/^\[x\]\s*/i, '☑ ')
        items.push(`<li>${inline(item)}</li>`)
      }
      out.push(ordered ? `<ol>${items.join('')}</ol>` : `<ul>${items.join('')}</ul>`)
      continue
    }
    if (l.startsWith('>')) {
      const q = []
      while (i < lines.length && lines[i].startsWith('>')) q.push(lines[i++].replace(/^>\s?/, ''))
      out.push(`<blockquote>${inline(q.join(' '))}</blockquote>`)
      continue
    }
    if (/^\s*<\/?(details|summary|div|br)/.test(l)) {
      out.push(l)
      i++
      continue
    }
    if (!l.trim()) {
      i++
      continue
    }
    const p = []
    while (i < lines.length && lines[i].trim() && !/^(#|```|\s*\||\s*[-*]\s|\s*\d+\.\s|>|\s*<)/.test(lines[i])) p.push(lines[i++])
    if (!p.length) p.push(lines[i++])
    out.push(`<p>${inline(p.join(' '))}</p>`)
  }
  return { html: out.join('\n'), diagrams }
}

const arch = md(fs.readFileSync(src, 'utf8'))
const adrDir = path.join(docs, 'adr')
const adrs = fs.existsSync(adrDir)
  ? fs.readdirSync(adrDir).filter((f) => /^\d{4}-.*\.md$/.test(f)).sort()
  : []
const adrHtml = adrs
  .map((f) => {
    const text = fs.readFileSync(path.join(adrDir, f), 'utf8')
    const title = (text.match(/^#\s+(.*)/m) || [, f])[1]
    const status = (text.match(/\*\*Status:?\*\*:?\s*([^\n]+)/i) || [, ''])[1].trim()
    const body = md(text.replace(/^#\s+.*\n/, ''))
    return `<details class="adr"><summary><span class="adr-id">${f.slice(0, 4)}</span> ${inline(title.replace(/^ADR[- ]?\d+:?\s*/i, ''))} <span class="adr-status">${inline(status)}</span></summary>${body.html}</details>`
  })
  .join('\n')

const title = (fs.readFileSync(src, 'utf8').match(/^#\s+(.*)/m) || [, 'Arhitektura'])[1]
const stamp = new Date().toLocaleString('hr-HR')
fs.mkdirSync(path.join(docs, 'assets'), { recursive: true })
fs.copyFileSync(path.join(here, 'vendor', 'mermaid.min.js'), path.join(docs, 'assets', 'mermaid.min.js'))

const html = `<!doctype html>
<html lang="hr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${esc(title)}</title>
<style>
:root{--bg:#f7f7f8;--card:#fff;--fg:#1d1d22;--muted:#6b6b76;--line:#e3e3e8;--accent:#4f46e5;--ok:#16a34a;--warn:#d97706}
@media (prefers-color-scheme:dark){:root{--bg:#16161a;--card:#1f1f25;--fg:#e8e8ee;--muted:#9a9aa6;--line:#2e2e36;--accent:#818cf8}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 system-ui,Segoe UI,sans-serif}
main{max-width:1040px;margin:0 auto;padding:20px 24px 60px}
h1{font-size:22px;margin:0 0 4px}h2{font-size:17px;margin:28px 0 10px;padding-top:12px;border-top:1px solid var(--line)}
h3{font-size:15px;margin:18px 0 8px}p,li{max-width:76ch}
.stamp{color:var(--muted);font-size:12px}
nav{position:sticky;top:0;background:var(--bg);padding:8px 0;display:flex;gap:6px;flex-wrap:wrap;z-index:5;border-bottom:1px solid var(--line)}
nav a{font-size:12px;padding:3px 10px;border:1px solid var(--line);border-radius:99px;color:var(--fg);text-decoration:none;background:var(--card)}
nav a:hover{border-color:var(--accent)}
.diagram{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px;overflow:auto;margin:10px 0}
.diagram pre.mermaid{margin:0;display:flex;justify-content:center}
.diagram .err{color:#dc2626;font:12px ui-monospace,monospace;white-space:pre-wrap}
table{border-collapse:collapse;width:100%;background:var(--card);border:1px solid var(--line);border-radius:10px;overflow:hidden;margin:8px 0}
th,td{padding:6px 10px;border-bottom:1px solid var(--line);text-align:left;vertical-align:top}th{background:color-mix(in srgb,var(--accent) 8%,var(--card));font-weight:600}
code{font:12.5px ui-monospace,Consolas,monospace;background:color-mix(in srgb,var(--fg) 7%,transparent);padding:1px 4px;border-radius:4px}
pre.code{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:10px;overflow:auto}
blockquote{margin:8px 0;padding:8px 14px;border-left:3px solid var(--accent);background:var(--card);border-radius:0 8px 8px 0}
details.adr{background:var(--card);border:1px solid var(--line);border-radius:10px;margin:6px 0;padding:8px 12px}
details.adr summary{cursor:pointer;font-weight:600}.adr-id{color:var(--muted);font:12px ui-monospace,monospace;margin-right:6px}
.adr-status{font-size:11px;font-weight:500;color:var(--ok);margin-left:6px}
</style></head><body><main>
<h1>${inline(title)}</h1><div class="stamp">docs/architecture.md · ${esc(stamp)} · ${arch.diagrams} dijagrama · ${adrs.length} ADR</div>
<nav id="toc"></nav>
${arch.html.replace(/^<h1[^>]*>.*?<\/h1>/, '')}
${adrs.length ? `<h2 id="adr">Odluke (ADR)</h2>${adrHtml}` : ''}
</main>
<script src="assets/mermaid.min.js"></script>
<script>
const toc=document.getElementById('toc');
document.querySelectorAll('main > h2').forEach(h=>{const a=document.createElement('a');a.href='#'+h.id;a.textContent=h.textContent;toc.appendChild(a)});
(async()=>{
  if(!window.mermaid){document.body.dataset.rendered='no-mermaid';return}
  const dark=matchMedia('(prefers-color-scheme: dark)').matches;
  mermaid.initialize({startOnLoad:false,theme:dark?'dark':'neutral',securityLevel:'strict',flowchart:{curve:'basis',useMaxWidth:false},sequence:{useMaxWidth:false},er:{useMaxWidth:false}});
  let ok=0,bad=0;
  for(const [i,el] of [...document.querySelectorAll('pre.mermaid')].entries()){
    const code=el.textContent;
    try{const {svg}=await mermaid.render('m'+i,code);el.innerHTML=svg;ok++}
    catch(e){bad++;el.outerHTML='<div class="err">Greška u dijagramu '+(i+1)+': '+String(e.message||e).replace(/</g,'&lt;')+'</div>'}
  }
  document.body.dataset.rendered=ok+'/'+(ok+bad);
})();
</script></body></html>
`
const outFile = path.join(docs, 'architecture.html')
fs.writeFileSync(outFile, html)
console.log(`wrote ${outFile} (${arch.diagrams} diagrams, ${adrs.length} ADRs)`)
