/**
 * Pure helpers for dsh-spill-result (no Host, no I/O) so they can be unit
 * tested with plain node. The spill decision itself lives in the Rust
 * `spill` binary (filter mode); these helpers only mirror its thresholds
 * to avoid spawning a process for small results.
 */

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
