// Integration test for apply()/runSpillFilter with a fake ctx (no Host needed).
// Needs @deepseek-ai/schemastery resolvable from this package, which is only
// true once the bundle is installed into a DSH profile. In a bare checkout the
// suite skips instead of failing, so `node --test` stays green either way.
// Also needs rust-script and tools/spill.rs (override with SPILL_RS).
import assert from 'node:assert/strict'
import { mkdtempSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { test } from 'node:test'

const spillDir = mkdtempSync(join(tmpdir(), 'dsh-spill-plugin-test-'))
// tools/spill.rs lives four levels up from this test file.
const spillScript =
  process.env.SPILL_RS ??
  fileURLToPath(new URL('../../../../tools/spill.rs', import.meta.url))

let apply = null
let skipReason = null
try {
  ({ apply } = await import('../index.js'))
} catch (error) {
  skipReason =
    error?.code === 'ERR_MODULE_NOT_FOUND'
      ? 'plugin dependencies are not installed in this checkout (install the bundle into a DSH profile first)'
      : `import failed: ${error?.message ?? error}`
  console.error(`apply.test.mjs: skipped — ${skipReason}`)
}

// Node treats the mere presence of `skip` as a skip signal, so only pass the
// option when the import actually failed.
const testOptions = skipReason ? { skip: skipReason } : {}

test('spill-result plugin rewrites oversized tool results', testOptions, async () => {
  let listener = null
  const ctx = {
    logger: { info: () => {}, warn: () => {} },
    on: (event, fn) => { if (event === 'tools/post-execute') listener = fn },
  }
  apply(ctx, {
    enabled: true,
    spillDir,
    spillCommand: 'rust-script',
    spillScript,
    maxLines: 120,
    maxBytes: 8192,
    headLines: 20,
    tailLines: 40,
    timeoutMs: 60000,
    excludeTools: [],
  })
  assert.ok(listener, 'tools/post-execute listener registered')

  const acceptNext = (content) => async () => ({ kind: 'accept', content })
  const exec = { name: 'bash' }

  // Small result: untouched.
  const small = [{ type: 'text', text: 'hello\n' }]
  const smallDecision = await listener(exec, { content: small, isError: false }, acceptNext(small))
  assert.deepEqual(smallDecision.content, small)

  // 500-line result: replaced by a bounded excerpt with a spill footer; file exists.
  const bigText =
    Array.from({ length: 500 }, (_, i) => (i === 249 ? 'UNIQUE-MIDDLE-LINE-250' : String(i + 1))).join('\n') + '\n'
  const big = [{ type: 'text', text: bigText }]
  const bigDecision = await listener(exec, { content: big, isError: false }, acceptNext(big))
  assert.equal(bigDecision.kind, 'accept')
  const replaced = bigDecision.content[0].text
  assert.ok(replaced.length <= 8192, `replacement bounded (got ${replaced.length})`)
  assert.match(replaced, /\[dsh-spill\]/)
  assert.doesNotMatch(replaced, /UNIQUE-MIDDLE-LINE-250/)
  const match = replaced.match(/full-output=(\S+)/)
  assert.ok(match, 'footer carries spill path')
  assert.ok(existsSync(match[1]), `spill file exists: ${match[1]}`)

  // Non-text content: untouched.
  const img = [{ type: 'image', data: 'AAAA' }]
  const imgDecision = await listener(exec, { content: img, isError: false }, acceptNext(img))
  assert.deepEqual(imgDecision.content, img)

  // Downstream block: never rewritten.
  const blocked = await listener(exec, { content: big, isError: false }, async () => ({
    kind: 'block',
    feedback: [{ type: 'text', text: 'no' }],
  }))
  assert.equal(blocked.kind, 'block')
})
