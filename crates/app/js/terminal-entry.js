// Source of crates/app/assets/xterm.js (`npm run term:rust`): the integrated terminal (xterm.js and
// its fit addon), driven from Rust (src/ui/terminal_panel.rs). A terminal outlives its DOM host: while
// no panel shows it, its element waits in a hidden parking div, so scrollback and state survive.
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import css from '@xterm/xterm/css/xterm.css'

const style = document.createElement('style')
style.textContent = css + '\n.mymux-term .xterm { height: 100%; padding: 4px 0 0 8px; } .mymux-term .xterm-viewport { background: transparent !important; }'
document.head.appendChild(style)

const parking = document.createElement('div')
parking.style.cssText = 'position:fixed;left:-10000px;top:0;width:800px;height:400px;visibility:hidden'
document.body.appendChild(parking)

const terms = new Map()

const cssVar = (name, fallback) => getComputedStyle(document.documentElement).getPropertyValue(name).trim() || fallback

function theme() {
  const light = document.documentElement.dataset.theme === 'light'
  return {
    background: cssVar('--color-bg-code', light ? '#f3f4f7' : '#0b0d11'),
    foreground: cssVar('--color-fg', light ? '#1b1f27' : '#e6e8ee'),
    cursor: cssVar('--color-accent', '#d97757'),
    cursorAccent: cssVar('--color-bg-code', '#0b0d11'),
    selectionBackground: light ? 'rgba(217,119,87,0.30)' : 'rgba(217,119,87,0.35)',
    ...(light
      ? { black: '#1b1f27', white: '#6b7280', brightWhite: '#374151', yellow: '#a16207', brightYellow: '#854d0e' }
      : {}),
  }
}

new MutationObserver(() => terms.forEach((t) => { t.term.options.theme = theme() })).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] })

function fit(t) {
  if (!t.host || !t.host.isConnected || t.host.clientWidth < 20 || t.host.clientHeight < 20) return
  try { t.fit.fit() } catch (_) {}
}

function decode(b64) {
  const bin = atob(b64)
  const out = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i)
  return out
}

window.mymuxTerm = {
  /** Creates a terminal; `send` receives {t:'input'|'resize'|'copy'|'paste'|'title', ...}. */
  create(id, fontSize, send) {
    if (terms.has(id)) { terms.get(id).send = send; return }
    const term = new Terminal({
      fontFamily: cssVar('--font-mono', 'Cascadia Mono, Consolas, monospace'),
      fontSize: fontSize || 13,
      lineHeight: 1.15,
      cursorBlink: true,
      scrollback: 10000,
      allowProposedApi: true,
      theme: theme(),
    })
    const fitAddon = new FitAddon()
    term.loadAddon(fitAddon)
    const el = document.createElement('div')
    el.className = 'mymux-term'
    el.style.cssText = 'width:100%;height:100%'
    parking.appendChild(el)
    term.open(el)
    const t = { term, fit: fitAddon, el, host: null, observer: null, send }
    terms.set(id, t)
    term.onData((data) => t.send({ t: 'input', data }))
    term.onResize(({ cols, rows }) => t.send({ t: 'resize', cols, rows }))
    term.onTitleChange((title) => t.send({ t: 'title', title }))
    // Ctrl+C copies while something is selected (otherwise it interrupts), Ctrl+Shift+C always copies;
    // Ctrl+V and Ctrl+Shift+V paste through the browser's own paste event.
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== 'keydown') return true
      const k = e.key.toLowerCase()
      if (e.ctrlKey && k === 'c' && (e.shiftKey || term.hasSelection())) {
        if (term.hasSelection()) t.send({ t: 'copy', text: term.getSelection() })
        term.clearSelection()
        e.preventDefault()
        return false
      }
      if (e.ctrlKey && k === 'v') return false
      return true
    })
    // Right click copies the selection, or pastes when nothing is selected (like Windows Terminal).
    el.addEventListener('contextmenu', (e) => {
      e.preventDefault()
      if (term.hasSelection()) {
        t.send({ t: 'copy', text: term.getSelection() })
        term.clearSelection()
      } else {
        t.send({ t: 'paste' })
      }
    })
    t.send({ t: 'resize', cols: term.cols, rows: term.rows })
  },
  /** Shows the terminal in the element with id `hostId`, following its size. */
  attach(id, hostId) {
    const t = terms.get(id)
    const host = document.getElementById(hostId)
    if (!t || !host) return false
    if (t.host !== host) {
      // One terminal per host: the one shown before goes back to the parking div.
      terms.forEach((o, oid) => { if (oid !== id && o.host === host) window.mymuxTerm.detach(oid) })
      if (t.observer) t.observer.disconnect()
      host.appendChild(t.el)
      t.host = host
      t.observer = new ResizeObserver(() => fit(t))
      t.observer.observe(host)
    }
    requestAnimationFrame(() => fit(t))
    return true
  },
  /** Moves the terminal back to the parking div (its panel is gone or shows another tab). */
  detach(id, hostId) {
    const t = terms.get(id)
    if (!t || (hostId && t.host && t.host.id !== hostId)) return
    if (t.observer) t.observer.disconnect()
    t.observer = null
    t.host = null
    parking.appendChild(t.el)
  },
  write(id, b64) {
    const t = terms.get(id)
    if (t) t.term.write(decode(b64))
  },
  paste(id, text) {
    const t = terms.get(id)
    if (t) t.term.paste(text)
  },
  focus(id) {
    const t = terms.get(id)
    if (t) t.term.focus()
  },
  fit(id) {
    const t = terms.get(id)
    if (t) fit(t)
  },
  /** The selected text, or the last `n` non-empty lines of the buffer when nothing is selected. */
  output(id, n) {
    const t = terms.get(id)
    if (!t) return ''
    if (t.term.hasSelection()) return t.term.getSelection()
    const buf = t.term.buffer.active
    const lines = []
    for (let i = 0; i < buf.length; i++) {
      const line = buf.getLine(i)
      if (!line) continue
      // Wrapped rows continue the previous logical line.
      if (line.isWrapped && lines.length) lines[lines.length - 1] += line.translateToString(true)
      else lines.push(line.translateToString(true))
    }
    while (lines.length && !lines[lines.length - 1].trim()) lines.pop()
    return lines.slice(-n).join('\n')
  },
  dispose(id) {
    const t = terms.get(id)
    if (!t) return
    if (t.observer) t.observer.disconnect()
    t.term.dispose()
    t.el.remove()
    terms.delete(id)
  },
}
