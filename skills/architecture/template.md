# Arhitektura: <Naziv>

> <Jedna rečenica: kako je složeno, npr. "Android aplikacija radi offline sa SQLite-om, sinkronizira se na Supabase.">

## Komponente

```mermaid
flowchart TB
  subgraph Klijent
    ui["Ekrani (UI)"]
    lokalno[("Lokalna baza")]
  end
  subgraph Server
    api["API"]
    baza[("Baza")]
  end
  ui --> lokalno
  lokalno -- "sync" --> api
  api --> baza
```

## Moduli

| Modul | Odgovornost | Ovisi o |
|---|---|---|
| `ui` | <ekrani iz makete> | `lokalno` |
| `lokalno` | <spremanje na uređaju> | — |
| `api` | <…> | `baza` |

## Tok podataka: <radnja #1 iz briefa>

```mermaid
sequenceDiagram
  actor K as Korisnik
  participant UI
  participant L as Lokalna baza
  participant S as Server
  K->>UI: <radnja>
  UI->>L: spremi
  L-->>S: sync kad ima mreže
```

## Model podataka

```mermaid
erDiagram
  ENTITET_A ||--o{ ENTITET_B : ima
  ENTITET_A {
    string id
    string naziv
  }
  ENTITET_B {
    string id
    datetime vrijeme
  }
```

## Ključne odluke

| Odluka | Izbor | ADR |
|---|---|---|
| <Stack> | <izbor> | [0001](adr/0001-stack.md) |

## Rizici
- <≤3, svaki s ublažavanjem>
