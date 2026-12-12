/**
 * Interface language. Croatian is the source: every string is written in Croatian and wrapped in t(),
 * which returns the English translation (keyed by the Croatian text) when English is chosen.
 * A missing translation falls back to the Croatian text.
 */
import main from './en-main'
import ui from './en-ui'
import chat from './en-chat'

export type Lang = 'hr' | 'en'
export const LANGS: { value: Lang; label: string }[] = [
  { value: 'hr', label: 'Hrvatski' },
  { value: 'en', label: 'English' },
]

const EN: Record<string, string> = { ...main, ...ui, ...chat }

let lang: Lang = 'hr'

export function setLang(l: unknown) { lang = l === 'en' ? 'en' : 'hr' }
export function getLang(): Lang { return lang }

/** Translates a Croatian string; `{name}` placeholders are filled from `vars`. */
export function t(hr: string, vars?: Record<string, string | number>): string {
  let s = lang === 'en' ? EN[hr] ?? hr : hr
  if (vars) s = s.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m))
  return s
}

/** Locale for dates and numbers in the chosen language. */
export function dateLocale(): string { return lang === 'en' ? 'en-GB' : 'hr-HR' }

/** Every Croatian key with an English translation (tests check coverage against it). */
export const EN_KEYS = (): string[] => Object.keys(EN)
