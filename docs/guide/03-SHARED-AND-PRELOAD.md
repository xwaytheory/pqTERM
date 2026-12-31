# 03 — Moduły współdzielone (`src/shared/`) i preload (`src/preload/`)

## `src/shared/`

Importy między plikami shared (i w testach) mają **jawne `.ts`** — `node --experimental-strip-types`
nie rozwiązuje bezrozszerzeniowych importów. Nie „poprawiać" tego.

### `types.ts`

- **`EngineId`** — unia 26 identyfikatorów:
  `'grok' | 'omp' | 'pi' | 'hermes' | 'opencode' | 'codex' | 'claude' | 'qwen' | 'dsh' | 'gemini' | 'crush' |
  'aider' | 'copilot' | 'antigravity' | 'zcode' | 'ori' | 'cursor' | 'freebuff' | 'kimi' | 'cline' | 'qoder' |
  'baicode' | 'kilocode' | 'codebuddy' | 'shell' | 'cmd'`
  (kolejność w `ENGINE_ORDER` jest źródłem prawdy dla UI i `parseEngine`).
- `isRawShell(id)` — `true` dla `'shell'`, `'cmd'` (surowe powłoki: bez auto-approve, bez seeda handoffu).
- `LayoutId = number` — liczba pane'ów w siatce (`paneCount(layout)`); `MAX_PANES`.
- `EngineAction = 'install' | 'update' | 'uninstall'`.
- `EngineSpec`/`ModelChoice` — patrz `engines.ts`; `ModelChoice = { id: string; ... }`.
- `AuthProvider = 'google' | 'local'`; `UserSession = { email; name; provider: AuthProvider; signedInAt: number }`.
- `GoogleOAuthConfig = { clientId: string; clientSecret: string }`.
- `AppSnapshot = { user: UserSession | null; google: GoogleOAuthConfig; workspaces: Workspace[];
  activeWorkspaceId: string | null; providers: Provider[]; sidebarOpen: boolean;
  notifications: NotificationSettings; ui: UiSettings }`.
- `Workspace = { id; title; cwd; layout: LayoutId; panes: PaneState[]; createdAt; updatedAt; zoomedPaneId?: string | null }`.
- `PaneState = { id; engine: EngineId | null; title; titleLocked?: boolean; model?: string | null;
  area?: Area; sessionId?: string; parentSessionId?: string; sessionHandle?: string }`.
- `PanePatch = Partial<{ engine: EngineId | null; model: string | null; title: string; titleLocked: boolean }>`.
- `NotificationSettings = { enabled: boolean; sound: boolean }`; `DEFAULT_NOTIFICATIONS`.
- `UiSettings`, `DEFAULT_UI`, `sanitizeUi(patch, prev)`, `UI_ZOOM_MIN`, `UI_ZOOM_MAX` — accent, font terminala,
  kursor, scrollback, zoom (patrz `ui.ts` i SettingsModal).
- `SyncEvent = { running: boolean; line: string; done?: number; total?: number }`.
- `ACTIVITY_LABELS` — mapa rodzajów aktywności na etykiety PL.
- `SnapZone` — strefy snapowania pane (patrz `grid.ts`/`snapAreas`).
- **`parseGridIntent(line)`** — wykrywa polecenie „uruchom w pozostałych/innych pane'ach" (PL+EN):
  regex m.in. `pozosta[łl]…`, `w reszcie`, `innych okn`, `wszystk… okn`, `other panes?`, `remaining panes?`,
  `all panes?`, `wszystkich pane`, `w pozosta`; wyciąga payload w cudzysłowach (`„""…”)`) lub po
  `prompt|zadaj|napisz|powiedz` z dwukropkiem/myślnikiem oraz nazwę silnika (skan `ENGINE_ORDER`,
  `claude code` → `claude`). Używane przez remote/komendy głosowe/bridge do „fill".

### `grid.ts` (492 linie, testy 374)

