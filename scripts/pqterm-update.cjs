const { spawnSync } = require('child_process')
const { createWriteStream, existsSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } = require('fs')
const https = require('https')
const { homedir, tmpdir } = require('os')
const { dirname, join, relative, resolve } = require('path')

// Daily copies follow GitHub. wip keeps its index; feat/* stays isolated.
const DAILY = new Map([
  ['.', 'main'],
  ['instances/dev', 'dev'],
  ['instances/test', 'test']
])

function originOk(url) {
  const u = String(url || '').trim().replace(/\/+$/, '').replace(/\.git$/, '')
  return /github\.com[:/]xwaytheory\/pqTERM$/i.test(u)
}

function parseWorktrees(text) {
  const out = []
  let cur = null
  for (const line of String(text || '').split(/\r?\n/)) {
    if (line.startsWith('worktree ')) {
      if (cur) out.push(cur)
      cur = { path: line.slice('worktree '.length).trim(), branch: null }
    } else if (cur && line.startsWith('branch ')) {
      const ref = line.slice('branch '.length).trim()
      cur.branch = ref.startsWith('refs/heads/') ? ref.slice('refs/heads/'.length) : ref
    }
  }
  if (cur) out.push(cur)
  return out
}

function normRel(root, target) {
  const rel = relative(resolve(root), resolve(target)).replace(/\\/g, '/')
  return rel === '' ? '.' : rel
}

function selectWorktrees(list, stableRoot) {
  if (list.length <= 1) return list.map((wt) => ({ ...wt, action: 'ff', reason: '' }))
  return list.map((wt) => {
    const expected = DAILY.get(normRel(stableRoot, wt.path).toLowerCase())
    if (!expected) return { ...wt, action: 'skip', reason: 'poza main/dev/test' }
    if (wt.branch !== expected) {
      return { ...wt, action: 'skip', reason: `gałąź ${wt.branch || 'detached'}, oczekiwano ${expected}` }
    }
    return { ...wt, action: 'ff', reason: '' }
  })
}

function planFastForward(entry, gitState) {
  if (entry.action === 'skip') return entry
  if (!entry.branch) return { ...entry, action: 'skip', reason: 'detached HEAD' }
  if (gitState.dirty) return { ...entry, action: 'skip', reason: 'lokalne zmiany — nic nie ruszam' }
  if (!gitState.hasUpstream) return { ...entry, action: 'skip', reason: `brak origin/${entry.branch}` }
  const ahead = gitState.ahead || 0
  const behind = gitState.behind || 0
  if (ahead > 0 && behind > 0) return { ...entry, action: 'skip', reason: 'historie się rozjechały' }
  if (behind === 0) {
    return { ...entry, action: 'skip', reason: ahead > 0 ? 'lokalnie nowsze niż GitHub' : 'aktualne' }
  }
  return { ...entry, action: 'ff', reason: '', behind }
}

function wantsInstall(files) {
  return files.some((f) => {
    const n = String(f).replace(/\\/g, '/')
    return n === 'package.json' || n === 'package-lock.json'
  })
}

// ponytail: any commit on the official tree triggers a full build, even docs-only — split when build time hurts
function treeAction(files, isAppRoot) {
  if (wantsInstall(files)) return isAppRoot ? 'rebuild' : 'install'
  if (isAppRoot) return 'build'
  return 'git'
}

function noticeFromCounts({ ahead, behind, branch, version, remoteVersion }) {
  if (!(behind > 0)) return null
  if (ahead > 0) {
    return { text: `Ta kopia rozjechała się z GitHub (${branch}). pqterm update jej nie zaktualizuje.` }
  }
  const ver = remoteVersion && version && remoteVersion !== version
    ? `Jest wersja ${remoteVersion} (tu ${version}). `
    : ''
  const commits = behind === 1 ? '1 nowszy commit' : `${behind} nowszych commitów`
  return {
    text: `${ver}GitHub ma ${commits} (${branch}). Zamknij pqTERM i w cmd wpisz: pqterm update`
  }
}

