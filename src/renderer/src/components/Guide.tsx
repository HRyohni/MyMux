import { useEffect, useState } from 'react'
import { ArrowLeft, ArrowRight, Sparkles, MessagesSquare, Globe, Keyboard, X } from 'lucide-react'
import { useStore } from '../store'
import { useSettings } from '../settings'
import { t } from '../../../shared/i18n'

type Step = { icon: React.ReactNode; title: string; intro: string; points: React.ReactNode[] }

const Kbd = ({ children }: { children: React.ReactNode }) => (
  <kbd className="px-1.5 py-px rounded border border-border-strong bg-bg text-[11.5px] font-mono text-fg">{children}</kbd>
)

function steps(k: Record<string, string>): Step[] {
  return [
    {
      icon: <Sparkles size={22} />, title: t('Dobrodošao u mymux'),
      intro: t('mymux je mjesto za rad s Claude Codeom: razgovori i browser u jednom prozoru.'),
      points: [
        t('Lijevo su razgovori i grupe, u sredini paneli s razgovorima, a desno browser.'),
        t('Ovaj vodič traje minutu. Kasnije ga opet otvoriš u Postavke → Općenito.'),
      ],
    },
    {
      icon: <MessagesSquare size={22} />, title: t('Razgovori i paneli'),
      intro: t('Svaki panel je jedan Claude Code razgovor u nekom repozitoriju.'),
      points: [
        <>{t('Novi razgovor:')} <Kbd>{k.newChat}</Kbd>. {t('Odabereš mapu projekta i pišeš.')}</>,
        <>{t('Podijeli ekran:')} <Kbd>{k.splitRight}</Kbd> {t('desno,')} <Kbd>{k.splitDown}</Kbd> {t('dolje.')}</>,
        <>{t('Grupe su kao kartice za cijeli raspored:')} <Kbd>{k.newGroup}</Kbd> {t('nova,')} <Kbd>Ctrl+1…9</Kbd> {t('skok.')}</>,
        <>{t('Pregled svih razgovora odjednom:')} <Kbd>{k.overview}</Kbd>.</>,
      ],
    },
    {
      icon: <Globe size={22} />, title: t('Browser'),
      intro: t('Claude vidi i koristi isti browser koji ti gledaš.'),
      points: [
        <>{t('Prikaži ili sakrij:')} <Kbd>{k.toggleBrowser}</Kbd>. {t('Može imati više kartica, svaka ima broj.')}</>,
        <>{t('U razgovoru napiši')} <Kbd>@tab2</Kbd> {t('ili povuci karticu u poruku, pa Claude zna na koju misliš.')}</>,
        t('Označi tekst na stranici ili u PDF-u i klikni "Pitaj mymux" za brzo pitanje o tome.'),
      ],
    },
    {
      icon: <Keyboard size={22} />, title: t('To je to'),
      intro: t('Svi prečaci se mogu promijeniti.'),
      points: [
        <>{t('Postavke:')} <Kbd>{k.settings}</Kbd>{t(', a pod "Prečaci" je popis svih i promjena.')}</>,
        t('Teme, veličina prikaza, MCP serveri i predlošci poruka su također u Postavkama.'),
      ],
    },
  ]
}

/** The walkthrough shown on the first start, and again from the settings. */
export default function Guide() {
  const keys = useSettings((s) => s.keys)
  const [i, setI] = useState(0)
  const list = steps(keys)
  const step = list[i]
  const last = i === list.length - 1

  const close = () => {
    useSettings.getState().set({ onboarded: true })
    useStore.getState().setGuideOpen(false)
  }

  useEffect(() => {
    const { pushOverlay, popOverlay } = useStore.getState()
    pushOverlay()
    return popOverlay
  }, [])
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') { e.stopPropagation(); close() }
      if (e.key === 'ArrowRight' || e.key === 'Enter') { e.preventDefault(); if (last) close(); else setI((n) => n + 1) }
      if (e.key === 'ArrowLeft') setI((n) => Math.max(0, n - 1))
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  })

  return (
    <div className="no-drag fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6">
      <div className="w-full max-w-lg rounded-2xl border border-border-strong bg-bg-elev shadow-2xl fade-in overflow-hidden">
        <div className="flex items-center gap-3 px-6 pt-6">
          <div className="w-11 h-11 rounded-xl bg-accent-soft text-accent flex items-center justify-center">{step.icon}</div>
          <div className="flex-1 min-w-0">
            <div className="text-[11px] uppercase tracking-wider text-fg-faint">{t('Korak {n} od {total}', { n: i + 1, total: list.length })}</div>
            <div className="text-[17px] font-semibold">{step.title}</div>
          </div>
          <button onClick={close} title={t('Preskoči vodič (Esc)')} className="self-start w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2"><X size={15} /></button>
        </div>
        <div className="px-6 pt-4 pb-2 min-h-56">
          <p className="text-[13.5px] text-fg-muted mb-3">{step.intro}</p>
          <ul className="space-y-2">
            {step.points.map((p, n) => (
              <li key={n} className="flex gap-2 text-[13px] leading-relaxed">
                <span className="mt-2 w-1.5 h-1.5 shrink-0 rounded-full bg-accent" />
                <span>{p}</span>
              </li>
            ))}
          </ul>
        </div>
        <div className="flex items-center gap-2 px-6 py-4 border-t border-border">
          <div className="flex gap-1.5 flex-1">
            {list.map((_, n) => (
              <button key={n} onClick={() => setI(n)} title={list[n].title}
                className={`h-1.5 rounded-full transition-all ${n === i ? 'w-5 bg-accent' : 'w-1.5 bg-border-strong hover:bg-fg-faint'}`} />
            ))}
          </div>
          {i > 0 && (
            <button onClick={() => setI(i - 1)} className="flex items-center gap-1 px-3 h-8 rounded-lg text-[13px] text-fg-muted hover:text-fg hover:bg-bg-elev2">
              <ArrowLeft size={14} /> {t('Natrag')}
            </button>
          )}
          <button onClick={() => (last ? close() : setI(i + 1))} className="flex items-center gap-1 px-4 h-8 rounded-lg bg-accent text-black text-[13px] font-medium">
            {last ? t('Kreni') : <>{t('Dalje')} <ArrowRight size={14} /></>}
          </button>
        </div>
      </div>
    </div>
  )
}
