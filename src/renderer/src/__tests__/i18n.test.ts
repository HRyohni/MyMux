import { describe, it, expect, afterEach } from 'vitest'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { t, setLang, EN_KEYS } from '../../../shared/i18n'

const SRC = resolve(__dirname, '../../..')

function files(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) return name === '__tests__' || name === 'i18n' ? [] : files(p)
    return /\.(ts|tsx)$/.test(name) && !name.endsWith('.d.ts') ? [p] : []
  })
}

/** Every first argument of t('…') written as a single-quoted literal. */
function keysUsed(): Map<string, string> {
  const out = new Map<string, string>()
  const re = /\bt\(\s*'((?:[^'\\]|\\.)*)'/g
  for (const f of files(SRC)) {
    const src = readFileSync(f, 'utf8')
    for (const m of src.matchAll(re)) {
      const key = m[1].replace(/\\(.)/g, (_x, c: string) => (c === 'n' ? '\n' : c))
      out.set(key, f.slice(SRC.length + 1))
    }
  }
  return out
}

describe('i18n', () => {
  afterEach(() => setLang('hr'))

  it('falls back to Croatian and fills placeholders', () => {
    expect(t('Nešto bez prijevoda {n}', { n: 3 })).toBe('Nešto bez prijevoda 3')
    setLang('en')
    expect(t('Nešto bez prijevoda {n}', { n: 3 })).toBe('Nešto bez prijevoda 3')
  })

  it('has an English translation for every t() key in the source', () => {
    const have = new Set(EN_KEYS())
    const missing = [...keysUsed()].filter(([k]) => !have.has(k)).map(([k, f]) => `${f}: ${k}`)
    expect(missing).toEqual([])
  })

  it('keeps the placeholders of each translation', () => {
    setLang('en')
    const bad = EN_KEYS().filter((k) => {
      const names = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(',')
      return names(k) !== names(t(k))
    })
    expect(bad).toEqual([])
  })
})
