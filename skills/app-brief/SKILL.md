---
name: app-brief
description: Step 1 of a new application - a short multiple-choice interview (5-8 questions) that turns an app idea into a one-page docs/brief.md (goal, users, top 3 actions, data, platform, not in v1, open questions). Use when the user starts a new app/project ("nova aplikacija", "imam ideju za aplikaciju", "napravi brief", "/app-brief"), or when architecture/ui-mockup find no docs/brief.md.
---

# App brief (step 1: Ideja)

Goal: in ≤ 3 rounds of clicks, get enough to write a one-page `docs/brief.md`.
The next skills (`architecture`, `ui-mockup`, the build) read only this file,
so it must be concrete. Output style: the `kratko` skill (verdict first, short).
Answer in the user's language (Croatian if they write Croatian).

## Flow

1. **Read what exists.** If `docs/brief.md` exists, show its goal line and ask:
   keep / edit a section / start over. Otherwise take the idea from the user's
   message (or ask one free-text question: "Opiši ideju u jednoj rečenici.").
2. **Interview: 5–8 questions, all multiple choice.**
   - Use the **AskUserQuestion** tool when available: 2–3 questions per call,
     2–4 options each, the most likely option first labelled "(preporuka)",
     `multiSelect: true` where several apply (users, actions, data).
   - Generate options **specific to the idea** (for a meter-reading app:
     "Terenski radnik", "Ured/administrator", "Kupac") — never generic filler.
   - The tool always allows "Other" — don't add your own "Drugo" option.
   - Without the tool: one compact numbered block per round (see `kratko`),
     user answers like "1A 2BC 3A".
   - Skip any question the idea already answers. Stop as soon as every
     brief section can be filled; never more than 8 questions total.
3. **Write `docs/brief.md`** from `template.md` in this folder (read it with the Read tool, not Bash; create `docs/`).
   One page: ≤ 40 lines. Facts from answers only; unknowns go to "Otvorena pitanja".
4. **Reply in kratko style**, e.g.:
   ```
   ✅ Brief spreman: docs/brief.md (3 radnje, 2 korisnika, Android + web).
   Otvoreno: 2 pitanja (u briefu).
   Dalje: **2 Arhitektura** → /architecture
   ```

## Question bank (pick what's still unknown, in this order)

| # | Topic | Typical options (adapt to the idea) |
|---|---|---|
| 1 | Who uses it | 2–4 concrete roles, multiSelect |
| 2 | Top actions | 4 candidate actions, user picks up to 3 (multiSelect) |
| 3 | Platform | Mobile app · Web app (mobile-friendly) · Desktop · Mobile + web admin |
| 4 | Connectivity | Mostly online · Must work offline, sync later · Offline only |
| 5 | Data | 3–4 candidate entities (e.g. Brojilo, Očitanje, Fotografija, Korisnik), multiSelect |
| 6 | Integrations | None in v1 · Import/export (CSV/Excel) · Existing system API · Maps/GPS |
| 7 | Scale v1 | 1–5 users · 5–50 · 50+ · Public |
| 8 | Not in v1 | 3–4 tempting features to postpone, multiSelect |

Don't ask about technology (stack is decided in `architecture`).

## Rules

- Never write prose paragraphs into the brief; bullets and short lines only.
- Numbers wherever possible ("~20 radnika", "200 očitanja/dan").
- If the project folder is a git repo, don't commit unless asked.
- Don't start the architecture yourself; offer it as the next step.
