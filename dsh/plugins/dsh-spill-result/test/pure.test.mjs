import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import {
  buildReplacementContent,
  countLines,
  defaultSpillDir,
  expandTilde,
  extractTextBlocks,
  needsSpill,
  resolveSpillDir,
  resolveSpillScript,
  spillScriptCandidates,
} from '../lib/pure.js'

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

assert.equal(expandTilde('~', '/tmp/fake-home'), '/tmp/fake-home')
assert.equal(expandTilde('~/.cache/dsh-spill', '/tmp/fake-home'), '/tmp/fake-home/.cache/dsh-spill')
assert.equal(expandTilde('/var/cache/dsh-spill', '/tmp/fake-home'), '/var/cache/dsh-spill')
assert.equal(expandTilde('~someone/x', '/tmp/fake-home'), '~someone/x')
assert.equal(expandTilde('~/x', ''), '~/x')

assert.equal(defaultSpillDir({ XDG_CACHE_HOME: '/var/cache' }, '/tmp/fake-home'), '/var/cache/dsh-spill')
assert.equal(defaultSpillDir({ XDG_CACHE_HOME: '' }, '/tmp/fake-home'), '/tmp/fake-home/.cache/dsh-spill')
assert.equal(defaultSpillDir({}, '/tmp/fake-home'), '/tmp/fake-home/.cache/dsh-spill')
assert.equal(resolveSpillDir('', { XDG_CACHE_HOME: '/var/cache' }, '/tmp/fake-home'), '/var/cache/dsh-spill')
assert.equal(resolveSpillDir(undefined, { XDG_CACHE_HOME: '/var/cache' }, '/tmp/fake-home'), '/var/cache/dsh-spill')
assert.equal(resolveSpillDir('~/spill', {}, '/tmp/fake-home'), '/tmp/fake-home/spill')
assert.equal(resolveSpillDir('/opt/spill', {}, '/tmp/fake-home'), '/opt/spill')

const candidates = spillScriptCandidates(new URL('../index.js', import.meta.url).href)
const portableScript = resolveSpillScript('', 'rust-script', candidates, existsSync, '/tmp/fake-home')
assert.ok(portableScript.endsWith('/tools/spill.rs'), `portable spillScript resolved: ${portableScript}`)
assert.ok(existsSync(portableScript), 'portable spillScript exists in the checkout')
assert.equal(
  resolveSpillScript('', 'rust-script', ['/a/tools/spill.rs', '/b/tools/spill.rs'], (p) => p === '/b/tools/spill.rs'),
  '/b/tools/spill.rs',
)
assert.equal(resolveSpillScript('', 'rust-script', candidates, () => false, '/tmp/fake-home'), '')
assert.equal(resolveSpillScript('', 'prebuilt-spill', candidates, () => true), '')
assert.equal(
  resolveSpillScript('~/tools/spill.rs', 'rust-script', [], () => false, '/tmp/fake-home'),
  '/tmp/fake-home/tools/spill.rs',
)

console.log('pure.test.mjs: all assertions passed')
