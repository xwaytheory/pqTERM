import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type PointerEvent as ReactPointerEvent
} from 'react'
import type { AppSnapshot, Workspace } from '../../../shared/types'
import {
  browser,
  type BrowserApproval,
  type BrowserBounds,
  type BrowserCandidate,
  type BrowserStatus
} from '../lib/tauriBridge'

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

function normalizeUrl(raw: string): string {
  const t = raw.trim()
  if (!t) return ''
  if (/^(https?:|about:)/i.test(t)) return t
  return `https://${t}`
}

const BROWSER_W_KEY = 'pq-browser-width'
const BROWSER_URL_KEY = 'pq-browser-url'
const BROWSER_W_DEFAULT = 380
const BROWSER_W_MIN = 300

function loadBrowserUrl(): string {
  try {
    const raw = localStorage.getItem(BROWSER_URL_KEY) ?? ''
    return /^(https?:|about:blank)/i.test(raw) ? raw : ''
  } catch {
    return ''
  }
}

function saveBrowserUrl(url: string): void {
  if (!/^(https?:|about:blank)/i.test(url)) return
  try {
    localStorage.setItem(BROWSER_URL_KEY, url)
  } catch {
    /* ignore unavailable localStorage */
  }
}

function clampBrowserWidth(w: number): number {
  const max = Math.max(BROWSER_W_MIN, Math.floor(window.innerWidth * 0.45))
  return Math.round(Math.min(max, Math.max(BROWSER_W_MIN, w)))
}

function loadBrowserWidth(): number {
  try {
    const raw = Number(localStorage.getItem(BROWSER_W_KEY))
    if (Number.isFinite(raw) && raw > 0) return clampBrowserWidth(raw)
  } catch {
    /* ignore unavailable localStorage */
  }
  return clampBrowserWidth(BROWSER_W_DEFAULT)
}

function saveBrowserWidth(w: number): void {
  try {
    localStorage.setItem(BROWSER_W_KEY, String(Math.round(w)))
  } catch {
    /* ignore unavailable localStorage */
  }
}

const QUICK_LINKS: { label: string; url: string }[] = [
  { label: 'AI Studio', url: 'https://aistudio.google.com/' },
  { label: 'ChatGPT', url: 'https://chatgpt.com/' },
  { label: 'Claude', url: 'https://claude.ai/' },
  { label: 'Gemini', url: 'https://gemini.google.com/' }
]

/**
 * CSS rect -> Tauri child-webview logical rect. The main WebView2 is zoomed via
 * `set_zoom` (ui.zoom), so `getBoundingClientRect()` returns CSS pixels in the
 * zoomed layout; logical = CSS × zoom. Without this the child lands at ~1/zoom
 * of the right panel (the 1.25 DPI glitch).
 */
function rectBounds(el: HTMLElement, zoom: number): BrowserBounds {
  const z = Number.isFinite(zoom) && zoom > 0 ? zoom : 1
  const r = el.getBoundingClientRect()
  return {
    x: Math.max(0, Math.round(r.left * z)),
    y: Math.max(0, Math.round(r.top * z)),
    width: Math.max(1, Math.round(r.width * z)),
    height: Math.max(1, Math.round(r.height * z))
  }
}

