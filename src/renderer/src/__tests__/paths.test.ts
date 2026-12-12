import { describe, expect, it } from 'vitest'
import { looksLikePath, pathBases, stripLine, PROSE_PATH } from '../paths'

describe('chat paths', () => {
  it('treats file and folder names as candidates', () => {
    expect(looksLikePath('C:\\Users\\Kulen\\Downloads\\')).toBe(true)
    expect(looksLikePath('2026-10-08 mario.docx')).toBe(true)
    expect(looksLikePath('src/main/agent.ts:42')).toBe(true)
    expect(looksLikePath('~/projects/aimux')).toBe(true)
  })
  it('skips code that is not a path', () => {
    expect(looksLikePath('npm run dev')).toBe(false)
    expect(looksLikePath('foo(bar)')).toBe(false)
    expect(looksLikePath('https://example.com/a.pdf')).toBe(false)
    expect(looksLikePath('--replay-user-messages')).toBe(false)
    expect(looksLikePath('GREZAH32')).toBe(false)
  })
  it('strips line suffixes', () => {
    expect(stripLine('a/b.ts:12:3')).toBe('a/b.ts')
    expect(stripLine('C:\\x\\y.ts')).toBe('C:\\x\\y.ts')
  })
  it('collects folders mentioned in a message', () => {
    const b = pathBases('Obje su u `C:\\Users\\Kulen\\Downloads\\`: `a.docx`, i C:\\tmp\\x.png.')
    expect(b).toContain('C:\\Users\\Kulen\\Downloads\\')
    expect(b).toContain('C:\\tmp\\x.png')
    expect(b).toContain('C:\\tmp\\')
  })
  it('finds absolute paths in prose without trailing punctuation', () => {
    const t = 'Spremljeno u C:\\Users\\Kulen\\AppData\\Local\\Temp\\a.png. Gotovo'
    expect([...t.matchAll(PROSE_PATH)].map((m) => m[0])).toEqual(['C:\\Users\\Kulen\\AppData\\Local\\Temp\\a.png'])
  })
})
