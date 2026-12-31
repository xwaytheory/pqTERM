import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { PqAPI } from '../../../shared/pqApi'
import { formatDroppedPaths, pathShellForPane, pickDropTarget } from './dropPaths'
import type {
  AgentMode,
  AppSnapshot,
  BoardSnapshot,
  ModeShortcut,
  PaneActivity,
  ProviderInfo,
  RemoteInfo,
  SyncEvent,
  UsageMap,
  UserSession,
  Workspace
} from '../../../shared/types'

function isTauriHost(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args)
  } catch (e) {
    throw e instanceof Error ? e : new Error(typeof e === 'string' ? e : JSON.stringify(e))
  }
}

function fire(cmd: string, args?: Record<string, unknown>): void {
  void call(cmd, args).catch((e) => console.error('[pqTERM]', cmd, 'failed:', e))
}

/** listen() resolves asynchronously; a disposed subscription unregisters on arrival. */
// PqAPI's unsubscribe only promises that calling it detaches the listener.
type Unsub = ReturnType<PqAPI['state']['onChange']>

function subscribe<T>(event: string, cb: (payload: T) => void): Unsub {
  let disposed = false
  let unlisten: UnlistenFn | undefined
  void listen<T>(event, (e) => {
    if (!disposed) cb(e.payload)
  })
    .then((u) => {
      if (disposed) u()
      else unlisten = u
    })
    .catch((e) => console.error('[pqTERM] listen failed:', event, e))
  return (() => {
    disposed = true
    unlisten?.()
    unlisten = undefined
  }) as unknown as Unsub
}

function parseJson(raw: unknown): unknown {
  if (typeof raw !== 'string') return raw
  try {
    return JSON.parse(raw)
  } catch {
    return null
  }
}

// ConPTY chunks are base64 of raw bytes and may split a multi-byte UTF-8
// character (ą, ł, …). Each pane gets one streaming decoder; state is reset on
// exit and kill so a new process never inherits half a character.
const decoders = new Map<string, TextDecoder>()

function decodeChunk(paneId: string, b64: string): string {
  let dec = decoders.get(paneId)
  if (!dec) {
    dec = new TextDecoder('utf-8', { fatal: false })
    decoders.set(paneId, dec)
  }
  const bin = atob(b64)
  const bytes = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i)
  return dec.decode(bytes, { stream: true })
}

function resetDecoder(paneId: string): void {
  decoders.delete(paneId)
}

interface TermDataEvent {
  paneId: string
  data: string
  seq: number
}

interface TermExitEvent {
  paneId: string
  code: number | null
}

type AppInfoResult = Awaited<ReturnType<PqAPI['app']['info']>>
type SpawnResult = Awaited<ReturnType<PqAPI['terminals']['spawn']>>
type BufferResult = Awaited<ReturnType<PqAPI['terminals']['buffer']>>
/** Result of `panes_switch_engine` plus the newer transport/turn details. */
export interface SwitchEngineOutcome {
  ok: boolean
  checkpoint: string | null
  reason?: string | null
  /** native | brief | none | clean */
  transport?: string
  turns?: number
  handoffFile?: string
}
type SwitchResult = Awaited<ReturnType<PqAPI['panes']['switchEngine']>>
type LifecycleResult = Awaited<ReturnType<PqAPI['engines']['lifecycle']>>

