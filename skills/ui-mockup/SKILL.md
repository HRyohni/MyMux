---
name: ui-mockup
description: Step 3 of a new application - a screen map plus a clickable HTML prototype with fake data in docs/mockups/ (index.html with navigation between screens), first as a grey wireframe, styled only after the layout is approved; "variants" mode shows 2-3 versions of one screen side by side. Opens in the mymux browser panel, where the user can point at an element with the picker and say what to change. Use for "maketa", "mockup", "wireframe", "kako bi izgledali ekrani", "varijante ekrana", "/ui-mockup", or change requests on an existing mockup ("pomakni ovo gore").
---

# UI mockup (step 3: UI maketa)

Input: `docs/brief.md` (top 3 actions → screens) and `docs/architecture.md` if present
(platform → device frame). Output in `docs/mockups/`. Reply style: `kratko` skill.
Answer in the user's language.

## Levels (always in this order)

| Level | `<html data-level>` | What | When |
|---|---|---|---|
| 1 Wireframe | `wire` + `data-allow-styled="false"` | grey boxes, labels, layout only | always first |
| 2 Styled | `styled` (remove `data-allow-styled`) | colours, radius, shadows via CSS vars | only after the user approves the layout or asks |

Same markup for both: level 2 = flip the attribute + optional `--wf-accent` etc. in the
page `<style>` under `html[data-level="styled"]`. Never jump to level 2 on your own.

## Flow

1. **Set up** (copies the kit, mermaid, and a starter `index.html` only if missing):
   ```bash
   node "<this skill folder>/setup.mjs" docs
   ```
   (`<this skill folder>` = the directory of this SKILL.md, e.g. `~/.claude/skills/ui-mockup`.)
2. **Plan screens**: 3–7 screens covering the brief's top 3 actions (+ start/list screen).
   Device from the platform: `data-device="phone" | "tablet" | "desktop"` on `<body>`.
3. **Write `docs/mockups/index.html`** — replace the starter screens. One
   `<section data-screen="id" data-title="Naziv">` per screen; first/`data-start` opens.
   Use kit classes only (table below); fake data via `data-repeat` + `{{tokens}}`.
   Every clickable thing that leads somewhere gets `data-go="<screen id>"`; the
   screen map is built from these automatically (toolbar → 🗺 Mapa ekrana).
   Give important elements `data-wf="screen.element"` so a picked element is easy to find.
4. **Write `docs/mockups/screens.md`**: the screen map as a Mermaid `flowchart LR`
   (same ids, edges labelled "klik X") + one line per screen: purpose. ≤ 30 lines.
5. **Open** `docs/mockups/index.html` with `mcp__mymux__browser_open_file` (outside mymux: don't use
   other browser tools, just give the path). Check:
   `mcp__mymux__browser_get_text` shows the toolbar with all screen names; click 1–2
   `data-go` elements (`browser_click`) to confirm navigation works.
6. **Reply** (kratko), always including the picker hint once:
   ```
   ✅ Maketa (wireframe): 5 ekrana, 9 prijelaza. Otvoreno desno.
   - Klikaj kroz ekrane; 🗺 Mapa ekrana pokazuje tokove
   - Promjena: klikni 🎯 (pokaži element), odaberi dio i napiši npr. "pomakni ovo gore"
   Layout OK? → **A) da, napravi stil** · B) varijante ekrana X · C) promjene
   ```

## Change requests from the picker

A message with "Mislim na ovaj element u browser panelu…" carries a CSS selector and
the element's HTML. Find it in `index.html` (by `data-wf`, text or structure), make the
smallest edit that does what was asked, then re-open the file (`browser_open_file`),
return to the edited screen with `browser_eval` → `wfGo('<screen id>')`, and reply in
one line: "✅ Pomaknuto gore (ekran Popis)."

## Variants mode

"Varijante za <ekran>" / "pokaži 2–3 verzije":
`node "<this skill folder>/setup.mjs" docs --variants <ekran>` → edit
`docs/mockups/variants-<ekran>.html`: 2–3 *meaningfully different* layouts in
`.wf-variants > [data-variant="A|B|C" data-title="…"]` columns, each with one
`<section data-screen>`. Ask which wins as a choice (AskUserQuestion when available);
the user can also click a column title (★). Then apply the winner to `index.html`.

## Kit reference (`kit/wire.css`, `kit/wire.js`)

| Need | Markup |
|---|---|
| Top bar / bottom tabs / sidebar | `.wf-bar` · `nav.wf-tabbar > span.on` · `.wf-split > .wf-side + main` |
| Layout | `.wf-col` `.wf-row` `.wf-grid` (`style="--cols:3"`) `.wf-pad` `.wf-scroll` `.wf-grow` `.wf-spacer` `.wf-center` |
| Content | `.wf-h1` `.wf-h2` `.wf-muted` `.wf-lines > i×3` (text placeholder) `.wf-card` `.wf-badge(.ok/.warn/.bad)` |
| Lists / tables | `.wf-list > .wf-item` · `table.wf-table` |
| Inputs | `.wf-input` (div or input/textarea/select) `.wf-label` `.wf-btn(.primary .block .big)` `.wf-toggle(.on)` `.wf-tabs > span.on` |
| Media | `.wf-img > span` (crossed box) `.wf-avatar` `.wf-icon` `.wf-map` `.wf-chart > i[style="height:40%"]` |
| Overlay | `.wf-modal#id > .wf-card` opened by `data-open="id"`, closed by `data-close` |
| Floating button | `button.wf-fab` |
| Designer note (wire only) | `.wf-note` |
| Navigate | `data-go="id"` · `data-back` · `data-label="…"` (edge label in the map) |
| Feedback | buttons without `data-go` toast "Klik: …"; custom `data-toast="Spremljeno"` |
| States | screen `data-states="puno,prazno,greška"` + children `data-state="prazno"` → toolbar switch |
| Fake data | `data-repeat="8"` clones; tokens `{{name}} {{first}} {{address}} {{street}} {{city}} {{phone}} {{email}} {{date}} {{time}} {{money}} {{code:BR}} {{int:10-500}} {{pick:a|b|c}} {{status}} {{title}} {{pct}} {{i}}` (Croatian, seeded); JS: `Fake.name()` etc. |

## Rules

- Wireframe = layout decisions only: no colours, no icons beyond `.wf-icon`, no logos.
- Real labels in the user's language (button text, headings), fake data for content.
- One file per prototype (`index.html`); no frameworks, no CDN, works offline.
- Don't build the real app here; the prototype is thrown away after step 4.
