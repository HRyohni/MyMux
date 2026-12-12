// Operations that span the store and the main process: opening, restoring, forking and closing sessions.
import { useStore, forgetRecent, WORKSPACE_KEY, startWorkspacePersistence } from './store'
import { parseWorkspace, restoreGroups, serializeWorkspace, type SavedWorkspace } from './layout'
import { unloadedAgents } from './reducer'
import { useSettings } from './settings'
import { googleUrl } from '../../shared/search'
import { t } from '../../shared/i18n'
import type { BrowserTab, CreateSessionOptions, ElementRef, ImageAttachment, SessionMeta } from '../../shared/ipc'

export const errText = (e: unknown) =>
  String(e instanceof Error ? e.message : e).replace(/^Error invoking remote method '[^']+': (Error: )?/, '')

/**
 * Creates a session and shows it in the given pane (null: sidebar only), loading the transcript
 * and its title when resuming.
 */
/** Model, effort and tool approval from the settings: every new conversation starts with these. */
export function sessionDefaults(): Pick<CreateSessionOptions, 'permissionMode' | 'model' | 'effort'> {
  const { defaultModel, defaultEffort, defaultMode } = useSettings.getState()
  return { permissionMode: defaultMode, model: defaultModel || undefined, effort: defaultEffort || undefined }
}

export async function openSession(paneId: string | null, opts: CreateSessionOptions, browserOpen = false): Promise<SessionMeta> {
  let title = opts.title
  let missing = false
  if (opts.resume) {
    const info = await window.mymux.getSessionInfo(opts.resume, opts.cwd).catch(() => null)
      ?? await window.mymux.getSessionInfo(opts.resume).catch(() => null)
    // Resuming a transcript that is gone (deleted, or never written because nothing was sent) kills the CLI.
    if (!info) {
      missing = true
      opts = { ...opts, resume: undefined }
    } else if (!title) {
      title = (info.customTitle || info.summary || '').replace(/\s+/g, ' ').slice(0, 60) || undefined
    }
  }
  const meta = await window.mymux.createSession({ mcpServers: useSettings.getState().mcpServers, ...opts, title })
  useStore.getState().addSession(meta, paneId, browserOpen)
  if (missing) useStore.getState().addInfo(meta.id, t('Prijašnji razgovor nije pronađen, pa je započet novi.'), 'info')
  if (opts.resume) {
    try {
      const history = await window.mymux.getHistory(opts.resume, opts.cwd)
      useStore.getState().loadHistory(meta.id, history)
      void loadSubagents(meta.id, opts.resume, opts.cwd)
    } catch (e) {
      useStore.getState().addInfo(meta.id, t('Povijest nije učitana: {error}', { error: errText(e) }), 'error')
    }
  }
  return meta
}

/** Fills in the nested transcripts of the subagents a resumed conversation had started. */
async function loadSubagents(sessionId: string, sdkSessionId: string, cwd: string) {
  const calls = unloadedAgents(useStore.getState().sessions[sessionId]?.items ?? [])
  if (calls.length === 0) return
  const history = await window.mymux.getSubagentHistory(sdkSessionId, cwd, calls.map((c) => c.agentId)).catch(() => ({}))
  for (const c of calls) {
    const msgs = (history as Record<string, Parameters<ReturnType<typeof useStore.getState>['loadSubagent']>[2]>)[c.agentId]
    if (msgs?.length) useStore.getState().loadSubagent(sessionId, c.toolId, msgs)
  }
}

/** Opens the conversations of a saved workspace and lays them out as they were. */
async function applyWorkspace(saved: SavedWorkspace) {
  const idOf = new Map<string, string>()
  await Promise.all(saved.sessions.map(async (s) => {
    try {
      const meta = await openSession(null, {
        cwd: s.cwd, resume: s.sdkSessionId, permissionMode: s.permissionMode, model: s.model, effort: s.effort, lazy: true,
        title: s.sdkSessionId ? s.title : undefined,
      }, s.browserOpen)
      idOf.set(s.key, meta.id)
    } catch (e) {
      console.warn('[mymux] sesija nije vraćena', s.title, e)
    }
  }))
  const r = restoreGroups(saved, idOf)
  useStore.getState().hydrate(r.groups, r.activeGroup, r.order, r.homes)
}

const LAYOUTS_KEY = 'mymux.layouts'

/** Named workspaces the user saved (groups, splits and their conversations). */
export function readLayouts(): Record<string, SavedWorkspace> {
  try {
    const all = JSON.parse(localStorage.getItem(LAYOUTS_KEY) ?? '{}') as Record<string, unknown>
    const out: Record<string, SavedWorkspace> = {}
    for (const [name, w] of Object.entries(all)) {
      const parsed = parseWorkspace(JSON.stringify(w))
      if (parsed) out[name] = parsed
    }
    return out
  } catch { return {} }
}

