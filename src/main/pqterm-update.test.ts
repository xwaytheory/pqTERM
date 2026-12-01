import { test } from 'node:test'
import assert from 'node:assert/strict'
import { join, resolve } from 'node:path'
import {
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
  versionNewer,
  setupAsset,
  releaseNotice
} from '../../scripts/pqterm-update.cjs'

const root = resolve('pqterm-root')
const dev = join(root, 'instances', 'dev')
const testWt = join(root, 'instances', 'test')
const wip = join(root, 'instances', 'wip')
const feat = join(root, 'instances', 'feat', 'engine-lifecycle')

test('origin accepts only this GitHub repo', () => {
  assert.equal(originOk('https://github.com/xwaytheory/pqTERM.git'), true)
  assert.equal(originOk('git@github.com:xwaytheory/pqTERM.git'), true)
  assert.equal(originOk('https://github.com/other/pqTERM.git'), false)
})

test('a spaced npm path is quoted for the shell, bare names stay bare', () => {
  assert.equal(quoteForShell('C:\\Program Files\\nodejs\\npm.cmd'), '"C:\\Program Files\\nodejs\\npm.cmd"')
  assert.equal(quoteForShell('npm.cmd'), 'npm.cmd')
  assert.equal(quoteForShell('C:\\Users\\ad min\\AppData\\Roaming\\npm\\npm.cmd'), '"C:\\Users\\ad min\\AppData\\Roaming\\npm\\npm.cmd"')
})

test('worktree list keeps main, dev and test and leaves wip and feat', () => {
  const text = [
    `worktree ${root}`,
    'HEAD abc',
    'branch refs/heads/main',
    '',
    `worktree ${dev}`,
    'HEAD def',
    'branch refs/heads/dev',
    '',
    `worktree ${testWt}`,
    'HEAD ghi',
    'branch refs/heads/test',
    '',
    `worktree ${wip}`,
    'HEAD jkl',
    'branch refs/heads/main',
    '',
    `worktree ${feat}`,
    'HEAD mno',
    'branch refs/heads/feat/engine-lifecycle',
    ''
  ].join('\n')
  const picked = selectWorktrees(parseWorktrees(text), root)
  assert.deepEqual(picked.map((wt) => wt.action), ['ff', 'ff', 'ff', 'skip', 'skip'])
  assert.match(picked[3].reason, /poza main/)
})

test('a single clone updates whatever branch it is on', () => {
  const picked = selectWorktrees([{ path: root, branch: 'main' }], root)
  assert.equal(picked[0].action, 'ff')
})

test('fast-forward only when GitHub is strictly ahead and the tree is clean', () => {
  const entry = { path: root, branch: 'main', action: 'ff', reason: '' }
  const clean = { dirty: false, hasUpstream: true, ahead: 0, behind: 0 }
  assert.equal(planFastForward(entry, { ...clean, behind: 4 }).action, 'ff')
  assert.equal(planFastForward(entry, { ...clean, dirty: true, behind: 4 }).action, 'skip')
  assert.equal(planFastForward(entry, { ...clean, ahead: 1, behind: 2 }).reason, 'historie się rozjechały')
  assert.equal(planFastForward(entry, { ...clean, ahead: 3 }).reason, 'lokalnie nowsze niż GitHub')
  assert.equal(planFastForward(entry, clean).reason, 'aktualne')
  assert.equal(planFastForward(entry, { ...clean, hasUpstream: false, behind: 1 }).action, 'skip')
})

test('install follows the root lockfile, build follows the official tree', () => {
  assert.equal(wantsInstall(['src/main/index.ts']), false)
  assert.equal(wantsInstall(['package-lock.json']), true)
  assert.equal(treeAction(['src/main/index.ts'], true), 'build')
  assert.equal(treeAction(['src/main/index.ts'], false), 'git')
  assert.equal(treeAction(['package.json'], false), 'install')
  assert.equal(treeAction(['package.json'], true), 'rebuild')
  assert.equal(treeAction(['package-lock.json'], true), 'rebuild')
})

