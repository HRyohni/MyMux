import { create } from 'zustand'
import type {
  SDKMessage, SessionMeta, PermissionRequest, PermissionMode, BrowserState, HistoryMessage, DownloadInfo, ModelOption,
  EffortLevel, ElicitationRequest, ElementRef,
} from '../../shared/ipc'
import { reduce, nid, withSubagent, type ChatItem } from './reducer'
import {
  leaves, mapLayout, removeLeaf, paneOfSession, groupOfSession, homeOf, serializeWorkspace, tuckOf, untuck, type Group, type Layout,
} from './layout'
import { t } from '../../shared/i18n'

export type { ChatItem, Block, ToolResult, ToolBlock } from './reducer'
export type { Layout, Group } from './layout'
export { leaves, paneOfSession, groupOfSession, homeOf }

export interface SessionState {
  meta: SessionMeta
  items: ChatItem[]
  pending: PermissionRequest[]
  /** MCP servers waiting for the user's input. */
  elicitations: ElicitationRequest[]
  browser: BrowserState | null
  browserOpen: boolean
  downloads: DownloadInfo[]
  /** Files open in the code editor of the browser panel; `active` hides the web page while set. */
  code: { files: { path: string; dirty: boolean }[]; active: string | null }
  /** Page elements referenced in the composer, sent with the next message. */
  elements: ElementRef[]
  /** Text to put into the composer (edit of an earlier message); the nonce makes repeats distinct. */
  draft?: { text: string; nonce: number; append?: boolean }
  findOpen: boolean
  browserFindOpen: boolean
}

export interface RecentEntry { sdkSessionId: string; cwd: string; title: string; at: number }

interface Store {
  sessions: Record<string, SessionState>
  order: string[]
  groups: Group[]
  activeGroup: string
  /** Session id -> id of the group it belongs to; the sidebar lists only the active group's. */
  homes: Record<string, string>
  sidebarCollapsed: boolean
  toggleSidebar(): void
  /** Open modal dialogs. The embedded browser views draw above the DOM, so they hide while this is > 0. */
  overlays: number
  pushOverlay(): void
  popOverlay(): void
  settingsOpen: boolean
  /** The walkthrough, opened again from the settings. */
  guideOpen: boolean
  setGuideOpen(open: boolean): void
  setSettingsOpen(open: boolean): void
  overviewOpen: boolean
  setOverviewOpen(open: boolean): void
  /** Models the CLI offers, learned from the first live session. */
  models: ModelOption[]
  setModels(models: ModelOption[]): void
  // groups
  addGroup(): void
  removeGroup(id: string): void
  switchGroup(id: string): void
  renameGroup(id: string, name: string): void
  /** Replaces the layout wholesale (workspace restore). */
  hydrate(groups: Group[], activeGroup: string, order: string[], homes?: Record<string, string>): void
  // sessions
  addSession(meta: SessionMeta, paneId?: string | null, browserOpen?: boolean): void
  removeSession(id: string): void
  applyMeta(meta: SessionMeta): void
  applyMessage(sessionId: string, msg: SDKMessage): void
  loadHistory(sessionId: string, msgs: HistoryMessage[]): void
  addInfo(sessionId: string, text: string, level?: 'info' | 'error'): void
  addPermission(req: PermissionRequest): void
  resolvePermission(sessionId: string, requestId: string): void
  addElicitation(req: ElicitationRequest): void
  resolveElicitation(sessionId: string, requestId: string): void
  /** Attaches a stored subagent transcript to its Agent call. */
  loadSubagent(sessionId: string, toolId: string, msgs: HistoryMessage[]): void
  applyBrowserState(state: BrowserState): void
  setBrowserOpen(sessionId: string, open: boolean): void
  applyDownload(d: DownloadInfo): void
  clearDownloads(sessionId: string): void
  setDraft(sessionId: string, text: string): void
  /** Adds text to the end of whatever the composer already holds ("Ask mymux" on a selection). */
  appendDraft(sessionId: string, text: string): void
  openCode(sessionId: string, path: string): void
  /** Shows a file's editor, or the web page with null. */
  showCode(sessionId: string, path: string | null): void
  closeCode(sessionId: string, path: string): void
  setCodeDirty(sessionId: string, path: string, dirty: boolean): void
  addElement(sessionId: string, element: ElementRef): void
  removeElement(sessionId: string, id: string): void
  clearElements(sessionId: string): void
  setFindOpen(sessionId: string, open: boolean): void
  setBrowserFindOpen(sessionId: string, open: boolean): void
  // panes
  focusPane(paneId: string): void
  splitPane(paneId: string, dir: 'horizontal' | 'vertical'): string
  closePane(paneId: string): void
  setPaneSession(paneId: string, sessionId: string | null): void
  /** Shows a session in the given pane, taking it out of whichever pane had it (drag and drop). */
  moveSession(sessionId: string, paneId: string): void
  showSession(sessionId: string): void
  /** Pulls a conversation out of its split to the edge of the window; it keeps running. */
  tuckPane(paneId: string): void
  /** Puts a tucked conversation back where it was. */
  untuckSession(sessionId: string): void
}