function createBridge(): PqAPI {
  const pq: PqAPI = {
    app: {
      minimize: () => fire('window_minimize'),
      maximize: () => fire('window_maximize_toggle'),
      close: () => fire('window_close'),
      version: () => call<string>('app_version'),
      info: () => call<AppInfoResult>('app_info'),
      toggleSidebar: () => call<void>('app_toggle_sidebar'),
      openUrl: (url: string) => call<void>('shell_open_external', { url })
    },
    update: {
      check: async () => {
        const info = await call<{ available?: boolean; ignored?: boolean; latest?: string; current?: string }>(
          'update_check'
        )
        if (!info || !info.available || info.ignored) return null
        return `Dostępna nowa wersja pq ${info.latest ?? ''} (masz ${info.current ?? ''})`
      }
    },
    remote: {
      info: () => call<RemoteInfo>('remote_info'),
      start: async () => {
        await call<boolean>('remote_start')
        return call<RemoteInfo>('remote_info')
      },
      stop: () => call<RemoteInfo>('remote_stop'),
      regenPin: () => call<RemoteInfo>('remote_regen_pin'),
      onChange: (cb: (info: RemoteInfo) => void) => subscribe<RemoteInfo>('remote:changed', cb)
    },
    sync: {
      start: async () => {
        await call<boolean>('sync_start')
      },
      last: () => call<SyncEvent>('sync_last'),
      onEvent: (cb: (ev: SyncEvent) => void) => subscribe<SyncEvent>('sync:event', cb)
    },
    usage: {
      get: () => call<UsageMap>('usage_get'),
      onChange: (cb: (m: UsageMap) => void) =>
        subscribe<unknown>('usage:changed', (raw) => {
          const v = parseJson(raw)
          if (!v || typeof v !== 'object' || Array.isArray(v)) return
          const rows = Object.values(v as Record<string, unknown>)
          if (!rows.length || !rows.every((r) => r && typeof r === 'object' && Array.isArray((r as { windows?: unknown }).windows))) return
          cb(v as UsageMap)
        })
    },
    activity: {
      get: () => call<Record<string, PaneActivity>>('activity_get'),
      focus: (workspaceId, paneId) =>
        call<void>('activity_focus', {
          workspaceId: workspaceId ?? null,
          paneId: paneId ?? null
        }),
      onChange: (cb: (paneId: string, activity: PaneActivity | null) => void) =>
        subscribe<{ paneId: string; activity: PaneActivity | null }>('activity:changed', (p) => {
          if (!p || typeof p.paneId !== 'string') return
          cb(p.paneId, p.activity ?? null)
        }),
      onFocus: (cb: (workspaceId: string, paneId: string) => void) =>
        subscribe<{ workspaceId: string; paneId: string }>('activity:focus', (p) => {
          if (!p || typeof p.workspaceId !== 'string' || typeof p.paneId !== 'string') return
          cb(p.workspaceId, p.paneId)
        })
    },
    notifications: {
      set: (settings) => call<void>('notifications_set', { settings })
    },
    ui: {
      set: (patch) => call<void>('ui_set', { patch })
    },
    board: {
      get: () => call<BoardSnapshot | null>('board_get'),
      onChange: (cb: (snap: BoardSnapshot) => void) =>
        subscribe<unknown>('board:changed', (raw) => {
          const v = parseJson(raw)
          if (!v || typeof v !== 'object' || Array.isArray(v)) return
          const b = v as Record<string, unknown>
          if (typeof b.boardPath === 'string' && Array.isArray(b.notes)) cb(v as BoardSnapshot)
        })
    },
    state: {
      load: () => call<AppSnapshot>('state_load'),
      onChange: (cb: (snap: AppSnapshot) => void) => subscribe<AppSnapshot>('state:changed', cb)
    },
    auth: {
      google: () => call<UserSession>('auth_google'),
      local: (email: string, name: string) => call<UserSession>('auth_local', { email, name }),
      signOut: () => call<void>('auth_sign_out'),
      saveGoogleConfig: (cfg) => call<void>('providers_set_auth_config', { config: cfg })
    },
    providers: {
      scan: () => call<ProviderInfo[]>('providers_scan', { email: null }),
      setEnabled: (id, enabled) => call<void>('providers_set_enabled', { id, enabled }),
      setModel: (id, modelId, enabled) => call<void>('providers_set_model', { id, modelId, enabled })
    },
    workspaces: {
      create: (input) =>
        call<Workspace>('workspace_create', {
          title: input.title,
          cwd: input.cwd,
          layout: input.layout,
          engines: input.engines
        }),
      update: (id, patch) => call<void>('workspace_update', { id, patch }),
      remove: (id) => call<void>('workspace_remove', { id }),
      reorder: (ids) => call<void>('workspace_reorder', { ids }),
      select: (id) => call<void>('workspace_select', { id }),
      pickFolder: () => call<string | null>('workspace_pick_folder'),
      openFolder: (id) => call<void>('workspace_open_folder', { id }),
      setLayout: (id, layout) => call<void>('workspace_set_layout', { id, layout }),
      setPane: (workspaceId, paneId, patch) =>
        call<void>('workspace_set_pane', { workspaceId, paneId, patch }),
      swapPanes: (workspaceId, aId, bId) =>
        call<void>('workspace_swap_panes', { workspaceId, aId, bId }),
      resizePane: (workspaceId, paneId, edge, dx, dy) =>
        call<void>('workspace_resize_pane', { workspaceId, paneId, edge, dx, dy }),
      snapPane: (workspaceId, paneId, zone) =>
        call<void>('workspace_snap_pane', { workspaceId, paneId, zone }),
      addPane: (workspaceId) => call<boolean>('workspace_add_pane', { workspaceId }),
      removePane: (workspaceId, paneId) => call<boolean>('workspace_remove_pane', { workspaceId, paneId })
    },
    files: {
      pathFor: () => ''
    },
    panes: {
      fill: (input) =>
        call<number[]>('panes_fill', {
          engine: input.engine,
          prompt: input.prompt ?? null,
          skipPaneId: input.skipPaneId ?? null
        }),
      switchEngine: (input) =>
        call<SwitchResult>('panes_switch_engine', {
          payload: {
            workspaceId: input.workspaceId,
            paneId: input.paneId,
            engine: input.engine,
            withContext: input.withContext
          }
        })
    },
    engines: {
      lifecycle: (id, action) =>
        call<LifecycleResult>('engines_lifecycle', { id, action })
    },
    terminals: {
      spawn: (input) => call<SpawnResult>('term_spawn', { payload: input }),
      buffer: (paneId) => call<BufferResult>('term_buffer', { paneId }),
      write: (paneId, data) => fire('pty_write', { paneId, data }),
      resize: (paneId, cols, rows) =>
        fire('pty_resize', { payload: { paneId, cols, rows, colsPx: 0, rowsPx: 0 } }),
      kill: async (paneId) => {
        resetDecoder(paneId)
        await call<void>('pty_kill', { paneId })
      },
      clipboardRead: async () => {
        try {
          const text = await call<string>('term_clipboard_read')
          if (text) return text
        } catch (e) {
          console.error('[pqTERM] term_clipboard_read failed:', e)
        }
        try {
          return (await navigator.clipboard?.readText?.()) ?? ''
        } catch {
          return ''
        }
      },
      clipboardReadImage: async () => {
        try {
          return await call<string>('term_clipboard_read_image')
        } catch (e) {
          console.error('[pqTERM] term_clipboard_read_image failed:', e)
          return ''
        }
      },
      clipboardWrite: async (text) => {
        try {
          await call<void>('term_clipboard_write', { text })
          return
        } catch (e) {
          console.error('[pqTERM] term_clipboard_write failed:', e)
        }
        try {
          await navigator.clipboard?.writeText?.(text)
        } catch {
          /* clipboard unavailable */
        }
      },
      onData: (cb: (paneId: string, data: string, seq: number) => void) =>
        subscribe<TermDataEvent>('term:data', (p) => {
          if (!p || typeof p.paneId !== 'string' || typeof p.data !== 'string') return
          cb(p.paneId, decodeChunk(p.paneId, p.data), Number(p.seq) || 0)
        }),
      onExit: (cb: (paneId: string, code: number) => void) =>
        subscribe<TermExitEvent>('term:exit', (p) => {
          if (!p || typeof p.paneId !== 'string') return
          resetDecoder(p.paneId)
          cb(p.paneId, typeof p.code === 'number' ? p.code : -1)
        })
    }
  }
  return pq
}