function pathWithBin(current, bin) {
  const parts = String(current || '').split(';').map((s) => s.trim()).filter(Boolean)
  if (parts.some((p) => p.toLowerCase() === bin.toLowerCase())) return current
  if (!current) return bin
  return String(current).replace(/;+\s*$/, '') + ';' + bin
}

function shimBody(node, script, runAsNode = false) {
  const env = runAsNode ? 'set ELECTRON_RUN_AS_NODE=1\r\n' : ''
  return `@echo off\r\n${env}"${node}" "${script}" %*\r\n`
}

function parsePending(text) {
  return String(text || '').split(/\r?\n/).map((line) => {
    const tab = line.indexOf('\t')
    if (tab < 1) return null
    const action = line.slice(0, tab)
    const dir = line.slice(tab + 1).trim()
    if ((action !== 'install' && action !== 'build' && action !== 'rebuild') || !dir) return null
    return { action, dir }
  }).filter(Boolean)
}

function formatPending(rows) {
  return rows.map((r) => `${r.action}\t${r.dir}`).join('\n') + (rows.length ? '\n' : '')
}

const PENDING_TEXT = 'Aktualizacja została przerwana przed przebudową. Zamknij pqTERM i w cmd wpisz: pqterm update'

// ── Wydania (instalacja kliencka bez gita) ────────────────────────────────
// Klient nie ma repo ani node'a: `pqterm update` pobiera instalator z najnowszego
// release'a na GitHubie i uruchamia go cicho (/S /D=<katalog instalacji>).
const RELEASES_API = 'https://api.github.com/repos/xwaytheory/pqTERM/releases/latest'
const SETUP_NAME = /^pqTERM-Setup-(\d+\.\d+\.\d+)\.exe$/i
const CHECK_TTL_MS = 6 * 60 * 60 * 1000

function versionParts(v) {
  return String(v || '').trim().replace(/^v/i, '').split('.').slice(0, 3).map((n) => Number.parseInt(n, 10) || 0)
}

function versionNewer(remote, local) {
  const a = versionParts(remote)
  const b = versionParts(local)
  for (let i = 0; i < 3; i++) {
    const x = a[i] || 0
    const y = b[i] || 0
    if (x !== y) return x > y
  }
  return false
}

