import { isValidElement, memo, useContext, useEffect, useMemo, useState } from 'react'
import ReactMarkdown, { defaultUrlTransform } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import hljs from 'highlight.js/lib/common'
import { Check, Copy } from 'lucide-react'
import { SessionContext } from './SessionContext'
import { openFileInPanel } from '../actions'
import { PATH_SCHEME, PROSE_PATH, looksLikePath, pathBases, stripLine } from '../paths'
import { t } from '../../../shared/i18n'

export function CopyButton({ text, title = t('Kopiraj'), className = '' }: { text: string | (() => string); title?: string; className?: string }) {
  const [done, setDone] = useState(false)
  const copy = (e: React.MouseEvent) => {
    e.stopPropagation()
    void navigator.clipboard.writeText(typeof text === 'function' ? text() : text).then(() => {
      setDone(true)
      setTimeout(() => setDone(false), 1200)
    }).catch(() => {})
  }
  return (
    <button onClick={copy} title={title}
      className={`w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev2 ${className}`}>
      {done ? <Check size={13} className="text-ok" /> : <Copy size={13} />}
    </button>
  )
}

const escapeHtml = (s: string) => s.replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' }[c] as string))

/** highlight.js output for a known language; plain escaped text otherwise (no guessing). */
export function highlight(code: string, lang?: string): string {
  if (lang && hljs.getLanguage(lang)) {
    try { return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value } catch { /* fall through */ }
  }
  return escapeHtml(code)
}

export function CodeBlock({ code, lang }: { code: string; lang?: string }) {
  const html = useMemo(() => highlight(code, lang), [code, lang])
  return (
    <div className="rounded-[10px] border border-border overflow-hidden bg-bg-code">
      <div className="flex items-center h-7 pl-3 pr-1 border-b border-border text-[11px] text-fg-faint font-mono select-none">
        <span className="flex-1">{lang || t('tekst')}</span>
        <CopyButton text={code} title={t('Kopiraj kod')} />
      </div>
      <pre><code dangerouslySetInnerHTML={{ __html: html }} /></pre>
    </div>
  )
}

type Resolved = { path: string; dir: boolean } | null
const resolveCache = new Map<string, { at: number; res: Promise<Resolved> }>()

/** Where a path mentioned in chat exists; remembered briefly so re-renders while streaming stay cheap. */
function resolveCached(cwd: string, bases: string[], path: string): Promise<Resolved> {
  const key = `${cwd}\n${bases.join('|')}\n${path}`
  const hit = resolveCache.get(key)
  if (hit && Date.now() - hit.at < 30000) return hit.res
  const res = window.mymux.resolvePath(cwd, bases, path).catch(() => null)
  resolveCache.set(key, { at: Date.now(), res })
  return res
}

/** A path from the message: clickable once it is known to exist. Ctrl+click opens it in its own app. */
function PathRef({ path, bases, code, children }: { path: string; bases: string[]; code: boolean; children: React.ReactNode }) {
  const ctx = useContext(SessionContext)
  const cwd = ctx?.cwd ?? ''
  const [target, setTarget] = useState<Resolved>(null)
  const clean = stripLine(path.trim())
  const basesKey = bases.join('|')
  useEffect(() => {
    let live = true
    setTarget(null)
    void resolveCached(cwd, bases, clean).then((r) => { if (live) setTarget(r) })
    return () => { live = false }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cwd, basesKey, clean])
  if (!target) return code ? <code>{children}</code> : <>{children}</>
  const open = (e: React.MouseEvent) => {
    e.preventDefault()
    e.stopPropagation()
    if (target.dir || e.ctrlKey || e.metaKey || !ctx) void window.mymux.browser.openPath(target.path)
    else openFileInPanel(ctx.sessionId, ctx.cwd, target.path)
  }
  const title = target.dir ? t('Otvori mapu {path}', { path: target.path }) : t('Otvori {path} (Ctrl+klik: u zadanoj aplikaciji)', { path: target.path })
  return (
    <a href="#" onClick={open} title={title} className="md-path">
      {code ? <code>{children}</code> : children}
    </a>
  )
}

type MdNode = { type: string; value?: string; url?: string; children?: MdNode[] }

/** Turns absolute paths written as plain text into links, so they can be checked and opened like inline code. */
function remarkProsePaths() {
  const walk = (node: MdNode) => {
    if (!node.children || node.type === 'link' || node.type === 'linkReference') return
    const next: MdNode[] = []
    for (const child of node.children) {
      if (child.type !== 'text' || !child.value) { walk(child); next.push(child); continue }
      let last = 0
      for (const m of child.value.matchAll(PROSE_PATH)) {
        const at = m.index ?? 0
        if (at > last) next.push({ type: 'text', value: child.value.slice(last, at) })
        next.push({ type: 'link', url: PATH_SCHEME + encodeURIComponent(m[0]), children: [{ type: 'text', value: m[0] }] })
        last = at + m[0].length
      }
      if (last === 0) next.push(child)
      else if (last < child.value.length) next.push({ type: 'text', value: child.value.slice(last) })
    }
    node.children = next
  }
  return (tree: MdNode) => walk(tree)
}

const urlTransform = (url: string) => (url.startsWith(PATH_SCHEME) ? url : defaultUrlTransform(url))

function Markdown({ text }: { text: string }) {
  const bases = useMemo(() => pathBases(text), [text])
  return (
    <div className="md text-[14.5px]">
      <ReactMarkdown
        remarkPlugins={[remarkGfm, remarkProsePaths]}
        urlTransform={urlTransform}
        components={{
          a: ({ href, children }) => href?.startsWith(PATH_SCHEME)
            ? <PathRef path={decodeURIComponent(href.slice(PATH_SCHEME.length))} bases={bases} code={false}>{children}</PathRef>
            : <a href={href} target="_blank" rel="noreferrer">{children}</a>,
          // Blocks never reach this: `pre` below renders their text itself.
          code: ({ children, className }) => {
            const raw = typeof children === 'string' ? children : ''
            return raw && looksLikePath(raw)
              ? <PathRef path={raw} bases={bases} code>{children}</PathRef>
              : <code className={className}>{children}</code>
          },
          pre: ({ children }) => {
            const child = Array.isArray(children) ? children[0] : children
            if (!isValidElement(child)) return <pre>{children}</pre>
            const props = child.props as { className?: string; children?: unknown }
            const lang = /language-([\w+#-]+)/.exec(props.className ?? '')?.[1]
            return <CodeBlock code={String(props.children ?? '').replace(/\n$/, '')} lang={lang} />
          },
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  )
}

export default memo(Markdown)
