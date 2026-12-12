// Source of crates/app/assets/codemirror.js (`npm run cm:rust`): the code editor of the browser panel
// (CodeMirror 6 with the setup of src/renderer/src/components/CodeEditor.tsx), driven from Rust.
import { basicSetup } from 'codemirror'
import { EditorState, Prec } from '@codemirror/state'
import { EditorView, keymap } from '@codemirror/view'
import { indentWithTab } from '@codemirror/commands'
import { HighlightStyle, LanguageDescription, syntaxHighlighting } from '@codemirror/language'
import { languages } from '@codemirror/language-data'
import { tags } from '@lezer/highlight'

// Colours come from the app's theme variables, so the editor follows dark and light mode by itself.
const theme = EditorView.theme({
  '&': { height: '100%', color: 'var(--color-fg)', backgroundColor: 'var(--color-bg-code)', fontSize: '12.5px' },
  '&.cm-focused': { outline: 'none' },
  '.cm-scroller': { fontFamily: 'var(--font-mono)', lineHeight: '1.6' },
  '.cm-content': { caretColor: 'var(--color-accent)' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--color-accent)', borderLeftWidth: '2px' },
  '.cm-gutters': { backgroundColor: 'var(--color-bg-code)', color: 'var(--color-fg-faint)', border: 'none' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--color-fg)' },
  '.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--color-fg) 4%, transparent)' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, ::selection': {
    backgroundColor: 'color-mix(in srgb, var(--color-accent) 28%, transparent) !important',
  },
  '.cm-selectionMatch': { backgroundColor: 'color-mix(in srgb, var(--color-accent) 16%, transparent)' },
  '.cm-matchingBracket, &.cm-focused .cm-matchingBracket': { backgroundColor: 'var(--color-accent-soft)', color: 'inherit', outline: 'none' },
  '.cm-foldGutter span': { color: 'var(--color-fg-faint)' },
  '.cm-foldPlaceholder': { backgroundColor: 'var(--color-bg-elev2)', border: 'none', color: 'var(--color-fg-muted)' },
  '.cm-panels': { backgroundColor: 'var(--color-bg-elev)', color: 'var(--color-fg)', borderBottom: '1px solid var(--color-border)' },
  '.cm-panels input, .cm-panels button': { fontFamily: 'var(--font-sans)', fontSize: '12px' },
  '.cm-textfield': { backgroundColor: 'var(--color-bg)', border: '1px solid var(--color-border)', borderRadius: '6px', color: 'var(--color-fg)' },
  '.cm-button': { backgroundImage: 'none', backgroundColor: 'var(--color-bg)', border: '1px solid var(--color-border)', borderRadius: '6px', color: 'var(--color-fg)' },
  '.cm-searchMatch': { backgroundColor: 'color-mix(in srgb, var(--color-warn) 30%, transparent)', outline: 'none' },
  '.cm-searchMatch-selected': { backgroundColor: 'color-mix(in srgb, var(--color-accent) 55%, transparent)' },
  '.cm-tooltip': { backgroundColor: 'var(--color-bg-elev)', border: '1px solid var(--color-border-strong)', borderRadius: '8px' },
  '.cm-tooltip-autocomplete ul li[aria-selected]': { backgroundColor: 'var(--color-bg-elev2)', color: 'var(--color-fg)' },
})

const syntax = HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.operatorKeyword, tags.controlKeyword], color: 'var(--hl-keyword)' },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: 'var(--hl-string)' },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: 'var(--hl-number)' },
  { tag: [tags.comment, tags.meta], color: 'var(--hl-comment)', fontStyle: 'italic' },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.heading], color: 'var(--hl-title)' },
  { tag: [tags.typeName, tags.className, tags.namespace], color: 'var(--hl-type)' },
  { tag: [tags.propertyName, tags.attributeName, tags.tagName, tags.labelName], color: 'var(--hl-attr)' },
  { tag: tags.strong, fontWeight: '600' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.link, color: 'var(--color-link)', textDecoration: 'underline' },
  { tag: tags.invalid, color: 'var(--color-danger)' },
])

/** Everything about an open file that must outlive its view (hidden panel, conversation tucked to the edge). */
const docs = new Map()

async function create(content, filename, doc) {
  const language = await LanguageDescription.matchFilename(languages, filename)?.load().catch(() => undefined)
  return EditorState.create({
    doc: content,
    extensions: [
      Prec.high(keymap.of([{ key: 'Mod-s', preventDefault: true, run: () => { doc.send({ t: 'save' }); return true } }])),
      basicSetup,
      keymap.of([indentWithTab]),
      theme,
      syntaxHighlighting(syntax),
      ...(language ? [language] : []),
      EditorView.updateListener.of((u) => { if (u.docChanged) doc.report() }),
    ],
  })
}

window.mymuxCM = {
  /** Shows the document `key` in the element `hostId`, creating it from `content` the first time. */
  async mount(key, hostId, content, filename, send) {
    let doc = docs.get(key)
    if (!doc) {
      doc = { state: null, saved: null, view: null, send, dirty: false }
      doc.report = () => {
        const now = doc.view ? !doc.view.state.doc.eq(doc.saved) : false
        if (now !== doc.dirty) { doc.dirty = now; doc.send({ t: 'dirty', dirty: now }) }
      }
      doc.state = await create(content, filename, doc)
      doc.saved = doc.state.doc
      docs.set(key, doc)
    }
    doc.send = send
    const host = document.getElementById(hostId)
    if (!host) return
    if (doc.view) doc.view.destroy()
    doc.view = new EditorView({ state: doc.state, parent: host })
    doc.dirty = !doc.view.state.doc.eq(doc.saved)
    send({ t: 'dirty', dirty: doc.dirty })
  },
  unmount(key) {
    const doc = docs.get(key)
    if (!doc || !doc.view) return
    doc.state = doc.view.state
    doc.view.destroy()
    doc.view = null
  },
  forget(key) { this.unmount(key); docs.delete(key) },
  text(key) { const d = docs.get(key); return d && d.view ? d.view.state.doc.toString() : null },
  /** Marks what is in the editor now as saved. */
  markSaved(key) { const d = docs.get(key); if (d && d.view) { d.saved = d.view.state.doc; d.report() } },
  setText(key, content) {
    const d = docs.get(key)
    if (!d || !d.view) return
    if (content !== d.view.state.doc.toString()) d.view.dispatch({ changes: { from: 0, to: d.view.state.doc.length, insert: content } })
    d.saved = d.view.state.doc
    d.report()
  },
  dirty(key) { const d = docs.get(key); return !!(d && d.view && !d.view.state.doc.eq(d.saved)) },
  focus(key) { const d = docs.get(key); if (d && d.view) d.view.focus() },
  /** The exact selection and its first and last line, for "Ask mymux". */
  selection(key) {
    const d = docs.get(key)
    if (!d || !d.view) return null
    const s = d.view.state
    const { from, to } = s.selection.main
    return { text: s.sliceDoc(from, to), first: s.doc.lineAt(from).number, last: s.doc.lineAt(to).number }
  },
}
