// DOM-side glue for the Dioxus UI: what must happen synchronously in the page or needs browser APIs
// the virtual DOM does not expose (window dragging, global shortcuts, text selections, find-in-chat
// highlights, the pie menu, pointer drags between panels, pasted files, the done chime).
// Messages go to Rust through `__mymux.send`, which the root component connects to an eval channel.
(() => {
  const S = (window.__mymux = {
    queue: [],
    send(m) { this.queue.push(m) },
    /** Combo -> action id, set from the settings. */
    keys: {},
    recording: false,
    guide: false,
    modal: false,
    quickNames: [],
    pieOpen: false,
    closePie: null,
    bubble: false,
  })
  const byId = (id) => document.getElementById(id)
  const closest = (t, sel) => (t && t.closest ? t.closest(sel) : t && t.parentElement ? t.parentElement.closest(sel) : null)

  // ---------------------------------------------------------------------------
  // Keyboard shortcuts (keys.ts comboOf; the app decides what a combo does)

  const UNSHIFT = { '|': '\\', '<': ',', '>': '.', '?': '/', ':': ';', '"': "'", '{': '[', '}': ']', _: '-', '+': '=' }
  const comboOf = (e) => {
    if (['Control', 'Shift', 'Alt', 'Meta', 'AltGraph'].includes(e.key)) return ''
    let key = e.key
    if (key === ' ') key = 'Space'
    else if (key.length === 1) key = (e.shiftKey && UNSHIFT[key]) || key.toUpperCase()
    const mods = [e.ctrlKey || e.metaKey ? 'Ctrl' : '', e.altKey ? 'Alt' : '', e.shiftKey ? 'Shift' : ''].filter(Boolean)
    return [...mods, key].join('+')
  }

  window.addEventListener('keydown', (e) => {
    if (S.recording) {
      e.preventDefault()
      e.stopPropagation()
      S.send({ t: 'record', key: e.key, ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey, meta: e.metaKey })
      return
    }
    if (S.guide && ['Escape', 'ArrowRight', 'ArrowLeft', 'Enter'].includes(e.key)) {
      if (e.key !== 'ArrowLeft') e.preventDefault()
      e.stopPropagation()
      S.send({ t: 'guide', key: e.key })
      return
    }
    if (e.key === 'Escape' && S.modal) {
      S.send({ t: 'escape' })
      return
    }
    // Ctrl+F and Ctrl+S belong to the code editor while it has focus.
    if ((e.ctrlKey || e.metaKey) && 'fs'.includes(e.key.toLowerCase()) && closest(e.target, '.cm-editor')) return
    if (e.ctrlKey && !e.shiftKey && !e.altKey && /^[1-9]$/.test(e.key)) {
      e.preventDefault()
      S.send({ t: 'group', n: Number(e.key) })
      return
    }
    if (e.ctrlKey && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'e') {
      e.preventDefault()
      S.send({ t: 'pick' })
      return
    }
    const combo = comboOf(e)
    if (!combo || !/^(Ctrl|Alt)\+/.test(combo)) return
    const action = S.keys[combo]
    if (!action) return
    e.preventDefault()
    S.send({ t: 'action', action })
  })

  // Composer keys whose default must be stopped before the app sees them.
  document.addEventListener('keydown', (e) => {
    const ta = closest(e.target, '[data-composer]')
    if (!ta) return
    const suggesting = ta.dataset.suggest === '1'
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) e.preventDefault()
    else if (suggesting && ['ArrowUp', 'ArrowDown', 'Tab', 'Escape'].includes(e.key)) e.preventDefault()
  }, true)

  // ---------------------------------------------------------------------------
  // Frameless window: dragging and double-click maximize on `.drag` areas

  document.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return
    const el = closest(e.target, '.drag, .no-drag, button, input, textarea, select, a, [contenteditable], [data-drag-kind]')
    if (el && el.classList.contains('drag')) S.send({ t: e.detail === 2 ? 'max' : 'drag' })
  })

  // ---------------------------------------------------------------------------
  // Caret of composer textareas (completion needs it) and their height

  const autosize = (el) => {
    el.style.height = '0px'
    el.style.height = Math.min(el.scrollHeight, 240) + 'px'
  }
  const caret = (e) => {
    const ta = closest(e.target, '[data-composer]')
    if (ta && typeof ta.selectionStart === 'number') S.send({ t: 'caret', id: ta.dataset.composer, pos: ta.selectionStart })
  }
  document.addEventListener('input', (e) => {
    if (e.target && e.target.dataset && e.target.dataset.autosize !== undefined) autosize(e.target)
    caret(e)
  })
  document.addEventListener('keyup', caret)
  document.addEventListener('click', caret)

  window.mymuxUi = {
    autosize(id) { const el = byId(id); if (el) autosize(el) },
    focus(id) { const el = byId(id); if (el) el.focus() },
    setCaret(id, pos) {
      const el = byId(id)
      if (!el) return
      el.focus()
      el.setSelectionRange(pos, pos)
      el.scrollTop = el.scrollHeight
      autosize(el)
    },
    caretOf(id) { const el = byId(id); return el && typeof el.selectionStart === 'number' ? el.selectionStart : null },
    blur() { if (document.activeElement && document.activeElement.blur) document.activeElement.blur() },
    select(id) { const el = byId(id); if (el) { el.focus(); el.select() } },
    scrollIntoView(id) { const el = byId(id); if (el) el.scrollIntoView({ block: 'nearest' }) },
    /** Bounds of an element in CSS pixels. */
    rect(id) { const el = byId(id); if (!el) return null; const r = el.getBoundingClientRect(); return { x: r.left, y: r.top, width: r.width, height: r.height } },
  }

  // ---------------------------------------------------------------------------
  // Pasted files go to the composer (images inline, the rest by path)

  document.addEventListener('paste', async (e) => {
    const ta = closest(e.target, '[data-composer]')
    if (!ta || !e.clipboardData) return
    const files = [...e.clipboardData.items].filter((i) => i.kind === 'file').map((i) => i.getAsFile()).filter(Boolean)
    if (!files.length) return
    e.preventDefault()
    const read = (f) => new Promise((res) => {
      const r = new FileReader()
      r.onload = () => res({ name: f.name, type: f.type, size: f.size, data: String(r.result) })
      r.onerror = () => res(null)
      r.readAsDataURL(f)
    })
    S.send({ t: 'paste', id: ta.dataset.composer, files: await Promise.all(files.map(read)) })
  }, true)

  // ---------------------------------------------------------------------------
  // Chat scrolling: follow new output while the view is at the bottom

  document.addEventListener('scroll', (e) => {
    const el = e.target
    if (el && el.dataset && el.dataset.stick !== undefined) {
      el.dataset.stick = el.scrollHeight - el.scrollTop - el.clientHeight < 80 ? '1' : '0'
    }
  }, true)

  window.mymuxChat = {
    stick(id) { const el = byId(id); if (el && el.dataset.stick !== '0') el.scrollTop = el.scrollHeight },
    jump(scrollId, itemId) {
      const el = byId(scrollId)
      const it = el && el.querySelector(`[data-item="${itemId}"]`)
      if (it) it.scrollIntoView({ block: 'start', behavior: 'smooth' })
    },
  }

  // ---------------------------------------------------------------------------
  // Find in the conversation: matches are painted with the CSS Custom Highlight API

  const ALL = 'mymux-find'
  const CURRENT = 'mymux-find-current'
  const style = document.createElement('style')
  style.textContent = `::highlight(${ALL}){background:color-mix(in srgb,var(--color-warn) 35%,transparent)}`
    + `::highlight(${CURRENT}){background:var(--color-accent);color:#000}`
  document.head.append(style)
  let ranges = []
  window.mymuxFind = {
    run(rootId, needle) {
      ranges = []
      const root = byId(rootId)
      if (!root || !needle) { this.clear(); return 0 }
      const q = needle.toLowerCase()
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
      for (let node = walker.nextNode(); node && ranges.length < 2000; node = walker.nextNode()) {
        const text = (node.nodeValue || '').toLowerCase()
        for (let at = text.indexOf(q); at >= 0; at = text.indexOf(q, at + q.length)) {
          const r = document.createRange()
          r.setStart(node, at)
          r.setEnd(node, at + q.length)
          ranges.push(r)
        }
      }
      if (!ranges.length) this.clear()
      return ranges.length
    },
    show(index) {
      if (!ranges.length) return this.clear()
      const cur = ranges[Math.min(index, ranges.length - 1)]
      CSS.highlights.set(ALL, new Highlight(...ranges))
      CSS.highlights.set(CURRENT, new Highlight(cur))
      if (cur.startContainer.parentElement) cur.startContainer.parentElement.scrollIntoView({ block: 'center' })
    },
    clear() { CSS.highlights.delete(ALL); CSS.highlights.delete(CURRENT) },
  }

  // ---------------------------------------------------------------------------
  // Selection bubble: "Ask mymux" / "Google it" over text selected inside `[data-selbubble]`

  const selectionIn = () => {
    const sel = getSelection()
    if (!sel || !sel.rangeCount) return null
    const host = (n) => closest(n && n.nodeType === 1 ? n : n && n.parentElement, '[data-selbubble]')
    const a = host(sel.anchorNode)
    if (!a || a !== host(sel.focusNode)) return null
    const cm = a.dataset.cm && window.mymuxCM ? window.mymuxCM.selection(a.dataset.cm) : null
    const text = (cm ? cm.text : sel.toString()).trim()
    if (!text) return null
    const r = sel.getRangeAt(0).getBoundingClientRect()
    if (r.width === 0 && r.height === 0) return null
    const area = a.getBoundingClientRect()
    return {
      key: a.dataset.selbubble, text: text.slice(0, 20000), left: r.left + r.width / 2, top: r.top,
      areaLeft: area.left, areaRight: area.right, first: cm ? cm.first : 0, last: cm ? cm.last : 0,
    }
  }
  const hideBubble = () => { if (S.bubble) { S.bubble = false; S.send({ t: 'sel', sel: null }) } }
  const showBubble = () => {
    const sel = selectionIn()
    if (!sel) return hideBubble()
    S.bubble = true
    S.send({ t: 'sel', sel })
  }
  document.addEventListener('mouseup', (e) => {
    if (e.button === 0 && !S.pieOpen && !closest(e.target, '[data-bubble]')) setTimeout(showBubble, 0)
  })
  document.addEventListener('mousedown', (e) => { if (!closest(e.target, '[data-bubble]')) hideBubble() })
  document.addEventListener('keyup', (e) => { if (e.shiftKey || e.key === 'Shift') showBubble() })
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape') hideBubble() })
  document.addEventListener('selectionchange', () => { if (S.bubble && !(getSelection() || '').toString().trim() && !S.pieOpen) hideBubble() })
  document.addEventListener('scroll', (e) => { if (S.bubble && closest(e.target, '[data-selbubble]')) hideBubble() }, true)
  window.addEventListener('resize', hideBubble)
  window.mymuxBubble = {
    clear() { const s = getSelection(); if (s) s.removeAllRanges(); S.bubble = false; if (S.closePie) S.closePie() },
  }

  // A long press on Ask mymux opens the pie of quick questions; let go early and it stays a normal click.
  document.addEventListener('mousedown', (e) => {
    const b = closest(e.target, '[data-askhold]')
    if (!b || e.button !== 0 || !S.quickNames.length) return
    const { clientX: x, clientY: y } = e
    const key = b.dataset.askhold
    const release = () => { clearTimeout(timer); window.removeEventListener('mouseup', release, true) }
    const timer = setTimeout(() => {
      window.removeEventListener('mouseup', release, true)
      const area = document.querySelector(`[data-selbubble="${key}"]`)
      S.pieOpen = true
      S.closePie = openPie({
        parent: document.body, x, y, names: S.quickNames,
        // The native browser view would cover anything drawn over it, so the pie stays over the chat.
        bounds: area ? area.getBoundingClientRect() : undefined,
        onPick: (i) => S.send({ t: 'pie', key, index: i }),
        onClose: () => { S.pieOpen = false; S.closePie = null },
      })
    }, 280)
    window.addEventListener('mouseup', release, true)
  }, true)
  document.addEventListener('click', (e) => {
    if (S.pieOpen && closest(e.target, '[data-askhold]')) { e.preventDefault(); e.stopPropagation() }
  }, true)

  // ---------------------------------------------------------------------------
  // Pointer drags between panels: a session from the sidebar onto a pane, a browser tab onto a composer.
  // Plain mouse events, because the native file-drop handler takes over HTML drag and drop.

  let drag = null
  document.addEventListener('mousedown', (e) => {
    const src = e.button === 0 && closest(e.target, '[data-drag-kind]')
    if (src) drag = { kind: src.dataset.dragKind, value: src.dataset.dragValue, label: src.dataset.dragLabel || '', x: e.clientX, y: e.clientY, ghost: null, over: null }
  })
  const dropAt = (kind, x, y) => {
    const el = document.elementFromPoint(x, y)
    const target = closest(el, '[data-drop]')
    return target && target.dataset.drop.split(' ').some((d) => d.startsWith(kind + ':')) ? target : null
  }
  document.addEventListener('mousemove', (e) => {
    if (!drag) return
    if (!drag.ghost) {
      if (Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 6) return
      drag.ghost = document.createElement('div')
      drag.ghost.className = 'mymux-drag-ghost'
      drag.ghost.textContent = drag.label
      document.body.append(drag.ghost)
      document.documentElement.classList.add('mymux-dragging')
    }
    drag.ghost.style.left = `${e.clientX + 12}px`
    drag.ghost.style.top = `${e.clientY + 8}px`
    const over = dropAt(drag.kind, e.clientX, e.clientY)
    if (over !== drag.over) {
      if (drag.over) drag.over.classList.remove('mymux-drop-over')
      if (over) over.classList.add('mymux-drop-over')
      drag.over = over
    }
  })
  document.addEventListener('mouseup', (e) => {
    if (!drag) return
    const d = drag
    drag = null
    if (!d.ghost) return
    d.ghost.remove()
    document.documentElement.classList.remove('mymux-dragging')
    if (d.over) d.over.classList.remove('mymux-drop-over')
    const target = dropAt(d.kind, e.clientX, e.clientY)
    if (!target) return
    const spec = target.dataset.drop.split(' ').find((x) => x.startsWith(d.kind + ':'))
    const ta = target.querySelector('textarea')
    S.send({ t: 'drop', kind: d.kind, value: d.value, target: spec.slice(d.kind.length + 1), caret: ta ? ta.selectionStart : null })
    // Swallow the click that would follow on the target.
    window.addEventListener('click', (ev) => { ev.stopPropagation(); ev.preventDefault() }, { capture: true, once: true })
  })

  // ---------------------------------------------------------------------------
  // Split separators: resizing panels by dragging

  window.mymuxSplit = {
    /**
     * Starts dragging the separator of the split `id`: its first child is resized live, and the
     * first panel's final share in percent is reported when the mouse is released.
     */
    start(id, vertical, minA, minB) {
      const box = byId(id)
      if (!box) return
      const r = box.getBoundingClientRect()
      const total = vertical ? r.height : r.width
      let pct = null
      document.documentElement.classList.add(vertical ? 'mymux-resizing-row' : 'mymux-resizing-col')
      box.dataset.resizing = '1'
      const move = (e) => {
        const at = (vertical ? e.clientY - r.top : e.clientX - r.left)
        const clamped = total > minA + minB ? Math.min(Math.max(at, minA), total - minB) : total / 2
        pct = (clamped / total) * 100
        box.firstElementChild.style.flex = `0 0 ${pct}%`
      }
      const up = (e) => {
        window.removeEventListener('mousemove', move, true)
        window.removeEventListener('mouseup', up, true)
        document.documentElement.classList.remove('mymux-resizing-row', 'mymux-resizing-col')
        delete box.dataset.resizing
        move(e)
        S.send({ t: 'split', id, pct })
      }
      window.addEventListener('mousemove', move, true)
      window.addEventListener('mouseup', up, true)
    },
  }

  // ---------------------------------------------------------------------------
  // The done chime: short two-note sound, synthesized so the app ships no audio file

  let ctx = null
  window.mymuxSound = (isError) => {
    try {
      ctx = ctx || new AudioContext()
      if (ctx.state === 'suspended') void ctx.resume()
      const notes = isError ? [330, 247] : [660, 880]
      const start = ctx.currentTime + 0.02
      notes.forEach((freq, i) => {
        const t = start + i * 0.13
        const osc = ctx.createOscillator()
        const gain = ctx.createGain()
        osc.type = 'sine'
        osc.frequency.value = freq
        gain.gain.setValueAtTime(0.0001, t)
        gain.gain.exponentialRampToValueAtTime(0.18, t + 0.015)
        gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.28)
        osc.connect(gain).connect(ctx.destination)
        osc.start(t)
        osc.stop(t + 0.3)
      })
    } catch { /* no audio device */ }
  }

  // ---------------------------------------------------------------------------
  // The pie menu (port of src/shared/pie.ts)

  const R = 88
  const CANCEL_R = 21
  const GAP = 5
  const INNER = CANCEL_R + GAP
  const LABEL_R = 58
  const firstAngle = (n) => (n === 2 ? 180 : -90)
  function pieIndexAt(dx, dy, n) {
    if (n <= 0 || Math.hypot(dx, dy) < INNER) return -1
    const step = 360 / n
    const deg = (Math.atan2(dy, dx) * 180) / Math.PI
    return Math.floor((((deg - firstAngle(n) + step / 2) % 360) + 360) % 360 / step) % n
  }
  function pieLines(name, width, max) {
    const lines = []
    let cur = ''
    for (const word of name.trim().split(/\s+/)) {
      if (cur && `${cur} ${word}`.length > width) { lines.push(cur); cur = word } else cur = cur ? `${cur} ${word}` : word
    }
    if (cur) lines.push(cur)
    const kept = lines.slice(0, max)
    const last = kept.length - 1
    if (last >= 0 && (lines.length > max || kept[last].length > width)) kept[last] = `${kept[last].slice(0, width - 1)}…`
    return kept
  }
  const polar = (radius, deg) => {
    const a = (deg * Math.PI) / 180
    return `${(radius * Math.cos(a)).toFixed(2)} ${(radius * Math.sin(a)).toFixed(2)}`
  }
  function wedgePath(from, to, gap) {
    const trim = (radius) => (Math.asin(gap / 2 / radius) * 180) / Math.PI
    const [a0, a1, b0, b1] = [from + trim(R), to - trim(R), from + trim(INNER), to - trim(INNER)]
    const large = a1 - a0 > 180 ? 1 : 0
    return `M${polar(INNER, b0)}L${polar(R, a0)}A${R} ${R} 0 ${large} 1 ${polar(R, a1)}L${polar(INNER, b1)}A${INNER} ${INNER} 0 ${large} 0 ${polar(INNER, b0)}Z`
  }
  function pieWedges(names) {
    const n = names.length
    const step = 360 / n
    return names.map((name, i) => {
      const mid = firstAngle(n) + i * step
      const half = n === 1 ? 179.99 : step / 2
      const [x, y] = polar(n === 1 ? 0 : LABEL_R, mid).split(' ').map(Number)
      const lines = pieLines(name, n <= 4 ? 12 : 9, n <= 4 ? 3 : 2)
      const top = y - ((lines.length - 1) * 12) / 2 + 3.5
      return { name, path: wedgePath(mid - half, mid + half, n === 1 ? 0 : GAP), lines: lines.map((text, k) => ({ text, x, y: top + k * 12 })) }
    })
  }
  const SVG = 'http://www.w3.org/2000/svg'
  function pieSvg(names) {
    const make = (tag, attrs = {}) => {
      const node = document.createElementNS(SVG, tag)
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v))
      return node
    }
    const svg = make('svg', { class: 'pie', width: R * 2, height: R * 2, viewBox: `${-R} ${-R} ${R * 2} ${R * 2}` })
    for (const w of pieWedges(names)) {
      const g = make('g', { class: 'w' })
      const title = make('title')
      title.textContent = w.name
      const text = make('text')
      for (const l of w.lines) {
        const span = make('tspan', { x: l.x, y: l.y })
        span.textContent = l.text
        text.append(span)
      }
      g.append(title, make('path', { d: w.path }), text)
      svg.append(g)
    }
    const cancel = make('g', { class: 'c' })
    const title = make('title')
    title.textContent = S.cancelLabel || 'Odustani'
    cancel.append(title, make('circle', { r: CANCEL_R }), make('path', { d: 'M-6 -6L6 6M6 -6L-6 6' }))
    svg.append(cancel)
    return svg
  }
  const PIE_CSS = `
    .pie { display: block; overflow: visible; animation: mymux-pie .12s ease-out; }
    @keyframes mymux-pie { from { opacity: 0; transform: scale(.8) } }
    .pie path { fill: var(--mymux-pie-bg, #161920); stroke: var(--mymux-pie-line, #343a47); stroke-width: 1; }
    .pie text { fill: var(--mymux-pie-fg, #e6e8ee); text-anchor: middle; pointer-events: none; font: 500 10.5px system-ui, -apple-system, "Segoe UI", sans-serif; }
    .pie .on path { fill: #d97757; }
    .pie .on text { fill: #000; }
    .pie .c circle { fill: var(--mymux-pie-bg, #161920); stroke: var(--mymux-pie-line, #343a47); stroke-width: 1; }
    .pie .c path { fill: none; stroke: var(--mymux-pie-fg, #e6e8ee); stroke-width: 2; stroke-linecap: round; }
    .pie .c.on circle { fill: #dc4a4a; stroke: #dc4a4a; }
    .pie .c.on path { stroke: #fff; }`
  function openPie(o) {
    const b = o.bounds || { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight }
    const fit = (v, lo, hi) => (lo > hi ? (lo + hi) / 2 : Math.min(Math.max(lo, v), hi))
    const cx = fit(o.x, b.left + R + 4, b.right - R - 4)
    const cy = fit(o.y, b.top + R + 4, b.bottom - R - 4)
    const el = document.createElement('div')
    el.style.cssText = `position:fixed;left:${cx - R}px;top:${cy - R}px;z-index:2147483647;pointer-events:auto;user-select:none`
    const shadow = el.attachShadow({ mode: 'open' })
    const sheet = new CSSStyleSheet()
    sheet.replaceSync(PIE_CSS)
    shadow.adoptedStyleSheets = [sheet]
    shadow.append(pieSvg(o.names))
    o.parent.appendChild(el)
    let held = true
    let cur = -1
    let leftMiddle = false
    const cancel = shadow.querySelector('.c')
    const mark = (i) => {
      if (i === cur) return
      cur = i
      shadow.querySelectorAll('.w').forEach((w, k) => w.classList.toggle('on', k === i))
    }
    const at = (e) => {
      const dx = e.clientX - cx
      const dy = e.clientY - cy
      return !held && Math.hypot(dx, dy) > R ? -1 : pieIndexAt(dx, dy, o.names.length)
    }
    const swallow = (e) => { e.preventDefault(); e.stopPropagation() }
    const move = (e) => {
      mark(at(e))
      if (cur >= 0) leftMiddle = true
      cancel.classList.toggle('on', cur < 0 && (leftMiddle || !held) && Math.hypot(e.clientX - cx, e.clientY - cy) < INNER)
    }
    const down = (e) => {
      swallow(e)
      const i = e.button === 0 ? at(e) : -1
      if (i < 0) close()
      else mark(i)
    }
    const up = (e) => {
      if (e.button !== 0) return
      swallow(e)
      if (cur < 0) {
        if (held && leftMiddle) close()
        held = false
        return
      }
      held = false
      const picked = cur
      close()
      o.onPick(picked)
    }
    const key = (e) => { if (e.key === 'Escape') { swallow(e); close() } }
    const close = () => {
      el.remove()
      window.removeEventListener('mousemove', move, true)
      window.removeEventListener('mousedown', down, true)
      window.removeEventListener('mouseup', up, true)
      window.removeEventListener('keydown', key, true)
      window.removeEventListener('blur', close)
      window.removeEventListener('resize', close)
      o.onClose()
    }
    window.addEventListener('mousemove', move, true)
    window.addEventListener('mousedown', down, true)
    window.addEventListener('mouseup', up, true)
    window.addEventListener('keydown', key, true)
    window.addEventListener('blur', close)
    window.addEventListener('resize', close)
    return close
  }
})()