Czysta matematyka siatki (bez DOM/Electrona). Stałe i funkcje:
- `GRID_GAP = 6` (px odstęp między pane'ami).
- `FULL = { x:0, y:0, w:1, h:1 }` (współrzędne znormalizowane 0..1).
- `splitInto`, `splitFromCells` — dzielenie największej komórki na pół, bezpiecznik iteracji 4096.
- `orientFor(area)` — `area.w >= area.h ? 'v' : 'h'` (orientacja podziału).
- `defaultAreas(n)` — domyślny układ równomierny dla n pane'ów.
- `resolveAreas(panes)` — area per pane (z fallbackiem `defaultAreas`).
- `applyAreasToPanes(panes, areas)` — ustawia `area` pane'om po `id`.
- `snapAreas(n, idx, zone)` — snap pane do strefy (`zone`: lewa/prawa/góra/dół/…/`'full'`); zwraca nowe area'y lub `null`.
- `resizePanes(areas, paneId, edge, dx, dy)` — zmiana rozmiaru krawędzią; `RESIZE_EDGES`, `type ResizeEdge`.
- Re-eksport `MIN_PANE_W`, `MIN_PANE_H`, `paneUnderMin`.
- Zasady: obszary znormalizowane; resize respektuje minima; `workspaces:snapPane` z `zone==='full'` ustawia
  `zoomedPaneId` (zoom), nie zmienia area'ów.

### `engineSwitch.ts` (35, testy 73)

- `CONTEXT_SOURCES = ['opencode', 'omp', 'codebuddy']` — silniki, z których można przenieść kontekst.
- `canSwitchWithContext(engine)` — czy źródło wspiera checkpoint/import.
- `switchTargets(...)` — lista celów przełączenia (z kontekstem lub czystych) dla menu `EngineSwitchMenu`.
- Logika przełączenia w main: `panes:switchEngine` → `handoffPane` (patrz 06).

### `order.ts` (+test)

- `reorderByIds(items, ids)` — zwraca nową tablicę w kolejności `ids` (walidacja w `workspaces:reorder`:
  niepusta ≤64, id string 1..128, długość zachowana, no-op gdy brak zmiany). Testy `order.test.ts`.

### `httpUrl.ts` (+test)

- `isHttpUrl(url)` — akceptuje tylko `http:`/`https:` (używane przy `openUrl`, `setWindowOpenHandler`, `will-navigate`).

### `term-geometry.ts` (+test)

- `PTY_MIN_COLS`, `PTY_MIN_ROWS` i geometria terminala (xterm ↔ PTY) — używane przez `pty-manager` i `TerminalPane`.

### `term-stream.ts` (+test)

- `appendTail(prev, data, cap?)` — dołączanie do bufora z limitem (scrollback PTY), używane w `appendBuf`.
- Logika `dropUntil`/sekwencji dla replay vs live (patrz `TerminalPane`: `stream.dropUntil = res.seq`,
  „Never shift() here: a dropped chunk tears the escape sequence that follows").

### `ui.ts` (+test)

- `DEFAULT_UI`, `sanitizeUi`, `UI_ZOOM_MIN`/`UI_ZOOM_MAX`, typ `UiSettings` — walidacja ustawień UI
  (te same reguły dla loadera stanu i IPC `ui:set`).

### `engine-parity.test.ts`

Test parytetu specyfikacji silników Electron ↔ Rust (`src-tauri/src/engines.rs`? / `crates/pq-core`).

---

## `src/preload/`

### `host.ts` (1 linia)

Pojedynczy re-eksport/typ dla preload (aby preload nie importował bezpośrednio `electron`? — sprawdzić w pliku).

### `index.d.ts` (9 linii)

Deklaracja `window.pq: PqAPI` (global augmentation).

### `index.ts` (256 linii)

- `scrub(e: unknown)` — usuwa prefix `^Error invoking remote method '[^']+': (Error: )?` i podmienia `electron` → `pq`
  w komunikatach błędów.
- `invoke<T>(channel, ...args): Promise<T>` — `ipcRenderer.invoke` + `scrub`.
- `on(channel, cb)` — subskrypcja z `ipcRenderer.on` zwracająca funkcję odsubskrybowania.
- `window.pq` (przez `contextBridge.exposeInMainWorld('pq', api)`):
  - `pq.app`:
    - `minimize()`, `maximize()`, `close()` — `ipcRenderer.send('window:*')`,
    - `version(): Promise<string>` → `app:version`,
    - `info(): Promise<{ mode: 'dev'|'prod'; name: string; edition: 'pq'|'dev'|'test'; build: number; version: string }>` → `app:info`,
    - `toggleSidebar()` → `app:toggleSidebar`,
    - `openUrl(url)` → `app:openUrl` (main waliduje `isHttpUrl`).
  - `pq.update.check(): Promise<string | null>` → `update:check` (uruchamia `pqterm-update.cjs --check`, parsuje
    ostatnią linię JSON `{notice:{text}}`; tekst 1..399 znaków inaczej `null`).
  - `pq.state`: `load()`, `onChange(cb)` (`state:changed`).
  - `pq.sync`: `start()`, `last()`, `onEvent(cb)` (`sync:event`).
  - `pq.pty` (nazwy metod w `index.ts`): spawn, write, resize, kill, buffer, onData, onExit, clipboard, itd.
  - `pq.board`: `get()`, `onChange(cb)` (`board:changed`).
  - `pq.remote`: `info()`, `start()`, `stop()`, `regenPin()`, `onChange(cb)` (rejestruje `remote:changed`,
    zwraca unsubscribe).
  - `pq.auth`, `pq.providers`, `pq.engines`, `pq.workspaces`, `pq.notifications`, `pq.ui`, `pq.activity`,
    `pq.panes` — odwzorowanie kanałów z 04.
- Pełna lista kanałów w [04-IPC-AND-PROTOCOLS.md](04-IPC-AND-PROTOCOLS.md).