function setupAsset(release) {
  const assets = Array.isArray(release?.assets) ? release.assets : []
  for (const asset of assets) {
    const m = SETUP_NAME.exec(String(asset?.name || ''))
    const url = String(asset?.browser_download_url || '')
    if (m && /^https:\/\//i.test(url)) return { version: m[1], name: String(asset.name), url }
  }
  return null
}

function releaseNotice(version, remoteVersion) {
  if (!version || !remoteVersion || !versionNewer(remoteVersion, version)) return null
  return { text: `Jest wersja ${remoteVersion} (tu ${version}). Zamknij pqTERM i w cmd wpisz: pqterm update` }
}

/** Instalacja z gita (dev/test/main) vs kliencka (rozpakowany instalator). */
function isGitInstall(root) {
  try {
    git(root, ['rev-parse', '--git-dir'])
    return true
  } catch {
    return false
  }
}

/** Katalog instalacji: scripts/ leży w <instalacja>\resources\app.asar.unpacked\scripts. */
function appRootFromScript() {
  const here = __dirname
  const parent = dirname(here)
  if (/app\.asar\.unpacked$/i.test(parent)) return dirname(dirname(parent))
  return join(here, '..')
}

function releaseCacheFile() {
  return join(process.env.LOCALAPPDATA || join(homedir(), 'AppData', 'Local'), 'pqTERM', 'release-check.json')
}

function readReleaseCache() {
  try {
    return JSON.parse(readFileSync(releaseCacheFile(), 'utf8'))
  } catch {
    return null
  }
}

function writeReleaseCache(row) {
  try {
    mkdirSync(dirname(releaseCacheFile()), { recursive: true })
    writeFileSync(releaseCacheFile(), JSON.stringify(row))
  } catch { /* cache jest opcjonalny */ }
}

function httpGet(url, depth = 0) {
  return new Promise((ok, fail) => {
    if (depth > 5) return fail(new Error('zbyt wiele przekierowań'))
    const req = https.get(url, { headers: { 'user-agent': 'pqTERM-updater', accept: 'application/vnd.github+json' } }, (res) => {
      const code = res.statusCode || 0
      if (code >= 300 && code < 400 && res.headers.location) {
        res.resume()
        const next = new URL(res.headers.location, url).toString()
        return ok(httpGet(next, depth + 1))
      }
      if (code !== 200) {
        res.resume()
        return fail(new Error(`HTTP ${code} — ${url}`))
      }
      const chunks = []
      res.on('data', (c) => chunks.push(c))
      res.on('end', () => ok(Buffer.concat(chunks)))
    })
    req.on('error', fail)
    req.setTimeout(20000, () => req.destroy(new Error('timeout połączenia')))
  })
}

function httpDownload(url, file, depth = 0) {
  return new Promise((ok, fail) => {
    if (depth > 5) return fail(new Error('zbyt wiele przekierowań'))
    const req = https.get(url, { headers: { 'user-agent': 'pqTERM-updater' } }, (res) => {
      const code = res.statusCode || 0
      if (code >= 300 && code < 400 && res.headers.location) {
        res.resume()
        const next = new URL(res.headers.location, url).toString()
        return ok(httpDownload(next, file, depth + 1))
      }
      if (code !== 200) {
        res.resume()
        return fail(new Error(`HTTP ${code} — ${url}`))
      }
      const out = createWriteStream(file)
      res.pipe(out)
      out.on('finish', () => out.close(() => ok(file)))
      out.on('error', fail)
    })
    req.on('error', fail)
    req.setTimeout(60000, () => req.destroy(new Error('timeout pobierania')))
  })
}

async function latestRelease() {
  const data = JSON.parse((await httpGet(RELEASES_API)).toString('utf8'))
  const asset = setupAsset(data)
  const version = asset?.version || String(data?.tag_name || '').replace(/^v/i, '')
  return { asset, version }
}

async function releaseCheck() {
  const version = readVersion(appRootFromScript())
  const cache = readReleaseCache()
  if (cache && Date.now() - Number(cache.at || 0) < CHECK_TTL_MS) {
    return releaseNotice(version, String(cache.version || ''))
  }
  try {
    const { version: remote } = await latestRelease()
    if (remote) writeReleaseCache({ at: Date.now(), version: remote })
    return releaseNotice(version, remote)
  } catch {
    return null
  }
}

async function releaseUpdate() {
  const root = appRootFromScript()
  const version = readVersion(root)
  if (pqtermRunning()) {
    console.log('[pqterm] zamknij pqTERM i wpisz jeszcze raz: pqterm update')
    return 2
  }
  console.log('[pqterm] sprawdzam wydania na GitHubie')
  let release
  try {
    release = await latestRelease()
  } catch (err) {
    console.error(`[pqterm] ${err instanceof Error ? err.message : err}`)
    return 1
  }
  if (!release.asset) {
    console.error('[pqterm] najnowsze wydanie nie ma instalatora pqTERM-Setup-*.exe')
    return 1
  }
  if (!versionNewer(release.asset.version, version)) {
    console.log(`[pqterm] aktualne (${version || '?'})`)
    return 0
  }
  const file = join(tmpdir(), release.asset.name)
  console.log(`[pqterm] pobieram ${release.asset.name} (tu ${version || '?'}, na GitHubie ${release.asset.version})`)
  try {
    await httpDownload(release.asset.url, file)
  } catch (err) {
    console.error(`[pqterm] ${err instanceof Error ? err.message : err}`)
    return 1
  }
  console.log('[pqterm] instaluję — chwilę to potrwa')
  const r = spawnSync(file, ['/S', `/D=${root}`], { stdio: 'inherit', windowsHide: true })
  try { unlinkSync(file) } catch { /* temp i tak sprzątnie system */ }
  if (r.error) {
    console.error(`[pqterm] ${r.error.message}`)
    return 1
  }
  if (r.status) {
    console.error(`[pqterm] instalator zakończył się kodem ${r.status}`)
    return 1
  }
  writeReleaseCache({ at: Date.now(), version: release.asset.version })
  console.log(`[pqterm] gotowe — uruchom pqTERM ${release.asset.version}`)
  return 0
}

function git(cwd, args) {
  const r = spawnSync('git', args, { cwd, encoding: 'utf8', windowsHide: true })
  if (r.error) throw r.error
  if (r.status !== 0) throw new Error((r.stderr || r.stdout || `git ${args.join(' ')}`).trim())
  return (r.stdout || '').replace(/\s+$/, '')
}

function stableRoot(from) {
  const common = git(from, ['rev-parse', '--git-common-dir'])
  return dirname(resolve(from, common))
}

function readVersion(cwd) {
  // instalacja kliencka: package.json siedzi w asarze (i w kopii unpacked obok)
  const tries = [
    join(cwd, 'package.json'),
    join(cwd, 'resources', 'app.asar.unpacked', 'package.json'),
    join(cwd, 'resources', 'app', 'package.json')
  ]
  for (const file of tries) {
    try {
      const version = JSON.parse(readFileSync(file, 'utf8')).version
      if (version) return version
    } catch { /* następna ścieżka */ }
  }
  return ''
}

function pendingFile() {
  const base = process.env.LOCALAPPDATA || join(homedir(), 'AppData', 'Local')
  return join(base, 'pqTERM', 'rebuild.txt')
}

function readPending() {
  try {
    return parsePending(readFileSync(pendingFile(), 'utf8'))
  } catch {
    return []
  }
}

function writePending(rows) {
  const file = pendingFile()
  if (!rows.length) {
    try { unlinkSync(file) } catch { /* already gone */ }
    return
  }
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, formatPending(rows))
}