/** Whole-GUI zoom: Ctrl +/−/0 → Rust `zoom_step`/`zoom_reset` (persisted in `ui.zoom`). */
function installZoomShortcuts(): void {
  window.addEventListener(
    'keydown',
    (e) => {
      if (!e.ctrlKey || e.altKey || e.metaKey) return
      const k = e.key
      if (k === '+' || k === '=') {
        e.preventDefault()
        fire('zoom_step', { delta: 0.1 })
      } else if (k === '-' || k === '_') {
        e.preventDefault()
        fire('zoom_step', { delta: -0.1 })
      } else if (k === '0') {
        e.preventDefault()
        fire('zoom_reset')
      }
    },
    true
  )
}

/** Native Tauri drag&drop: WebView2 has no `File.path`; resolve the pane under
 *  the cursor from the drop position, quote the real paths and write them to the PTY. */
async function handleNativeDrop(
  pq: PqAPI,
  paths: string[],
  position: { x: number; y: number }
): Promise<void> {
  const dpr = window.devicePixelRatio || 1
  const el = document.elementFromPoint(position.x / dpr, position.y / dpr)
  const underId = el?.closest?.('[data-pane-id]')?.getAttribute('data-pane-id') ?? null
  const activeEl = document.activeElement
  const focusedId =
    activeEl instanceof Element
      ? activeEl.closest?.('[data-pane-id]')?.getAttribute('data-pane-id') ?? null
      : null
  let snap: AppSnapshot
  try {
    snap = await pq.state.load()
  } catch (e) {
    console.error('[pqTERM] drop: state load failed:', e)
    return
  }
  const ws = snap.workspaces.find((w) => w.id === snap.activeWorkspaceId)
  if (!ws) return
  const candidates = ws.panes.map((p) => ({ id: p.id, engine: p.engine ?? null }))
  const target = pickDropTarget(candidates, underId, focusedId)
  if (!target) return
  const payload = formatDroppedPaths(paths, pathShellForPane({ engine: target.engine }))
  if (!payload) return
  await pq.terminals.write(target.id, payload)
}

