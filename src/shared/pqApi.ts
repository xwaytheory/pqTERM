import type {
  AppSnapshot,
  BoardSnapshot,
  EngineAction,
  EngineId,
  GoogleOAuthConfig,
  LayoutId,
  NotificationSettings,
  PaneActivity,
  PanePatch,
  ProviderInfo,
  RemoteInfo,
  SnapZone,
  SyncEvent,
  UiSettings,
  UsageMap,
  UserSession,
  Workspace
} from './types.ts'
import type { ResizeEdge } from './grid.ts'

/** Contract between the renderer and the Tauri host (`window.pq`). */
export interface PqAPI {
  app: {
    minimize: () => void
    maximize: () => void
    close: () => void
    version: () => Promise<string>
    info: () => Promise<{
      mode: 'dev' | 'prod'
      name: string
      edition: 'pq' | 'dev' | 'test'
      build: number
      version: string
    }>
    toggleSidebar: () => Promise<void>
    openUrl: (url: string) => Promise<void>
  }
  update: {
    check: () => Promise<string | null>
  }
  remote: {
    info: () => Promise<RemoteInfo>
    start: () => Promise<RemoteInfo>
    stop: () => Promise<RemoteInfo>
    regenPin: () => Promise<RemoteInfo>
    onChange: (cb: (info: RemoteInfo) => void) => () => void
  }
  sync: {
    start: () => Promise<void>
    last: () => Promise<SyncEvent>
    onEvent: (cb: (ev: SyncEvent) => void) => () => void
  }
  usage: {
    get: () => Promise<UsageMap>
    onChange: (cb: (m: UsageMap) => void) => () => void
  }
  activity: {
    get: () => Promise<Record<string, PaneActivity>>
    focus: (workspaceId: string | null, paneId: string | null) => Promise<void>
    onChange: (cb: (paneId: string, activity: PaneActivity | null) => void) => () => void
    onFocus: (cb: (workspaceId: string, paneId: string) => void) => () => void
  }
  notifications: {
    set: (settings: NotificationSettings) => Promise<void>
  }
  ui: {
    set: (patch: Partial<UiSettings>) => Promise<void>
  }
  board: {
    get: () => Promise<BoardSnapshot | null>
    onChange: (cb: (snap: BoardSnapshot) => void) => () => void
  }
  state: {
    load: () => Promise<AppSnapshot>
    onChange: (cb: (snap: AppSnapshot) => void) => () => void
  }
  auth: {
    google: () => Promise<UserSession>
    local: (email: string, name: string) => Promise<UserSession>
    signOut: () => Promise<void>
    saveGoogleConfig: (cfg: GoogleOAuthConfig) => Promise<void>
  }
  providers: {
    scan: () => Promise<ProviderInfo[]>
    setEnabled: (id: EngineId, enabled: boolean) => Promise<void>
    setModel: (id: EngineId, modelId: string, enabled: boolean) => Promise<void>
  }
  workspaces: {
    create: (input: {
      title: string
      cwd: string
      layout: LayoutId
      engines: EngineId[]
    }) => Promise<Workspace>
    update: (id: string, patch: Partial<Workspace>) => Promise<void>
    remove: (id: string) => Promise<void>
    reorder: (ids: string[]) => Promise<void>
    select: (id: string | null) => Promise<void>
    pickFolder: () => Promise<string | null>
    openFolder: (id: string) => Promise<void>
    setLayout: (id: string, layout: LayoutId) => Promise<void>
    setPane: (workspaceId: string, paneId: string, patch: PanePatch) => Promise<void>
    swapPanes: (workspaceId: string, aId: string, bId: string) => Promise<void>
    resizePane: (
      workspaceId: string,
      paneId: string,
      edge: ResizeEdge,
      dx: number,
      dy: number
    ) => Promise<void>
    snapPane: (workspaceId: string, paneId: string, zone: SnapZone) => Promise<void>
    addPane: (workspaceId: string) => Promise<boolean>
    removePane: (workspaceId: string, paneId: string) => Promise<boolean>
  }
  files: {
    pathFor: (file: File) => string
  }
  panes: {
    fill: (input: { engine: string; prompt?: string; skipPaneId?: string }) => Promise<number[]>
    switchEngine: (input: {
      workspaceId: string
      paneId: string
      engine: EngineId
      withContext: boolean
    }) => Promise<{
      ok: boolean
      checkpoint: string | null
      reason?: string
    }>
  }
  engines: {
    lifecycle: (id: EngineId, action: EngineAction) => Promise<{ ok: boolean; message: string }>
  }
  terminals: {
    spawn: (input: {
      paneId: string
      workspaceId: string
      engine: EngineId
      model?: string
      cols?: number
      rows?: number
    }) => Promise<{
      id: string
      replay: string
      replaySeq: number
      existed?: boolean
      replayCols?: number
      replayRows?: number
    }>
    buffer: (paneId: string) => Promise<{
      data: string
      seq: number
      cols?: number
      rows?: number
    }>
    write: (paneId: string, data: string) => void
    resize: (paneId: string, cols: number, rows: number) => void
    kill: (paneId: string) => Promise<void>
    clipboardRead: () => Promise<string>
    clipboardReadImage: () => Promise<string>
    clipboardWrite: (text: string) => Promise<void>
    onData: (cb: (paneId: string, data: string, seq: number) => void) => () => void
    onExit: (cb: (paneId: string, code: number) => void) => () => void
  }
}

declare global {
  interface Window {
    pq: PqAPI
  }
}
