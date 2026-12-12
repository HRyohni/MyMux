// Injected into every page of the browser panel (port of src/preload/page.ts and src/shared/pie.ts).
// When the user selects text, a small bubble offers "Ask mymux" (quote it into the chat; held down, a
// pie of quick questions) and "Google it". It also draws the element picker that references a part of
// the page in the chat. WebView2 has no isolated world, so the script keeps everything in a closure and a
// closed shadow root, keeps its own copies of the natives it needs, and signs its messages with a
// per-tab nonce the page never sees (only clicks with isTrusted reach the app).
// In the built-in PDF viewer the selection lives inside the plugin; the app reads it there and hands
// it to pdfSelection() below, which shows the same bubble.
(() => {
  if (window.top !== window || window.__mymux) return
  const wv = window.chrome && window.chrome.webview
  if (!wv) return
  const NONCE = '__MYMUX_NONCE__'
  const post = wv.postMessage.bind(wv)
  const stringify = JSON.stringify
  const getSel = window.getSelection.bind(window)
  const selText = Selection.prototype.toString
  const attachShadow = Element.prototype.attachShadow
  const send = (msg) => { msg.n = NONCE; post(stringify(msg)) }

  const MAX = 20000
  const MAX_HTML = 1500
  const HOLD_MS = 280

  /** Pushed by the app: quick questions and the translated labels. */
  let quick = []
  let tips = { hold: 'Drži za brza pitanja', cancel: 'Odustani' }

  // ---- pie menu (src/shared/pie.ts) ----------------------------------------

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
    title.textContent = tips.cancel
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

  /** Opens the pie while the mouse button is still down; returns a function that closes it. */
  function openPie(o) {
    const b = { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight }
    const fit = (v, lo, hi) => (lo > hi ? (lo + hi) / 2 : Math.min(Math.max(lo, v), hi))
    const cx = fit(o.x, b.left + R + 4, b.right - R - 4)
    const cy = fit(o.y, b.top + R + 4, b.bottom - R - 4)
    const el = document.createElement('div')
    el.style.cssText = `position:fixed;left:${cx - R}px;top:${cy - R}px;z-index:2147483647;pointer-events:auto;user-select:none`
    const shadow = attachShadow.call(el, { mode: 'closed' })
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
      if (e.isTrusted) o.onPick(picked)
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

  // ---- selection bubble (src/preload/page.ts) ------------------------------

  let host = null
  let root = null
  let bubble = null
  let askBtn = null
  let catcher = null
  let box = null
  let boxTag = null
  let text = ''
  let closePie = null
  let holdTimer
  /** The bubble shows a selection of the PDF viewer, which this page cannot see itself. */
  let pdfText = false
  let bubbleUsedAt = 0
  const isPdf = document.contentType === 'application/pdf'

  const STYLES = `
    .b { position: fixed; display: none; gap: 2px; padding: 3px; border-radius: 10px; pointer-events: auto;
      background: #161920; border: 1px solid #343a47; box-shadow: 0 6px 20px rgba(0,0,0,.35);
      font: 500 12.5px/1 system-ui, -apple-system, "Segoe UI", sans-serif; color: #e6e8ee; user-select: none; }
    button { all: unset; display: flex; align-items: center; gap: 6px; padding: 6px 9px; border-radius: 7px; cursor: pointer; white-space: nowrap; }
    button:hover { background: #1d212b; }
    svg { width: 13px; height: 13px; flex: none; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
    .ask svg { color: #d97757; }
    .catch { position: fixed; inset: 0; display: none; pointer-events: auto; cursor: crosshair; }
    .box { position: fixed; display: none; box-sizing: border-box; pointer-events: none; border: 2px solid #d97757; border-radius: 3px; background: rgba(217,119,87,.14); }
    .tag { position: absolute; left: -2px; bottom: 100%; margin-bottom: 4px; max-width: 320px; padding: 3px 6px; border-radius: 5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
      background: #d97757; color: #000; font: 500 11px/1.2 ui-monospace, Consolas, monospace; }
    .box.low .tag { bottom: auto; top: 100%; margin: 4px 0 0; }`

  function div(className, parent) {
    const el = document.createElement('div')
    el.className = className
    parent.appendChild(el)
    return el
  }

  function actionButton(action, label, shapes, parent) {
    const btn = document.createElement('button')
    btn.dataset.action = action
    const svg = document.createElementNS(SVG, 'svg')
    svg.setAttribute('viewBox', '0 0 24 24')
    for (const [tag, attrs] of shapes) {
      const shape = document.createElementNS(SVG, tag)
      for (const [k, v] of Object.entries(attrs)) shape.setAttribute(k, v)
      svg.append(shape)
    }
    btn.append(svg, label)
    parent.appendChild(btn)
    return btn
  }

  function build() {
    host = document.createElement('mymux-selection')
    host.style.cssText = 'all:initial;position:fixed;inset:0 auto auto 0;z-index:2147483647;pointer-events:none'
    root = attachShadow.call(host, { mode: 'closed' })
    const sheet = new CSSStyleSheet()
    sheet.replaceSync(STYLES)
    root.adoptedStyleSheets = [sheet]
    bubble = div('b', root)
    askBtn = actionButton('ask', 'Ask mymux', [['path', { d: 'M7.9 20A9 9 0 1 0 4 16.1L2 22Z' }]], bubble)
    askBtn.className = 'ask'
    askBtn.title = tips.hold
    actionButton('google', 'Google it', [['circle', { cx: '11', cy: '11', r: '8' }], ['path', { d: 'm21 21-4.3-4.3' }]], bubble)
    catcher = div('catch', root)
    box = div('box', root)
    boxTag = div('tag', box)
    // Keep the selection alive while the bubble is clicked.
    bubble.addEventListener('mousedown', (e) => {
      e.preventDefault()
      e.stopPropagation()
      if (e.button === 0 && e.isTrusted && e.target.closest('[data-action="ask"]')) holdForPie(e)
    })
    bubble.addEventListener('click', (e) => {
      const btn = e.target.closest('button')
      if (!e.isTrusted || !btn || !text || closePie) return
      bubbleUsedAt = Date.now()
      send({ t: 'sel', action: btn.dataset.action, text })
      hide()
      getSel()?.removeAllRanges()
    })
    catcher.addEventListener('mousemove', (e) => { if (!closePie) highlight(underPointer(e.clientX, e.clientY)) })
    catcher.addEventListener('mousedown', pressElement)
    catcher.addEventListener('wheel', scrollUnder, { passive: true })
    document.documentElement.appendChild(host)
  }

  /** Opens the pie if the mouse stays down long enough. */
  function hold(e, onHeld, onPick, onClosed) {
    const release = () => { clearTimeout(holdTimer); window.removeEventListener('mouseup', release, true) }
    window.addEventListener('mouseup', release, true)
    holdTimer = setTimeout(() => {
      window.removeEventListener('mouseup', release, true)
      const list = quick
      if (list.length === 0) return
      onHeld()
      closePie = openPie({
        parent: root, x: e.clientX, y: e.clientY, names: list.map((q) => q.name),
        onPick: (i) => onPick(list[i]),
        onClose: () => { closePie = null; if (onClosed) onClosed() },
      })
    }, HOLD_MS)
  }

  function holdForPie(e) {
    const picked = text
    hold(e, () => { bubble.style.display = 'none' }, (q) => {
      bubbleUsedAt = Date.now()
      send({ t: 'sel', action: 'ask', text: picked, quick: q.id })
      hide()
      getSel()?.removeAllRanges()
    }, () => { bubble.style.display = 'flex' })
  }

  function hide() {
    if (closePie) closePie()
    if (bubble) bubble.style.display = 'none'
    text = ''
    pdfText = false
  }

  /** The PDF viewer's selection, at a point of this page (negative: unknown, so near the top). */
  function pdfSelection(picked, x, y) {
    // Right after a bubble click the viewer still reports the old selection; don't bring the bubble back.
    if (closePie || picking || Date.now() - bubbleUsedAt < 400) return
    const t = String(picked || '').trim()
    if (!t) { if (pdfText) hide(); return }
    const px = x >= 0 ? x : window.innerWidth / 2
    const py = y >= 0 ? y : window.innerHeight / 3
    place(t, { left: px, top: py - 10, bottom: py + 10, width: 0, height: 20 })
    pdfText = true
  }

  function show() {
    if (pdfText) return
    const sel = getSel()
    const picked = sel ? selText.call(sel).trim() : ''
    if (!sel || sel.rangeCount === 0 || !picked) return hide()
    const rect = sel.getRangeAt(0).getBoundingClientRect()
    if (rect.width === 0 && rect.height === 0) return hide()
    place(picked, rect)
  }

  function place(picked, rect) {
    if (!host || !host.isConnected) build()
    text = picked.slice(0, MAX)
    const b = bubble
    b.style.display = 'flex'
    const w = b.offsetWidth
    const h = b.offsetHeight
    const left = Math.min(Math.max(8, rect.left + rect.width / 2 - w / 2), window.innerWidth - w - 8)
    const top = rect.top - h - 8 >= 4 ? rect.top - h - 8 : Math.min(rect.bottom + 8, window.innerHeight - h - 4)
    b.style.left = `${left}px`
    b.style.top = `${top}px`
  }

  // ---- element picker ------------------------------------------------------

  let picking = false
  let hovered = null
  let pressed = null

  /** The topmost page element at a point, looking through open shadow roots. */
  function underPointer(x, y) {
    let el = document.elementsFromPoint(x, y).find((n) => n !== host) ?? null
    while (el?.shadowRoot) {
      const inner = el.shadowRoot.elementsFromPoint(x, y).find((n) => n !== el && el.shadowRoot.contains(n))
      if (!inner) break
      el = inner
    }
    return el
  }

  const shortTag = (el) => {
    const cls = typeof el.className === 'string' ? el.className.trim().split(/\s+/).filter(Boolean).slice(0, 2) : []
    return [el.tagName.toLowerCase(), el.id ? `#${el.id}` : '', ...cls.map((c) => `.${c}`)].join('')
  }

  function highlight(el) {
    hovered = el
    if (!el) { box.style.display = 'none'; return }
    const r = el.getBoundingClientRect()
    box.style.cssText = `display:block;left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`
    box.classList.toggle('low', r.top < 28)
    boxTag.textContent = `${shortTag(el)}  ${Math.round(r.width)}×${Math.round(r.height)}`
  }

  /** The catcher is over the whole page, so the wheel has to reach what is under it by hand. */
  function scrollUnder(e) {
    for (let n = hovered; n; n = n.parentElement) {
      const y = getComputedStyle(n).overflowY
      if (n.scrollHeight > n.clientHeight && (y === 'auto' || y === 'scroll')) { n.scrollBy(0, e.deltaY); break }
      if (n === document.documentElement) { n.scrollBy(0, e.deltaY); break }
    }
    requestAnimationFrame(() => highlight(underPointer(e.clientX, e.clientY)))
  }

  /** A CSS selector that matches only this element, from the nearest thing with a stable name. */
  function selectorOf(el) {
    const scope = el.getRootNode()
    const unique = (sel) => { try { return scope.querySelectorAll(sel).length === 1 } catch { return false } }
    const stable = (n) => {
      if (n.id && unique(`#${CSS.escape(n.id)}`)) return `#${CSS.escape(n.id)}`
      for (const attr of ['data-testid', 'data-test', 'data-cy', 'name', 'aria-label']) {
        const v = n.getAttribute(attr)
        const sel = v && `${n.tagName.toLowerCase()}[${attr}="${CSS.escape(v)}"]`
        if (sel && unique(sel)) return sel
      }
      return ''
    }
    const parts = []
    for (let n = el; n && n !== document.documentElement; n = n.parentElement) {
      const name = stable(n)
      if (name) { parts.unshift(name); break }
      const tag = n.tagName.toLowerCase()
      const same = n.parentElement ? [...n.parentElement.children].filter((c) => c.tagName === n.tagName) : []
      parts.unshift(same.length > 1 ? `${tag}:nth-of-type(${same.indexOf(n) + 1})` : tag)
      if (unique(parts.join(' > '))) break
    }
    return parts.join(' > ')
  }

  function describe(el) {
    const r = el.getBoundingClientRect()
    const html = el.outerHTML
    const label = el.innerText || el.textContent || el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('placeholder') || ''
    return {
      tag: shortTag(el),
      selector: selectorOf(el),
      text: label.replace(/\s+/g, ' ').trim().slice(0, 500),
      html: html.length > MAX_HTML ? `${html.slice(0, MAX_HTML)}…` : html,
      rect: { x: r.left, y: r.top, width: r.width, height: r.height },
    }
  }

  function startPick() {
    if (picking) return
    if (!host || !host.isConnected) build()
    hide()
    picking = true
    catcher.style.display = 'block'
  }

  function stopPick() {
    picking = false
    pressed = null
    clearTimeout(holdTimer)
    if (closePie) closePie()
    if (catcher) catcher.style.display = 'none'
    if (box) box.style.display = 'none'
  }

  function pressElement(e) {
    e.preventDefault()
    e.stopPropagation()
    if (!e.isTrusted) return
    if (e.button !== 0) { cancelPick(); return }
    const el = underPointer(e.clientX, e.clientY)
    if (!el) return
    pressed = el
    hold(e, () => { pressed = null }, (q) => void finishPick(el, q.id))
  }

  function cancelPick() {
    stopPick()
    send({ t: 'pickEnd' })
  }

  async function finishPick(el, quickId) {
    const data = describe(el)
    cancelPick()
    // The highlight must be off the screen before the app takes the picture of the element.
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
    send({
      t: 'el', el: data, quick: quickId, sx: window.scrollX, sy: window.scrollY,
      vw: window.innerWidth, vh: window.innerHeight, dpr: window.devicePixelRatio || 1,
    })
  }

  // ---- login forms ---------------------------------------------------------
  // Tells the app whether the page shows a password field (its "save login" button). The user name
  // and password go to the app only through the signed channel: when the app asks (login()), and when
  // a filled-in form is sent or goes away, so the button still works on the page that follows.

  const shownInput = (el) => !el.disabled && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== 'hidden'
  const passwordField = () => [...document.querySelectorAll('input[type=password]')].find(shownInput) || null
  const USER_TYPES = ['text', 'email', 'tel']

  /** The user name field of a password field: autocomplete=username/email, else the nearest text input before it. */
  function userField(pw) {
    const inputs = [...((pw && pw.form) || document).querySelectorAll('input')].filter((i) => i !== pw && shownInput(i))
    const named = inputs.find((i) => /\b(username|email)\b/.test(i.getAttribute('autocomplete') || ''))
    if (named) return named
    const before = pw ? inputs.filter((i) => pw.compareDocumentPosition(i) & Node.DOCUMENT_POSITION_PRECEDING) : inputs
    return before.reverse().find((i) => USER_TYPES.includes(i.type)) || null
  }

  function readLogin() {
    const pw = passwordField() || [...document.querySelectorAll('input[type=password]')].find((i) => i.value) || null
    const user = userField(pw)
    return { user: user ? user.value.trim() : '', pass: pw ? pw.value : '' }
  }

  let loginOn = false
  let loginTimer = 0
  /** What was last typed into the login form, until it is handed to the app. */
  let typed = null
  const remember = () => { const v = readLogin(); if (v.pass) typed = v }
  const flushTyped = () => { if (typed) { send({ t: 'loginSeen', user: typed.user, pass: typed.pass }); typed = null } }
  function checkLogin() {
    loginTimer = 0
    const on = !!passwordField()
    if (on !== loginOn) { loginOn = on; send({ t: 'login', on }) }
    if (!on) flushTyped()
  }
  const queueLogin = () => { if (!loginTimer) loginTimer = setTimeout(checkLogin, 400) }
  new MutationObserver(queueLogin).observe(document, { childList: true, subtree: true, attributes: true, attributeFilter: ['type', 'style', 'class', 'hidden', 'disabled'] })
  document.addEventListener('DOMContentLoaded', queueLogin)
  window.addEventListener('load', queueLogin)
  const onLoginInput = (e) => { if (loginOn && e.isTrusted && e.target instanceof HTMLInputElement) remember() }
  document.addEventListener('input', onLoginInput, true)
  document.addEventListener('change', onLoginInput, true)
  document.addEventListener('submit', () => { remember(); flushTyped() }, true)
  window.addEventListener('pagehide', () => { if (loginOn) remember(); flushTyped() })

  // ---- wiring --------------------------------------------------------------

  const onBubble = (e) => !!host && e.target === host
  window.addEventListener('mouseup', (e) => {
    if (pressed && e.button === 0 && e.isTrusted) { const el = pressed; pressed = null; void finishPick(el) }
    if (e.button === 0 && !onBubble(e) && !closePie && !picking) setTimeout(show, 0)
  }, true)
  window.addEventListener('keyup', (e) => { if (!picking && (e.shiftKey || e.key === 'Shift' || (e.ctrlKey && e.key === 'a'))) show() }, true)
  window.addEventListener('mousedown', (e) => { if (!onBubble(e)) hide() }, true)
  window.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return
    if (picking && !closePie) { e.preventDefault(); e.stopPropagation(); cancelPick() } else if (!closePie) hide()
  }, true)
  window.addEventListener('scroll', () => hide(), true)
  window.addEventListener('resize', () => hide())
  document.addEventListener('selectionchange', () => { const s = getSel(); if (text && !(s && selText.call(s).trim())) hide() })

  // What the app calls: settings it pushes and the picker switch. Calling them only changes this page's own UI.
  Object.defineProperty(window, '__mymux', {
    value: Object.freeze({
      config(c) {
        if (Array.isArray(c.quick)) quick = c.quick.filter((q) => q && typeof q.id === 'string' && typeof q.name === 'string')
        if (c.tips) tips = c.tips
        if (askBtn) askBtn.title = tips.hold
      },
      pick(on) { if (on) startPick(); else stopPick() },
      pdfSelection(picked, x, y) { if (isPdf) pdfSelection(picked, Number(x), Number(y)) },
      // The app takes the answer only right after the user clicked its "save login" button.
      login() { const v = readLogin(); send({ t: 'loginNow', ...(v.pass || !typed ? v : typed) }) },
    }),
  })
  send({ t: 'hello', pdf: isPdf })
})()