export const selectActiveGroup = (s: { groups: Group[]; activeGroup: string }): Group =>
  s.groups.find((g) => g.id === s.activeGroup) ?? s.groups[0]
export const selectLayout = (s: { groups: Group[]; activeGroup: string }) => selectActiveGroup(s).layout
export const selectFocusedPane = (s: { groups: Group[]; activeGroup: string }) => selectActiveGroup(s).focusedPane

// ---------------------------------------------------------------------------
// Recent sessions (persisted for "restore" on the welcome screen)

export function readRecent(): RecentEntry[] {
  try { return JSON.parse(localStorage.getItem('mymux.recent') ?? '[]') } catch { return [] }
}
function rememberRecent(meta: SessionMeta) {
  if (!meta.sdkSessionId || meta.title === 'Novi razgovor') return
  try {
    const list = readRecent().filter((r) => r.sdkSessionId !== meta.sdkSessionId)
    list.unshift({ sdkSessionId: meta.sdkSessionId, cwd: meta.cwd, title: meta.title, at: Date.now() })
    localStorage.setItem('mymux.recent', JSON.stringify(list.slice(0, 20)))
  } catch { /* storage unavailable */ }
}
export function forgetRecent(sdkSessionId: string) {
  try { localStorage.setItem('mymux.recent', JSON.stringify(readRecent().filter((r) => r.sdkSessionId !== sdkSessionId))) } catch { /* ignore */ }
}

// ---------------------------------------------------------------------------

const rootPane = `p${Date.now().toString(36)}`
const rootGroup = `g${Date.now().toString(36)}`

/** Applies a change to the active group (or the given one). */
function updateGroup(s: Store, fn: (g: Group) => Partial<Group>, id = s.activeGroup): Partial<Store> {
  return { groups: s.groups.map((g) => (g.id === id ? { ...g, ...fn(g) } : g)) }
}

function updateSession(s: Store, id: string, fn: (cur: SessionState) => Partial<SessionState>): Partial<Store> {
  const cur = s.sessions[id]
  if (!cur) return {}
  return { sessions: { ...s.sessions, [id]: { ...cur, ...fn(cur) } } }
}

const freshSession = (meta: SessionMeta, browserOpen = false): SessionState => ({
  meta, items: [], pending: [], elicitations: [], browser: null, browserOpen, downloads: [], code: { files: [], active: null }, elements: [], findOpen: false, browserFindOpen: false,
})

const withoutTucked = (g: Group, sessionId: string): Group =>
  (g.tucked?.some((t) => t.sessionId === sessionId) ? { ...g, tucked: g.tucked.filter((t) => t.sessionId !== sessionId) } : g)

