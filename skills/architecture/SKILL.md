---
name: architecture
description: Step 2 of a new application - reads docs/brief.md and produces docs/architecture.md (Mermaid component diagram, data flow, data model), a rendered offline docs/architecture.html shown in the browser panel, decision cards asked as choices, and one short ADR per decision in docs/adr/. Use when the user asks for architecture / arhitektura / "kako bi to složio" / stack choice / "/architecture", or asks to change the architecture or a decision (re-render after every change).
---

# Architecture (step 2: Arhitektura)

Input: `docs/brief.md` (if missing → run the `app-brief` skill first).
Output, all in the project repo:

| File | What |
|---|---|
| `docs/architecture.md` | source of truth: diagrams as Mermaid + short bullets |
| `docs/architecture.html` | rendered by `render.mjs`, offline (mermaid in `docs/assets/`) |
| `docs/adr/NNNN-<slug>.md` | one ADR per key decision (`adr-template.md`) |

Reply style: `kratko` skill. Answer in the user's language.

## Flow

1. **Read** `docs/brief.md` (and existing `docs/architecture.md` / `docs/adr/` if present —
   then only change what was asked, keep ADR numbers).
2. **Find 2–5 key decisions** the brief forces (stack/platform, storage, offline/sync,
   auth, hosting, integration). The stack is chosen per project — there is no default.
3. **Decision cards → ask as choices.** For each decision, 2–3 options with one-line
   pro/con and a recommendation fitted to the brief (team of 1, cost, offline need…).
   - Use **AskUserQuestion** when available: ≤ 3 decisions per call, recommended option
     first with "(preporuka)", option description = "+ pro · − con" in ≤ 15 words.
   - Without it: the kratko "Trebaš odlučiti" block; wait for the answer.
   - If the user says "odluči sam" / "preporuka", take the recommendations.
4. **Write `docs/architecture.md`** from `template.md`:
   - **Komponente**: Mermaid `flowchart TB` (the browser panel is narrow, ~500 px), 4–9 boxes, grouped with `subgraph`
     (Klijent / Server / Vanjsko). These boxes are the **modules** the build step will
     split work by — name them as modules (e.g. `sync`, `ocitanja-ui`), each with a
     one-line responsibility in the "Moduli" table.
   - **Tok podataka**: Mermaid `sequenceDiagram` of the #1 action from the brief
     (≤ 12 messages); add a second only for offline/sync if relevant.
   - **Model podataka**: Mermaid `erDiagram` from the brief's entities (key fields only).
   - **Ključne odluke**: one row per decision: odluka · izbor · ADR link.
   - Bullets only, no prose paragraphs. ≤ 120 lines total.
5. **Write one ADR per decision** in `docs/adr/` (`0001-baza.md`, …) from
   `adr-template.md`: ≤ 20 lines, status "Prihvaćeno". A changed decision → new ADR
   that says "Zamjenjuje 000N", and set the old one's status to "Zamijenjeno s 000M".
6. **Render + show**:
   ```bash
   node "<this skill folder>/render.mjs" docs
   ```
   (`<this skill folder>` = the directory of this SKILL.md, e.g.
   `~/.claude/skills/architecture`). Then open it with
   `mcp__mymux__browser_open_file` (path `docs/architecture.html`) when that tool
   exists (outside mymux: don't use other browser tools, just give the path). Check it rendered: `mcp__mymux__browser_get_text` must not contain
   "Greška u dijagramu" (or eval `document.body.dataset.rendered` → "3/3").
   Fix the Mermaid and re-render on errors. Without node: copy
   `vendor/mermaid.min.js` to `docs/assets/` and write the HTML by hand with
   `<pre class="mermaid">` blocks.
7. **Reply** (kratko), e.g.:
   ```
   ✅ Arhitektura: 6 modula, 3 odluke (ADR 0001–0003). Otvoreno desno.
   - Stack: Expo (Android) + Supabase
   - Offline: SQLite na uređaju, sync kad ima mreže
   Promjene? Pokaži element u dijagramu ili napiši. Dalje: **3 UI maketa** → /ui-mockup
   ```

## Change requests

"Promijeni X", a picked element from the diagram ("ovo spoji s…"), or a different
choice on a decision → edit `architecture.md` (+ ADR if a decision changed), re-run
`render.mjs`, reload the panel (`browser_open_file` again), reply with one line
saying what changed.

## Mermaid tips (avoid render errors)

- Node ids ASCII only (`ocitanja`), labels in quotes for Croatian/spaces: `ocit["Očitanja"]`.
- No parentheses/colons in unquoted labels. `erDiagram` attribute types: one word (`string`, `int`, `datetime`).
- `erDiagram` relation: `BROJILO ||--o{ OCITANJE : ima`.
- Keep diagrams ≤ 12 nodes; split rather than cram.