export interface PaneQuotaEvent {
  paneId: string
  workspaceId: string
  engine: string
  signal: { kind: string; matched: string; message: string }
}

export interface PaneModeResult {
  ok: boolean
  mode: AgentMode
  injected: boolean
  reason?: string
  promptFile?: string
}

export interface PaneSwitchResultEvent extends SwitchEngineOutcome {
  paneId: string
}

/** Subscribe to `pane:switch-result` emitted after every engine switch. */
export function onPaneSwitchResult(cb: (r: PaneSwitchResultEvent) => void): () => void {
  if (!isTauriHost()) return () => {}
  const unsub = subscribe<PaneSwitchResultEvent>('pane:switch-result', (p) => {
    if (!p || typeof p.paneId !== 'string') return
    cb(p)
  })
  return () => unsub()
}

/** Tauri-only: send one bracketed paste + a separate Enter (200 ms pause). */
export async function paneSendPrompt(paneId: string, text: string): Promise<boolean> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<boolean>('pane_send_prompt', { payload: { paneId, text } })
}

/** Tauri-only: re-paste the saved handoff brief for this pane's thread. */
export async function paneRepasteBrief(paneId: string): Promise<boolean> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<boolean>('pane_repaste_brief', { paneId })
}

export interface ModePrompts {
  plan: string
  build: string
  planDir: string
}

/** Tauri-only: persist Build/Plan mode and inject the exact Polish prompt. */
export async function paneSetMode(input: {
  workspaceId: string
  paneId: string
  mode: AgentMode
  inject?: boolean
}): Promise<PaneModeResult> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<PaneModeResult>('pane_set_mode', { payload: input })
}

/** Tauri-only: read-only Plan/Build prompt preview for Settings. */
export async function paneGetModePrompts(workspaceId?: string): Promise<ModePrompts> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<ModePrompts>('pane_get_mode_prompts', { workspaceId: workspaceId ?? null })
}

