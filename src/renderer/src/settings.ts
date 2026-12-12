import { create } from 'zustand'
import type { PermissionMode, EffortLevel, McpServerSpec } from '../../shared/ipc'
import { DEFAULT_KEYS, type ActionId } from './keys'
import { DEFAULT_QUICK_ASKS, type QuickAsk } from '../../shared/pie'
import { setLang, type Lang } from '../../shared/i18n'

/** A reusable prompt offered from the composer menu. */
export interface PromptTemplate { id: string; name: string; text: string }

export interface Settings {
  theme: 'dark' | 'light'
  /** Interface language; applied at the next start. */
  language: Lang
  /** Zoom factor of the whole UI; this is how the font size is changed. */
  zoom: number
  sound: boolean
  defaultModel: string
  defaultMode: PermissionMode
  defaultEffort: EffortLevel | ''
  keys: Record<ActionId, string>
  prompts: PromptTemplate[]
  /** Questions of the pie menu behind a long press on Ask mymux. */
  quickAsks: QuickAsk[]
  /** MCP servers added in the app; every new session gets them on top of Claude Code's own. */
  mcpServers: Record<string, McpServerSpec>
  /** The first-start walkthrough was seen (or skipped). */
  onboarded: boolean
}

const KEY = 'mymux.settings'

const DEFAULTS: Settings = {
  theme: 'dark', language: 'hr', zoom: 1, sound: true, defaultModel: '', defaultMode: 'default', defaultEffort: '', keys: DEFAULT_KEYS,
  prompts: [], quickAsks: DEFAULT_QUICK_ASKS, mcpServers: {}, onboarded: false,
}

function systemLang(): Lang {
  return /^(hr|bs|sr|sh)\b/i.test(navigator.language) ? 'hr' : 'en'
}

/** Saved shortcuts of actions that still exist (removed actions are dropped). */
function knownKeys(keys: Partial<Record<string, string>> | undefined): Partial<Record<ActionId, string>> {
  if (!keys) return {}
  return Object.fromEntries(Object.entries(keys).filter(([id]) => id in DEFAULT_KEYS)) as Partial<Record<ActionId, string>>
}

function load(): Settings {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? 'null') as Partial<Settings> | null
    // The sound toggle used to be stored on its own.
    const legacySound = localStorage.getItem('mymux.sound')
    return {
      ...DEFAULTS,
      ...(legacySound !== null ? { sound: legacySound !== '0' } : {}),
      ...saved,
      // Settings saved before the walkthrough existed mean the app is not new to this user.
      onboarded: saved ? saved.onboarded ?? true : false,
      // Existing users keep Croatian; a new install follows the system language.
      language: saved?.language ?? (saved ? 'hr' : systemLang()),
      keys: { ...DEFAULT_KEYS, ...knownKeys(saved?.keys) },
    }
  } catch { return DEFAULTS }
}


interface SettingsStore extends Settings {
  set(patch: Partial<Settings>): void
  setKey(action: ActionId, combo: string): void
  resetKeys(): void
}

const initial = load()
// The language is fixed for the life of the window, so everything rendered agrees.
setLang(initial.language)

export const useSettings = create<SettingsStore>((set) => ({
  ...initial,
  set: (patch) => set(patch),
  setKey: (action, combo) => set((s) => ({ keys: { ...s.keys, [action]: combo } })),
  resetKeys: () => set({ keys: DEFAULT_KEYS }),
}))

let initialized = false

/** Applies theme and zoom to the document and keeps the settings saved. */
export function initSettings() {
  if (initialized) return
  initialized = true
  let quickSent: QuickAsk[] | null = null
  const apply = (s: Settings) => {
    document.documentElement.dataset.theme = s.theme
    void window.mymux.window.setZoom(s.zoom)
    if (s.quickAsks !== quickSent) {
      quickSent = s.quickAsks
      void window.mymux.browser.setQuickAsks(s.quickAsks.map(({ id, name }) => ({ id, name })))
    }
  }
  apply(useSettings.getState())
  void window.mymux.window.setLanguage(initial.language)
  useSettings.subscribe((s) => {
    apply(s)
    const { theme, language, zoom, sound, defaultModel, defaultMode, defaultEffort, keys, prompts, quickAsks, mcpServers, onboarded } = s
    try {
      localStorage.setItem(KEY, JSON.stringify({
        theme, language, zoom, sound, defaultModel, defaultMode, defaultEffort, keys, prompts, quickAsks, mcpServers, onboarded,
      }))
    } catch { /* storage unavailable */ }
  })
}