export const useStore = create<Store>((set, get) => ({
  sessions: {},
  order: [],
  groups: [{ id: rootGroup, name: 'Grupa 1', layout: { kind: 'leaf', id: rootPane, sessionId: null }, focusedPane: rootPane }],
  activeGroup: rootGroup,
  homes: {},
  sidebarCollapsed: (() => { try { return localStorage.getItem('mymux.sidebarCollapsed') === '1' } catch { return false } })(),

  toggleSidebar: () => set((s) => {
    const next = !s.sidebarCollapsed
    try { localStorage.setItem('mymux.sidebarCollapsed', next ? '1' : '0') } catch { /* ignore */ }
    return { sidebarCollapsed: next }
  }),

  overlays: 0,
  pushOverlay: () => set((s) => ({ overlays: s.overlays + 1 })),
  popOverlay: () => set((s) => ({ overlays: Math.max(0, s.overlays - 1) })),
  settingsOpen: false,
  guideOpen: false,
  setGuideOpen: (open) => set({ guideOpen: open }),
  setSettingsOpen: (open) => set({ settingsOpen: open }),
  overviewOpen: false,
  setOverviewOpen: (open) => set({ overviewOpen: open }),
  models: [],
  setModels: (models) => set({ models }),

  addGroup: () => set((s) => {
    const pane = nid()
    const n = s.groups.length + 1
    const g: Group = { id: nid(), name: t('Grupa {n}', { n }), layout: { kind: 'leaf', id: pane, sessionId: null }, focusedPane: pane }
    return { groups: [...s.groups, g], activeGroup: g.id }
  }),

  removeGroup: (id) => set((s) => {
    if (s.groups.length <= 1) {
      // Last group: just empty it.
      return updateGroup(s, (g) => ({ layout: mapLayout(g.layout, (l) => ({ ...l, sessionId: null })) }), id)
    }
    const idx = s.groups.findIndex((g) => g.id === id)
    const groups = s.groups.filter((g) => g.id !== id)
    const neighbour = groups[Math.max(0, idx - 1)].id
    const activeGroup = s.activeGroup === id ? neighbour : s.activeGroup
    // The closed group's conversations stay open; they move to the neighbouring group.
    const homes = { ...s.homes }
    for (const sid of Object.keys(s.sessions)) if (homeOf(s, sid) === id) homes[sid] = neighbour
    return { groups, activeGroup, homes }
  }),

  switchGroup: (id) => set((s) => (s.groups.some((g) => g.id === id) && s.activeGroup !== id ? { activeGroup: id } : {})),

  renameGroup: (id, name) => set((s) => updateGroup(s, () => ({ name: name.trim() || t('Grupa') }), id)),

  hydrate: (groups, activeGroup, order, homes = {}) => set((s) => ({
    groups, activeGroup, order: [...order, ...s.order.filter((id) => !order.includes(id))], homes: { ...s.homes, ...homes },
  })),

  addSession: (meta, paneId, browserOpen) => set((s) => {
    const base = {
      sessions: { ...s.sessions, [meta.id]: freshSession(meta, browserOpen) },
      order: [meta.id, ...s.order.filter((x) => x !== meta.id)],
    }
    // null: the session is only listed in the sidebar, not shown in a pane.
    if (paneId === null) return { ...base, homes: { ...s.homes, [meta.id]: s.activeGroup } }
    const target = paneId ?? selectActiveGroup(s).focusedPane
    const owner = s.groups.find((g) => leaves(g.layout).some((l) => l.id === target))
    if (!owner) return { ...base, homes: { ...s.homes, [meta.id]: s.activeGroup } }
    return {
      ...base,
      homes: { ...s.homes, [meta.id]: owner.id },
      ...updateGroup(s, (gr) => ({
        layout: mapLayout(gr.layout, (l) => (l.id === target ? { ...l, sessionId: meta.id } : l)),
        focusedPane: target,
      }), owner.id),
    }
  }),

  removeSession: (id) => set((s) => {
    const { [id]: _gone, ...rest } = s.sessions
    const { [id]: _home, ...homes } = s.homes
    return {
      sessions: rest,
      homes,
      order: s.order.filter((x) => x !== id),
      groups: s.groups.map((g) => ({ ...withoutTucked(g, id), layout: mapLayout(g.layout, (l) => (l.sessionId === id ? { ...l, sessionId: null } : l)) })),
    }
  }),

  applyMeta: (meta) => set((s) => {
    rememberRecent(meta)
    const cur = s.sessions[meta.id]
    if (!cur) {
      // Session created outside the UI (dev autoprompt): adopt it into the focused pane if empty.
      const g = selectActiveGroup(s)
      const focused = leaves(g.layout).find((l) => l.id === g.focusedPane)
      const place = focused && !focused.sessionId
      return {
        sessions: { ...s.sessions, [meta.id]: freshSession(meta) },
        order: [meta.id, ...s.order],
        homes: { ...s.homes, [meta.id]: s.activeGroup },
        ...(place ? updateGroup(s, (gr) => ({ layout: mapLayout(gr.layout, (l) => (l.id === gr.focusedPane ? { ...l, sessionId: meta.id } : l)) })) : {}),
      }
    }
    return { sessions: { ...s.sessions, [meta.id]: { ...cur, meta } } }
  }),

  applyMessage: (sessionId, msg) => set((s) => updateSession(s, sessionId, (cur) => {
    const items = reduce(cur.items, msg)
    return items === cur.items ? {} : { items }
  })),

  loadHistory: (sessionId, msgs) => set((s) => updateSession(s, sessionId, (cur) => {
    let items: ChatItem[] = []
    for (const m of msgs) {
      if (m.type === 'system') continue
      items = reduce(items, { type: m.type, uuid: m.uuid, message: m.message, parent_tool_use_id: m.parent_tool_use_id } as unknown as SDKMessage)
    }
    return { items: [...items, ...cur.items] }
  })),

  addInfo: (sessionId, text, level = 'info') => set((s) => updateSession(s, sessionId, (cur) => ({
    items: [...cur.items, { kind: 'info', id: nid(), text, level }],
  }))),

  addPermission: (req) => set((s) => updateSession(s, req.sessionId, (cur) => ({ pending: [...cur.pending, req] }))),

  resolvePermission: (sessionId, requestId) => set((s) => updateSession(s, sessionId, (cur) => ({
    pending: cur.pending.filter((p) => p.requestId !== requestId),
  }))),

  addElicitation: (req) => set((s) => updateSession(s, req.sessionId, (cur) => ({ elicitations: [...cur.elicitations, req] }))),

  resolveElicitation: (sessionId, requestId) => set((s) => updateSession(s, sessionId, (cur) => ({
    elicitations: cur.elicitations.filter((e) => e.requestId !== requestId),
  }))),

  loadSubagent: (sessionId, toolId, msgs) => set((s) => updateSession(s, sessionId, (cur) => {
    const items = withSubagent(cur.items, toolId, msgs)
    return items === cur.items ? {} : { items }
  })),

  applyBrowserState: (state) => set((s) => updateSession(s, state.sessionId, () => ({ browser: state }))),

  setBrowserOpen: (sessionId, open) => set((s) => updateSession(s, sessionId, (cur) => (cur.browserOpen === open ? {} : { browserOpen: open }))),

  applyDownload: (d) => set((s) => updateSession(s, d.sessionId, (cur) => ({
    downloads: cur.downloads.some((x) => x.id === d.id) ? cur.downloads.map((x) => (x.id === d.id ? d : x)) : [...cur.downloads, d],
  }))),

  clearDownloads: (sessionId) => set((s) => updateSession(s, sessionId, (cur) => ({
    downloads: cur.downloads.filter((d) => d.state === 'progressing'),
  }))),

  setDraft: (sessionId, text) => set((s) => updateSession(s, sessionId, () => ({ draft: { text, nonce: Date.now() } }))),
  appendDraft: (sessionId, text) => set((s) => updateSession(s, sessionId, () => ({ draft: { text, nonce: Date.now(), append: true } }))),

  openCode: (sessionId, path) => set((s) => updateSession(s, sessionId, ({ code }) => ({
    browserOpen: true,
    code: { files: code.files.some((f) => f.path === path) ? code.files : [...code.files, { path, dirty: false }], active: path },
  }))),
  showCode: (sessionId, path) => set((s) => updateSession(s, sessionId, ({ code }) => ({ code: { ...code, active: path } }))),
  closeCode: (sessionId, path) => set((s) => updateSession(s, sessionId, ({ code }) => {
    const files = code.files.filter((f) => f.path !== path)
    return { code: { files, active: code.active === path ? files[files.length - 1]?.path ?? null : code.active } }
  })),
  setCodeDirty: (sessionId, path, dirty) => set((s) => updateSession(s, sessionId, ({ code }) => (
    code.files.find((f) => f.path === path)?.dirty === dirty ? {} : { code: { ...code, files: code.files.map((f) => (f.path === path ? { ...f, dirty } : f)) } }
  ))),

  addElement: (sessionId, element) => set((s) => updateSession(s, sessionId, (cur) => ({ elements: [...cur.elements, element] }))),
  removeElement: (sessionId, id) => set((s) => updateSession(s, sessionId, (cur) => ({ elements: cur.elements.filter((e) => e.id !== id) }))),
  clearElements: (sessionId) => set((s) => updateSession(s, sessionId, () => ({ elements: [] }))),

  setFindOpen: (sessionId, open) => set((s) => updateSession(s, sessionId, () => ({ findOpen: open }))),

  setBrowserFindOpen: (sessionId, open) => set((s) => updateSession(s, sessionId, () => ({ browserFindOpen: open }))),

  focusPane: (paneId) => set((s) => (selectFocusedPane(s) === paneId ? {} : updateGroup(s, () => ({ focusedPane: paneId })))),

  splitPane: (paneId, dir) => {
    const fresh = { kind: 'leaf' as const, id: nid(), sessionId: null }
    set((s) => updateGroup(s, (g) => ({
      layout: mapLayout(g.layout, (l) => (l.id === paneId ? { kind: 'split', id: nid(), dir, a: l, b: fresh } : l)),
      focusedPane: fresh.id,
    })))
    return fresh.id
  },

  closePane: (paneId) => set((s) => updateGroup(s, (g) => {
    const next = removeLeaf(g.layout, paneId)
    if (!next) return { layout: mapLayout(g.layout, (l) => ({ ...l, sessionId: null })) } // last pane: just empty it
    const focused = leaves(next).some((l) => l.id === g.focusedPane) ? g.focusedPane : leaves(next)[0].id
    return { layout: next, focusedPane: focused }
  })),

  setPaneSession: (paneId, sessionId) => set((s) => {
    if (sessionId) {
      const other = groupOfSession(s.groups, sessionId)
      if (other) {
        const pane = paneOfSession(other.layout, sessionId)!
        if (other.id !== s.activeGroup || pane !== paneId) {
          return { activeGroup: other.id, ...updateGroup(s, () => ({ focusedPane: pane }), other.id) }
        }
      }
    }
    return {
      ...updateGroup(s, (g) => ({
        layout: mapLayout(g.layout, (l) => (l.id === paneId ? { ...l, sessionId } : l)),
        focusedPane: paneId,
      })),
      ...(sessionId ? { homes: { ...s.homes, [sessionId]: s.activeGroup } } : {}),
    }
  }),

  moveSession: (sessionId, paneId) => set((s) => {
    if (!s.sessions[sessionId]) return {}
    const owner = s.groups.find((g) => leaves(g.layout).some((l) => l.id === paneId))
    if (!owner) return {}
    return {
      activeGroup: owner.id,
      homes: { ...s.homes, [sessionId]: owner.id },
      groups: s.groups.map((g) => ({
        ...withoutTucked(g, sessionId),
        layout: mapLayout(g.layout, (l) => (l.id === paneId ? { ...l, sessionId } : l.sessionId === sessionId ? { ...l, sessionId: null } : l)),
        focusedPane: g.id === owner.id ? paneId : g.focusedPane,
      })),
    }
  }),

  showSession: (sessionId) => {
    const s = get()
    if (s.groups.some((g) => g.tucked?.some((t) => t.sessionId === sessionId))) return s.untuckSession(sessionId)
    const other = groupOfSession(s.groups, sessionId)
    if (other) {
      const pane = paneOfSession(other.layout, sessionId)!
      set({ activeGroup: other.id, ...updateGroup(s, () => ({ focusedPane: pane }), other.id) })
    } else {
      // Not on screen: show it in its own group.
      const home = homeOf(s, sessionId)
      if (home !== s.activeGroup) set({ activeGroup: home })
      get().setPaneSession(selectFocusedPane(get()), sessionId)
    }
  },

  tuckPane: (paneId) => set((s) => updateGroup(s, (g) => {
    const sessionId = leaves(g.layout).find((l) => l.id === paneId)?.sessionId
    const place = tuckOf(g.layout, paneId)
    const layout = removeLeaf(g.layout, paneId)
    if (!sessionId || !place || !layout) return {}
    const focused = leaves(layout).some((l) => l.id === g.focusedPane) ? g.focusedPane : leaves(layout)[0].id
    return { layout, focusedPane: focused, tucked: [...(g.tucked ?? []), { ...place, sessionId, paneId }] }
  })),

  untuckSession: (sessionId) => set((s) => {
    const owner = s.groups.find((g) => g.tucked?.some((t) => t.sessionId === sessionId))
    const entry = owner?.tucked?.find((t) => t.sessionId === sessionId)
    if (!owner || !entry) return {}
    return {
      activeGroup: owner.id,
      ...updateGroup(s, (g) => ({
        layout: untuck(g.layout, entry, g.focusedPane), focusedPane: entry.paneId, tucked: g.tucked?.filter((t) => t !== entry),
      }), owner.id),
    }
  }),
}))

