import { useEffect, useState } from 'react'
import type { EngineAction, ProviderInfo } from '../../../shared/types'
import { isRawShell } from '../../../shared/types'
import EngineMark from './EngineMark'
import {
  cliUpdateAll,
  cliUpdateCheck,
  cliUpdateRetry,
  isTauriHost,
  onCliUpdate,
  type CliUpdateItem,
  type CliUpdateSnapshot,
  type CliUpdateStatus
} from '../lib/tauriBridge'

/**
 * Engine/auth/model switches. Sits in the Settings modal (tab "silniki"); no
 * modal chrome of its own. Global CLI updater + lifecycle buttons exist only in
 * the Tauri host — Electron keeps the exact old panel.
 */
export default function ProvidersPanel({
  providers,
  email
}: {
  providers: ProviderInfo[]
  email?: string
}) {
  const tauri = isTauriHost()
  const [snap, setSnap] = useState<CliUpdateSnapshot | null>(null)
  const [stopRunning, setStopRunning] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const [now, setNow] = useState(() => Date.now())

  useEffect(() => {
    if (!tauri) return
    return onCliUpdate((next) => setSnap(next))
  }, [tauri])

  const running = !!snap?.running
  // live second counter for checking/running rows
  useEffect(() => {
    setNow(Date.now())
    if (!running) return
    const t = window.setInterval(() => setNow(Date.now()), 500)
    return () => window.clearInterval(t)
  }, [running])

  const detected = providers.filter((p) => p.installed && !isRawShell(p.id)).length
  const authed = providers.filter((p) => p.detectedAuth && !isRawShell(p.id)).length
  const items = new Map((snap?.items ?? []).map((it) => [it.id, it]))
  const list = snap?.items ?? []
  const total = snap?.total ?? 0
  const done = snap?.done ?? 0
  const pct = total > 0 ? Math.round((done / total) * 100) : 0
  const count = (pred: (s: CliUpdateStatus) => boolean) =>
    list.filter((it) => pred(it.status)).length
  const nRunning = count((s) => s === 'checking' || s === 'running')
  const nUpdated = count((s) => s === 'updated')
  const nErrors = count((s) => s === 'failed')
  const nSkipped = count((s) => s === 'skippedManual' || s === 'upToDate')
  const nLocked = count((s) => s === 'lockedRunning')

  const check = () => {
    setErr(null)
    void cliUpdateCheck()
      .then(setSnap)
      .catch((e) => setErr(String(e?.message ?? e)))
  }
  const updateAll = () => {
    setErr(null)
    void cliUpdateAll({ stopRunning })
      .then(setSnap)
      .catch((e) => setErr(String(e?.message ?? e)))
  }
  const retry = (id: string) => {
    setErr(null)
    void cliUpdateRetry(id, stopRunning)
      .then(setSnap)
      .catch((e) => setErr(String(e?.message ?? e)))
  }
  const copy = (text: string) => {
    void window.pq.terminals.clipboardWrite(text)
  }

  return (
    <>
      <div className="sub">
        skan lokalnych CLI i plików auth. konto: <b>{email ?? '—'}</b>. zaznacz, których agentów
        chcesz widzieć w gridzie.
      </div>
      <div className="hint">
        engines {detected} installed · {authed} auth
      </div>
      <div className="modal-actions" style={{ marginTop: 0, marginBottom: 12, justifyContent: 'flex-start', flexWrap: 'wrap' }}>
        <button className="ghost" onClick={() => void window.pq.providers.scan()}>
          re-scan
        </button>
        {tauri ? (
          <>
            <button className="ghost" disabled={running} onClick={check}>
              Sprawdź wersje
            </button>
            <button className="ghost" disabled={running} onClick={updateAll}>
              Aktualizuj wszystkie
            </button>
            <label className="check" title="Zamyka okna działających CLI przed aktualizacją i wznawia je w tym samym wątku">
              <input
                type="checkbox"
                checked={stopRunning}
                onChange={(e) => setStopRunning(e.target.checked)}
              />
              Zatrzymaj otwarte i wznów po aktualizacji
            </label>
          </>
        ) : null}
      </div>
      {tauri && snap && total > 0 ? (
        <div className="cli-progress" aria-label="postęp aktualizacji CLI">
          <div className="cli-progress-head">
            <span className="cli-progress-title">
              {running ? 'Aktualizacja CLI w toku…' : 'Globalna aktualizacja CLI'}
            </span>
            <span className="cli-progress-count">
              {done}/{total} · {pct}%
            </span>
          </div>
          <div
            className={`cli-progress-track${running ? ' running' : ''}`}
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={total}
            aria-valuenow={done}
          >
            <div className="cli-progress-fill" style={{ width: `${pct}%` }} />
          </div>
          <div className="cli-progress-stats">
            <span className="cli-stat ok">zaktualizowane: {nUpdated}</span>
            <span className="cli-stat run">w toku: {nRunning}</span>
            <span className="cli-stat err">błędy: {nErrors}</span>
            <span className="cli-stat">pominięte: {nSkipped}</span>
            <span className="cli-stat warn">zablokowane: {nLocked}</span>
            {snap.current ? <span className="cli-stat current">{snap.current}</span> : null}
          </div>
        </div>
      ) : null}
      {tauri && err ? (
        <div className="hint" style={{ color: '#ff7b72', marginBottom: 8 }}>
          {err}
        </div>
      ) : null}
      {providers
        .filter((p) => !isRawShell(p.id))
        .map((p) => (
          <ProviderCard
            key={p.id}
            p={p}
            email={email}
            tauri={tauri}
            item={items.get(p.id)}
            now={now}
            onRetry={retry}
            onCopy={copy}
          />
        ))}
    </>
  )
}