test('launch notice names the command only when a fast-forward exists', () => {
  const behind = noticeFromCounts({
    ahead: 0, behind: 2, branch: 'main', version: '1.3.11', remoteVersion: '1.3.11'
  })
  assert.match(behind.text, /2 nowszych commitów/)
  assert.match(behind.text, /pqterm update/)
  const release = noticeFromCounts({
    ahead: 0, behind: 1, branch: 'main', version: '1.3.11', remoteVersion: '1.3.12'
  })
  assert.match(release.text, /1\.3\.12/)
  assert.equal(noticeFromCounts({
    ahead: 2, behind: 0, branch: 'dev', version: '1.3.11', remoteVersion: '1.3.11'
  }), null)
  assert.match(noticeFromCounts({
    ahead: 1, behind: 1, branch: 'main', version: '1.3.11', remoteVersion: '1.3.11'
  }).text, /rozjechała się/)
})

test('PATH gains the shim directory once', () => {
  assert.equal(pathWithBin('', 'C:\\bin'), 'C:\\bin')
  assert.equal(pathWithBin('C:\\Windows', 'C:\\bin'), 'C:\\Windows;C:\\bin')
  assert.equal(pathWithBin('C:\\bin', 'c:\\bin'), 'C:\\bin')
  assert.match(shimBody('C:\\node.exe', 'C:\\pq\\scripts\\pqterm-update.cjs'), /pqterm-update\.cjs/)
})

test('a failed rebuild is remembered as one row', () => {
  const text = formatPending([{ action: 'build', dir: root }])
  assert.deepEqual(parsePending(text), [{ action: 'build', dir: root }])
  assert.deepEqual(parsePending(formatPending([{ action: 'rebuild', dir: root }])), [{ action: 'rebuild', dir: root }])
  assert.deepEqual(parsePending('nope\n'), [])
})

test('pending rows only count inside this install tree', () => {
  assert.equal(inTree(root, join(root, 'instances', 'dev')), true)
  assert.equal(inTree(root, root), true)
  assert.equal(inTree(root, join(root, '..', 'other-pqTERM')), false)
  assert.equal(inTree(root, 'C:\\Users\\pq\\AppData\\Local\\Temp\\pq-sandbox'), false)
})

test('release versions compare numerically, not as text', () => {
  assert.equal(versionNewer('1.9.10', '1.9.9'), true)
  assert.equal(versionNewer('1.9.3', '1.9.2'), true)
  assert.equal(versionNewer('2.0.0', '1.99.99'), true)
  assert.equal(versionNewer('1.9.2', '1.9.2'), false)
  assert.equal(versionNewer('1.9.2', '1.9.10'), false)
  assert.equal(versionNewer('v1.9.3', '1.9.2'), true)
})

test('only the NSIS setup asset from a release is offered', () => {
  const release = {
    tag_name: 'v1.9.4',
    assets: [
      { name: 'pqTERM-Setup-1.9.4.exe.blockmap', browser_download_url: 'https://x/blockmap' },
      { name: 'pqTERM-Setup-1.9.4.exe', browser_download_url: 'https://x/setup' },
      { name: 'pq 1.9.4.msi', browser_download_url: 'https://x/msi' }
    ]
  }
  assert.deepEqual(setupAsset(release), {
    version: '1.9.4',
    name: 'pqTERM-Setup-1.9.4.exe',
    url: 'https://x/setup'
  })
  assert.equal(setupAsset({ tag_name: 'v1.9.4', assets: [] }), null)
  assert.equal(setupAsset({ assets: [{ name: 'pqTERM-Setup-1.9.4.exe', browser_download_url: 'http://x' }] }), null)
})

test('a client install is told to run pqterm update only when GitHub is newer', () => {
  assert.equal(releaseNotice('1.9.3', '1.9.3'), null)
  assert.equal(releaseNotice('1.9.3', '1.9.2'), null)
  const notice = releaseNotice('1.9.3', '1.9.4')
  assert.match(notice.text, /1\.9\.4/)
  assert.match(notice.text, /pqterm update/)
  assert.equal(releaseNotice('', '1.9.4'), null)
})

test('without node.exe the shim runs pqterm.exe as node', () => {
  const shim = shimBody('C:\pq\pqterm.exe', 'C:\pq\scripts\pqterm-update.cjs', true)
  assert.match(shim, /set ELECTRON_RUN_AS_NODE=1/)
  assert.match(shim, /pqterm\.exe/)
  assert.doesNotMatch(shimBody('C:\node.exe', 'C:\pq\scripts\pqterm-update.cjs'), /ELECTRON_RUN_AS_NODE/)
})