function samePath(a, b) {
  return resolve(a).toLowerCase() === resolve(b).toLowerCase()
}

// ponytail: rebuild.txt jest współdzielony — obce kopii (np. sandbox w Temp) obsłuży tylko jej własny update
function inTree(stable, dir) {
  return !normRel(stable, dir).startsWith('..')
}

// ponytail: image-name filter only — a host launched via electron.exe (dev/rebuild)
// would otherwise skip the lock check; check both possible image names.
function pqtermRunning() {
  if (process.platform !== 'win32') return false
  for (const image of ['pqterm.exe', 'electron.exe']) {
    const r = spawnSync('tasklist', ['/FI', `IMAGENAME eq ${image}`, '/NH'], {
      encoding: 'utf8',
      windowsHide: true
    })
    if (new RegExp(`\\b${image}\\b`, 'i').test(r.stdout || '')) return true
  }
  return false
}

function npmBin() {
  if (process.platform !== 'win32') return 'npm'
  const r = spawnSync('where.exe', ['npm.cmd'], { encoding: 'utf8', windowsHide: true })
  const line = (r.stdout || '').split(/\r?\n/).map((s) => s.trim()).find(Boolean)
  if (line) return line
  const fallback = join(homedir(), 'AppData', 'Roaming', 'npm', 'npm.cmd')
  return existsSync(fallback) ? fallback : 'npm.cmd'
}

