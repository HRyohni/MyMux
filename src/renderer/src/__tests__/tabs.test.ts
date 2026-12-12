import { describe, expect, it } from 'vitest'
import { tabContext } from '../actions'

const tabs = [
  { id: 't1', title: 'E-kolegiji', url: 'https://moodle.srce.hr/course', loading: false },
  { id: 't4', title: 'Rekurzivne relacije', url: 'https://moodle.srce.hr/a.pdf', loading: false },
]

describe('tabContext', () => {
  it('resolves @tabN to the tab at that position', () => {
    const ctx = tabContext('sažmi @tab2 pa usporedi s @tab1, opet @tab2', tabs, 't1')
    expect(ctx).toContain('@tab1 = browser tab id "t1" (trenutno aktivan): E-kolegiji')
    expect(ctx).toContain('@tab2 = browser tab id "t4": Rekurzivne relacije https://moodle.srce.hr/a.pdf')
    expect(ctx.match(/@tab2 =/g)).toHaveLength(1)
  })
  it('adds nothing without mentions and flags missing tabs', () => {
    expect(tabContext('bez taba, mail@tab1.hr', tabs)).toBe('')
    expect(tabContext('@tab9', tabs)).toContain('@tab9: taj tab više ne postoji')
  })
})