export type CliUpdateStatus =
  | 'pending'
  | 'checking'
  | 'running'
  | 'updated'
  | 'upToDate'
  | 'skippedManual'
  | 'lockedRunning'
  | 'failed'

export interface CliUpdateItem {
  id: string
  name: string
  status: CliUpdateStatus
  fromVersion?: string
  toVersion?: string
  latestVersion?: string
  reason?: string
  command?: string
  logTail?: string
  startedAt?: number
  elapsedMs?: number
}

export interface CliUpdateSnapshot {
  running: boolean
  current?: string
  done: number
  total: number
  items: CliUpdateItem[]
}

/** Tauri-only: check installed CLI versions (parallel `--version` + npm view). */
export async function cliUpdateCheck(): Promise<CliUpdateSnapshot> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<CliUpdateSnapshot>('cli_update_check')
}

/** Tauri-only: start `Update all` in the backend (same as top-bar sync). */
export async function cliUpdateAll(options: {
  ids?: string[]
  stopRunning?: boolean
} = {}): Promise<CliUpdateSnapshot> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<CliUpdateSnapshot>('cli_update_all', {
    options: {
      ids: options.ids ?? null,
      stopRunning: options.stopRunning ?? false
    }
  })
}

/** Tauri-only: retry a single engine update. */
export async function cliUpdateRetry(
  id: string,
  stopRunning = false
): Promise<CliUpdateSnapshot> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<CliUpdateSnapshot>('cli_update_retry', { id, stopRunning })
}

/** Tauri-only: live `cli:update` snapshots emitted by the Rust updater. */
export function onCliUpdate(cb: (snap: CliUpdateSnapshot) => void): () => void {
  if (!isTauriHost()) return () => {}
  const unsub = subscribe<CliUpdateSnapshot>('cli:update', (snap) => {
    if (!snap || typeof snap !== 'object' || !Array.isArray(snap.items)) return
    cb(snap)
  })
  return () => unsub()
}

/** Subscription for `pane:quota`. */
export function onPaneQuota(cb: (p: PaneQuotaEvent) => void): () => void {
  if (!isTauriHost()) return () => {}
  const unsub = subscribe<PaneQuotaEvent>('pane:quota', (p) => {
    if (!p || typeof p.paneId !== 'string') return
    cb(p)
  })
  return () => {
    unsub()
  }
}

async function installNativeDrop(pq: PqAPI): Promise<void> {
  try {
    const { getCurrentWebview } = await import('@tauri-apps/api/webview')
    const webview = getCurrentWebview()
    await webview.onDragDropEvent((event) => {
      const payload = event.payload
      if (payload.type !== 'drop' || !payload.paths.length) return
      void handleNativeDrop(pq, payload.paths, payload.position)
    })
  } catch (e) {
    console.error('[pqTERM] drag-drop listener failed:', e)
  }
}

let latestSnapshot: AppSnapshot | null = null
let modeShortcutInstalled = false

function matchesModeShortcut(e: KeyboardEvent, shortcut: ModeShortcut): boolean {
  if (shortcut === 'alt-p') {
    return e.altKey && !e.ctrlKey && !e.metaKey && (e.code === 'KeyP' || e.key.toLowerCase() === 'p')
  }
  if (shortcut === 'ctrl-dot') {
    return e.ctrlKey && !e.altKey && !e.metaKey && (e.code === 'Period' || e.key === '.')
  }
  return e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey && e.key === 'Tab'
}

