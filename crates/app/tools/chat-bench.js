// Measures the open conversation: run with MYMUX_DEV_JS="$(cat chat-bench.js)" (two scripts, split
// on the line of two semicolons: the first, early, watches long tasks while the history renders; the second measures).
// Results come back as "[mymux js] {...}" lines on stdout.
(() => {
  window.__bench = { long: [] }
  try {
    new PerformanceObserver((l) => { for (const e of l.getEntries()) window.__bench.long.push([e.startTime, e.duration]) }).observe({ type: 'longtask', buffered: true })
  } catch (e) { window.__bench.err = String(e) }
  // When the conversation shows up (ms since the page started): the first message, and the last
  // change of the message count before it stays put for half a second.
  const b = window.__bench
  let last = -1
  const poll = () => {
    const n = document.querySelectorAll('[data-item], [data-vid]').length
    const now = performance.now()
    if (n > 0 && b.firstAt === undefined) b.firstAt = Math.round(now)
    if (n !== last) { last = n; b.settledAt = Math.round(now) }
    if (b.firstAt === undefined || now - b.settledAt < 500) requestAnimationFrame(poll)
  }
  requestAnimationFrame(poll)
})()
;;
(async () => {
  const log = (o) => window.__mymux.send({ t: 'log', text: JSON.stringify(o) })
  const raf = () => new Promise((r) => requestAnimationFrame(() => r(performance.now())))
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  const stats = (a) => {
    const s = [...a].sort((x, y) => x - y)
    const q = (p) => +s[Math.min(s.length - 1, Math.floor(p * s.length))].toFixed(1)
    return { n: s.length, avg: +(s.reduce((x, y) => x + y, 0) / s.length).toFixed(1), p50: q(0.5), p95: q(0.95), max: q(1), over50: s.filter((x) => x > 50).length }
  }
  const el = document.querySelector('[id^="chat-scroll-"]')
  if (!el) return log({ error: 'no chat' })
  const long = (window.__bench && window.__bench.long) || []
  const load = { longTasks: long.length, longMs: Math.round(long.reduce((a, [, d]) => a + d, 0)), maxLongMs: Math.round(Math.max(0, ...long.map(([, d]) => d))) }
  const dom = () => ({ nodes: document.getElementsByTagName('*').length, renderedPrompts: el.querySelectorAll('[data-item]').length, renderedItems: el.querySelectorAll('[data-vid]').length || null, scrollHeight: el.scrollHeight })
  const heap = performance.memory ? Math.round(performance.memory.usedJSHeapSize / 1048576) : null
  log({ phase: 'loaded', firstAt: window.__bench && window.__bench.firstAt, settledAt: window.__bench && window.__bench.settledAt, heapMB: heap, ...load, ...dom() })

  const onScreen = () => {
    const v = el.getBoundingClientRect()
    for (const c of el.querySelectorAll('[data-vid], [data-item]')) {
      const r = c.getBoundingClientRect()
      if (r.bottom > v.top + 10 && r.top < v.bottom - 10 && r.height > 0) return c
    }
    return null
  }
  // Scroll up 300px a frame (a fast wheel), from the bottom over 200 frames.
  el.scrollTop = el.scrollHeight
  await raf()
  let last = await raf()
  const frames = []
  let fastBlank = 0
  for (let i = 0; i < 200; i++) {
    el.scrollTop -= 300
    const now = await raf()
    frames.push(now - last)
    last = now
    if (!onScreen()) fastBlank++
  }
  log({ phase: 'scroll-up-300px-per-frame', ...stats(frames), blankFrames: fastBlank, ...dom() })

  // Slow scroll up (60px a frame): a message on screen must move by exactly that much, otherwise the
  // view jumped (heights changing above it without compensation); frames without any message on
  // screen are blank.
  let jumpsSeen = 0
  let blank = 0
  let worstJump = 0
  for (let i = 0; i < 300; i++) {
    const c = onScreen()
    const before = c && c.getBoundingClientRect().top
    const from = el.scrollTop
    el.scrollTop -= 60
    await raf()
    // What the user asked for; the page may scroll further to make up for content changing above.
    const moved = Math.min(60, from)
    if (!onScreen()) blank++
    if (c && c.isConnected && moved > 0) {
      const off = Math.abs(c.getBoundingClientRect().top - before - moved)
      if (off > 2) { jumpsSeen++; worstJump = Math.max(worstJump, Math.round(off)) }
    }
  }
  log({ phase: 'slow-scroll-up-60px', frames: 300, jumps: jumpsSeen, worstJumpPx: worstJump, blankFrames: blank })

  // Jumps: to the top, then back to the bottom; time until two quiet frames.
  const settle = async () => {
    const t0 = performance.now()
    let prev = ''
    let quiet = 0
    let lastFrame = t0
    let worst = 0
    // Settled: a message on screen and nothing changing for 10 frames (and at least 150 ms).
    while ((quiet < 10 || performance.now() - t0 < 150 || !onScreen()) && performance.now() - t0 < 5000) {
      const now = await raf()
      worst = Math.max(worst, now - lastFrame)
      lastFrame = now
      const shape = `${el.scrollHeight} ${el.scrollTop} ${el.querySelectorAll('[data-vid]').length}`
      quiet = shape === prev ? quiet + 1 : 0
      prev = shape
    }
    return { ms: Math.round(performance.now() - t0), worstFrame: Math.round(worst) }
  }
  el.scrollTop = 0
  const top = await settle()
  top.firstShown = !!onScreen() && el.scrollTop < 5
  el.scrollTop = el.scrollHeight
  const bottom = await settle()
  log({ phase: 'jumps', toTop: top, toBottom: bottom, atBottom: el.scrollHeight - el.scrollTop - el.clientHeight < 2, ...dom() })

  // Re-render: open the find bar (the whole chat renders again), then search.
  const before = long.length
  const t0 = performance.now()
  window.dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, bubbles: true }))
  let input = null
  while (!input && performance.now() - t0 < 5000) {
    await raf()
    input = document.querySelector('[id^="find-chat-scroll-"]')
  }
  const openMs = Math.round(performance.now() - t0)
  await sleep(300)
  const t1 = performance.now()
  input.value = "Prompt 7"
  input.dispatchEvent(new Event('input', { bubbles: true }))
  let label = ''
  while (performance.now() - t1 < 8000) {
    await raf()
    label = input.parentElement.querySelector('span.tabular-nums')?.textContent || ''
    if (/\d+ \/ \d+/.test(label)) break
  }
  const findMs = Math.round(performance.now() - t1)
  // Step to the last match (Shift+Enter from the first) and check it is on screen.
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true }))
  await sleep(1500)
  label = input.parentElement.querySelector('span.tabular-nums')?.textContent || ''
  const cur = CSS.highlights.get('mymux-find-current')
  let visible = false
  let text = ''
  if (cur) {
    for (const r of cur) {
      const b = r.getBoundingClientRect()
      const v = el.getBoundingClientRect()
      visible = b.top >= v.top && b.bottom <= v.bottom
      text = (r.startContainer.textContent || '').slice(0, 40)
    }
  }
  log({ phase: 'find', openMs, findMs, label, lastMatchVisible: visible, lastMatchText: text, longTasksDuring: long.length - before })
})()