function writeLayouts(all: Record<string, SavedWorkspace>) {
  try { localStorage.setItem(LAYOUTS_KEY, JSON.stringify(all)) } catch { /* storage unavailable */ }
}

export function saveLayout(name: string) {
  writeLayouts({ ...readLayouts(), [name]: serializeWorkspace(useStore.getState()) })
}

export function deleteLayout(name: string) {
  const { [name]: _gone, ...rest } = readLayouts()
  writeLayouts(rest)
}

/** Replaces what is open with a saved layout. The conversations being closed stay resumable. */
export async function loadLayout(name: string) {
  const saved = readLayouts()[name]
  if (!saved) return
  await Promise.all(Object.keys(useStore.getState().sessions).map((id) => closeSession(id)))
  await applyWorkspace(saved)
}

let restored: Promise<void> | null = null

/** Reopens the groups, splits and conversations that were open when the app last closed. Runs once. */
export function restoreWorkspace(): Promise<void> {
  restored ??= (async () => {
    try {
      const saved = parseWorkspace(localStorage.getItem(WORKSPACE_KEY))
      // Sessions created before the UI was up (dev hooks) own the initial pane; leave the layout alone then.
      if (saved && Object.keys(useStore.getState().sessions).length === 0) await applyWorkspace(saved)
    } finally {
      startWorkspacePersistence()
    }
  })()
  return restored
}

/** Ends a session's process and removes it from the UI. The transcript stays on disk. */
export async function closeSession(sessionId: string) {
  await window.mymux.closeSession(sessionId).catch(() => {})
  useStore.getState().removeSession(sessionId)
}

/**
 * Continues the conversation from just before one of its prompts, in a copy of the transcript.
 * The original stays untouched and resumable. `inPlace` swaps the copy into the same pane,
 * otherwise it opens in a new split. Returns the new session.
 */
export async function branchBefore(
  sessionId: string, paneId: string, prompt: { uuid?: string; text: string }, inPlace: boolean,
): Promise<SessionMeta> {
  const st = useStore.getState()
  const meta = st.sessions[sessionId]?.meta
  if (!meta) throw new Error(t('Sesija više nije otvorena'))
  const { sdkSessionId } = await window.mymux.fork(sessionId, { beforeUuid: prompt.uuid, beforeText: prompt.text, title: meta.title })
  const opts: CreateSessionOptions = {
    cwd: meta.cwd, resume: sdkSessionId ?? undefined, permissionMode: meta.permissionMode, model: meta.model, effort: meta.effort,
    title: sdkSessionId ? meta.title : undefined,
  }
  if (inPlace) {
    await closeSession(sessionId)
    return openSession(paneId, opts)
  }
  return openSession(st.splitPane(paneId, 'horizontal'), opts)
}

/** Copies the whole conversation into a new session shown in a split next to the original. */
export async function forkToSplit(sessionId: string, paneId: string): Promise<void> {
  const st = useStore.getState()
  const meta = st.sessions[sessionId]?.meta
  if (!meta) return
  const { sdkSessionId } = await window.mymux.fork(sessionId, { title: t('{title} (kopija)', { title: meta.title }) })
  if (!sdkSessionId) throw new Error(t('Razgovor još nema poruka koje bi se kopirale'))
  await openSession(st.splitPane(paneId, 'horizontal'), {
    cwd: meta.cwd, resume: sdkSessionId, permissionMode: meta.permissionMode, model: meta.model, effort: meta.effort,
  })
}

/** Deletes a stored transcript for good, closing the session first if it is open. */
export async function deleteStoredSession(sdkSessionId: string, cwd?: string) {
  const open = Object.values(useStore.getState().sessions).find((s) => s.meta.sdkSessionId === sdkSessionId)
  if (open) await closeSession(open.meta.id)
  await window.mymux.deleteStored(sdkSessionId, cwd)
  forgetRecent(sdkSessionId)
}

/** Hides a stored transcript from the session list (tag "archived"), closing it first if it is open. */
export async function archiveStoredSession(sdkSessionId: string, cwd: string | undefined, archived: boolean) {
  if (archived) {
    const open = Object.values(useStore.getState().sessions).find((s) => s.meta.sdkSessionId === sdkSessionId)
    if (open) await closeSession(open.meta.id)
    forgetRecent(sdkSessionId)
  }
  await window.mymux.tagStored(sdkSessionId, archived ? 'archived' : null, cwd)
}

