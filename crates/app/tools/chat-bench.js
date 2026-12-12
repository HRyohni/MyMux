// Measures the open conversation: run with MYMUX_DEV_JS="$(cat chat-bench.js)" (two scripts split on
// `;;`: the first, early, watches long tasks while the history renders; the second measures).
// Results come back as "[mymux js] {...}" lines on stdout.
(() => {
  window.__bench = { long: [] }
  try {
    new PerformanceObserver((l) => { for (const e of l.getEntries()) window.__bench.long.push([e.startTime, e.duration]) }).observe({ type: 'longtask', buffered: true })
  } catch (e) { window.__bench.err = String(e) }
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
  const long = window.__bench.long
  const load = { longTasks: long.length, longMs: Math.round(long.reduce((a, [, d]) => a + d, 0)), maxLongMs: Math.round(Math.max(0, ...long.map(([, d]) => d))) }
  const dom = () => ({ nodes: document.getElementsByTagName('*').length, rendered: el.querySelectorAll('[data-item], [data-vid]').length, scrollHeight: el.scrollHeight })
  log({ phase: 'loaded', ...load, ...dom() })

  // Scroll up 300px a frame (a fast wheel), from the bottom over 200 frames.
  el.scrollTop = el.scrollHeight
  await raf()
  let last = await raf()
  const frames = []
  for (let i = 0; i < 200; i++) {
    el.scrollTop -= 300
    const now = await raf()
    frames.push(now - last)
    last = now
  }
  log({ phase: 'scroll-up-300px-per-frame', ...stats(frames), ...dom() })

  // Jumps: to the top, then back to the bottom; time until two quiet frames.
  const settle = async () => {
    const t0 = performance.now()
    let prev = el.scrollHeight
    let quiet = 0
    let lastFrame = t0
    let worst = 0
    while (quiet < 3 && performance.now() - t0 < 5000) {
      const now = await raf()
      worst = Math.max(worst, now - lastFrame)
      lastFrame = now
      quiet = el.scrollHeight === prev ? quiet + 1 : 0
      prev = el.scrollHeight
    }
    return { ms: Math.round(performance.now() - t0), worstFrame: Math.round(worst) }
  }
  el.scrollTop = 0
  const top = await settle()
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