const STATUS_LABEL: Record<CliUpdateStatus, string> = {
  pending: 'dostępna aktualizacja',
  checking: 'sprawdzam…',
  running: 'w toku…',
  updated: 'zaktualizowano',
  upToDate: 'aktualne',
  skippedManual: 'ręczna aktualizacja',
  lockedRunning: 'działa w oknie',
  failed: 'błąd'
}

const ACTION_LABEL: Record<EngineAction, string> = {
  install: 'instaluj',
  update: 'aktualizuj',
  uninstall: 'odinstaluj'
}

function statusClass(status: CliUpdateStatus): string {
  if (status === 'updated' || status === 'upToDate') return 'badge ok'
  if (status === 'lockedRunning' || status === 'skippedManual') return 'badge warn'
  if (status === 'failed') return 'badge err'
  if (status === 'checking' || status === 'running') return 'badge cli-running'
  return 'badge'
}

function versionPill(from?: string, to?: string): string | null {
  if (from && to && from !== to) return `v${from} → v${to}`
  if (to) return `v${to}`
  if (from) return `v${from}`
  return null
}

function ProviderCard({
  p,
  email,
  tauri,
  item,
  now,
  onRetry,
  onCopy
}: {
  p: ProviderInfo
  email?: string
  tauri: boolean
  item?: CliUpdateItem
  now: number
  onRetry: (id: string) => void
  onCopy: (text: string) => void
}) {
  const matched = email && p.matchedEmail && p.matchedEmail === email.toLowerCase()
  const [actionMsg, setActionMsg] = useState<string | null>(null)
  const versionFrom = item?.fromVersion
  const versionTo = item?.toVersion ?? item?.latestVersion
  const pill = versionPill(versionFrom, versionTo)
  const active = item && (item.status === 'checking' || item.status === 'running')
  const canRetry =
    item &&
    (item.status === 'failed' || item.status === 'lockedRunning' || item.status === 'pending')
  const canCopy = item && item.command && (item.status === 'skippedManual' || item.status === 'failed')
  const statusStyle =
    item?.status === 'failed'
      ? { color: '#ff7b72', borderColor: '#ff7b72' }
      : item?.status === 'skippedManual' || item?.status === 'lockedRunning'
        ? { color: '#e3b341', borderColor: '#e3b341' }
        : undefined
  const elapsedSec = active
    ? Math.max(0, Math.floor((now - (item.startedAt ?? now)) / 1000))
    : item?.elapsedMs !== undefined
      ? Math.max(0, Math.round(item.elapsedMs / 100) / 10)
      : null

  const runAction = (action: EngineAction) => {
    setActionMsg(null)
    void window.pq.engines
      .lifecycle(p.id, action)
      .then((r) => setActionMsg(r.message))
      .catch((e) => setActionMsg(String(e?.message ?? e)))
  }

  return (
    <div className={`prov${active ? ' cli-active' : ''}`}>
      <div className="prov-top">
        <button
          className={p.enabled ? 'switch on' : 'switch'}
          onClick={() => void window.pq.providers.setEnabled(p.id, !p.enabled)}
          aria-label="toggle"
        >
          <i />
        </button>
        <EngineMark id={p.id} name={p.name} color={p.color} logo={p.logo} icon={p.icon} mark={p.mark} size={34} />
        <div className="nm">
          <b style={{ color: p.color }}>{p.name}</b>
          <div className="hint" style={{ marginTop: 2 }}>
            {p.vendor} · {p.resolvedPath ?? p.command}
            {!tauri && versionFrom ? ` · v${versionFrom}` : ''}
            {!tauri && versionTo && versionTo !== versionFrom ? ` → v${versionTo}` : ''}
          </div>
        </div>
        {pill ? <span className="cli-version-pill">{pill}</span> : null}
        {p.installed ? <span className="badge ok">installed</span> : <span className="badge">missing</span>}
        {p.detectedAuth ? <span className="badge ok">auth</span> : <span className="badge warn">no auth</span>}
        {matched ? <span className="badge ok">email match</span> : null}
      </div>
      {tauri && active ? (
        <div className="cli-row-progress" role="progressbar" aria-label={`${p.name} w toku`}>
          <div className="cli-row-track">
            <i />
          </div>
        </div>
      ) : null}
      {tauri && item ? (
        <div className="cli-row-status">
          <span className={statusClass(item.status)} style={statusStyle}>
            {STATUS_LABEL[item.status]}
            {active && elapsedSec !== null ? ` ${elapsedSec} s` : ''}
          </span>
          {!active && elapsedSec !== null && item.status !== 'pending' ? (
            <span className="hint">{elapsedSec} s</span>
          ) : null}
          {item.reason ? <span className="cli-row-reason">{item.reason}</span> : null}
          {canRetry ? (
            <button className="ghost" style={{ padding: '2px 8px', fontSize: 11 }} onClick={() => onRetry(item.id)}>
              Retry
            </button>
          ) : null}
          {canCopy && item.command ? (
            <button
              className="ghost"
              style={{ padding: '2px 8px', fontSize: 11 }}
              onClick={() => onCopy(item.command ?? '')}
            >
              Kopiuj komendę
            </button>
          ) : null}
          {item.status === 'failed' && item.logTail && item.logTail !== item.reason ? (
            <details className="cli-error-log">
              <summary>log błędu</summary>
              <pre>{item.logTail}</pre>
            </details>
          ) : null}
          {item.status === 'failed' && item.command ? (
            <details className="cli-error-log">
              <summary>komenda</summary>
              <pre>{item.command}</pre>
            </details>
          ) : null}
        </div>
      ) : null}
      {tauri && p.actions.length > 0 ? (
        <div className="hint" style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 6, marginTop: 6 }}>
          {p.actions.map((action) => (
            <button
              key={action}
              className="ghost"
              style={{ padding: '2px 8px', fontSize: 11 }}
              onClick={() => runAction(action)}
              title={`Uruchom „${ACTION_LABEL[action]}” w osobnym oknie jako Administrator (UAC)`}
            >
              {ACTION_LABEL[action]}
            </button>
          ))}
          {actionMsg ? <span style={{ opacity: 0.85 }}>{actionMsg}</span> : null}
        </div>
      ) : null}
      {p.models.length > 0 && (
        <div className="models">
          {p.models.map((m) => (
            <label key={m.id} className="check">
              <input
                type="checkbox"
                checked={m.enabled}
                onChange={() => void window.pq.providers.setModel(p.id, m.id, !m.enabled)}
              />
              {m.name}
            </label>
          ))}
        </div>
      )}
    </div>
  )
}