// ---------------------------------------------------------------------------
// Workspace persistence: groups, splits and open conversations survive a restart.

export const WORKSPACE_KEY = 'mymux.workspace'

/** Starts saving the workspace on every change. Called once the saved one has been restored. */
export function startWorkspacePersistence() {
  let timer: ReturnType<typeof setTimeout> | undefined
  let last = ''
  useStore.subscribe((s) => {
    clearTimeout(timer)
    timer = setTimeout(() => {
      const json = JSON.stringify(serializeWorkspace(s))
      if (json === last) return
      last = json
      try { localStorage.setItem(WORKSPACE_KEY, json) } catch { /* storage unavailable */ }
    }, 300)
  })
}

export const PERMISSION_MODES: { value: PermissionMode; label: string; hint: string }[] = [
  { value: 'default', label: 'Pitaj', hint: 'Traži odobrenje za alate koji mijenjaju stanje' },
  { value: 'acceptEdits', label: 'Prihvati izmjene', hint: 'Izmjene datoteka bez pitanja, ostalo pita' },
  { value: 'bypassPermissions', label: 'Bez pitanja', hint: 'Sve dopušteno, koristi oprezno' },
  { value: 'plan', label: 'Plan', hint: 'Samo čitanje i planiranje' },
]

/** Shown until a live session reports what the CLI really offers. */
export const FALLBACK_MODELS: ModelOption[] = [
  { value: 'fable', label: 'Fable' },
  { value: 'opus', label: 'Opus' },
  { value: 'sonnet', label: 'Sonnet' },
  { value: 'haiku', label: 'Haiku' },
]

export const EFFORT_LABELS: Record<EffortLevel, string> = {
  low: 'nizak', medium: 'srednji', high: 'visok', xhigh: 'vrlo visok', max: 'maksimalan',
}
