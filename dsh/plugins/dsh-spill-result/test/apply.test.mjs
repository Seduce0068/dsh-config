// Integration test for apply()/runSpillFilter with a fake ctx (no Host needed).
// Needs @deepseek-ai/schemastery resolvable from this package, which is only
// true once the bundle is installed into a DSH profile. In a bare checkout the
// suite skips instead of failing, so `node --test` stays green either way.
// Also needs rust-script and tools/spill.rs (override with SPILL_RS).
import assert from 'node:assert/strict'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { after, test } from 'node:test'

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

const tempDirs = []
function makeTempDir(prefix) {
  const dir = mkdtempSync(join(tmpdir(), prefix))
  tempDirs.push(dir)
  return dir
}

after(() => {
  for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true })
})

function makeHarness() {
  let listener = null
  const ctx = {
    logger: { info: () => {}, warn: () => {} },
    on: (event, fn) => {
      if (event === 'tools/post-execute') listener = fn
    },
  }
  return { ctx, getListener: () => listener }
}

async function withEnv(overrides, fn) {
  const previous = new Map()
  for (const [key, value] of Object.entries(overrides)) {
    previous.set(key, process.env[key])
    if (value === undefined) delete process.env[key]
    else process.env[key] = value
  }
  try {
    return await fn()
  } finally {
    for (const [key, value] of previous) {
      if (value === undefined) delete process.env[key]
      else process.env[key] = value
    }
  }
}

const acceptNext = (content) => async () => ({ kind: 'accept', content })
const exec = { name: 'bash' }
const bigText = `${Array.from({ length: 500 }, (_, i) => (i === 249 ? 'UNIQUE-MIDDLE-LINE-250' : String(i + 1))).join('\n')}\n`
const big = [{ type: 'text', text: bigText }]
const spillScriptOverride = process.env.SPILL_RS ? { spillScript: process.env.SPILL_RS } : {}
const realHome = process.env.HOME
const toolchainEnv = {}
if (!process.env.RUSTUP_HOME && realHome && existsSync(join(realHome, '.rustup'))) {
  toolchainEnv.RUSTUP_HOME = join(realHome, '.rustup')
}
if (!process.env.CARGO_HOME && realHome && existsSync(join(realHome, '.cargo'))) {
  toolchainEnv.CARGO_HOME = join(realHome, '.cargo')
}

function spillPathFrom(text) {
  const match = text.match(/full-output=(\S+)/)
  assert.ok(match, 'footer carries spill path')
  return match[1]
}

test('spill-result plugin rewrites oversized tool results', testOptions, async () => {
  const spillDir = makeTempDir('dsh-spill-plugin-test-')
  const { ctx, getListener } = makeHarness()
  // spillCommand/spillScript are omitted: rust-script + tools/spill.rs must
  // resolve portably relative to index.js (works for web and headless).
  apply(ctx, { enabled: true, spillDir, timeoutMs: 60000, ...spillScriptOverride })
  const listener = getListener()
  assert.ok(listener, 'tools/post-execute listener registered')

  // Small result: untouched.
  const small = [{ type: 'text', text: 'hello\n' }]
  const smallDecision = await listener(exec, { content: small, isError: false }, acceptNext(small))
  assert.deepEqual(smallDecision.content, small)

  // 500-line result: replaced by a bounded head/tail excerpt with a spill footer; file exists.
  const bigDecision = await listener(exec, { content: big, isError: false }, acceptNext(big))
  assert.equal(bigDecision.kind, 'accept')
  const replaced = bigDecision.content[0].text
  assert.ok(replaced.length <= 8192, `replacement bounded (got ${replaced.length})`)
  assert.match(replaced, /\[dsh-spill\]/)
  assert.match(replaced, /middle omitted/)
  assert.match(replaced, /(?:^|\n)1(?:\n|$)/, 'head line retained')
  assert.match(replaced, /(?:^|\n)500(?:\n|$)/, 'tail line retained')
  assert.doesNotMatch(replaced, /UNIQUE-MIDDLE-LINE-250/)
  const spillPath = spillPathFrom(replaced)
  assert.equal(dirname(spillPath), spillDir)
  assert.ok(existsSync(spillPath), `spill file exists: ${spillPath}`)
  assert.match(readFileSync(spillPath, 'utf8'), /UNIQUE-MIDDLE-LINE-250/)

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

test('default spillDir honors XDG_CACHE_HOME, HOME cache and ~ expansion', testOptions, async () => {
  const xdgRoot = makeTempDir('dsh-spill-xdg-')
  const xdgHarness = makeHarness()
  await withEnv({ XDG_CACHE_HOME: xdgRoot, DSH_SPILL_DIR: undefined }, async () => {
    apply(xdgHarness.ctx, { enabled: true, timeoutMs: 60000, ...spillScriptOverride })
    const decision = await xdgHarness
      .getListener()(exec, { content: big, isError: false }, acceptNext(big))
    const spillPath = spillPathFrom(decision.content[0].text)
    assert.equal(dirname(spillPath), join(xdgRoot, 'dsh-spill'))
    assert.ok(existsSync(spillPath))
  })

  const fakeHome = join(makeTempDir('dsh-spill-home-'), 'home')
  mkdirSync(fakeHome, { recursive: true })
  await withEnv({ HOME: fakeHome, XDG_CACHE_HOME: undefined, DSH_SPILL_DIR: undefined, ...toolchainEnv }, async () => {
    const homeHarness = makeHarness()
    apply(homeHarness.ctx, { enabled: true, timeoutMs: 60000, ...spillScriptOverride })
    const homeDecision = await homeHarness
      .getListener()(exec, { content: big, isError: false }, acceptNext(big))
    const homePath = spillPathFrom(homeDecision.content[0].text)
    assert.equal(dirname(homePath), join(fakeHome, '.cache', 'dsh-spill'))
    assert.ok(existsSync(homePath))

    const tildeHarness = makeHarness()
    apply(tildeHarness.ctx, {
      enabled: true,
      spillDir: '~/tilde-spill',
      timeoutMs: 60000,
      ...spillScriptOverride,
    })
    const tildeDecision = await tildeHarness
      .getListener()(exec, { content: big, isError: false }, acceptNext(big))
    const tildePath = spillPathFrom(tildeDecision.content[0].text)
    assert.equal(dirname(tildePath), join(fakeHome, 'tilde-spill'))
    assert.ok(existsSync(tildePath))
  })
})

test('spill-result plugin fails open when the spill process fails', testOptions, async () => {
  const spillDir = makeTempDir('dsh-spill-failopen-')
  for (const spillCommand of ['dsh-spill-nonexistent-cmd-xyz', 'false']) {
    const { ctx, getListener } = makeHarness()
    apply(ctx, { enabled: true, spillDir, spillCommand, timeoutMs: 1000 })
    const decision = await getListener()(exec, { content: big, isError: false }, acceptNext(big))
    assert.equal(decision.kind, 'accept')
    assert.deepEqual(decision.content, big, `unchanged on failure (${spillCommand})`)
  }
})
