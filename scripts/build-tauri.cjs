#!/usr/bin/env node
/**
 * build-tauri.cjs — build the renderer, phone UI and Rust/Tauri binaries.
 *
 * Usage: node scripts/build-tauri.cjs [--release]
 */
const { spawnSync } = require('child_process')
const { existsSync } = require('fs')
const { join } = require('path')

const root = join(__dirname, '..')
const release = process.argv.includes('--release')

function run(label, cmd, args, cwd = root) {
  console.log(`[build-tauri] ${label}`)
  const r = spawnSync(cmd, args, { cwd, stdio: 'inherit' })
  if (r.error) {
    console.error(`[build-tauri] ${label} failed: ${r.error.message}`)
    process.exit(1)
  }
  if (r.status !== 0) process.exit(r.status ?? 1)
}

run('renderer', process.execPath, [join(root, 'scripts', 'build-renderer.cjs'), 'build'])
run('phone', process.execPath, [
  join(root, 'node_modules', 'vite', 'bin', 'vite.js'),
  'build',
  '--config',
  'phone.vite.config.ts'
])
run(
  'cargo build',
  'cargo',
  ['build', '--bins', '--features', 'tauri/custom-protocol', ...(release ? ['--release'] : [])],
  join(root, 'src-tauri')
)

const targetDir = join(root, 'src-tauri', 'target', release ? 'release' : 'debug')
const required = [
  join(root, 'out', 'renderer', 'index.html'),
  join(root, 'out', 'phone', 'index.html'),
  join(targetDir, 'pq.exe'),
  join(targetDir, 'pqterm.exe')
]
const missing = required.filter((p) => !existsSync(p))
if (missing.length) {
  console.error('[build-tauri] missing build artifacts:')
  for (const p of missing) console.error(`  ${p}`)
  process.exit(1)
}

console.log('[build-tauri] OK')
for (const p of required) console.log(`  ${p}`)