function onModeShortcut(e: KeyboardEvent): void {
  if (e.defaultPrevented || e.repeat) return
  const shortcut: ModeShortcut = latestSnapshot?.ui?.modeShortcut ?? 'alt-p'
  if (!matchesModeShortcut(e, shortcut)) return
  const active = document.activeElement as HTMLElement | null
  if (!active) return
  const paneEl = active.closest?.('[data-pane-id]') as HTMLElement | null
  if (!paneEl) return
  const tag = active.tagName
  const isXterm =
    active.classList?.contains('xterm-helper-textarea') || !!active.closest?.('.xterm')
  if (
    (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || active.isContentEditable) &&
    !isXterm
  ) {
    return
  }
  const paneId = paneEl.dataset.paneId
  const snap = latestSnapshot
  if (!paneId || !snap) return
  const ws = snap.workspaces.find((w) => w.panes.some((p) => p.id === paneId))
  const pane = ws?.panes.find((p) => p.id === paneId)
  if (!ws || !pane || !pane.engine || pane.engine === 'shell' || pane.engine === 'cmd') return
  const mode: AgentMode = pane.mode === 'plan' ? 'build' : 'plan'
  e.preventDefault()
  e.stopPropagation()
  void paneSetMode({ workspaceId: ws.id, paneId, mode }).catch((err) =>
    console.error('[pqTERM] mode shortcut failed:', err)
  )
}

/** Global Build ↔ Plan shortcut (ui.modeShortcut) for the focused terminal pane. */
function installModeShortcut(): void {
  if (modeShortcutInstalled) return
  modeShortcutInstalled = true
  void call<AppSnapshot>('state_load')
    .then((s) => {
      if (s && Array.isArray(s.workspaces)) latestSnapshot = s
    })
    .catch(() => {})
  subscribe<AppSnapshot>('state:changed', (s) => {
    if (s && Array.isArray(s.workspaces)) latestSnapshot = s
  })
  window.addEventListener('keydown', onModeShortcut, true)
}

/** Install `window.pq` inside the Tauri webview. */
export function installTauriBridge(): void {
  if (typeof window === 'undefined' || window.pq || !isTauriHost()) return
  const pq = createBridge()
  window.pq = pq
  installZoomShortcuts()
  installModeShortcut()
  void installNativeDrop(pq)
}

export type BrowserBackendKind = 'embedded' | 'cdp' | null

export interface BrowserLockInfo {
  holder?: string | null
  emergency_stop?: boolean
}

export interface BrowserStatus {
  connected: boolean
  backend?: BrowserBackendKind
  port?: number | null
  kind?: string | null
  profileDir?: string
  embeddedOpen?: boolean
  embeddedVisible?: boolean
  url?: string
  title?: string
  error?: string
  lock?: BrowserLockInfo
}

export interface BrowserBounds {
  x: number
  y: number
  width: number
  height: number
}

export interface BrowserCandidate {
  kind: string
  label: string
  path: string
}

export interface BrowserChangePayload {
  status: BrowserStatus
  lock?: BrowserLockInfo
  approvalResolved?: string
  allow?: boolean
  [key: string]: unknown
}

export interface BrowserApproval {
  id: string
  paneId: string
  action: string
  args: Record<string, unknown>
  timeoutMs: number
}

