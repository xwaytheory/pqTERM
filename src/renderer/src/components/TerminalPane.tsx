import {
  memo,
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent
} from 'react'
import { createPortal } from 'react-dom'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import { WebLinksAddon } from '@xterm/addon-web-links'
import {
  ACTIVITY_LABELS,
  clipTitle,
  FONT_STACKS,
  isDefaultPaneTitle,
  isRawShell,
  parseGridIntent,
  type AgentMode,
  type BrowserAccess,
  type CursorStyleId,
  type EngineId,
  type EngineAction,
  type EngineUsage,
  type FontId,
  type PaneArea,
  type PaneActivity,
  type PaneState,
  type ProviderInfo
} from '../../../shared/types'
import { areaStyle } from '../../../shared/grid'
import { paneUnderMin } from '../../../shared/term-geometry'
import { formatDroppedPaths, pathShellForPane, quotePath } from '../lib/dropPaths'
import {
  brainBuildAutoReport,
  brainReset,
  brainSendText,
  brainState,
  brainStop,
  browser,
  onBrainChange,
  onPaneQuota,
  onPaneSwitchResult,
  paneGetModePrompts,
  paneRepasteBrief,
  paneSendPrompt,
  paneSetMode,
  paneSetOrchestrator,
  type BrainChangeEvent,
  type PaneSwitchResultEvent
} from '../lib/tauriBridge'
import EngineMark from './EngineMark'
import EngineSwitchMenu from './EngineSwitchMenu'

const ACTION_LABEL: Record<EngineAction, string> = {
  install: 'Zainstaluj',
  update: 'Aktualizuj',
  uninstall: 'Odinstaluj'
}

/** 16px glyph inside the 24px footer hit area. */
function ActionIcon({ action }: { action: EngineAction }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {action === 'update' ? (
        <>
          <path d="M20 11a8 8 0 1 0-2.3 5.7" />
          <path d="M20 4v7h-7" />
        </>
      ) : action === 'uninstall' ? (
        <>
          <path d="M4 7h16" />
          <path d="M10 4h4" />
          <path d="M6 7l1 13h10l1-13" />
        </>
      ) : (
        <>
          <path d="M12 4v11" />
          <path d="M7 10l5 5 5-5" />
          <path d="M5 20h14" />
        </>
      )}
    </svg>
  )
}

/** 14px heart inside a 24px hit area. Outline = off, filled = on. */
function Heart({ filled }: { filled: boolean }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width="14"
      height="14"
      fill={filled ? 'currentColor' : 'none'}
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 20.5 4.9 13.6A4.9 4.9 0 0 1 12 6.9a4.9 4.9 0 0 1 7.1 6.7L12 20.5Z" />
    </svg>
  )
}

function resetLeft(ms?: number): string {
  if (!ms) return ''
  const d = ms - Date.now()
  if (d <= 0) return 'soon'
  const m = Math.round(d / 60000)
  if (m < 60) return `${m}m`
  const h = Math.round(m / 60)
  if (h < 48) return `${h}h`
  return `${Math.round(h / 24)}d`
}

function UsageChip({ usage }: { usage: EngineUsage }) {
  if (!usage.windows.length) return null
  return (
    <span className="usage">
      {usage.windows.slice(0, 2).map((w) => {
        const pct = Math.max(0, Math.min(100, Math.round(w.usedPct)))
        const filled = Math.round((pct / 100) * 7)
        const bar = '▮'.repeat(filled) + '▯'.repeat(7 - filled)
        const tone = pct >= 90 ? 'hot' : pct >= 70 ? 'warm' : 'ok'
        const left = resetLeft(w.resetAt)
        return (
          <span
            key={w.id}
            className={`uchip ${tone}`}
            title={`${usage.plan ? usage.plan + ' · ' : ''}${w.label} ${pct}% used${left ? ' · reset ' + left : ''}`}
          >
            <span className="ubar">{bar}</span>
            <span className="upct">{pct}%</span>
            <span className="ulbl">{w.label}</span>
          </span>
        )
      })}
    </span>
  )
}