export default function BrowserPanel({
  modalOpen,
  zoom = 1,
  workspaces,
  onClose
}: {
  modalOpen: boolean
  zoom?: number
  workspaces: Workspace[]
  onClose: () => void
}) {
  const [status, setStatus] = useState<BrowserStatus | null>(null)
  const [mode, setMode] = useState<'embedded' | 'external'>('embedded')
  const [candidates, setCandidates] = useState<BrowserCandidate[]>([])
  const [externalKind, setExternalKind] = useState('')
  const [port, setPort] = useState('9222')
  const [url, setUrl] = useState('')
  const [error, setError] = useState('')
  const [note, setNote] = useState('')
  const [busy, setBusy] = useState(false)
  const [initDone, setInitDone] = useState(false)
  const [panelWidth, setPanelWidth] = useState(loadBrowserWidth)
  const [showDetails, setShowDetails] = useState(false)

  const dragRef = useRef<{ startX: number; startWidth: number; pointerId: number } | null>(null)
  const dockRef = useRef<HTMLDivElement>(null)
  const boundsRef = useRef<BrowserBounds | null>(null)
  const openedRef = useRef(false)
  const restoreUrlRef = useRef<string | null>(null)
  const busyRef = useRef(false)
  const modalRef = useRef(modalOpen)
  modalRef.current = modalOpen
  const zoomRef = useRef(zoom)
  zoomRef.current = zoom
  const modeRef = useRef(mode)
  modeRef.current = mode
  const urlRef = useRef(url)
  urlRef.current = url
  busyRef.current = busy

  const openEmbedded = useCallback(async (b: BrowserBounds | null, navigateUrl?: string) => {
    if (!b || b.width < 2 || b.height < 2) return
    setBusy(true)
    setError('')
    try {
      await browser.openEmbedded(navigateUrl ?? null, b)
      await browser.setBounds(b)
      const hidden = modalRef.current
      await browser.setVisible(!hidden)
      const s = await browser.status()
      setStatus(s)
      if (s.url && s.url !== 'about:blank') setUrl(s.url)
    } catch (e) {
      setError(errText(e))
      openedRef.current = false
    } finally {
      setBusy(false)
    }
  }, [])

  useEffect(() => {
    const onWinResize = (): void => setPanelWidth((w) => clampBrowserWidth(w))
    window.addEventListener('resize', onWinResize)
    return () => window.removeEventListener('resize', onWinResize)
  }, [])

  function onResizePointerDown(e: ReactPointerEvent<HTMLDivElement>): void {
    if (e.button !== 0) return
    e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    const asideWidth = dockRef.current?.parentElement?.getBoundingClientRect().width
    dragRef.current = {
      startX: e.clientX,
      startWidth: Math.round(asideWidth || panelWidth),
      pointerId: e.pointerId
    }
    document.body.classList.add('browser-resizing')
  }

  function onResizePointerMove(e: ReactPointerEvent<HTMLDivElement>): void {
    const d = dragRef.current
    if (!d || e.pointerId !== d.pointerId) return
    setPanelWidth(clampBrowserWidth(d.startWidth + (d.startX - e.clientX)))
  }

  function onResizePointerUp(e: ReactPointerEvent<HTMLDivElement>): void {
    const d = dragRef.current
    if (!d || e.pointerId !== d.pointerId) return
    dragRef.current = null
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId)
    }
    document.body.classList.remove('browser-resizing')
    setPanelWidth((w) => {
      const clamped = clampBrowserWidth(w)
      saveBrowserWidth(clamped)
      return clamped
    })
  }

  function resetBrowserWidth(): void {
    setPanelWidth(() => {
      const w = clampBrowserWidth(BROWSER_W_DEFAULT)
      saveBrowserWidth(w)
      return w
    })
  }

  useEffect(() => {
    let cancelled = false
    void browser
      .status()
      .then((s) => {
        if (cancelled) return
        setStatus(s)
        if (s.backend === 'cdp') {
          setMode('external')
          modeRef.current = 'external'
        }
        if (s.url && s.url !== 'about:blank') {
          setUrl(s.url)
        } else {
          const saved = loadBrowserUrl()
          if (saved) {
            setUrl(saved)
            restoreUrlRef.current = saved
          }
        }
        setInitDone(true)
      })
      .catch((e) => {
        if (!cancelled) {
          setError(errText(e))
          setInitDone(true)
        }
      })
    void browser
      .detectExternal()
      .then((list) => {
        if (cancelled) return
        setCandidates(list)
        if (list[0]) setExternalKind((cur) => cur || list[0].kind)
      })
      .catch(() => {})
    const off = browser.onChange((p) => {
      setStatus(p.status)
      if (p.status.backend === 'cdp') setMode('external')
      if (p.status.url && p.status.url !== 'about:blank') setUrl(p.status.url)
    })
    return () => {
      cancelled = true
      off()
      void browser.setVisible(false).catch(() => {})
    }
  }, [])

  useEffect(() => {
    if (url.trim()) saveBrowserUrl(url.trim())
  }, [url])

  // Details change the dock height: reschedule native WebView2 bounds after layout.
  useEffect(() => {
    const id = window.requestAnimationFrame(() => window.dispatchEvent(new Event('resize')))
    return () => window.cancelAnimationFrame(id)
  }, [showDetails])

  useEffect(() => {
    if (!initDone) return
    const el = dockRef.current
    if (!el) return
    if (modeRef.current !== 'embedded') return
    const push = (): void => {
      const b = rectBounds(el, zoomRef.current)
      boundsRef.current = b
      if (b.width < 2 || b.height < 2) return
      if (openedRef.current) {
        void browser.setBounds(b).catch(() => {})
        return
      }
      openedRef.current = true
      const restoreUrl = restoreUrlRef.current ?? undefined
      restoreUrlRef.current = null
      void openEmbedded(b, restoreUrl)
    }
    const ro = new ResizeObserver(push)
    ro.observe(el)
    window.addEventListener('resize', push)
    push()
    return () => {
      ro.disconnect()
      window.removeEventListener('resize', push)
    }
  }, [openEmbedded, initDone, zoom])

  // Native child HWND is always above DOM: hide it under any modal, in
  // external mode, or when the panel is collapsed.
  useEffect(() => {
    const b = boundsRef.current
    if (modalOpen) {
      void browser.setVisible(false).catch(() => {})
      return
    }
    if (mode !== 'embedded') {
      void browser.setVisible(false).catch(() => {})
      return
    }
    if (!b) return
    if (status?.backend === 'embedded' || status?.embeddedOpen) {
      void browser
        .setBounds(b)
        .then(() => browser.setVisible(true))
        .catch(() => {})
    }
  }, [modalOpen, mode, status?.backend, status?.embeddedOpen, zoom])

  async function selectMode(next: 'embedded' | 'external'): Promise<void> {
    setMode(next)
    setError('')
    setNote('')
    if (next === 'embedded') {
      openedRef.current = true
      await openEmbedded(
        boundsRef.current ?? (dockRef.current ? rectBounds(dockRef.current, zoomRef.current) : null),
        url.trim() ? normalizeUrl(url) : undefined
      )
    } else {
      await browser.setVisible(false).catch(() => {})
    }
  }

  async function goQuick(target: string): Promise<void> {
    setError('')
    setUrl(target)
    try {
      await browser.nav('go', target)
    } catch (err) {
      setError(errText(err))
    }
  }

  async function submitUrl(e: FormEvent): Promise<void> {
    e.preventDefault()
    const target = normalizeUrl(url)
    if (!target) return
    setError('')
    try {
      await browser.nav('go', target)
      setUrl(target)
    } catch (err) {
      setError(errText(err))
    }
  }

  async function navAction(action: 'back' | 'forward' | 'reload'): Promise<void> {
    setError('')
    try {
      await browser.nav(action)
    } catch (err) {
      setError(errText(err))
    }
  }

  async function launchExternal(): Promise<void> {
    if (!externalKind) return
    const p = Math.max(1, Number(port) || 9222)
    setBusy(true)
    setError('')
    setNote('')
    try {
      await browser.launchExternal(externalKind, p)
      setNote(`Uruchomiono ${externalKind} na porcie ${p} — po starcie kliknij „Połącz CDP”.`)
    } catch (err) {
      setError(errText(err))
    } finally {
      setBusy(false)
    }
  }

  async function connectExternal(): Promise<void> {
    const p = Math.max(1, Number(port) || 9222)
    setBusy(true)
    setError('')
    setNote('')
    try {
      const s = await browser.connectCdp(p)
      setStatus(s)
      setMode('external')
      await browser.setVisible(false).catch(() => {})
    } catch (err) {
      setError(errText(err))
    } finally {
      setBusy(false)
    }
  }

  async function disconnectExternal(): Promise<void> {
    setError('')
    try {
      await browser.disconnect()
      setStatus(await browser.status())
    } catch (err) {
      setError(errText(err))
    }
  }

  async function stopAll(): Promise<void> {
    try {
      const s = await browser.emergencyStop(true)
      setStatus(s)
      setNote('STOP: dostęp przeglądarki dla wszystkich CLI zatrzymany.')
    } catch (err) {
      setError(errText(err))
    }
  }

  async function resumeAll(): Promise<void> {
    try {
      const s = await browser.emergencyStop(false)
      setStatus(s)
      setNote('Dostęp wznowiony.')
    } catch (err) {
      setError(errText(err))
    }
  }

  async function unlock(): Promise<void> {
    try {
      await browser.unlock()
      setStatus(await browser.status())
    } catch (err) {
      setError(errText(err))
    }
  }

  const connected = !!status?.connected
  const backend = status?.backend ?? null
  const embeddedActive = mode === 'embedded' && backend === 'embedded'
  const emergency = !!status?.lock?.emergency_stop
  const holder = status?.lock?.holder ?? ''
  const profileDir = status?.profileDir ?? ''
  const holderLabel = (() => {
    if (!holder) return ''
    let idx = 0
    for (const w of workspaces) {
      for (const p of w.panes) {
        idx += 1
        if (p.id === holder) {
          const name = p.title?.trim() || p.engine || 'okno CLI'
          return `${idx} · ${name}`
        }
      }
    }
    return 'inne okno CLI'
  })()
  const quickRow = (
    <div className="browser-quick browser-quickrow" role="group" aria-label="szybkie skróty">
      <div className="browser-quick-links">
        {QUICK_LINKS.map((l) => (
          <button
            key={l.label}
            type="button"
            className="ghost nodrag"
            disabled={busy}
            title={l.url}
            onClick={() => void goQuick(l.url)}
          >
            {l.label}
          </button>
        ))}
      </div>
      <div className="browser-quick-actions">
        <button
          type="button"
          className="ghost browser-details-toggle nodrag"
          aria-expanded={showDetails}
          title="Pokaż techniczne szczegóły przeglądarki"
          onClick={() => setShowDetails((v) => !v)}
        >
          {showDetails ? '▾ Szczegóły' : '▸ Szczegóły'}
        </button>
        <button
          type="button"
          className="browser-stop nodrag"
          title="Natychmiast odcina dostęp wszystkich CLI do przeglądarki (do czasu kliknięcia Wznów)"
          onClick={() => void stopAll()}
        >
          STOP
        </button>
      </div>
    </div>
  )

  return (
    <aside
      className="browser-panel"
      style={{ width: `${panelWidth}px` }}
      aria-label="Panel przeglądarki"
    >
      <div
        className="browser-resize-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label="Zmień szerokość panelu przeglądarki"
        aria-valuemin={BROWSER_W_MIN}
        aria-valuenow={panelWidth}
        title="Przeciągnij, aby zmienić szerokość (dwuklik = reset)"
        onPointerDown={onResizePointerDown}
        onPointerMove={onResizePointerMove}
        onPointerUp={onResizePointerUp}
        onPointerCancel={onResizePointerUp}
        onDoubleClick={resetBrowserWidth}
      />
      <div className="browser-head">
        <span className="browser-title">Przeglądarka</span>
        <span className={`browser-state${emergency ? ' stop' : connected ? ' on' : ''}`}>
          {emergency ? 'Zatrzymana' : connected ? 'Połączona' : 'Rozłączona'}
        </span>
        <button className="iconx" title="zamknij panel" onClick={onClose}>
          ✕
        </button>
      </div>

      <div className="browser-modes" role="tablist" aria-label="tryb przeglądarki">
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'embedded'}
          className={mode === 'embedded' ? 'on' : ''}
          disabled={busy}
          onClick={() => void selectMode('embedded')}
        >
          Wbudowana (WebView2)
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'external'}
          className={mode === 'external' ? 'on' : ''}
          disabled={busy}
          onClick={() => void selectMode('external')}
        >
          Zewnętrzna (Helium/Chrome/Edge)
        </button>
      </div>

      {mode === 'embedded' ? (
        <>
          <form className="browser-nav" onSubmit={(e) => void submitUrl(e)}>
            <button
              type="button"
              className="ghost"
              title="wstecz"
              disabled={backend !== 'embedded'}
              onClick={() => void navAction('back')}
            >
              ←
            </button>
            <button
              type="button"
              className="ghost"
              title="naprzód"
              disabled={backend !== 'embedded'}
              onClick={() => void navAction('forward')}
            >
              →
            </button>
            <button
              type="button"
              className="ghost"
              title="odśwież"
              disabled={backend !== 'embedded'}
              onClick={() => void navAction('reload')}
            >
              ⟳
            </button>
            <input
              type="text"
              className="browser-url"
              placeholder="https://…"
              aria-label="adres"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
            />
          </form>
          {quickRow}
          {embeddedActive && status?.title ? (
            <div className="browser-page" title={status.url}>
              {status.title} {status.url ? `· ${status.url}` : ''}
            </div>
          ) : null}
        </>
      ) : (
        <div className="browser-external">
          {quickRow}
          <label className="browser-field">
            <span>Przeglądarka</span>
            <select
              value={externalKind}
              onChange={(e) => setExternalKind(e.target.value)}
              disabled={!candidates.length}
            >
              {candidates.length ? (
                candidates.map((c) => (
                  <option key={c.kind} value={c.kind}>
                    {c.label}
                  </option>
                ))
              ) : (
                <option value="">brak wykrytych przeglądarek</option>
              )}
            </select>
          </label>
          <label className="browser-field">
            <span>Port CDP</span>
            <input
              type="number"
              min={1}
              max={65535}
              value={port}
              onChange={(e) => setPort(e.target.value)}
            />
          </label>
          <div className="browser-actions">
            <button
              type="button"
              className="ghost"
              disabled={busy || !externalKind}
              onClick={() => void launchExternal()}
            >
              Uruchom
            </button>
            <button
              type="button"
              className="ghost"
              disabled={busy}
              onClick={() => void connectExternal()}
            >
              Połącz CDP
            </button>
            {backend === 'cdp' ? (
              <button type="button" className="ghost" onClick={() => void disconnectExternal()}>
                Rozłącz
              </button>
            ) : null}
          </div>
        </div>
      )}

      {showDetails ? (
        <div className="browser-details">
          <div className="browser-info">
            {mode === 'embedded' ? (
              <>
                Silnik: WebView2. Wbudowana WebView2 działa w procesie bez portu debugowania, z
                izolowanym profilem <code>browser-webview-profile</code> i bez IPC. Logowanie Google
                może być zablokowane w WebView2 — wtedy przełącz na tryb Zewnętrzna.
              </>
            ) : (
              <>
                Silnik: CDP (zewnętrzna przeglądarka). Zewnętrzny Chromium z osobnym profilem{' '}
                <code>browser-cdp-profile</code> i portem CDP (tylko localhost).
              </>
            )}
          </div>
          {profileDir ? (
            <div className="browser-profile" title={profileDir}>
              profil: <code>{profileDir}</code>
            </div>
          ) : null}
          <div className="browser-info">
            <strong>Odblokuj</strong> zwalnia przeglądarkę, gdy okno CLI ją trzyma. <strong>STOP</strong>{' '}
            natychmiast odcina dostęp wszystkim CLI do czasu kliknięcia <strong>Wznów</strong>.
          </div>
        </div>
      ) : null}

      {emergency ? (
        <div className="browser-paused" role="status">
          <span>Dostęp CLI wstrzymany</span>
          <button type="button" className="ghost" title="Ponownie pozwala CLI korzystać z przeglądarki" onClick={() => void resumeAll()}>
            Wznów
          </button>
        </div>
      ) : null}

      {holder ? (
        <div className="browser-row">
          <span className="browser-holder" title={holderLabel}>
            Używana przez: <strong>{holderLabel}</strong>
          </span>
          <button
            type="button"
            className="ghost"
            title="Zwalnia przeglądarkę, jeśli to okno CLI utknęło i blokuje ją innym"
            onClick={() => void unlock()}
          >
            Odblokuj
          </button>
        </div>
      ) : null}

      {error ? <div className="browser-error" role="alert">{error}</div> : null}
      {note ? <div className="browser-note" role="status">{note}</div> : null}

      <div ref={dockRef} className="browser-dock">
        {mode === 'embedded' ? (
          embeddedActive ? (
            <span className="browser-dock-hint">WebView2 zajmuje ten obszar (natywne HWND).</span>
          ) : (
            <span className="browser-dock-hint">{busy ? 'Otwieram wbudowaną WebView2…' : 'Wbudowana przeglądarka nie jest otwarta.'}</span>
          )
        ) : (
          <span className="browser-dock-hint">
            Tryb zewnętrzny: strona jest w osobnym oknie Helium/Chrome/Edge. Podłącz CDP powyżej, aby
            sterować nią z CLI.
          </span>
        )}
      </div>
    </aside>
  )
}