/** Tauri-only: built-in WebView2 browser + external CDP controls. */
export const browser = {
  status: () => call<BrowserStatus>('browser_status'),
  detectExternal: () => call<BrowserCandidate[]>('browser_detect_external'),
  launchExternal: (kind: string, port?: number) =>
    call<Record<string, unknown>>('browser_launch_external', { kind, port: port ?? null }),
  connectCdp: (port: number) =>
    call<BrowserStatus>('browser_connect_cdp', { port }),
  disconnect: () => call<boolean>('browser_disconnect'),
  openEmbedded: (url?: string | null, bounds?: BrowserBounds | null) =>
    call<Record<string, unknown>>('browser_open_embedded', {
      url: url ?? null,
      bounds: bounds ?? null
    }),
  closeEmbedded: () => call<Record<string, unknown>>('browser_close_embedded'),
  setBounds: (b: BrowserBounds) =>
    call<Record<string, unknown>>('browser_set_bounds', {
      x: b.x,
      y: b.y,
      width: b.width,
      height: b.height
    }),
  setVisible: (visible: boolean) =>
    call<Record<string, unknown>>('browser_set_visible', { visible }),
  nav: (action: 'back' | 'forward' | 'reload' | 'go', url?: string) =>
    call<Record<string, unknown>>('browser_nav', { action, url: url ?? null }),
  setAccess: (workspaceId: string, paneId: string, access: 'off' | 'read-only' | 'full' | 'ask') =>
    call<Record<string, unknown>>('browser_set_access', { workspaceId, paneId, access }),
  emergencyStop: (stopped: boolean) => call<BrowserStatus>('browser_emergency_stop', { stopped }),
  unlock: () => call<boolean>('browser_unlock'),
  resolveApproval: (id: string, allow: boolean) =>
    call<boolean>('browser_resolve_approval', { id, allow }),
  onChange: (cb: (payload: BrowserChangePayload) => void) => {
    if (!isTauriHost()) return () => {}
    const unsub = subscribe<BrowserChangePayload>('browser:changed', (p) => {
      if (!p || typeof p !== 'object' || !p.status) return
      cb(p)
    })
    return () => unsub()
  },
  onApproval: (cb: (a: BrowserApproval) => void) => {
    if (!isTauriHost()) return () => {}
    const unsub = subscribe<BrowserApproval>('browser:approval', (a) => {
      if (!a || typeof a.id !== 'string' || typeof a.paneId !== 'string' || typeof a.action !== 'string')
        return
      cb(a)
    })
    return () => unsub()
  }
}

export interface BrainChangeEvent {
  paneId: string
  round: number
  maxRounds: number
  paused: boolean
  lastDirectiveKind?: string
  lastDirectivePayload?: string
  repeatedErrorCount?: number
  decision?: string
  site?: string
  orchestrator?: boolean
  workspaceId?: string
  lastErrorSig?: string | null
}

export interface BrainSendResult {
  reply: string
  directive: string
  payload: string
  site: string
  round: number
  maxRounds: number
  decision: string
  reminder: string
  paused: boolean
}

/** Tauri-only: enable/disable WebOrchestrator or change its max rounds. */
export async function paneSetOrchestrator(input: {
  workspaceId: string
  paneId: string
  enabled: boolean
  maxRounds?: number
}): Promise<BrainChangeEvent> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<BrainChangeEvent>('pane_set_orchestrator', { payload: input })
}

/** Tauri-only: current loop state (round, max rounds, paused, last directive). */
export async function brainState(paneId: string): Promise<BrainChangeEvent> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<BrainChangeEvent>('brain_state', { paneId })
}

/** Tauri-only: reset the round and error counters (UI only). */
export async function brainReset(paneId: string): Promise<BrainChangeEvent> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<BrainChangeEvent>('brain_reset', { paneId })
}

/** Tauri-only: pause the WebOrchestrator loop. */
export async function brainStop(paneId: string): Promise<BrainChangeEvent> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<BrainChangeEvent>('brain_stop', { paneId })
}

/** Tauri-only: build the compact report (`git diff --stat` + session tail). */
export async function brainBuildAutoReport(workspaceId: string, paneId: string): Promise<string> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<string>('brain_build_auto_report', { workspaceId, paneId })
}

/** Tauri-only: user-initiated send to the Brain (same exchange as brain ask/report). */
export async function brainSendText(input: {
  workspaceId: string
  paneId: string
  text: string
  errorSig?: string | null
}): Promise<BrainSendResult> {
  if (!isTauriHost()) throw new Error('tylko w hoście Tauri')
  return call<BrainSendResult>('brain_send_text', {
    workspaceId: input.workspaceId,
    paneId: input.paneId,
    text: input.text,
    errorSig: input.errorSig ?? null
  })
}

/** Live `brain:changed` events (safe disposed unsubscribe on unmount). */
export function onBrainChange(cb: (p: BrainChangeEvent) => void): () => void {
  if (!isTauriHost()) return () => {}
  const unsub = subscribe<BrainChangeEvent>('brain:changed', (p) => {
    if (!p || typeof p.paneId !== 'string') return
    cb(p)
  })
  return () => unsub()
}

export { isTauriHost }