function TerminalPane({
  pane,
  workspaceId,
  cwd,
  providers,
  focused,
  zoomed,
  renameNonce,
  usage,
  activity,
  focusRequest,
  index,
  area,
  fontId,
  fontSize,
  cursorStyle,
  cursorBlink,
  scrollback,
  favoriteEngines,
  onAdd,
  onClose,
  onFocus,
  onZoom,
  onDragStart
}: {
  pane: PaneState
  workspaceId: string
  cwd: string
  providers: ProviderInfo[]
  focused: boolean
  zoomed: boolean
  renameNonce: number
  usage?: EngineUsage
  activity?: PaneActivity
  focusRequest: number
  index: number
  area?: PaneArea
  fontId: FontId
  fontSize: number
  cursorStyle: CursorStyleId
  cursorBlink: boolean
  scrollback: number
  favoriteEngines: EngineId[]
  onAdd: () => void
  onClose: () => void
  onFocus: () => void
  onZoom: () => void
  onDragStart?: (paneId: string, e: PointerEvent<HTMLElement>) => void
}) {
  const host = useRef<HTMLDivElement>(null)
  const termRef = useRef<Terminal | null>(null)
  const fitRef = useRef<FitAddon | null>(null)
  const appliedFocusRequest = useRef(0)
  const spawned = useRef(false)
  const lineBuf = useRef('')
  // ConPTY resize-repaint does NOT erase the old frame — cells not covered by
  // the new repaint keep stale content (ghost/doubled TUI). Before the first
  // data after a real PTY resize we erase the viewport so the repaint lands
  // on a clean slate (same trick Windows Terminal does internally).
  const pendingClearRef = useRef(false)
  const lastSentSizeRef = useRef<{ c: number; r: number }>({ c: 0, r: 0 })
  // Pane is laid out below the geometry floor: the terminal keeps its last good
  // size, so what you would see is a bigger frame clipped by the pane border —
  // it reads as corruption. Blank it and say why instead.
  const [tooSmall, setTooSmall] = useState(false)
  const [dragOver, setDragOver] = useState(false)
  const [dropStatus, setDropStatus] = useState<string | null>(null)
  const [quota, setQuota] = useState<{ message: string } | null>(null)
  const [quotaNote, setQuotaNote] = useState('')
  const [switchAnchor, setSwitchAnchor] = useState<HTMLButtonElement | null>(null)
  const [busy, setBusy] = useState<Map<string, EngineAction>>(new Map())
  const [installError, setInstallError] = useState<string | null>(null)
  const [modeNote, setModeNote] = useState<{ text: string; mode?: AgentMode; file?: string } | null>(null)
  const [accessMenu, setAccessMenu] = useState<{ x: number; y: number } | null>(null)
  const [accessError, setAccessError] = useState<string | null>(null)
  const [browserNotice, setBrowserNotice] = useState<{ mode: string } | null>(null)
  const browserNoticeShownRef = useRef(false)
  const [brain, setBrain] = useState<BrainChangeEvent | null>(null)
  const [brainBusy, setBrainBusy] = useState(false)
  const [orchPendingGoal, setOrchPendingGoal] = useState(false)
  const [orchGoal, setOrchGoal] = useState('')
  const [orchAccessAsk, setOrchAccessAsk] = useState(false)
  const [brainReportOpen, setBrainReportOpen] = useState(false)
  const [brainReport, setBrainReport] = useState('')
  const [brainTurnEnded, setBrainTurnEnded] = useState(false)
  const [brainDismissed, setBrainDismissed] = useState('')
  // OpenCode behaviour: toggling BUILD/PLAN only switches the mode; the mode
  // prompt is bundled with the first user message sent through this bar.
  const [modePendingPrompt, setModePendingPrompt] = useState(false)
  const [modePendingInput, setModePendingInput] = useState('')
  const [switchResult, setSwitchResult] = useState<PaneSwitchResultEvent | null>(null)
  const inputRef = useRef<HTMLInputElement>(null)
  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState(pane.title)
  // The snapshot echo is async; a fast second click must not compute from the
  // same stale array (it would re-send the first patch and the heart would stick).
  const favoritesRef = useRef(favoriteEngines)
  useEffect(() => {
    favoritesRef.current = favoriteEngines
  }, [favoriteEngines])

  // Tauri-only: a quota signal shows a compact banner; the user decides to switch.
  useEffect(() => {
    setQuota(null)
    setQuotaNote('')
    setSwitchAnchor(null)
    setModeNote(null)
    if (!pane.engine || isRawShell(pane.engine)) return
    return onPaneQuota((p) => {
      if (p.paneId !== pane.id) return
      setQuota({ message: p.signal?.message ?? '' })
    })
  }, [pane.id, pane.engine])

  const paneMode: AgentMode = pane.mode === 'plan' ? 'plan' : 'build'
  const orchestratorOn = Boolean(pane.orchestrator)
  const brainRound = brain?.round ?? 0
  const brainMax = brain?.maxRounds ?? pane.orchestratorMaxRounds ?? 25
  const browserAccessNow = pane.browserAccess ?? 'off'
  const brainBrowserBlocked = browserAccessNow === 'off' || browserAccessNow === 'read-only'
  const prevActivityKindRef = useRef<string | undefined>(undefined)

  // Live WebOrch state: initial load per pane + `brain:changed` subscription.
  useEffect(() => {
    setBrain(null)
    setBrainReportOpen(false)
    setBrainReport('')
    setBrainTurnEnded(false)
    setBrainDismissed('')
    setOrchAccessAsk(false)
    prevActivityKindRef.current = undefined
    if (!pane.orchestrator) return
    let alive = true
    void brainState(pane.id)
      .then((st) => {
        if (alive) setBrain((cur) => cur ?? st)
      })
      .catch((err) => {
        if (alive) {
          setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
        }
      })
    return () => {
      alive = false
    }
  }, [pane.id, pane.orchestrator])

  useEffect(() => {
    return onBrainChange((ev) => {
      if (ev.paneId !== pane.id) return
      setBrain((cur) => ({ ...(cur ?? {}), ...ev }))
      setBrainDismissed('')
    })
  }, [pane.id])

  // Auto-proposal only: when CLI activity leaves `running`, highlight the
  // report button. Never sends anything without a user click.
  useEffect(() => {
    const kind = activity?.kind
    const prev = prevActivityKindRef.current
    prevActivityKindRef.current = kind
    if (!pane.orchestrator) {
      setBrainTurnEnded(false)
      return
    }
    if (kind === 'running') {
      setBrainTurnEnded(false)
      return
    }
    if (prev === 'running') setBrainTurnEnded(true)
  }, [activity?.kind, pane.orchestrator])

  async function setOrchestrator(enabled: boolean): Promise<void> {
    setAccessError(null)
    setBrainBusy(true)
    try {
      const res = await paneSetOrchestrator({
        workspaceId,
        paneId: pane.id,
        enabled
      })
      setBrain((cur) => ({ ...(cur ?? {}), ...res }))
      if (enabled) {
        setOrchPendingGoal(true)
      } else {
        setOrchPendingGoal(false)
        setOrchGoal('')
        setOrchAccessAsk(false)
      }
    } catch (err) {
      setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBrainBusy(false)
    }
  }

  function toggleOrchestrator(): void {
    if (pane.orchestrator) {
      void setOrchestrator(false)
      return
    }
    if (brainBrowserBlocked) {
      setAccessError(null)
      setOrchAccessAsk(true)
      return
    }
    void setOrchestrator(true)
  }

  async function confirmOrchAccess(access: 'full' | 'ask'): Promise<void> {
    setOrchAccessAsk(false)
    setAccessError(null)
    setBrainBusy(true)
    try {
      await browser.setAccess(workspaceId, pane.id, access)
      const res = await paneSetOrchestrator({
        workspaceId,
        paneId: pane.id,
        enabled: true
      })
      setBrain((cur) => ({ ...(cur ?? {}), ...res }))
      setOrchPendingGoal(true)
    } catch (err) {
      setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBrainBusy(false)
    }
  }

  function orchestratorContract(): string {
    const modeName = paneMode === 'plan' ? 'PLAN' : 'BUILD'
    return (
      `KONTRAKT WYKONAWCY WebOrchestrator (tryb ${modeName}, runda 0/${brainMax}): wykonujesz tylko jedno zadanie naraz z najnowszego znacznika [[NEXT_TASK]] od Mozgu i nie planujesz samowolnie dalszych krokow. ` +
      `Po kazdym zadaniu wysylasz zwiezly raport przez \`pqterm brain report\` i czekasz na kolejne polecenie. ` +
      `Na [[ASK_USER]] zatrzymujesz sie natychmiast i pokazujesz pytanie uzytkownikowi. Na [[DONE]] konczysz petle i podsumowujesz wynik. Nie czytasz ani nie wysylasz sekretow.`
    )
  }

  async function startOrchGoal(): Promise<void> {
    const goal = orchGoal.trim()
    if (!goal) return
    const ok = await pasteToCli(
      `${orchestratorContract()}\n\n---\n\n${goal}`,
      'nie udało się wysłać celu do PTY — sprawdź, czy CLI działa.'
    )
    if (ok) {
      setOrchPendingGoal(false)
      setOrchGoal('')
    }
  }

  function pasteToCli(text: string, failMsg: string): Promise<boolean> {
    setAccessError(null)
    return paneSendPrompt(pane.id, text)
      .then((ok) => {
        if (!ok) setAccessError(`WebOrch: ${failMsg}`)
        return ok
      })
      .catch((err) => {
        setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
        return false
      })
  }

  async function buildReport(): Promise<void> {
    setAccessError(null)
    setBrainBusy(true)
    try {
      const text = await brainBuildAutoReport(workspaceId, pane.id)
      setBrainReport(text)
      setBrainReportOpen(true)
    } catch (err) {
      setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBrainBusy(false)
    }
  }

  async function sendReport(): Promise<void> {
    const text = brainReport.trim()
    if (!text) return
    setAccessError(null)
    setBrainBusy(true)
    try {
      const res = await brainSendText({ workspaceId, paneId: pane.id, text })
      setBrain((cur) => ({
        ...(cur ?? {}),
        paneId: pane.id,
        round: res.round,
        maxRounds: res.maxRounds,
        paused: res.paused,
        lastDirectiveKind: res.directive,
        lastDirectivePayload: res.payload,
        decision: res.decision,
        site: res.site
      }))
      setBrainDismissed('')
      setBrainReportOpen(false)
      setBrainReport('')
      setBrainTurnEnded(false)
    } catch (err) {
      setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBrainBusy(false)
    }
  }

  async function resetBrainLoop(): Promise<void> {
    setAccessError(null)
    setBrainBusy(true)
    try {
      const st = await brainReset(pane.id)
      setBrain((cur) => ({ ...(cur ?? {}), ...st }))
      setBrainDismissed('')
      setBrainReportOpen(false)
      setBrainTurnEnded(false)
    } catch (err) {
      setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBrainBusy(false)
    }
  }

  async function stopBrainLoop(): Promise<void> {
    setAccessError(null)
    setBrainBusy(true)
    try {
      const st = await brainStop(pane.id)
      setBrain((cur) => ({ ...(cur ?? {}), ...st }))
    } catch (err) {
      setAccessError(`WebOrch: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBrainBusy(false)
    }
  }

  const stopReason =
    brain?.decision === 'stop_max_rounds'
      ? `Zatrzymano bezpiecznikiem rund (${brainRound}/${brainMax}) — kliknij Kontynuuj, aby iść dalej.`
      : brain?.decision === 'stop_repeated_error'
        ? 'Zatrzymano: AI Studio dało 2 identyczne błędy z rzędu — sprawdź CLI i kliknij Kontynuuj.'
        : brain?.decision === 'stop_paused'
          ? 'Zatrzymano: pętla wstrzymana (Stop).'
          : null
  const brainKind = brain?.lastDirectiveKind ?? ''
  const brainAwaitingUser = brainKind === 'ask_user'
  const brainPayload = brain?.lastDirectivePayload ?? ''
  const brainBannerKey = `${brainKind}:${brain?.decision ?? ''}:${brainRound}:${brainPayload}`
  const showDirectiveBanner =
    orchestratorOn && !stopReason && brainDismissed !== brainBannerKey &&
    (brainKind === 'next_task' || brainKind === 'ask_user' || brainKind === 'done')
  const showStopBanner = orchestratorOn && Boolean(stopReason) && brainDismissed !== brainBannerKey

  async function applyMode(mode: AgentMode, inject = false): Promise<void> {
    setModeNote(null)
    try {
      const res = await paneSetMode({ workspaceId, paneId: pane.id, mode, inject })
      if (res.ok && !inject) {
        setModePendingPrompt(true)
        return
      }
      if (!res.ok || !res.injected) {
        setModeNote({
          text: res.reason ?? 'Prompt nie został wstrzyknięty — zapisany do pliku.',
          mode,
          file: res.promptFile
        })
      }
    } catch (err) {
      setModeNote({ text: err instanceof Error ? err.message : String(err) })
    }
  }

  async function sendModeBundle(withInstruction: boolean): Promise<void> {
    const msg = modePendingInput.trim()
    if (!withInstruction && !msg) return
    setModeNote(null)
    try {
      const prompts = await paneGetModePrompts(workspaceId)
      const instruction = paneMode === 'plan' ? prompts.plan : prompts.build
      const text =
        withInstruction && msg
          ? `${instruction}\n\n---\n\n${msg}`
          : withInstruction
            ? instruction
            : msg
      const ok = await paneSendPrompt(pane.id, text)
      if (!ok) {
        setModeNote({
          text: 'Nie udało się wysłać wiadomości do PTY — sprawdź, czy CLI działa.',
          mode: paneMode
        })
        return
      }
      setModePendingPrompt(false)
      setModePendingInput('')
    } catch (err) {
      setModeNote({ text: err instanceof Error ? err.message : String(err) })
    }
  }

  const ACCESS_LABEL: Record<BrowserAccess, string> = {
    off: 'OFF',
    'read-only': 'Read',
    full: 'Full',
    ask: 'Ask'
  }

  function openAccessMenu(e: ReactMouseEvent<HTMLButtonElement>): void {
    e.stopPropagation()
    const r = e.currentTarget.getBoundingClientRect()
    setAccessError(null)
    setAccessMenu((cur) => (cur ? null : { x: r.left, y: r.bottom + 4 }))
  }

  async function pickAccess(access: BrowserAccess): Promise<void> {
    setAccessMenu(null)
    setAccessError(null)
    const previous = pane.browserAccess ?? 'off'
    try {
      await browser.setAccess(workspaceId, pane.id, access)
      if (
        !browserNoticeShownRef.current &&
        previous === 'off' &&
        access !== 'off' &&
        pane.engine &&
        !isRawShell(pane.engine)
      ) {
        browserNoticeShownRef.current = true
        setBrowserNotice({ mode: ACCESS_LABEL[access] })
      }
    } catch (err) {
      setAccessError(
        `Dostęp przeglądarki: ${err instanceof Error ? err.message : String(err)}`
      )
    }
  }

  // Close the access popover on outside click / Escape.
  useEffect(() => {
    if (!accessMenu) return
    const onDown = (e: Event) => {
      if ((e.target as HTMLElement | null)?.closest('.access-menu, .browser-access-btn')) return
      setAccessMenu(null)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setAccessMenu(null)
    }
    document.addEventListener('pointerdown', onDown, true)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('pointerdown', onDown, true)
      document.removeEventListener('keydown', onKey)
    }
  }, [accessMenu])

  // Engine/session switches in Plan mode: ask for the first message instead of
  // pasting a standalone Plan prompt.
  useEffect(() => {
    if (pane.mode === 'plan' && pane.engine && !isRawShell(pane.engine)) {
      setModePendingPrompt(true)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pane.engine, pane.sessionId])

  // Keyboard shortcut (Alt+P) or any other source changes pane.mode: show the
  // pending bar so the mode prompt is bundled with the next message.
  const prevModeRef = useRef(pane.mode)
  useEffect(() => {
    if (prevModeRef.current !== pane.mode) {
      prevModeRef.current = pane.mode
      setModePendingPrompt(true)
    }
  }, [pane.mode])

  // Clear the switch-result banner when the engine changes (a new switch emits
  // its own event right after the state update).
  useEffect(() => {
    setSwitchResult(null)
  }, [pane.engine])

  useEffect(() => {
    return onPaneSwitchResult((r) => {
      if (r.paneId !== pane.id) return
      setSwitchResult(r)
    })
  }, [pane.id])

  async function copyModePrompt(mode: AgentMode): Promise<void> {
    try {
      const prompts = await paneGetModePrompts(workspaceId)
      await window.pq.terminals.clipboardWrite(mode === 'plan' ? prompts.plan : prompts.build)
    } catch (err) {
      console.error('[pqTERM] copy mode prompt failed:', err)
    }
  }

  async function switchFromQuota(engine: EngineId, withContext: boolean): Promise<void> {
    setSwitchAnchor(null)
    try {
      const res = await window.pq.panes.switchEngine({
        workspaceId,
        paneId: pane.id,
        engine,
        withContext
      })
      if (!res.ok) setQuotaNote(`Nie zmieniono CLI: ${res.reason ?? 'nieznany błąd'}`)
      else {
        setQuota(null)
        setQuotaNote('')
      }
    } catch (error) {
      console.error('[pqTERM] engine switch failed', error)
      setQuotaNote('Nie udało się zmienić CLI.')
    }
  }

  const provider = providers.find((p) => p.id === pane.engine)
  const engineName = provider?.name ?? pane.engine ?? 'idle'

  /** PTY resize that arms a viewport erase before the ConPTY repaint lands. */
  function sendResize(c: number, r: number): void {
    const last = lastSentSizeRef.current
    if (last.c === c && last.r === r) return
    lastSentSizeRef.current = { c, r }
    pendingClearRef.current = true
    window.pq.terminals.resize(pane.id, c, r)
  }

  useEffect(() => {
    spawned.current = false
    if (!pane.engine || !host.current) {
      termRef.current?.dispose()
      termRef.current = null
      return
    }

    const term = new Terminal({
      cursorBlink,
      cursorStyle,
      fontFamily: FONT_STACKS[fontId],
      fontSize,
      lineHeight: 1.2,
      theme: {
        background: '#0b0d10',
        foreground: '#d6deea',
        // Chrome is grayscale (Settings → wygląd); the ANSI palette stays a
        // normal one so CLI colour keeps meaning (diffs, git status, logs).
        cursor: '#dfe4ea',
        cursorAccent: '#07080a',
        selectionBackground: '#2b3138',
        black: '#0b0d10',
        red: '#ff5c7a',
        green: '#3fb950',
        yellow: '#f5c542',
        blue: '#7aa2ff',
        magenta: '#c084fc',
        cyan: '#5eead4',
        white: '#d6deea',
        brightBlack: '#4e5868',
        brightRed: '#ff8aa0',
        brightGreen: '#56d364',
        brightYellow: '#ffe08a',
        brightBlue: '#a8c4ff',
        brightMagenta: '#ddb4ff',
        brightCyan: '#99f6e4',
        brightWhite: '#ffffff'
      },
      allowProposedApi: true,
      scrollback,
      // Sessions run through node-pty with useConpty:true — tell xterm so its
      // ConPTY heuristics apply (wrapped-line detection, scrollback-on-grow).
      // Without this, TUI redraws leave glued/duplicated line fragments
      // (e.g. "ugSuggested", "ress Enter") because xterm assumes unwrapped
      // lines when ConPTY repaints them.
      windowsPty: { backend: 'conpty' }
    })
    const fit = new FitAddon()
    term.loadAddon(fit)
    const openLink = (_ev: MouseEvent, uri: string) => {
      void window.pq.app.openUrl(uri)
    }
    term.options.linkHandler = { activate: openLink, allowNonHttpProtocols: false }
    term.loadAddon(new WebLinksAddon(openLink))
    // Clipboard: Tauri has no context menu and the browser paste never
    // reaches the pty reliably — handle it explicitly via main-process
    // clipboard (no permission prompts) + xterm paste (bracketed-paste aware).
    term.attachCustomKeyEventHandler((e) => {
      const mod = e.ctrlKey || e.metaKey
      if (mod && !e.altKey && e.code === 'KeyV') {
if (pane.engine && !isRawShell(pane.engine)) {
          // Agent TUIs (opencode & co.) handle clipboard themselves via
          // DOM paste → bracketed paste → own PowerShell clipboard read.
          // Let xterm.js pass the event through so they receive [Image 1].
          return true
        }
        // Shell panes: DOM paste is unreliable — handle via
        // main-process clipboard + xterm paste.
        e.preventDefault()
        void pasteFromClipboard()
        return false
      }
      if (mod && e.shiftKey && !e.altKey && e.code === 'KeyC') {
        // Ctrl+Shift+C — copy selection (plain Ctrl+C stays ETX for the pty).
        e.preventDefault()
        void copySelectionToClipboard()
        return false
      }
      if (!mod && e.shiftKey && !e.altKey && e.code === 'Insert') {
        e.preventDefault()
        void pasteFromClipboard()
        return false
      }
      return true
    })
    term.open(host.current)
    termRef.current = term
    fitRef.current = fit

    // sessions run in the main process for as long as the app lives — this pane
    // may mount, unmount, or just stay hidden; here we only attach to the stream.
    const stream = {
      applied: false,
      dropUntil: 0,
      pending: [] as { d: string; s: number }[],
      overflowed: false
    }
    // Coalesce live writes to one xterm.write per animation frame; order and
    // dropUntil gating stay synchronous, only the paint hop is batched.
    let writeQueue: string[] = []
    let writeRaf: number | null = null
    const flushWrites = () => {
      writeRaf = null
      if (!writeQueue.length) return
      const text = writeQueue.length === 1 ? writeQueue[0] : writeQueue.join('')
      writeQueue = []
      term.write(text)
    }
    const enqueueWrite = (data: string) => {
      writeQueue.push(data)
      if (writeRaf === null) writeRaf = requestAnimationFrame(flushWrites)
    }
    const offData = window.pq.terminals.onData((id, data, seq) => {
      if (id !== pane.id) return
      if (!stream.applied) {
        stream.pending.push({ d: data, s: seq })
        // Never shift() here: a dropped chunk tears the escape sequence that
        // spans it, which is what smears fragments of old frames onto the
        // screen. Flag the overflow and re-attach from main's buffer instead.
        if (stream.pending.length > 500) stream.overflowed = true
        return
      }
      if (!seq || seq > stream.dropUntil) {
        if (pendingClearRef.current) {
          pendingClearRef.current = false
          // Erase AND home: ConPTY's repaint assumes the cursor is where its own
          // model put it, so erasing without homing lands the frame offset.
          enqueueWrite('\x1b[2J\x1b[H')
        }
        enqueueWrite(data)
      }
    })
    const offExit = window.pq.terminals.onExit((id, code) => {
      if (id !== pane.id) return
      flushWrites()
      term.write(`\r\n\x1b[90m[pqTERM] process exit ${code}\x1b[0m\r\n`)
    })
    term.onData((d) => {
      window.pq.terminals.write(pane.id, d)
      if (d.startsWith('\x1b')) return
      for (const ch of d) {
        if (ch === '\r' || ch === '\n') {
          const line = lineBuf.current
          lineBuf.current = ''
          const intent = parseGridIntent(line)
          if (intent) {
            void window.pq.panes.fill({
              engine: intent.engine || (pane.engine as string),
              prompt: intent.prompt,
              skipPaneId: pane.id
            })
          }
        } else if (ch === '\b' || ch === '\x7f') {
          lineBuf.current = lineBuf.current.slice(0, -1)
        } else if (ch >= ' ') {
          lineBuf.current += ch
          if (lineBuf.current.length > 400) lineBuf.current = lineBuf.current.slice(-400)
        }
      }
    })

    // A window that comes back from minimize gets no resize callback, and xterm
    // only repaints when something asked for a refresh while it was paused — so
    // ask, explicitly. This repaints xterm's own buffer: no reflow, no PTY hop.
    const onVisibility = () => {
      const term = termRef.current
      if (document.visibilityState === 'visible' && term) term.refresh(0, term.rows - 1)
    }
    document.addEventListener('visibilitychange', onVisibility)

    let resizeTimer: ReturnType<typeof setTimeout> | undefined
    const ro = new ResizeObserver(() => {
      try {
        // hidden hosts report 0x0 — fitting them would shrink the PTY to the
        // minimum and garble output; fit only when the host is actually laid out
        if (!host.current || host.current.clientHeight < 10 || host.current.clientWidth < 10) return
        // A pane smaller than MIN_PANE_* must not drive the PTY: ConPTY reflows
        // to a ~2-column terminal and the TUI comes back as one letter per
        // line. Keep the last good fit; refit when the pane grows again.
        const small = paneUnderMin(host.current.clientWidth, host.current.clientHeight)
        setTooSmall(small)
        if (small) return
        fit.fit()
        if (!spawned.current) return
        // Coalesce a burst of layout callbacks (window drag, pane-edge drag,
        // maximize) into ONE resize to the PTY 50 ms after the layout settles.
        // Every resize makes ConPTY repaint the whole viewport, and a repaint
        // racing xterm's own reflow is what smears old frames across the pane -
        // so fewer, later resizes beat a resize per frame.
        clearTimeout(resizeTimer)
        resizeTimer = setTimeout(() => sendResize(term.cols, term.rows), 50)
      } catch {
        /* ignore */
      }
    })
    ro.observe(host.current)

    const start = async () => {
      try {
        // Same floor as the ResizeObserver: a pane born below it must not
        // propose 2-column geometry to the PTY on its first fit.
        if (host.current && !paneUnderMin(host.current.clientWidth, host.current.clientHeight)) fit.fit()
      } catch {
        /* ignore */
      }
      let res: Awaited<ReturnType<typeof window.pq.terminals.spawn>>
      try {
        res = await window.pq.terminals.spawn({
          paneId: pane.id,
          workspaceId,
          engine: pane.engine as EngineId,
          model: pane.model,
          cols: term.cols,
          rows: term.rows
        })
        if (stream.overflowed) {
          // Output outran this view while it was attaching. Main's buffer already
          // holds everything that was queued, so re-attach from that single piece.
          const whole = await window.pq.terminals.buffer(pane.id)
          res = { ...res, replay: whole.data, replaySeq: whole.seq, replayCols: whole.cols, replayRows: whole.rows }
          stream.pending = []
        }
      } catch (err) {
        // Padnięty IPC spawn nie zwala UI pane'a — pane zostaje idle, a sesja
        // w mainie żyje dalej; user może ją przywrócić kliknięciem.
        console.error('[pqTERM] spawn/replay failed:', err)
        return
      }
      stream.dropUntil = res.replaySeq
      stream.applied = true
      // The PTY is not necessarily where we asked it to be: a resumed session
      // keeps its own geometry and the boot path spawns at 80x24. Record what it
      // reports, or the resize below looks like a no-op to the dedupe and ConPTY
      // never repaints — the replayed frame then stays reflowed (old lines
      // glued and smeared across the viewport).
      lastSentSizeRef.current = { c: res.replayCols || term.cols, r: res.replayRows || term.rows }
      // Replay the buffer in the size it was captured at — ConPTY positioned
      // cursor/erasures for those cols, so rendering it at the current size
      // glues fragments of old lines into new ones. Resize back to fit after
      // and let the PTY repaint cleanly at the real size.
      // ponytail: only the buffer tail is guaranteed to match replayCols, so a
      // persisted seed can still hold content drawn at older widths (harmless:
      // the forced resize below makes ConPTY repaint the whole viewport).
      // Upgrade: seed the log with the tail only.
      const rc = res.replayCols
      const rr = res.replayRows
      if (res.replay && rc && rr && (rc !== term.cols || rr !== term.rows)) {
        try {
          term.resize(rc, rr)
          term.write(res.replay)
          try {
            fit.fit()
          } catch {
            /* ignore */
          }
        } catch {
          term.write(res.replay)
        }
      } else if (res.replay) {
        term.write(res.replay)
      }
      // Align the PTY with the fitted view on EVERY attach, replay or not. The
      // PTY is not necessarily where we asked it to be: boot spawns the active
      // workspace at 80x24 (restoreSession) and spawn() then hands back that
      // live session instead of starting one at our size. An empty replay (the
      // CLI had not printed yet - the usual race) used to skip the only resize
      // on this path, so the TUI kept drawing for 80 columns inside a wider
      // xterm until some later window/pane/zoom event "fixed" it - that jump
      // plus the stale-width frame is what looks like artifacts. Deduped by
      // sendResize: nothing is sent when the PTY already sits at this size.
      sendResize(term.cols, term.rows)
      for (const c of stream.pending) {
        if (!c.s || c.s > stream.dropUntil) term.write(c.d)
      }
      stream.pending = []
      spawned.current = true
    }
    requestAnimationFrame(() => {
      void start()
    })

    return () => {
      offData()
      offExit()
      if (writeRaf !== null) cancelAnimationFrame(writeRaf)
      writeQueue = []
      ro.disconnect()
      document.removeEventListener('visibilitychange', onVisibility)
      clearTimeout(resizeTimer)
      term.dispose()
      termRef.current = null
      // do NOT kill the pty — the session keeps running in the main process
    }
    // re-attach only when engine identity changes
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pane.id, pane.engine, pane.model, workspaceId])

  useEffect(() => {
    try {
      if (!host.current || host.current.clientHeight < 10) return
      if (paneUnderMin(host.current.clientWidth, host.current.clientHeight)) return
      fitRef.current?.fit()
      const term = termRef.current
      if (term && spawned.current) {
        sendResize(term.cols, term.rows)
      }
    } catch {
      /* ignore */
    }
    // `focused` is not a dep: refitting on every click fired a viewport scroll
    // at scrollTop 0, which xterm applies as "jump to the top of the buffer".
  }, [zoomed, pane.id])

  // Look settings apply live: cursor options are plain option writes.
  useEffect(() => {
    const term = termRef.current
    if (!term) return
    term.options.cursorBlink = cursorBlink
    term.options.cursorStyle = cursorStyle
    term.options.scrollback = scrollback
  }, [cursorBlink, cursorStyle, scrollback])

  // A font change moves the cell size, so the fit (and with it the PTY size) must
  // be recomputed — on the next frame, once xterm has re-measured the cell.
  useEffect(() => {
    const term = termRef.current
    if (!term) return
    term.options.fontFamily = FONT_STACKS[fontId]
    term.options.fontSize = fontSize
    const frame = requestAnimationFrame(() => {
      const hostEl = host.current
      if (!hostEl || !termRef.current) return
      try {
        if (paneUnderMin(hostEl.clientWidth, hostEl.clientHeight)) return
        fitRef.current?.fit()
        if (spawned.current) sendResize(termRef.current.cols, termRef.current.rows)
      } catch {
        /* ignore */
      }
    })
    return () => cancelAnimationFrame(frame)
  }, [fontId, fontSize])

  useEffect(() => {
    if (!focusRequest || appliedFocusRequest.current === focusRequest) return
    const frame = requestAnimationFrame(() => {
      if (!host.current?.clientHeight || !termRef.current) return
      appliedFocusRequest.current = focusRequest
      termRef.current.focus()
    })
    return () => cancelAnimationFrame(frame)
  }, [focusRequest, pane.engine])

  useEffect(() => {
    if (focused && renameNonce > 0) beginRename()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [renameNonce])

  useEffect(() => {
    if (!focused || editing) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'F2') return
      const tag = (e.target as HTMLElement | null)?.tagName
      if (tag === 'INPUT' || tag === 'TEXTAREA') return
      e.preventDefault()
      beginRename()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [focused, editing, pane.title])

  function beginRename(): void {
    const start = isDefaultPaneTitle(pane.title, engineName) ? '' : pane.title
    setDraft(start)
    setEditing(true)
    requestAnimationFrame(() => {
      inputRef.current?.focus()
      inputRef.current?.select()
    })
  }

  async function commitRename(): Promise<void> {
    setEditing(false)
    const t = clipTitle(draft, 120)
    if (!t) {
      await window.pq.workspaces.setPane(workspaceId, pane.id, {
        title: engineName,
        titleLocked: false
      })
      return
    }
    await window.pq.workspaces.setPane(workspaceId, pane.id, { title: t, titleLocked: true })
  }

  async function unlockTitle(): Promise<void> {
    await window.pq.workspaces.setPane(workspaceId, pane.id, {
      title: engineName,
      titleLocked: false
    })
  }

  async function pasteFromClipboard(): Promise<void> {
    const term = termRef.current
    if (!term) return
    try {
      // Try image clipboard first (more reliable for images than the
      // combined text-first clipboardRead which may miss images).
      const imagePath = await window.pq.terminals.clipboardReadImage()
      if (imagePath) {
        // Image saved by main process; paste its quoted file path so plain
        // shells can reference the file.
        const quotedPath = quotePath(imagePath, 'cmd')
        term.paste(quotedPath.replace(/\r\n|\r|\n/g, '\r'))
        return
      }
      const text = await window.pq.terminals.clipboardRead()
      if (!text) return
      // Enter sends \r — normalize pasted newlines the same way so multi-line
      // paste behaves like typed input in every engine.
      term.paste(text.replace(/\r\n|\r|\n/g, '\r'))
    } catch {
      /* clipboard unavailable — ignore */
    }
  }

  async function copySelectionToClipboard(): Promise<boolean> {
    const term = termRef.current
    if (!term || !term.hasSelection()) return false
    const sel = term.getSelection()
    if (!sel) return false
    try {
      await window.pq.terminals.clipboardWrite(sel)
    } catch {
      return false
    }
    term.clearSelection()
    return true
  }

  const enabled = providers.filter((p) => p.enabled && !isRawShell(p.id))
  const rawShells = providers.filter((p) => isRawShell(p.id))

  function tileName(p: ProviderInfo): string {
    return p.id === 'shell' ? 'PowerShell' : p.name
  }

  // All tiles (CLIs + raw shell) sorted alphabetically so the grid reads
  // the same in every pane size.
  const tiles = [...enabled, ...rawShells]
  tiles.sort((a, b) => tileName(a).localeCompare(tileName(b), 'en', { sensitivity: 'base' }))

  // Keep the user's starring order; a disabled/missing engine simply drops out
  // until it is enabled again (the persisted id is never pruned here).
  const favoriteSet = new Set(favoriteEngines)
  const favoriteTiles = favoriteEngines
    .map((id) => tiles.find((p) => p.id === id))
    .filter((p): p is ProviderInfo => Boolean(p))

  function toggleFavorite(engine: EngineId): void {
    const current = favoritesRef.current
    const next = current.includes(engine)
      ? current.filter((id) => id !== engine)
      : [...current, engine]
    favoritesRef.current = next
    void window.pq.ui.set({ favoriteEngines: next }).catch((err) => {
      if (favoritesRef.current === next) favoritesRef.current = current
      setInstallError('Nie udało się zapisać ulubionych. Spróbuj ponownie.')
      console.error('[pqTERM] favourites save failed', err)
    })
  }

  async function runAction(engine: EngineId, action: EngineAction) {
    setInstallError(null)
    setBusy((prev) => new Map(prev).set(engine, action))
    try {
      const res = await window.pq.engines.lifecycle(engine, action)
      if (!res.ok) setInstallError(res.message)
    } catch (err) {
      setInstallError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy((prev) => {
        const next = new Map(prev)
        next.delete(engine)
        return next
      })
    }
  }

  async function launch(engine: EngineId, allIdle = false) {
    if (allIdle) {
      await window.pq.panes.fill({ engine })
      return
    }
    setInstallError(null)
    let p = providers.find((x) => x.id === engine)
    // Always re-scan: an external install/update/uninstall window may have
    // changed PATH since the last scan, so the tile must not launch (or
    // re-offer) a CLI that is already gone.
    try {
      p = (await window.pq.providers.scan()).find((x) => x.id === engine)
    } catch {
      /* stale p is fine */
    }
    if (p && !p.installed) {
      await runAction(engine, 'install')
      // pane launches on the next click, once the scan actually detects the CLI
      return
    }
    await window.pq.workspaces.setPane(workspaceId, pane.id, { engine })
  }


  function onDragOver(e: DragEvent): void {
    if (!pane.engine) return
    if (![...e.dataTransfer.types].includes('Files')) return
    e.preventDefault()
    // dropEffect 'copy' is only the OS cursor hint (link/move/copy). We do NOT copy file
    // bytes into the PTY — we insert quoted absolute paths (paths-only DnD).
    e.dataTransfer.dropEffect = 'copy'
    setDragOver(true)
  }

  function onDragLeave(e: DragEvent): void {
    // dragleave fires when moving between children too — only clear when the
    // pointer truly left the pane (or left the window: relatedTarget === null).
    const next = e.relatedTarget as unknown as Node | null
    if (next && e.currentTarget.contains(next)) return
    setDragOver(false)
  }

  function onDropFiles(e: DragEvent): void {
    e.preventDefault()
    setDragOver(false)
    if (!pane.engine) return
    const files = [...e.dataTransfer.files]
    if (!files.length) return
    const paths: string[] = []
    const failed: string[] = []
    for (const f of files) {
      const abs = window.pq.files.pathFor(f)
      if (abs) paths.push(abs)
      else failed.push(f.name || '(unnamed)')
    }
    if (failed.length) {
      const msg = `DnD: failed to resolve path (${failed.length}/${files.length}): ${failed.slice(0, 3).join(', ')}`
      console.warn('[pqTERM]', msg)
      setDropStatus(msg)
      window.setTimeout(() => setDropStatus(null), 4000)
    }
    const payload = formatDroppedPaths(paths, pathShellForPane({ engine: pane.engine }))
    if (!payload) {
      if (!failed.length) {
        setDropStatus('DnD: no paths to insert')
        window.setTimeout(() => setDropStatus(null), 3000)
      }
      return
    }
    onFocus()
    window.pq.terminals.write(pane.id, payload)
  }

  function onHeadPointerDown(e: PointerEvent<HTMLElement>): void {
    if (e.button !== 0) return
    if ((e.target as HTMLElement).closest('button, input')) return
    if (!onDragStart) return
    onDragStart(pane.id, e)
  }

  return (
    <section
      className={`pane${focused ? ' focused' : ''}${zoomed ? ' zoomed-pane' : ''}${dragOver ? ' drop-target' : ''}${activity?.unread ? ' activity-unread' : ''}`}
      data-pane-id={pane.id}
      style={areaStyle(area)}
      onMouseDown={onFocus}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDropFiles}
    >
      <div
        className="pane-head"
        onPointerDown={onHeadPointerDown}
        onDoubleClick={(e) => {
          if ((e.target as HTMLElement).closest('button, input, .t')) return
          onZoom()
        }}
      >
        <EngineMark
          id={pane.engine ?? undefined}
          name={provider?.name ?? engineName}
          color={provider?.color ?? '#4e5868'}
          logo={provider?.logo}
          icon={provider?.icon}
          mark={provider?.mark}
          size={20}
        />
<span className="slot" title={`pqterm send ${index} …`}>
          {index}
        </span>
        {editing ? (
          <input
            ref={inputRef}
            className="rename"
            value={draft}
            placeholder={engineName}
            maxLength={120}
            onChange={(e) => setDraft(e.target.value)}
            onMouseDown={(e) => e.stopPropagation()}
            onBlur={() => void commitRename()}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault()
                void commitRename()
              }
              if (e.key === 'Escape') {
                e.preventDefault()
                setEditing(false)
              }
            }}
          />
        ) : (
          <span
            className="t"
            title={`${pane.title} — ${cwd} · dwuklik albo F2 — własny tytuł`}
            onDoubleClick={(e) => {
              e.stopPropagation()
              beginRename()
            }}
          >
            {pane.engine ? pane.title : 'idle'}
            {pane.model ? ` · ${pane.model}` : ''}
          </span>
        )}
        {pane.titleLocked ? (
          <button
            className="iconx lock"
            title="tytuł ręczny — kliknij, żeby wrócić do nazwy CLI"
            onClick={(e) => {
              e.stopPropagation()
              void unlockTitle()
            }}
          >
            ●
          </button>
        ) : null}
        {pane.engine && !isRawShell(pane.engine) ? (
          <>
            <button
              type="button"
              className={`mode-toggle nodrag${paneMode === 'plan' ? ' plan' : ''}`}
              onMouseDown={(e) => e.stopPropagation()}
              aria-label={`tryb agenta: ${paneMode === 'plan' ? 'Plan' : 'Build'} — kliknij, aby przełączyć`}
              title={
                paneMode === 'plan'
                  ? 'tryb PLAN (tylko odczyt) — kliknij, aby wrócić do BUILD'
                  : 'tryb BUILD — kliknij, aby przełączyć na PLAN (tylko odczyt)'
              }
              style={{
                padding: '1px 7px',
                fontSize: 10,
                fontWeight: 700,
                letterSpacing: 0.5,
                borderRadius: 4,
                cursor: 'pointer',
                border: paneMode === 'plan' ? '1px solid #f5c542' : '1px solid #3a4048',
                background: paneMode === 'plan' ? 'rgba(245,197,66,0.14)' : 'transparent',
                color: paneMode === 'plan' ? '#f5c542' : '#aab2bf'
              }}
              onClick={(e) => {
                e.stopPropagation()
                void applyMode(paneMode === 'plan' ? 'build' : 'plan')
              }}
            >
              {paneMode === 'plan' ? 'PLAN' : 'BUILD'}
            </button>
            <button
              type="button"
              className={`browser-access-btn nodrag${(pane.browserAccess ?? 'off') !== 'off' ? ' on' : ''}${accessMenu ? ' open' : ''}`}
              aria-haspopup="dialog"
              aria-expanded={Boolean(accessMenu)}
              aria-label="dostęp przeglądarki dla tego okna"
              title="dostęp przeglądarki dla CLI w tym oknie (OFF / Read / Full / Ask)"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={openAccessMenu}
            >
              {ACCESS_LABEL[pane.browserAccess ?? 'off']} ▾
            </button>
            {paneMode === 'plan' && (pane.browserAccess === 'full' || pane.browserAccess === 'ask') ? (
              <span
                className="browser-access-plan"
                title="tryb PLAN ogranicza dostęp przeglądarki do odczytu"
              >
                Read (plan)
              </span>
            ) : null}
            <button
              type="button"
              className={`orch-btn nodrag${orchestratorOn ? ' on' : ''}`}
              aria-pressed={orchestratorOn}
              disabled={brainBusy}
              title={
                orchestratorOn
                  ? 'WebOrchestrator włączony — kliknij, aby wyłączyć'
                  : 'Włącz WebOrchestrator (Mózg w przeglądarce)'
              }
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                toggleOrchestrator()
              }}
            >
              <span
                className={`orch-dot${orchestratorOn ? (brainAwaitingUser ? ' ask' : ' on') : ''}`}
                aria-hidden="true"
              />
              WebOrch
            </button>
            <button
              type="button"
              className="ghost mode-resend nodrag"
              title="Wyślij ponownie prompt bieżącego trybu do tego CLI (bracketed paste)"
              style={{ padding: '1px 6px', fontSize: 10 }}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                void applyMode(paneMode, true)
              }}
            >
              Wyślij prompt
            </button>
          </>
        ) : null}
        {pane.engine && usage ? <UsageChip usage={usage} /> : null}
        {activity ? (
          <span
            className={`activity-badge activity-${activity.kind}${activity.unread ? ' unread' : ''}`}
            title={`${ACTIVITY_LABELS[activity.kind]}${activity.unread ? ' · nieprzeczytane' : ''}`}
            aria-label={`${ACTIVITY_LABELS[activity.kind]}${activity.unread ? ' · nieprzeczytane' : ''}`}
          >
            {ACTIVITY_LABELS[activity.kind]}
          </span>
        ) : null}
        <button
          className="iconx zoom"
          title={zoomed ? 'wróć do siatki (ctrl+shift+g)' : 'powiększ na całą siatkę (ctrl+shift+f)'}
          onClick={(e) => {
            e.stopPropagation()
            onZoom()
          }}
        >
          {zoomed ? '⊟' : '⛶'}
        </button>
        <button
          className="iconx add"
          title="dodaj okno CLI — otworzy się puste, z wyborem silnika"
          aria-label="dodaj okno CLI"
          onClick={(e) => {
            e.stopPropagation()
            onAdd()
          }}
        >
          +
        </button>
        <button
          type="button"
          className="iconx nodrag"
          title={
            pane.engine
              ? 'zamknij okno — sesja CLI zostanie zakończona, siatka zmieści pozostałe'
              : 'usuń to puste okno z siatki'
          }
          aria-label="zamknij okno CLI"
          onMouseDown={(e) => e.stopPropagation()}
          onClick={(e) => {
            e.stopPropagation()
            onClose()
          }}
        >
          ×
        </button>
      </div>
      {modePendingPrompt && pane.engine && !isRawShell(pane.engine) ? (
        <div className="mode-pending nodrag" role="group" aria-label="pierwsza wiadomość z instrukcją trybu">
          <span className={`mode-pending-tag${paneMode === 'plan' ? ' plan' : ''}`}>
            {paneMode === 'plan' ? 'PLAN' : 'BUILD'}
          </span>
          <span className="mode-pending-hint">
            Napisz wiadomość — wyśle się razem z instrukcją trybu
          </span>
          <input
            className="mode-pending-input nodrag"
            value={modePendingInput}
            placeholder="Twoja wiadomość…"
            aria-label="Pierwsza wiadomość razem z instrukcją trybu"
            onChange={(e) => setModePendingInput(e.target.value)}
            onMouseDown={(e) => e.stopPropagation()}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault()
                void sendModeBundle(true)
              }
              if (e.key === 'Escape') {
                e.preventDefault()
                setModePendingPrompt(false)
              }
            }}
          />
          <button
            type="button"
            className="mode-pending-send nodrag"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              void sendModeBundle(true)
            }}
          >
            Wyślij
          </button>
          <button
            type="button"
            className="ghost nodrag"
            title="Wyślij samą instrukcję trybu, bez wiadomości"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              void sendModeBundle(false)
            }}
          >
            Sama instrukcja
          </button>
          <button
            type="button"
            className="quota-close nodrag"
            aria-label="pomiń instrukcję trybu"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              setModePendingPrompt(false)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {pane.engine && !isRawShell(pane.engine) && orchAccessAsk && !orchestratorOn ? (
        <div className="brain-proposal nodrag" role="group" aria-label="propozycja dostępu do AI Studio">
          <span className="brain-proposal-text">Włączyć dostęp do AI Studio?</span>
          <button
            type="button"
            className="brain-btn primary nodrag"
            disabled={brainBusy}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              void confirmOrchAccess('full')
            }}
          >
            Full
          </button>
          <button
            type="button"
            className="brain-btn nodrag"
            disabled={brainBusy}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              void confirmOrchAccess('ask')
            }}
          >
            Ask
          </button>
          <button
            type="button"
            className="brain-btn nodrag"
            disabled={brainBusy}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              setOrchAccessAsk(false)
            }}
          >
            Anuluj
          </button>
        </div>
      ) : null}
      {pane.engine && !isRawShell(pane.engine) && orchestratorOn && orchPendingGoal ? (
        <div className="brain-bar nodrag" role="region" aria-label="WebOrchestrator — cel">
          <div className="brain-row">
            <span className="brain-pill">WebOrch</span>
            <span className="brain-goal-hint">
              Wpisz cel — wyśle się z wbudowaną instrukcją połączenia z AI Studio
            </span>
            <input
              className="brain-goal-input nodrag"
              value={orchGoal}
              placeholder="Cel…"
              aria-label="Cel WebOrchestratora"
              onChange={(e) => setOrchGoal(e.target.value)}
              onMouseDown={(e) => e.stopPropagation()}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  void startOrchGoal()
                }
                if (e.key === 'Escape') {
                  e.preventDefault()
                  setOrchPendingGoal(false)
                  setOrchGoal('')
                }
              }}
            />
            <button
              type="button"
              className="brain-btn primary nodrag"
              disabled={brainBusy || !orchGoal.trim()}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                void startOrchGoal()
              }}
            >
              Start
            </button>
            <button
              type="button"
              className="quota-close nodrag"
              aria-label="zamknij pasek celu WebOrch"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                setOrchPendingGoal(false)
                setOrchGoal('')
              }}
            >
              ×
            </button>
          </div>
        </div>
      ) : null}
      {pane.engine && !isRawShell(pane.engine) && orchestratorOn ? (
        <div className="brain-bar nodrag" role="region" aria-label="WebOrchestrator">
          <div className="brain-row brain-row-line">
            <span
              className={`brain-dot${brainAwaitingUser ? ' ask' : ' on'}`}
              aria-hidden="true"
            />
            <span className="brain-pill">WebOrch</span>
            <span className="brain-status" role="status">
              {brainBrowserBlocked ? 'brak dostępu do AI Studio' : 'Połączony z WebOrchestratorem'}
            </span>
            <span className="brain-actions">
              <button
                type="button"
                className={`brain-btn nodrag${brainTurnEnded ? ' attn' : ''}`}
                disabled={brainBusy}
                title="Awaryjne wysłanie raportu, jeśli CLI nie zgłosiło go samo"
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation()
                  void buildReport()
                }}
              >
                Raport
              </button>
              <button
                type="button"
                className="brain-btn nodrag"
                disabled={brainBusy}
                title="Zatrzymuje pętlę WebOrch w tym oknie"
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation()
                  void stopBrainLoop()
                }}
              >
                Stop
              </button>
            </span>
          </div>
          {brainReportOpen ? (
            <div className="brain-report-box">
              <textarea
                className="brain-report-input nodrag"
                value={brainReport}
                aria-label="Podgląd raportu do Mózgu"
                rows={4}
                onChange={(e) => setBrainReport(e.target.value)}
                onMouseDown={(e) => e.stopPropagation()}
              />
              <div className="brain-report-actions">
                <button
                  type="button"
                  className="brain-btn primary nodrag"
                  disabled={brainBusy || !brainReport.trim()}
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation()
                    void sendReport()
                  }}
                >
                  Wyślij
                </button>
                <button
                  type="button"
                  className="brain-btn nodrag"
                  disabled={brainBusy}
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation()
                    setBrainReportOpen(false)
                  }}
                >
                  Anuluj
                </button>
              </div>
            </div>
          ) : null}
        </div>
      ) : null}
      {showStopBanner ? (
        <div className="brain-banner stop" role="alert">
          <span className="brain-banner-title">WebOrch STOP</span>
          <span className="brain-banner-text">{stopReason}</span>
          <button
            type="button"
            className="brain-btn nodrag"
            disabled={brainBusy}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              void resetBrainLoop()
            }}
          >
            {brain?.decision === 'stop_paused' ? 'Wznów' : 'Kontynuuj'}
          </button>
          <button
            type="button"
            className="quota-close nodrag"
            aria-label="zamknij komunikat stopu WebOrch"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              setBrainDismissed(brainBannerKey)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {showDirectiveBanner ? (
        <div
          className={`brain-banner ${brainKind === 'ask_user' ? 'ask' : brainKind === 'done' ? 'done' : 'next'}`}
          role={brainKind === 'ask_user' ? 'alert' : 'status'}
        >
          <span className="brain-banner-title">
            {brainKind === 'ask_user'
              ? 'MÓZG PYTA CIEBIE'
              : brainKind === 'done'
                ? 'GOTOWE'
                : 'ZADANIE OD MÓZGU'}
          </span>
          <span className="brain-banner-text">{brainPayload}</span>
          {brainKind === 'next_task' ? (
            <button
              type="button"
              className="brain-btn primary nodrag"
              disabled={brainBusy}
              title="Wklej treść zadania do CLI (bracketed paste + Enter, tylko po kliknięciu)"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                void pasteToCli(
                  brainPayload,
                  'nie udało się wkleić zadania do PTY — sprawdź, czy CLI działa.'
                )
              }}
            >
              Wklej zadanie do CLI
            </button>
          ) : null}
          {brainKind === 'done' ? (
            <button
              type="button"
              className="brain-btn nodrag"
              disabled={brainBusy}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                void resetBrainLoop()
              }}
            >
              Reset
            </button>
          ) : null}
          <button
            type="button"
            className="quota-close nodrag"
            aria-label="zamknij baner WebOrch"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation()
              setBrainDismissed(brainBannerKey)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {accessError ? (
        <div className="quota-banner access-error" role="alert">
          <span className="quota-text">{accessError}</span>
          <button
            type="button"
            className="quota-close"
            aria-label="zamknij błąd dostępu przeglądarki"
            onClick={(e) => {
              e.stopPropagation()
              setAccessError(null)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {browserNotice ? (
        <div className="quota-banner browser-notice" role="status">
          <span className="quota-text">
            Włączono przeglądarkę ({browserNotice.mode}) — możesz teraz użyć pqterm browser
          </span>
          <button
            type="button"
            className="quota-switch"
            title="Wyślij CLI jedną linię o włączonej przeglądarce (bracketed paste)"
            onClick={(e) => {
              e.stopPropagation()
              const line = `Przeglądarka włączona (${browserNotice.mode}) — możesz teraz użyć pqterm browser.`
              setBrowserNotice(null)
              void paneSendPrompt(pane.id, line).catch((err) =>
                console.error('[pqTERM] powiadomienie CLI nie powiodło się:', err)
              )
            }}
          >
            Powiadom CLI
          </button>
          <button
            type="button"
            className="quota-close"
            aria-label="zamknij komunikat o przeglądarce"
            onClick={(e) => {
              e.stopPropagation()
              setBrowserNotice(null)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {switchResult ? (
        <div
          className={`quota-banner switch-result${switchResult.ok ? '' : ' error'}`}
          role="status"
        >
          <span className="quota-text">
            {switchResult.ok ? '' : 'Nie zmieniono CLI: '}
            {switchResult.reason ?? (switchResult.ok ? 'Przełączono CLI.' : 'nieznany błąd')}
            {switchResult.turns !== undefined ? ` · ${switchResult.turns} tur` : ''}
            {switchResult.transport
              ? ` · ${
                  switchResult.transport.trim().toLowerCase() === 'none'
                    ? 'pominięto'
                    : switchResult.transport
                }`
              : ''}
          </span>
          {switchResult.handoffFile ? (
            <button
              type="button"
              className="quota-switch"
              title={switchResult.handoffFile}
              onClick={(e) => {
                e.stopPropagation()
                void paneRepasteBrief(pane.id)
                  .then((ok) =>
                    setSwitchResult((cur) =>
                      cur
                        ? {
                            ...cur,
                            reason: ok
                              ? 'Brief wklejony ponownie.'
                              : 'Nie udało się wkleić briefu.'
                          }
                        : cur
                    )
                  )
                  .catch((err) =>
                    setSwitchResult((cur) =>
                      cur
                        ? { ...cur, reason: err instanceof Error ? err.message : String(err) }
                        : cur
                    )
                  )
              }}
            >
              Wklej brief ponownie
            </button>
          ) : null}
          <button
            type="button"
            className="quota-close"
            aria-label="zamknij wynik przełączenia CLI"
            onClick={(e) => {
              e.stopPropagation()
              setSwitchResult(null)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {accessMenu
        ? createPortal(
            <div
              className="engine-menu access-menu nodrag"
              role="dialog"
              aria-label="dostęp przeglądarki"
              style={{ left: accessMenu.x, top: accessMenu.y }}
              onMouseDown={(e) => e.stopPropagation()}
            >
              <div className="engine-menu-head">
                <span className="engine-menu-session">Dostęp przeglądarki</span>
                <span className="engine-menu-vendor">{pane.title}</span>
              </div>
              {(['off', 'read-only', 'full', 'ask'] as BrowserAccess[]).map((a) => (
                <button
                  key={a}
                  type="button"
                  className={`engine-menu-item${(pane.browserAccess ?? 'off') === a ? ' on' : ''}`}
                  onClick={(e) => {
                    e.stopPropagation()
                    void pickAccess(a)
                  }}
                >
                  <span className="engine-menu-name">{ACCESS_LABEL[a]}</span>
                  <span className="engine-menu-vendor">
                    {(pane.browserAccess ?? 'off') === a
                      ? 'aktywny'
                      : a === 'off'
                        ? 'brak dostępu'
                        : a === 'read-only'
                          ? 'tylko odczyt'
                          : a === 'full'
                            ? 'pełny'
                            : 'pytaj o zgodę'}
                  </span>
                </button>
              ))}
            </div>,
            document.body
          )
        : null}
      {quota ? (
        <div className="quota-banner" role="status">
          <span className="quota-text" title={quota.message}>
            Wykryto limit modelu — przełącz CLI i kontynuuj tę samą sesję
          </span>
          {quotaNote ? <span className="quota-note">{quotaNote}</span> : null}
          <button
            type="button"
            className="quota-switch"
            onClick={(e) => {
              e.stopPropagation()
              setSwitchAnchor(e.currentTarget)
            }}
          >
            przełącz CLI
          </button>
          <button
            type="button"
            className="quota-close"
            aria-label="zamknij komunikat limitu"
            onClick={(e) => {
              e.stopPropagation()
              setQuota(null)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {modeNote ? (
        <div className="quota-banner mode-note" role="status">
          <span className="quota-text">{modeNote.text}</span>
          {modeNote.mode ? (
            <button
              type="button"
              className="quota-switch"
              onClick={(e) => {
                e.stopPropagation()
                void copyModePrompt(modeNote.mode as AgentMode)
              }}
            >
              Kopiuj prompt
            </button>
          ) : null}
          {modeNote.file ? (
            <button
              type="button"
              className="quota-switch"
              title={modeNote.file}
              onClick={(e) => {
                e.stopPropagation()
                void window.pq.terminals.clipboardWrite(modeNote.file ?? '')
              }}
            >
              Kopiuj ścieżkę
            </button>
          ) : null}
          <button
            type="button"
            className="quota-close"
            aria-label="zamknij komunikat trybu"
            onClick={(e) => {
              e.stopPropagation()
              setModeNote(null)
            }}
          >
            ×
          </button>
        </div>
      ) : null}
      {switchAnchor ? (
        <EngineSwitchMenu
          anchor={switchAnchor}
          title={pane.title}
          providers={providers}
          favorites={favoriteEngines}
          current={pane.engine}
          onPick={(engine, withContext) => {
            void switchFromQuota(engine, withContext)
          }}
          onClose={(focusAnchor) => {
            const el = switchAnchor
            setSwitchAnchor(null)
            if (focusAnchor) (el as HTMLElement | null)?.focus?.()
          }}
        />
      ) : null}
      {pane.engine ? (
        <>
          <div
            className={`xterm-host${tooSmall ? ' too-small' : ''}`}
            ref={host}
            onContextMenu={(e) => {
              // Windows-Terminal behavior: selection present → copy it,
              // otherwise paste from system clipboard.
              e.preventDefault()
              e.stopPropagation()
              void copySelectionToClipboard().then((copied) => {
                if (!copied) void pasteFromClipboard()
              })
            }}
          />
          {tooSmall ? <div className="pane-min-hint">okno za małe dla terminala — powiększ</div> : null}
          {dropStatus ? <div className="drop-overlay drop-status">{dropStatus}</div> : null}
          {dragOver ? <div className="drop-overlay">upuść ścieżki</div> : null}
        </>
      ) : (
        <div className="picker">
          <div className="picker-inner">
          <div className="favbar" role="group" aria-label="ulubione silniki">
            <span className="favbar-label">ulubione</span>
            {favoriteTiles.length ? (
              <ul className="favbar-list">
                {favoriteTiles.map((p) => {
                  const name = tileName(p)
                  const busyAction = busy.get(p.id)
                  return (
                    <li key={p.id}>
                      <button
                        className={`fav${p.installed ? '' : ' missing'}`}
                        disabled={Boolean(busyAction)}
                        title={
                          busyAction
                            ? `${name} — ${ACTION_LABEL[busyAction].toLowerCase()}…`
                            : p.installed
                              ? `${name} — uruchom · shift+klik = wszystkie puste okna`
                              : p.actions.includes('install')
                                ? `${name} — nie zainstalowano, kliknięcie zainstaluje`
                                : `${name} — nie zainstalowano`
                        }
                        onClick={(e) => void launch(p.id, e.shiftKey)}
                      >
                        <EngineMark
                          id={p.id}
                          name={name}
                          color={p.color}
                          logo={p.logo}
                          icon={p.icon}
                          mark={p.mark}
                          size={15}
                        />
                        <span className="n">{name}</span>
                      </button>
                    </li>
                  )
                })}
              </ul>
            ) : (
              <span className="favbar-empty">kliknij serce na kafelku</span>
            )}
          </div>
          <h3>SPAWN ENGINE</h3>
          {installError && (
            <div className="hint" style={{ marginTop: -8, color: '#ff387b' }}>
              {installError}
            </div>
          )}
          <div className="hint" style={{ marginTop: -8 }}>
            shift+klik = wszystkie puste okna
          </div>
          <div className="engines">
            {tiles.map((p) => {
              const isShell = isRawShell(p.id)
              const busyAction = busy.get(p.id)
              const name = tileName(p)
              const vendor = isShell ? 'Windows' : p.vendor
              const status = isShell
                ? 'raw shell'
                : busyAction
                  ? `${ACTION_LABEL[busyAction].toLowerCase()}…`
                  : p.installed
                    ? p.detectedAuth
                      ? 'detected'
                      : 'installed'
                    : p.actions.includes('install')
                      ? 'click to install'
                      : 'nie zainstalowano'
              // Installed tiles offer update/uninstall in the footer dock; a
              // missing CLI installs from the tile itself (launch() routes it).
              const shown = p.installed ? p.actions.filter((a) => a !== 'install') : []
              return (
                <div key={p.id} className="eng-slot">
                  <button
                    className={`eng${!p.installed ? ' disabled-visual' : ''}`}
                    style={!p.installed ? { opacity: 0.35, filter: 'grayscale(1)' } : undefined}
                    disabled={Boolean(busyAction)}
                    title={`${name} · ${vendor} — ${status}`}
                    onClick={(e) => launch(p.id, e.shiftKey)}
                  >
                    <EngineMark
                      id={p.id}
                      name={name}
                      color={p.color}
                      logo={p.logo}
                      icon={p.icon}
                      mark={p.mark}
                      size={34}
                    />
                    <span className="meta">
                      <span className="n" style={{ color: p.color }}>
                        {name}
                      </span>
                      <span className="v">{vendor}</span>
                    </span>
                  </button>
                  <button
                    className={`fav-btn${favoriteSet.has(p.id) ? ' on' : ''}`}
                    aria-pressed={favoriteSet.has(p.id)}
                    aria-label={`ulubione: ${name}`}
                    title={`${favoriteSet.has(p.id) ? 'usuń z ulubionych' : 'dodaj do ulubionych'} — ${name}`}
                    onClick={(e) => {
                      e.stopPropagation()
                      toggleFavorite(p.id)
                    }}
                  >
                    <Heart filled={favoriteSet.has(p.id)} />
                  </button>
                  <div className="eng-foot">
                    <span className="st" title={status}>
                      {status}
                    </span>
                    {shown.length ? (
                      <div className="eng-actions">
                        {shown.map((a) => (
                          <button
                            key={a}
                            className={`eng-act ${a}`}
                            disabled={Boolean(busyAction)}
                            aria-label={`${ACTION_LABEL[a]} ${name}`}
                            title={`${ACTION_LABEL[a]} — otworzy cmd z gotowym skryptem`}
                            onClick={(e) => {
                              e.stopPropagation()
                              void runAction(p.id, a)
                            }}
                          >
                            <ActionIcon action={a} />
                          </button>
                        ))}
                      </div>
                    ) : null}
                  </div>
                </div>
              )
            })}
          </div>
          </div>
        </div>
      )}
    </section>
  )
}

/**
 * Visited workspaces retain their xterm views; PTYs live independently in main.
 * When a view does remount, the replay buffer restores its terminal output.
 *
 * The handler props are deliberately left out of the comparison — DeckScreen rebuilds them on
 * every render, but each one reads live state through refs, so an older closure still acts on
 * the current workspace instead of a stale snapshot.
 */
export default memo(TerminalPane, (a, b) =>
  a.pane === b.pane &&
  a.workspaceId === b.workspaceId &&
  a.cwd === b.cwd &&
  a.providers === b.providers &&
  a.focused === b.focused &&
  a.zoomed === b.zoomed &&
  a.renameNonce === b.renameNonce &&
  a.usage === b.usage &&
  a.activity === b.activity &&
  a.focusRequest === b.focusRequest &&
  a.index === b.index &&
  a.area === b.area &&
  a.fontId === b.fontId &&
  a.fontSize === b.fontSize &&
  a.cursorStyle === b.cursorStyle &&
  a.cursorBlink === b.cursorBlink &&
  a.scrollback === b.scrollback &&
  a.favoriteEngines.join('\u0000') === b.favoriteEngines.join('\u0000')
)