/** Markdown quote of selected text for the composer, naming the page it came from if any. */
export function quoteSelection(text: string, source?: { title: string; url: string }): string {
  const quoted = text.trim().split(/\r?\n/).map((l) => (l.trim() ? `> ${l}` : '>')).join('\n')
  const url = source?.url && !source.url.startsWith('data:') ? source.url : ''
  const from = url ? `\n>\n> — ${source?.title && !url.includes(source.title) ? `${source.title} (${url})` : url}` : ''
  return `${quoted}${from}\n\n`
}

// Shown by the browser panel as they are; everything else opens in the code editor.
const BROWSER_ONLY = /\.(pdf|docx?|pptx?|ppsx|xlsx?|xlsm|ods|png|jpe?g|gif|webp|bmp|ico|mp4|webm|mp3|wav|zip|exe|dll)$/i

/** Opens a file for the user: the code editor for text, the browser panel for documents and anything not editable. */
export function openFileInPanel(sessionId: string, cwd: string, path: string) {
  const st = useStore.getState()
  st.setBrowserOpen(sessionId, true)
  const inBrowser = () => {
    st.showCode(sessionId, null)
    void window.mymux.browser.openFile(sessionId, path)
  }
  if (BROWSER_ONLY.test(path)) return inBrowser()
  window.mymux.readFile(cwd, path).then((f) => st.openCode(sessionId, f.path)).catch(inBrowser)
}

/** "Ask mymux": quote the selection into the conversation's composer. */
export function askAbout(sessionId: string, text: string, source?: { title: string; url: string }) {
  useStore.getState().appendDraft(sessionId, quoteSelection(text, source))
}

/** Sends `context` with a question of the pie menu right away. Ended sessions cannot send, so it waits in the composer. */
export function sendQuickAsk(sessionId: string, context: string, quickId: string, images: ImageAttachment[] = []) {
  const ask = useSettings.getState().quickAsks.find((q) => q.id === quickId)
  const st = useStore.getState()
  const session = st.sessions[sessionId]
  if (!ask || !session) return
  if (session.meta.ended) return st.appendDraft(sessionId, `${context}${ask.text}`)
  window.mymux.send(sessionId, `${context}${ask.text}`, images)
    .catch((e) => st.addInfo(sessionId, t('Poruka nije poslana: {error}', { error: errText(e) }), 'error'))
}

/** How an element referenced in the browser panel reads in a message. */
export function elementContext(el: ElementRef): string {
  const page = el.url ? (el.title && !el.url.includes(el.title) ? `${el.title} (${el.url})` : el.url) : 'browser panel'
  const fence = el.html.includes('```') ? '````' : '```'
  return [
    t('Mislim na ovaj element u browser panelu, stranica {page}:', { page }),
    `- ${t('selektor')}: \`${el.selector}\``,
    ...(el.text ? [`- ${t('tekst')}: "${el.text}"`] : []),
    '',
    `${fence}html`,
    el.html,
    fence,
    '',
    '',
  ].join('\n')
}

/** Dragged from the browser panel's tab strip onto the composer: the tab's number. */
export const TAB_DRAG_TYPE = 'application/x-mymux-tab'

/** `@tab2` in a message points at the second tab of the browser panel, as numbered in the tab strip. */
export const TAB_MENTION = /(^|\s)@tab(\d+)\b/g

/** What the `@tabN` mentions of a message refer to, resolved now so later tab changes can't shift them. */
export function tabContext(text: string, tabs: BrowserTab[], activeTab?: string): string {
  const nums = [...new Set([...text.matchAll(TAB_MENTION)].map((m) => Number(m[2])))].sort((a, b) => a - b)
  const lines = nums.flatMap((n) => {
    const tb = tabs[n - 1]
    if (!tb) return [`- @tab${n}: ${t('taj tab više ne postoji')}`]
    return [`- @tab${n} = browser tab id "${tb.id}"${tb.id === activeTab ? ` (${t('trenutno aktivan')})` : ''}: ${tb.title || t('(bez naslova)')} ${tb.url}`]
  })
  if (lines.length === 0) return ''
  return `\n\n${t('Tabovi browser panela koje spominjem (prije čitanja prebaci se na tab s browser_tabs select):')}\n${lines.join('\n')}`
}

/** The cropped pictures of referenced elements, as message images. */
export const elementImages = (els: ElementRef[]): ImageAttachment[] =>
  els.flatMap((el) => (el.image ? [{ mediaType: 'image/png', data: el.image }] : []))

/** "Google it": search for the selection in a new tab of the conversation's browser panel. */
export function googleIt(sessionId: string, text: string) {
  useStore.getState().setBrowserOpen(sessionId, true)
  void window.mymux.browser.newTab(sessionId, googleUrl(text))
}
