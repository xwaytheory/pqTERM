#!/usr/bin/env node
/**
 * build-tauri.cjs — build the renderer, phone UI and Rust/Tauri binaries.
 *
 * Usage: node scripts/build-tauri.cjs [--release] [--installer]
 *   --installer  builds the NSIS installer pqTERM-Setup-<ver>.exe (+ .sha256)
 */
const { spawnSync } = require('child_process')
const { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } = require('fs')
const { createHash } = require('crypto')
const { join } = require('path')

const root = join(__dirname, '..')
const release = process.argv.includes('--release') || process.argv.includes('--installer')
const installer = process.argv.includes('--installer')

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

if (installer) {
  const conf = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'))
  const version = conf.version
  const binDir = join(root, 'src-tauri', 'bin')
  mkdirSync(binDir, { recursive: true })
  const ext = join(binDir, 'pqterm-x86_64-pc-windows-msvc.exe')
  copyFileSync(join(targetDir, 'pqterm.exe'), ext)
  run(
    'tauri nsis',
    'cargo',
    [
      'tauri',
      'build',
      '--ignore-version-mismatches',
      '--bundles',
      'nsis',
      '--config',
      join(root, 'src-tauri', 'tauri.release.conf.json')
    ],
    join(root, 'src-tauri')
  )
  const nsisDir = join(targetDir, 'bundle', 'nsis')
  const produced = join(nsisDir, `pqTERM_${version}_x64-setup.exe`)
  if (!existsSync(produced)) {
    console.error(`[build-tauri] installer not found: ${produced}`)
    process.exit(1)
  }
  const out = join(nsisDir, `pqTERM-Setup-${version}.exe`)
  copyFileSync(produced, out)
  const bytes = readFileSync(out)
  const sha = createHash('sha256').update(bytes).digest('hex')
  writeFileSync(`${out}.sha256`, `${sha}  pqTERM-Setup-${version}.exe\n`, 'utf8')
  console.log(`[build-tauri] INSTALLER ${out}`)
  console.log(`[build-tauri] SIZE ${bytes.length} bytes`)
  console.log(`[build-tauri] SHA256 ${sha}`)
}

console.log('[build-tauri] OK')
for (const p of required) console.log(`  ${p}`)
