/** Helpers for making file paths in chat text clickable. */

const ABS_WIN = /^(?:[A-Za-z]:[\\/]|\\\\[^\\]+\\)/
const ABS_POSIX = /^(?:~[\\/]|\/)/
const LINE_SUFFIX = /:\d+(?::\d+)?$/

/** Strips a trailing `:line[:col]`, which tools and Claude often append. */
export function stripLine(path: string): string {
  return path.replace(LINE_SUFFIX, '')
}

/** Whether inline code could name a file or folder; existence is checked separately. */
export function looksLikePath(s: string): boolean {
  const t = s.trim()
  if (!t || t.length > 400 || /[\n\r\t<>|"*?{}`]/.test(t) || /^[-$#@]/.test(t)) return false
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(t)) return false // URLs
  if (ABS_WIN.test(t) || ABS_POSIX.test(t)) return true
  const p = stripLine(t)
  if (/[()=;,]/.test(p) && !/\.[A-Za-z0-9]{1,6}$/.test(p)) return false
  return /[\\/]/.test(p) || /\.[A-Za-z0-9]{1,6}$/.test(p)
}

/** Absolute Windows paths written as plain text (no spaces, which would make the end ambiguous). */
export const PROSE_PATH = /(?:[A-Za-z]:\\|\\\\)[^\s:*?"<>|`]*[^\s:*?"<>|`.,;:!)\]}'’]/g

/**
 * Folders a relative name in the same message may live in: every absolute path the
 * message mentions, and the folder of each (a name often follows "u `C:\x\`:").
 */
export function pathBases(text: string): string[] {
  const out = new Set<string>()
  for (const m of text.matchAll(/(?:[A-Za-z]:[\\/]|\\\\)[^`\n"<>|*?]*/g)) {
    const p = stripLine(m[0].trim().replace(/[.,;:)\]]+$/, ''))
    if (!p) continue
    out.add(p)
    const cut = Math.max(p.lastIndexOf('\\'), p.lastIndexOf('/'))
    if (cut > 2) out.add(p.slice(0, cut + 1))
  }
  return [...out]
}

export const PATH_SCHEME = 'mymux-path:'
