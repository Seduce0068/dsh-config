/**
 * Pure helpers for dsh-spill-result (no Host, no I/O) so they can be unit
 * tested with plain node. The spill decision itself lives in the Rust
 * `spill` binary (filter mode); these helpers only mirror its thresholds
 * to avoid spawning a process for small results.
 */

import { homedir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

/** Expand a leading `~` or `~/` against `home` (other forms stay literal). */
export function expandTilde(value, home = homedir()) {
  if (typeof value !== 'string' || value === '') return value
  if (value === '~') return home || value
  if (value.startsWith('~/') && typeof home === 'string' && home !== '') {
    return path.join(home, value.slice(2))
  }
  return value
}

/**
 * Default spill directory: `$XDG_CACHE_HOME/dsh-spill`, or
 * `path.join(homedir(), '.cache', 'dsh-spill')` when XDG_CACHE_HOME is unset.
 */
export function defaultSpillDir(env = process.env, home = homedir()) {
  const xdg = typeof env?.XDG_CACHE_HOME === 'string' && env.XDG_CACHE_HOME !== '' ? env.XDG_CACHE_HOME : ''
  if (xdg !== '') return path.join(expandTilde(xdg, home), 'dsh-spill')
  return path.join(home, '.cache', 'dsh-spill')
}

/** Resolve an explicit or empty `spillDir` value and expand `~` / `~/`. */
export function resolveSpillDir(value, env = process.env, home = homedir()) {
  const raw = typeof value === 'string' && value !== '' ? value : defaultSpillDir(env, home)
  return expandTilde(raw, home)
}

/**
 * Candidate `tools/spill.rs` paths found by walking up from a module URL.
 * This keeps the plugin portable across web/headless profiles without any
 * machine-specific absolute path in cordis.patch.yml.
 */
export function spillScriptCandidates(importMetaUrl, maxDepth = 8) {
  if (typeof importMetaUrl !== 'string' || !importMetaUrl.startsWith('file:')) return []
  let dir
  try {
    dir = path.dirname(fileURLToPath(importMetaUrl))
  } catch {
    return []
  }
  const candidates = []
  for (let i = 0; i < maxDepth; i++) {
    candidates.push(path.join(dir, 'tools', 'spill.rs'))
    const parent = path.dirname(dir)
    if (parent === dir) break
    dir = parent
  }
  return candidates
}

/**
 * Resolve `spillScript`: expand `~` for an explicit value, or when empty and
 * `spillCommand` is `rust-script`, pick the first existing relative candidate.
 */
export function resolveSpillScript(value, spillCommand, candidates = [], exists = () => false, home = homedir()) {
  const explicit = typeof value === 'string' ? value : ''
  if (explicit !== '') return expandTilde(explicit, home)
  if (spillCommand !== 'rust-script') return ''
  for (const candidate of candidates) {
    if (typeof candidate === 'string' && candidate !== '' && exists(candidate)) return candidate
  }
  return ''
}

/** Line count with the same semantics as the Rust side (trailing newline ignored). */
export function countLines(text) {
  if (text.length === 0) return 0
  const newlines = text.split('\n').length - 1
  return text.endsWith('\n') ? newlines : newlines + 1
}

/**
 * Join the text of every content block. Returns null when the content is
 * not purely text blocks: replacing rich content (images, files) with a
 * single text excerpt would silently drop blocks, so the caller must
 * leave such results untouched.
 */
export function extractTextBlocks(content) {
  if (!Array.isArray(content) || content.length === 0) return null
  const parts = []
  for (const block of content) {
    if (block === null || typeof block !== 'object' || block.type !== 'text' || typeof block.text !== 'string') {
      return null
    }
    parts.push(block.text)
  }
  return parts.join('\n')
}

/** Mirror of the Rust threshold check: spill when lines OR bytes exceed. */
export function needsSpill(text, { maxLines = 120, maxBytes = 8192 } = {}) {
  return countLines(text) > maxLines || Buffer.byteLength(text, 'utf8') > maxBytes
}

/** Replacement content: the bounded excerpt plus the spill footer line(s). */
export function buildReplacementContent(excerpt, footer) {
  const text = footer ? `${excerpt}${excerpt.endsWith('\n') || excerpt === '' ? '' : '\n'}${footer}` : excerpt
  return [{ type: 'text', text }]
}