// cmd splits a shell line at the first unquoted space, so npm.cmd found in
// "C:\Program Files\nodejs" on the client machine ran as "C:\Program". Only the
// program path needs quoting today (args are simple words: install/run/build),
// a marker so spaced arguments would have to be quoted here.
const quoteForShell = (s) => (/[\s"]/.test(s) ? `"${s}"` : s)

function runCmd(file, args, cwd) {
  // Node ≥21 refuses bare .cmd/.bat in spawnSync (CVE-2024-27980) — route through the shell
  const viaShell = process.platform === 'win32' && /\.(cmd|bat)$/i.test(file)
  const r = spawnSync(viaShell ? quoteForShell(file) : file, args, { cwd, stdio: 'inherit', windowsHide: true, shell: viaShell })
  if (r.error) throw r.error
  if (r.status) throw new Error(`${file} ${args.join(' ')} zakończył się kodem ${r.status}`)
}

function inspect(entry) {
  // -uno: untracked files don't block a ff-merge (git still refuses to overwrite them)
  const dirty = git(entry.path, ['status', '--porcelain', '-uno']).length > 0
  let hasUpstream = false
  try {
    git(entry.path, ['rev-parse', '--verify', '--quiet', `refs/remotes/origin/${entry.branch}`])
    hasUpstream = true
  } catch {
    hasUpstream = false
  }
  let ahead = 0
  let behind = 0
  if (hasUpstream && entry.branch) {
    const parts = git(entry.path, ['rev-list', '--left-right', '--count', `HEAD...origin/${entry.branch}`])
      .split(/\s+/)
      .map(Number)
    ahead = parts[0] || 0
    behind = parts[1] || 0
  }
  return { dirty, hasUpstream, ahead, behind }
}

function changedFiles(cwd, branch) {
  const out = git(cwd, ['diff', '--name-only', `HEAD...origin/${branch}`])
  if (!out) return []
  return out.split(/\r?\n/).map((s) => s.trim()).filter(Boolean)
}

function findNode() {
  const base = require('path').basename(process.execPath).toLowerCase()
  if (process.env.ELECTRON_RUN_AS_NODE !== '1' && base.startsWith('node')) return process.execPath
  if (process.platform !== 'win32') return 'node'
  const r = spawnSync('where.exe', ['node.exe'], { encoding: 'utf8', windowsHide: true })
  return (r.stdout || '').split(/\r?\n/).map((s) => s.trim()).find(Boolean) || ''
}

function psQuote(s) {
  return `'${String(s).replace(/'/g, "''")}'`
}

function readUserPath() {
  const r = spawnSync('powershell.exe', [
    '-NoProfile',
    '-Command',
    "[Environment]::GetEnvironmentVariable('Path','User')"
  ], { encoding: 'utf8', windowsHide: true })
  if (r.status) throw new Error((r.stderr || 'nie dało się odczytać PATH').toString().trim())
  return (r.stdout || '').replace(/\r?\n$/, '')
}

function writeUserPath(value) {
  const r = spawnSync('powershell.exe', [
    '-NoProfile',
    '-Command',
    `[Environment]::SetEnvironmentVariable('Path', ${psQuote(value)}, 'User')`
  ], { windowsHide: true })
  if (r.status) throw new Error('nie dało się zapisać PATH')
}

function ensureCmd() {
  if (process.platform !== 'win32') return 0
  const selfRoot = join(__dirname, '..')
  let stable = selfRoot
  try { stable = stableRoot(selfRoot) } catch { /* this folder is the install */ }
  const atStable = join(stable, 'scripts', 'pqterm-update.cjs')
  const script = existsSync(atStable) ? atStable : join(selfRoot, 'scripts', 'pqterm-update.cjs')
  // Klient nie ma node'a — wtedy `pqterm` chodzi na własnym pqterm.exe (ELECTRON_RUN_AS_NODE).
  const node = findNode()
  const runAsNode = !node
  const exe = node || process.execPath
  const bin = join(process.env.LOCALAPPDATA || join(homedir(), 'AppData', 'Local'), 'pqTERM', 'bin')
  mkdirSync(bin, { recursive: true })
  writeFileSync(join(bin, 'pqterm.cmd'), shimBody(exe, script, runAsNode))
  try {
    const cur = readUserPath()
    const next = pathWithBin(cur, bin)
    if (next !== cur) writeUserPath(next)
  } catch (err) {
    process.stderr.write(`[pqterm] PATH bez zmian: ${err instanceof Error ? err.message : err}\n`)
  }
  return 0
}

function followsGitHub(root) {
  const stable = stableRoot(root)
  const listed = parseWorktrees(git(root, ['worktree', 'list', '--porcelain']))
  const mine = selectWorktrees(listed, stable).find((wt) => samePath(wt.path, root))
  return Boolean(mine && mine.action === 'ff')
}

async function check() {
  const root = join(__dirname, '..')
  if (!isGitInstall(root)) {
    // klient: brak repo → porównujemy wersję z najnowszym wydaniem na GitHubie
    process.stdout.write(JSON.stringify({ notice: await releaseCheck() }) + '\n')
    return 0
  }
  let notice = null
  try {
    if (!followsGitHub(root)) throw new Error('skip')
    const url = git(root, ['remote', 'get-url', 'origin'])
    if (!originOk(url)) throw new Error('origin')
    const branch = git(root, ['rev-parse', '--abbrev-ref', 'HEAD'])
    if (!branch || branch === 'HEAD') throw new Error('detached')
    git(root, ['fetch', 'origin', `+refs/heads/${branch}:refs/remotes/origin/${branch}`])
    const parts = git(root, ['rev-list', '--left-right', '--count', `HEAD...origin/${branch}`])
      .split(/\s+/)
      .map(Number)
    let remoteVersion = ''
    try {
      remoteVersion = JSON.parse(git(root, ['show', `origin/${branch}:package.json`])).version || ''
    } catch { /* version line is optional */ }
    notice = noticeFromCounts({
      ahead: parts[0] || 0,
      behind: parts[1] || 0,
      branch,
      version: readVersion(root),
      remoteVersion
    })
  } catch {
    notice = null
  }
  if (!notice) {
    let own = root
    try { own = stableRoot(root) } catch { /* this folder is the install */ }
    if (readPending().some((row) => inTree(own, row.dir))) notice = { text: PENDING_TEXT }
  }
  process.stdout.write(JSON.stringify({ notice }) + '\n')
  return 0
}

function finishTree(dir, action, pending) {
  const rest = pending.filter((row) => !samePath(row.dir, dir))
  // remember the job BEFORE building — a killed build recovers on the next run
  writePending(rest.concat([{ action, dir }]))
  try {
    if (action === 'install' || action === 'rebuild') {
      console.log(`[pqterm] npm install w ${dir}`)
      runCmd(npmBin(), ['install'], dir)
    }
    if (action === 'build' || action === 'rebuild') {
      console.log(`[pqterm] przebudowuję ${dir}`)
      runCmd(npmBin(), ['run', 'build'], dir)
    }
    writePending(rest)
    return { pending: rest, ok: true }
  } catch (err) {
    console.error(`[pqterm] ${err instanceof Error ? err.message : err}`)
    return { pending: rest.concat([{ action, dir }]), ok: false }
  }
}

async function update() {
  const root = join(__dirname, '..')
  if (!isGitInstall(root)) return releaseUpdate()
  let url
  try {
    url = git(root, ['remote', 'get-url', 'origin'])
  } catch {
    console.error('[pqterm] to nie jest kopia git albo nie ma git w PATH')
    return 1
  }
  if (!originOk(url)) {
    console.error(`[pqterm] origin to nie jest github.com/xwaytheory/pqTERM (${url})`)
    return 1
  }
  let stable
  try {
    stable = stableRoot(root)
  } catch (err) {
    console.error('[pqterm]', err instanceof Error ? err.message : err)
    return 1
  }
  console.log('[pqterm] pobieram z GitHuba')
  try {
    git(root, ['fetch', 'origin', '+refs/heads/*:refs/remotes/origin/*', '--prune'])
  } catch (err) {
    console.error('[pqterm]', err instanceof Error ? err.message : err)
    return 1
  }
  let selected
  try {
    const listed = parseWorktrees(git(root, ['worktree', 'list', '--porcelain']))
    selected = selectWorktrees(listed, stable)
  } catch (err) {
    console.error('[pqterm]', err instanceof Error ? err.message : err)
    return 1
  }
  const single = selected.length <= 1
  const running = pqtermRunning()
  // ponytail: rebuild.txt jest współdzielony — wiersze obcych kopii zachowujemy
  // dla ich własnego update'a, worktreey tej kopii (main/dev/test) przetwarzamy,
  // resztę (stale ścieżki) wywalamy
  const foreign = []
  let pending = []
  const rows = readPending()
  for (const row of rows) {
    if (!inTree(stable, row.dir)) foreign.push(row)
    else if (selected.some((e) => samePath(e.path, row.dir))) pending.push(row)
  }
  if (pending.length + foreign.length !== rows.length) writePending(foreign.concat(pending))
  let failed = false
  let locked = false
  const queued = []

  for (const entry of selected) {
    const label = `${entry.path} (${entry.branch || 'detached'})`
    if (entry.action === 'skip') {
      console.log(`[pqterm] ${label} — pomijam: ${entry.reason}`)
      continue
    }
    let plan
    try {
      plan = planFastForward(entry, inspect(entry))
    } catch (err) {
      console.error(`[pqterm] ${label} — ${err instanceof Error ? err.message : err}`)
      failed = true
      continue
    }
    const appRoot = single || samePath(entry.path, stable)
    const remembered = pending.find((row) => samePath(row.dir, entry.path))
    if (plan.action !== 'ff') {
      if (remembered) {
        if (running) {
          console.log(`[pqterm] ${label} — pomijam: zamknij pqTERM i uruchom jeszcze raz (została przebudowa)`)
          locked = true
        } else {
          const act = remembered.action === 'install' && appRoot ? 'rebuild' : remembered.action
          queued.push({ dir: entry.path, action: act })
        }
      } else console.log(`[pqterm] ${label} — ${plan.reason}`)
      continue
    }
    let files = []
    try {
      files = changedFiles(entry.path, entry.branch)
    } catch (err) {
      console.error(`[pqterm] ${label} — ${err instanceof Error ? err.message : err}`)
      failed = true
      continue
    }
    let action = treeAction(files, appRoot)
    if (remembered?.action === 'install') action = appRoot ? 'rebuild' : 'install'
    else if (remembered?.action === 'rebuild') action = 'rebuild'
    if (running && action !== 'git') {
      console.log(`[pqterm] ${label} — pomijam: zamknij pqTERM i uruchom jeszcze raz (trzeba przebudować)`)
      locked = true
      continue
    }
    try {
      git(entry.path, ['merge', '--ff-only', `origin/${entry.branch}`])
      console.log(`[pqterm] ${label} — dociągnięte ${plan.behind}`)
    } catch (err) {
      console.error(`[pqterm] ${label} — ${err instanceof Error ? err.message : err}`)
      failed = true
      continue
    }
    if (action !== 'git') queued.push({ dir: entry.path, action })
  }

  for (const job of queued) {
    const result = finishTree(job.dir, job.action, pending)
    pending = result.pending
    if (!result.ok) failed = true
  }
  if (foreign.length) writePending(foreign.concat(pending))
  if (failed) return 1
  if (locked) {
    console.log('[pqterm] część kopii czeka. Zamknij pqTERM i wpisz jeszcze raz: pqterm update')
    return 2
  }
  console.log('[pqterm] gotowe')
  return 0
}

async function main() {
  const arg = process.argv[2]
  if (arg === '--ensure-cmd') return ensureCmd()
  if (arg === '--check') return check()
  if (arg === 'update') return update()
  console.log('pqterm update   — pobiera main, dev i test z GitHuba i przebudowuje oficjalną kopię')
  return 0
}

module.exports = {
  originOk,
  parseWorktrees,
  selectWorktrees,
  planFastForward,
  wantsInstall,
  treeAction,
  noticeFromCounts,
  pathWithBin,
  shimBody,
  parsePending,
  formatPending,
  inTree,
  quoteForShell,
  versionParts,
  versionNewer,
  setupAsset,
  releaseNotice,
  PENDING_TEXT
}

if (require.main === module) {
  main().then(
    (code) => process.exit(code),
    (err) => {
      console.error(`[pqterm] ${err instanceof Error ? err.message : err}`)
      process.exit(1)
    }
  )
}
