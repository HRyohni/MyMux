/* Mockup kit runtime: screen navigation, toolbar, screen map, fake data, states, variants.
   Markup contract (see SKILL.md):
     <body data-device="phone|tablet|desktop">
     <section data-screen="id" data-title="Naziv" [data-start]> … </section>
     any element: data-go="id" (navigate), data-back, data-open="modalId", data-close,
                  data-toast="text", data-repeat="N" (clone N times, fills {{tokens}}),
                  data-state="name" inside a screen with data-states="a,b,c". */
(() => {
  // ---------- fake data (seeded, so reloads look the same) ----------
  let seed = 7
  const rnd = () => ((seed = (seed * 16807) % 2147483647) - 1) / 2147483646
  const pick = (a) => a[Math.floor(rnd() * a.length)]
  const int = (a, b) => a + Math.floor(rnd() * (b - a + 1))
  const first = ['Ivan', 'Ana', 'Marko', 'Petra', 'Luka', 'Maja', 'Josip', 'Ivana', 'Tomislav', 'Lucija', 'Mateo', 'Nina', 'Filip', 'Sara', 'Karlo']
  const last = ['Horvat', 'Kovačević', 'Babić', 'Marić', 'Jurić', 'Novak', 'Knežević', 'Vuković', 'Perić', 'Matić', 'Tomić', 'Pavlović', 'Šarić']
  const streets = ['Ilica', 'Vukovarska', 'Savska cesta', 'Riva', 'Zagrebačka', 'Istarska', 'Ulica grada Vukovara', 'Trg bana Jelačića', 'Splitska', 'Osječka']
  const cities = ['Zagreb', 'Split', 'Rijeka', 'Osijek', 'Pula', 'Zadar', 'Varaždin', 'Karlovac', 'Šibenik', 'Dubrovnik']
  const words = ['Pregled', 'Izvještaj', 'Zadatak', 'Narudžba', 'Projekt', 'Sastanak', 'Račun', 'Ponuda', 'Obilazak', 'Mjerenje']
  const statuses = ['Novo', 'U tijeku', 'Gotovo', 'Čeka']
  const pad = (n, w) => String(n).padStart(w, '0')
  const date = (back = 30) => {
    const d = new Date(Date.UTC(2026, 11, 12) - int(0, back) * 864e5)
    return `${d.getUTCDate()}.${d.getUTCMonth() + 1}.${d.getUTCFullYear()}.`
  }
  const Fake = {
    seed: (s) => (seed = s),
    int, pick,
    first: () => pick(first),
    name: () => `${pick(first)} ${pick(last)}`,
    street: () => `${pick(streets)} ${int(1, 180)}`,
    city: () => pick(cities),
    address: () => `${pick(streets)} ${int(1, 180)}, ${pick(cities)}`,
    phone: () => `09${int(1, 9)} ${int(100, 999)} ${int(1000, 9999)}`,
    email: () => `${pick(first).toLowerCase()}.${pick(last).toLowerCase().normalize('NFD').replace(/[̀-ͯ]/g, '').replace('đ', 'd')}@primjer.hr`,
    date, time: () => `${pad(int(7, 18), 2)}:${pad(int(0, 59), 2)}`,
    money: () => `${int(5, 950)},${pad(int(0, 99), 2)} €`,
    code: (p = 'BR') => `${p}-${int(100000, 999999)}`,
    word: () => pick(words), status: () => pick(statuses),
    title: () => `${pick(words)} ${int(1, 99)}`,
    pct: () => `${int(0, 100)} %`,
    list: (n, fn) => Array.from({ length: n }, (_, i) => fn(i)),
  }
  window.Fake = Fake

  // {{name}}, {{address}}, {{i}}, {{int:10-500}}, {{code:BR}}, {{pick:a|b|c}}
  const fill = (s, i) =>
    s.replace(/\{\{\s*(\w+)(?::([^}]*))?\s*\}\}/g, (m, k, arg) => {
      if (k === 'i') return String(i + 1)
      if (k === 'int') { const [a, b] = (arg || '1-100').split('-').map(Number); return String(int(a, b)) }
      if (k === 'pick') return pick((arg || '').split('|'))
      if (k === 'code') return Fake.code(arg || 'BR')
      return typeof Fake[k] === 'function' ? Fake[k]() : m
    })
  const expand = (root) => {
    root.querySelectorAll('[data-repeat]').forEach((el) => {
      const n = Number(el.dataset.repeat) || 3
      el.removeAttribute('data-repeat')
      const tpl = el.outerHTML
      el.outerHTML = Fake.list(n, (i) => fill(tpl, i)).join('')
    })
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
    for (let n; (n = walk.nextNode()); ) if (n.nodeValue.includes('{{')) n.nodeValue = fill(n.nodeValue, 0)
  }

  // ---------- toast ----------
  let toastEl, toastT
  const toast = (msg) => {
    if (!toastEl) { toastEl = document.createElement('div'); toastEl.className = 'wf-toast'; document.body.appendChild(toastEl) }
    toastEl.textContent = msg
    toastEl.classList.add('show')
    clearTimeout(toastT)
    toastT = setTimeout(() => toastEl.classList.remove('show'), 1400)
  }
  window.wfToast = toast

  const init = () => {
    expand(document.body)
    const body = document.body
    const device = body.dataset.device || 'phone'
    body.classList.add('wf-device-' + device)
    const variantsMode = !!document.querySelector('.wf-variants')
    const screens = [...document.querySelectorAll('[data-screen]')].filter((s) => !s.closest('.wf-variants'))
    const title = (s) => s.dataset.title || s.dataset.screen

    // stage wraps the screens
    const stage = document.createElement('div')
    stage.className = 'wf-stage'
    if (screens.length) { screens[0].before(stage); screens.forEach((s) => stage.appendChild(s)) }

    // toolbar
    const bar = document.createElement('div')
    bar.className = 'wf-toolbar'
    body.prepend(bar)
    const btn = (label, on, cls) => { const b = document.createElement('button'); b.textContent = label; b.onclick = on; if (cls) b.className = cls; bar.appendChild(b); return b }
    const sep = () => bar.appendChild(Object.assign(document.createElement('span'), { className: 'sep' }))
    const tabs = {}
    screens.forEach((s) => (tabs[s.dataset.screen] = btn(title(s), () => go(s.dataset.screen))))
    let mapBtn, mapView
    if (screens.length > 1) { sep(); mapBtn = btn('🗺 Mapa ekrana', () => go('__map')) }
    const states = document.createElement('span')
    states.style.display = 'contents'
    bar.appendChild(states)
    bar.appendChild(Object.assign(document.createElement('span'), { className: 'grow' }))
    const html = document.documentElement
    const lvl = btn('', () => {
      html.dataset.level = html.dataset.level === 'styled' ? 'wire' : 'styled'
      lvl.textContent = html.dataset.level === 'styled' ? '◐ Stil' : '▢ Wireframe'
      localStorage.setItem('wf-level:' + location.pathname, html.dataset.level)
    })
    const saved = localStorage.getItem('wf-level:' + location.pathname)
    if (saved && html.dataset.allowStyled !== 'false') html.dataset.level = saved
    lvl.textContent = html.dataset.level === 'styled' ? '◐ Stil' : '▢ Wireframe'
    if (html.dataset.allowStyled === 'false') lvl.style.display = 'none'

    // screen map
    const edges = []
    screens.forEach((s) => s.querySelectorAll('[data-go]').forEach((el) => {
      const to = el.dataset.go
      const strong = el.querySelector('b,strong,.wf-h2')
      const raw = el.dataset.label || el.getAttribute('aria-label') || (strong ? strong.textContent : (el.innerText || el.textContent || '').split('\n').map((x) => x.trim()).filter(Boolean).pop()) || ''
      const label = raw.replace(/[▢□☐]/g, '').trim().replace(/\s+/g, ' ').slice(0, 28)
      if (!edges.some((e) => e.from === s.dataset.screen && e.to === to)) edges.push({ from: s.dataset.screen, to, label })
    }))
    if (screens.length > 1) {
      mapView = document.createElement('div')
      mapView.className = 'wf-map-view'
      const ids = new Set(screens.map((s) => s.dataset.screen))
      const safe = (id) => 's_' + id.replace(/[^\w]/g, '_')
      const q = (t) => '"' + t.replace(/"/g, "'") + '"'
      const src = ['flowchart LR']
        .concat(screens.map((s) => `  ${safe(s.dataset.screen)}[${q(title(s))}]`))
        .concat(edges.filter((e) => ids.has(e.to)).map((e) => `  ${safe(e.from)} -->${e.label ? '|' + q(e.label) + '|' : ''} ${safe(e.to)}`))
        .join('\n')
      const rows = edges.map((e) => `<tr><td>${title(screens.find((s) => s.dataset.screen === e.from))}</td><td>klik „${e.label || '…'}”</td><td>→ ${ids.has(e.to) ? title(screens.find((s) => s.dataset.screen === e.to)) : e.to + ' ⚠️ ne postoji'}</td></tr>`).join('')
      mapView.innerHTML = `<div class="diagram"><pre class="mermaid-src" style="display:none"></pre><div class="out">Mapa: ${screens.length} ekrana, ${edges.length} prijelaza</div></div><table><tr><th>Ekran</th><th>Radnja</th><th>Vodi na</th></tr>${rows}</table>`
      mapView.querySelector('.mermaid-src').textContent = src
      body.appendChild(mapView)
      window.wfScreenMap = src
      const draw = async () => {
        if (!window.mermaid || mapView.dataset.drawn) return
        mapView.dataset.drawn = '1'
        try {
          mermaid.initialize({ startOnLoad: false, theme: 'neutral', securityLevel: 'strict' })
          const { svg } = await mermaid.render('wfmap', src)
          const out = mapView.querySelector('.out')
          out.innerHTML = svg
          out.querySelectorAll('g.node').forEach((n) => {
            const m = n.id.match(/s_([\w]+?)-\d+$/)
            const s = m && screens.find((x) => safe(x.dataset.screen) === 's_' + m[1])
            if (s) n.addEventListener('click', () => go(s.dataset.screen))
          })
        } catch (e) { mapView.querySelector('.out').textContent = 'Mapa se nije nacrtala: ' + e.message }
      }
      mapView.draw = draw
      // mermaid is optional: ../assets/mermaid.min.js (copied by the architecture/ui-mockup skill)
      if (!window.mermaid) {
        const sc = document.createElement('script')
        sc.src = body.dataset.mermaid || '../assets/mermaid.min.js'
        sc.onload = () => mapView.classList.contains('wf-active') && draw()
        document.head.appendChild(sc)
      }
    }

    // state switcher for the current screen
    const showStates = (s) => {
      states.innerHTML = ''
      const list = (s && s.dataset.states || '').split(',').map((x) => x.trim()).filter(Boolean)
      if (!list.length) return
      states.appendChild(Object.assign(document.createElement('span'), { className: 'sep' }))
      const setState = (name) => {
        s.querySelectorAll('[data-state]').forEach((el) => el.classList.toggle('wf-state-on', el.dataset.state === name))
        states.querySelectorAll('button').forEach((b) => b.classList.toggle('on', b.textContent === name))
        s.dataset.current = name
      }
      list.forEach((name) => { const b = document.createElement('button'); b.textContent = name; b.onclick = () => setState(name); states.appendChild(b) })
      setState(s.dataset.current || list[0])
    }

    const go = (id, push = true) => {
      if (id === '__map' && mapView) {
        screens.forEach((s) => s.classList.remove('wf-active'))
        stage.style.display = 'none'
        mapView.classList.add('wf-active')
        states.innerHTML = ''
        mapView.draw()
      } else {
        const s = screens.find((x) => x.dataset.screen === id)
        if (!s) return toast('Ekran „' + id + '” još ne postoji')
        if (mapView) mapView.classList.remove('wf-active')
        stage.style.display = ''
        screens.forEach((x) => x.classList.toggle('wf-active', x === s))
        showStates(s)
      }
      Object.entries(tabs).forEach(([k, b]) => b.classList.toggle('on', k === id))
      if (mapBtn) mapBtn.classList.toggle('on', id === '__map')
      if (push && location.hash !== '#/' + id) history.pushState(null, '', '#/' + id)
      window.scrollTo(0, 0)
    }
    window.wfGo = go
    window.addEventListener('popstate', () => go(location.hash.replace(/^#\//, '') || start, false))

    // clicks: navigation, modals, toggles, feedback
    document.addEventListener('click', (e) => {
      const t = e.target.closest('[data-go],[data-back],[data-open],[data-close],[data-toast],.wf-toggle,.wf-tabs > *,.wf-btn,button')
      if (!t || t.closest('.wf-toolbar')) return
      if (t.dataset.go) { e.preventDefault(); return go(t.dataset.go) }
      if (t.hasAttribute('data-back')) return history.back()
      if (t.dataset.open) return document.getElementById(t.dataset.open)?.classList.add('open')
      if (t.hasAttribute('data-close')) return t.closest('.wf-modal')?.classList.remove('open')
      if (t.classList.contains('wf-toggle')) return t.classList.toggle('on')
      if (t.parentElement?.classList.contains('wf-tabs')) { [...t.parentElement.children].forEach((c) => c.classList.toggle('on', c === t)); return }
      if (t.dataset.toast) return toast(t.dataset.toast)
      if (t.matches('.wf-btn,button')) toast('Klik: ' + (t.textContent.trim() || 'gumb'))
    })
    document.querySelectorAll('.wf-modal').forEach((m) => m.addEventListener('click', (e) => e.target === m && m.classList.remove('open')))

    // variants: label columns, click a label to mark the pick
    document.querySelectorAll('.wf-variants > [data-variant]').forEach((v) => {
      const l = document.createElement('div')
      l.className = 'wf-variant-label'
      l.textContent = `${v.dataset.variant}: ${v.dataset.title || ''}`
      l.title = 'Klik = označi kao odabrano'
      l.style.cursor = 'pointer'
      l.onclick = () => v.classList.toggle('picked')
      v.prepend(l)
    })
    // Fit all variants side by side in a narrow panel by scaling them down.
    const fitVariants = () => document.querySelectorAll('.wf-variants').forEach((wrap) => {
      const cols = [...wrap.children].filter((c) => c.dataset.variant)
      wrap.style.zoom = 1
      const need = cols.reduce((w, c) => w + c.offsetWidth, 0) + 24 * (cols.length - 1) + 40
      wrap.style.zoom = Math.max(0.4, Math.min(1, window.innerWidth / need))
    })
    if (variantsMode) { fitVariants(); window.addEventListener('resize', fitVariants) }
    if (variantsMode && !screens.length) { bar.prepend(Object.assign(document.createElement('span'), { textContent: 'Varijante — klikni naslov za odabir', style: 'margin-right:8px' })) }

    const start = (screens.find((s) => s.hasAttribute('data-start')) || screens[0])?.dataset.screen
    if (start) go(location.hash.replace(/^#\//, '') || start, false)
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init)
  else init()
})()
