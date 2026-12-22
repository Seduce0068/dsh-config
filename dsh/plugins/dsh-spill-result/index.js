import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import z from '@deepseek-ai/schemastery'
import {
  buildReplacementContent,
  defaultSpillDir,
  extractTextBlocks,
  needsSpill,
  resolveSpillDir,
  resolveSpillScript,
  spillScriptCandidates,
} from './lib/pure.js'

/**
 * @local/dsh-spill-result — Host-only Cordis plugin.
 *
 * Enforces the uniform spill policy (default 120 lines / 8 KB) on every tool
 * result through the `tools/post-execute` waterfall: oversized purely-text
 * results are replaced by a bounded head/tail excerpt whose full text lives
 * in a spill file under the spill directory (written by the Rust `spill`
 * binary in filter mode). Below the threshold, non-text content, blocked
 * downstream decisions, and any spill failure leave the result untouched
 * (fail-open: a broken spill path must never break tool execution).
 *
 * The durable replacement is what future requests see; the full original
 * remains only in the spill file (retention: 24 h by default, cleaned by
 * the spill binary on every startup). See README.md for that trade-off.
 */

/** Validated config is handed to `apply` as its second argument. */
export const Config = z.object({
  enabled: z.boolean().default(true),
  /** Spill directory (default $XDG_CACHE_HOME/dsh-spill or ~/.cache/dsh-spill). */
  spillDir: z.string().default(defaultSpillDir()),
  /** Spill executable. Default: `rust-script` running `spillScript`. */
  spillCommand: z.string().default('rust-script'),
  /** Path to spill.rs (default: resolved relative to this module for `rust-script`). */
  spillScript: z.string().default(''),
  maxLines: z.number().default(120),
  maxBytes: z.number().default(8192),
  headLines: z.number().default(20),
  tailLines: z.number().default(40),
  /** Per-spill subprocess timeout in ms. */
  timeoutMs: z.number().default(30000),
  /** Tool names (`exec.name`) never spilled, e.g. tools whose output the model must always see whole. */
  excludeTools: z.array(z.string()).default([]),
})

export function normalizeConfig(config = {}) {
  const spillCommand =
    typeof config.spillCommand === 'string' && config.spillCommand !== '' ? config.spillCommand : 'rust-script'
  const candidates = spillScriptCandidates(import.meta.url)
  return {
    enabled: config.enabled !== false,
    spillDir: resolveSpillDir(config.spillDir),
    spillCommand,
    spillScript: resolveSpillScript(config.spillScript, spillCommand, candidates, existsSync),
    maxLines: Number.isFinite(config.maxLines) && config.maxLines > 0 ? Math.floor(config.maxLines) : 120,
    maxBytes: Number.isFinite(config.maxBytes) && config.maxBytes > 0 ? Math.floor(config.maxBytes) : 8192,
    headLines: Number.isFinite(config.headLines) && config.headLines >= 0 ? Math.floor(config.headLines) : 20,
    tailLines: Number.isFinite(config.tailLines) && config.tailLines >= 0 ? Math.floor(config.tailLines) : 40,
    timeoutMs: Number.isFinite(config.timeoutMs) && config.timeoutMs > 0 ? Math.floor(config.timeoutMs) : 30000,
    excludeTools: Array.isArray(config.excludeTools) ? config.excludeTools.filter((v) => typeof v === 'string') : [],
  }
}

/**
 * Run the spill binary in filter mode over `text`. Resolves to
 * `{ stdout, stderr }` on exit 0, or null on any failure (spawn error,
 * timeout, non-zero exit, oversized collected output).
 */
export function runSpillFilter(text, rawConfig, label) {
  const cfg = normalizeConfig(rawConfig)
  return new Promise((resolve) => {
    const args = []
    if (cfg.spillScript !== '') args.push(cfg.spillScript)
    args.push(
      '--filter',
      '--label', label,
      '--max-lines', String(cfg.maxLines),
      '--max-bytes', String(cfg.maxBytes),
      '--head-lines', String(cfg.headLines),
      '--tail-lines', String(cfg.tailLines),
      '--spill-dir', cfg.spillDir,
    )
    let child
    try {
      child = spawn(cfg.spillCommand, args, { stdio: ['pipe', 'pipe', 'pipe'] })
    } catch {
      resolve(null)
      return
    }
    const chunks = { stdout: [], stderr: [] }
    let collected = 0
    let overflowed = false
    let timedOut = false
    let settled = false
    const finish = (value) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      resolve(value)
    }
    const timer = setTimeout(() => {
      timedOut = true
      try { child.kill('SIGKILL') } catch { /* already gone */ }
    }, cfg.timeoutMs)
    const collect = (key) => (chunk) => {
      if (overflowed) return
      collected += chunk.length
      if (collected > 1024 * 1024) {
        overflowed = true
        try { child.kill('SIGKILL') } catch { /* already gone */ }
        return
      }
      chunks[key].push(chunk)
    }
    child.stdout.on('data', collect('stdout'))
    child.stderr.on('data', collect('stderr'))
    child.on('error', () => {
      finish(null)
    })
    child.on('close', (code) => {
      if (code !== 0 || overflowed || timedOut) {
        finish(null)
        return
      }
      finish({
        stdout: Buffer.concat(chunks.stdout).toString('utf8'),
        stderr: Buffer.concat(chunks.stderr).toString('utf8'),
      })
    })
    child.stdin.on('error', () => { /* surfaced via close code */ })
    child.stdin.end(text)
  })
}

/** Plugin entry */
export function apply(ctx, config = {}) {
  const cfg = normalizeConfig(config)
  const logger = ctx.logger
  const log = (level, payload) => {
    try {
      const method = logger?.[level] ?? logger?.info
      if (typeof method === 'function') method.call(logger, 'dsh-spill-result %o', payload)
    } catch {
      // Logging must never fail an event listener.
    }
  }

  if (!cfg.enabled) {
    log('info', { event: 'disabled' })
    return
  }
  log('info', { event: 'activated', maxLines: cfg.maxLines, maxBytes: cfg.maxBytes, spillDir: cfg.spillDir })

  ctx.on('tools/post-execute', async (exec, result, next) => {
    // Delegate first so other policies/downstream decisions keep their say;
    // a `block` decision is never rewritten into an accept.
    const downstream = await next()
    try {
      if (downstream.kind !== 'accept') return downstream
      const toolName = typeof exec?.name === 'string' ? exec.name : 'tool'
      if (cfg.excludeTools.includes(toolName)) return downstream
      const source = downstream.content ?? result.content
      const text = extractTextBlocks(source)
      if (text === null) return downstream
      if (!needsSpill(text, cfg)) return downstream
      const spilled = await runSpillFilter(text, cfg, toolName)
      if (spilled === null) {
        log('warn', { event: 'spill-process-failed', tool: toolName })
        return downstream
      }
      log('info', { event: 'spilled', tool: toolName, footer: spilled.stderr.trim() })
      return { kind: 'accept', content: buildReplacementContent(spilled.stdout, spilled.stderr) }
    } catch (error) {
      log('warn', { event: 'spill-listener-error', error: String(error) })
      return downstream
    }
  })
}