/** Ask-approval bar: works even when BrowserPanel is closed. */
export function BrowserApprovalBar({ snap }: { snap: AppSnapshot }) {
  const [approval, setApproval] = useState<BrowserApproval | null>(null)
  const [left, setLeft] = useState(60)

  useEffect(() => {
    return browser.onApproval((a) => {
      setApproval(a)
      setLeft(Math.max(1, Math.ceil((a.timeoutMs || 60000) / 1000)))
    })
  }, [])

  useEffect(() => {
    if (!approval) return
    const t = window.setInterval(() => {
      setLeft((v) => {
        if (v <= 1) {
          window.clearInterval(t)
          setApproval(null)
          return 0
        }
        return v - 1
      })
    }, 1000)
    return () => window.clearInterval(t)
  }, [approval])

  if (!approval) return null
  const pane = snap.workspaces.flatMap((w) => w.panes.map((p) => ({ w, p }))).find((x) => x.p.id === approval.paneId)
  const paneLabel = pane
    ? `${pane.p.title}${pane.p.engine ? ` (${pane.p.engine})` : ''} — ${pane.w.title}`
    : approval.paneId
  const argsText = (() => {
    try {
      const entries = Object.entries(approval.args ?? {}).filter(([, v]) => v !== null && v !== undefined && v !== '')
      return entries.map(([k, v]) => `${k}: ${typeof v === 'string' ? v : JSON.stringify(v)}`).join(' · ')
    } catch {
      return ''
    }
  })()

  async function decide(allow: boolean): Promise<void> {
    const id = approval?.id
    if (!id) return
    setApproval(null)
    try {
      await browser.resolveApproval(id, allow)
    } catch (e) {
      console.error('[pqTERM] resolve approval failed:', e)
    }
  }

  return (
    <div className="browser-approval" role="alertdialog" aria-label="Zgoda Ask na akcję przeglądarki">
      <div className="browser-approval-text">
        <strong>Ask:</strong> okno <span>{paneLabel}</span> prosi o akcję{' '}
        <code>{approval.action}</code>
        {argsText ? (
          <>
            {' '}
            → <code>{argsText}</code>
          </>
        ) : null}
      </div>
      <div className="browser-approval-meta">wygasa za {left} s</div>
      <button type="button" className="browser-allow" onClick={() => void decide(true)}>
        Zezwól
      </button>
      <button type="button" className="ghost" onClick={() => void decide(false)}>
        Odrzuć
      </button>
    </div>
  )
}
