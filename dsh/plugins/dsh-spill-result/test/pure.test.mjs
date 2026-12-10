import assert from 'node:assert/strict'
import { countLines, extractTextBlocks, needsSpill, buildReplacementContent } from '../lib/pure.js'

assert.equal(countLines(''), 0)
assert.equal(countLines('a'), 1)
assert.equal(countLines('a\n'), 1)
assert.equal(countLines('a\nb\n'), 2)
assert.equal(countLines('a\nb'), 2)

assert.equal(extractTextBlocks([{ type: 'text', text: 'x' }]), 'x')
assert.equal(extractTextBlocks([{ type: 'text', text: 'a' }, { type: 'text', text: 'b' }]), 'a\nb')
assert.equal(extractTextBlocks([{ type: 'image', data: '...' }]), null)
assert.equal(extractTextBlocks([]), null)
assert.equal(extractTextBlocks(undefined), null)

const big = Array.from({ length: 500 }, (_, i) => String(i + 1)).join('\n')
assert.equal(needsSpill(big), true)
assert.equal(needsSpill('a\nb\n'), false)
assert.equal(needsSpill('x'.repeat(9000)), true) // byte threshold, single line
assert.equal(needsSpill('ok', { maxLines: 120, maxBytes: 8192 }), false)

const replacement = buildReplacementContent('head\n[..]\n', '[dsh-spill] full-output=/tmp/x.log\n')
assert.equal(replacement[0].type, 'text')
assert.match(replacement[0].text, /full-output=\/tmp\/x\.log/)

console.log('pure.test.mjs: all assertions passed')
