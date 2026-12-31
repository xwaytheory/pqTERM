# 02 — Proces główny (`src/main/`)

Wszystkie moduły main to TypeScript (strict, `tsconfig.node.json`). Testy `*.test.ts` leżą
obok modułów i są uruchamiane przez `node --experimental-strip-types --test` (poza TS projektami).
Poniżej: lista plików z liczbą linii, eksporty/stałe/wartości i opis zachowania.

Spis plików (`src/main/`, 51 plików `.ts`):

```
attention.ts 45 (+test 51)      auth.ts 368                      board.ts 356 (+test 70)
bridge.ts 232 (+test 121)       db-title.ts 31 (+test 40)        engines.ts 448
env.ts 81                       handle-capture.ts 151 (+test 146) handoff.ts 59 (+test 29)
host.ts 12                      index.ts 2196                    install-scripts.ts 206 (+test 184)
ledger.ts 163 (+test 88)        opencode-session.ts 94            opencode-title.ts 18
osc-notify.ts 102 (+test 75)    osc-title.ts 99 (+test 116)       pane-activity.ts 298 (+test 269)
pane-title.ts 38 (+test 44)     pqterm-ctl.ts 134                 pqterm-update.test.ts 175
profile-state.ts 11 (+test 21)  providers.ts 252                  pty-manager.ts 359
remote.ts 746                   resolve-launch.ts 242             resume.ts 238 (+test 104)
session-adapters.ts 102         session-carry.ts 163              session-import.ts 86 (+test 63)
session-native.ts 190 (+test 127) session-transcripts.ts 164 (+test 99) store.ts 124
sync.ts 174                     trust.ts 281 (+test 34)           usage.ts 306
voice-host.ts 690 (+smoke 376)  ws-coalesce.ts 97 (+test 88)
```

---

## `index.ts` (2196 linii)

Moduł spinający. Importuje m.in. `host.ts` (`app, BrowserWindow, clipboard, dialog, ipcMain, Notification, session, shell`),
`env.ts` (`productName, runningDev, editionId, buildNumber, profileDirName`), `shared/types`, `shared/grid`,
`shared/order`, `shared/httpUrl`, `store`, `trust`, `providers`, `auth`, `pty-manager`, `pane-activity`,
`engines`, `sync`, `install-scripts`, `board`, `usage`, `bridge`, `remote`, `resume`, `ledger`, `session-adapters`,
`handoff`, `session-carry`, `handle-capture`, `voice-host`, `pane-title`, `opencode-title`.

### Stan globalny
- `state: AppSnapshot` — inicjalizowany domyślnie: `{ user:null, google:{clientId:'',clientSecret:''}, workspaces:[], activeWorkspaceId:null, providers:[], sidebarOpen:true, notifications:{...DEFAULT_NOTIFICATIONS}, ui:{...DEFAULT_UI} }`.
- `mainWindow: BrowserWindow | null`, `focusedPaneId: string | null`, `paneNotifications: Map<string, Notification>`,
  `activityTimer`, `titlePoller`, `titlePollBusy`, `lastSerializedState`, `switchingPanes: Set<string>`,
  `lastInputAt: Map<string, number>`, `pendingTitlePanes: Set<string>`, `titleFlushTimer`, `zoomPersistTimer`.
- `board = new BoardHub()`, `bridge: PaneBridge`, `remote: RemoteHub`, `syncer = new EngineSync(...)`, `usage = new UsageHub()`.
- `ptys = new PtyManager(() => mainWindow, { extraEnv, onStart, onInput, onOutput, onExit, onNotice, onTitle })`.

### Hooki PtyManagera w `index.ts`
- `extraEnv(paneId)`: `PQ_SLOT` (slot 1-based w **własnym** workspace pane'a) + `board.extraEnv(paneId)` + `bridge.envFor(paneId, slot)`.
- `onStart(paneId, engine)`: `activity.start(paneId, { agent: !isRawShell(engine) })` (engin ze spawnu, nie ze state — handoff spawnuje przed przepisaniem).
- `onInput`: rejestruje `lastInputAt.set(paneId, Date.now())` (seed handoffu nie sklei się z pisaniem) + `activity.input(paneId)`.
- `onOutput`: `activity.output`, `board.onOutput`, `remote?.pushTerm`.
- `onExit(paneId, code, intentional)`: `activity.exit`, `board.paneEnd`, `remote?.pushExit`; jeśli `!intentional` → `writePaneCheckpoint(paneId)` (crash = automatyczny trigger checkpointu).
- `onNotice(paneId, notice)`: `activity.notice(title, body)` + `notifyPane(paneId, paneAlertTitle(paneId, notice.title), notice.body)`.
- `onTitle(paneId, title)`: `applyAutoTitle(paneId, title)`.

### Funkcje pomocnicze
- `paneIsFocused(paneId)` — czy pane jest w aktywnym workspace, nie ukryty zoomem i okno ma focus.
- `notifyPane(paneId, title, body)` — `new Notification` z guardami (`state.notifications.enabled`, deduplikacja `paneNotifications`, `sound`?), klik → fokus okna/pane, zamykanie po `close`.
- `paneAlertTitle(paneId, cliTitle?)` — bazuje na `titleLocked`/tytule pane/a lub nazwie silnika.
- `MODEL_RE = /^[\w./:+-]{1,128}$/` — walidacja modelu.
- `validPanePatch(patch)` — `engine` ∈ `ENGINE_SPECS` lub `null`, `model` zgodny `MODEL_RE` lub `null`, `title` string, `titleLocked` boolean.
- `ledgerRoot()` = `checkpointRoot(process.env.LOCALAPPDATA || app.getPath('userData'), profileDirName())`.
- `repoChanges(cwd)` — `git status --porcelain --untracked-files=no` (timeout 5000, `windowsHide`, maxBuffer 1 MiB), obcina do pierwszych 40 linii, nigdy nie rzuca (pane już umiera).
- `interface PaneCheckpoint { path: string; transcript: Transcript }`.
- `writePaneCheckpoint(paneId)` — znajdź workspace+pane; wymaga `engine` i `sessionId`; kandydaci na handle:
  `pane.sessionHandle` oraz (dla `codebuddy` z żywym pid) `codebuddyTraceHandle(pid)`; brak handle → `null`
  („pusty checkpoint wyglądałby jak kontekst"). Czyta transkrypt `readTranscript(engine, {cwd, handle, target: provider?.resolvedPath})`,
  preferuje kandydata z niepustymi `events`, aktualizuje `pane.sessionHandle` jeśli inny; zapisuje `writeCheckpoint(ledgerRoot(), {...})` z `changes: await repoChanges(cwd)`.
- `captureHandleLater(paneId, since = Date.now())` — 20 iteracji co 500 ms: tylko dla `codebuddy` bez `sessionHandle`,
  `captureCodebuddyHandle(pid, ws.cwd, since-5000)`; wiąże uchwyt jeśli PTY żyje.
- `waitForPrompt(paneId, timeoutMs = 25000)` — czeka aż `ptys.buffer(paneId).seq` przestanie się zmieniać:
  pierwsza zmiana (`seq > 0`), potem `now - firstAt >= 4000 && now - quietSince >= 1500`; loop co 120 ms.
  Zwraca `firstAt > 0` przy timeout.
- `switchingPanes` — lock jednego przełączenia na pane (blokuje podwójny klik).
- `handoffPane(paneId, engine, opts: { withContext?: boolean })` → `Promise<{ok, checkpoint, reason?}>`:
  walidacje (`nie ma takiego pane`, `to CLI już działa w tym oknie`, `przełączanie tego okna już trwa`,
  `okno jest puste — uruchom silnik z pickera`, `silnik niezainstalowany`), zapis checkpointu (gdy `withContext`),
  ponowne sprawdzenie stanu, `carrySession` (gdy `withContext && status==='ok' && events.length>0`) → import
  rozmowy do docelowego CLI (`carried.handle`, `carried.args`), `mintSessionId()`, spawn,
  jeśli spawn nie żyje → pane wraca do `idle` (`engine:null,title:'idle'`, komunikat
  `nowy CLI nie wystartował — stare CLI zostało zatrzymane`), inaczej aktualizacja stanu:
  `engine`, `sessionId:nextSessionId`, `parentSessionId: p.sessionId`, `sessionHandle: importedHandle ?? undefined`,
  `model: undefined`, `title: nextTitle` (zachowuje tytuł zadania: `pane.titleLocked` lub tytuł ≠ nazwa starego silnika;
  inaczej nazwa nowego). Jeśli `importedHandle` → zwrot `rozmowa przeniesiona do <nazwa>` (bez seedu).
  Bez kontekstu → `{ok:true,checkpoint:null}`. Raw shell → `powłoka nie przyjmuje seeda — kontekst: <checkpoint>`.
  Brak `waitForPrompt` → `checkpoint zapisany, ale CLI nie odpowiedział — wklej seed ręcznie: <checkpoint>`.
  Jeśli pane zmienił silnik/sessionId → `pane zmienił się w trakcie — seed pominięty`. Jeśli użytkownik pisał
  (`lastInputAt > spawnAt`) → `wpisałeś już tekst — seed pominięty, kontekst: <checkpoint>`.
  Inaczej `ptys.write(paneId, seed + '\r')`, wynik `nie udało się przenieść rozmowy — nowy CLI dostał seed`.
  Blokada `switchingPanes` zwalniana w `finally`.
- `requireRenderer(event)` — sprawdza nadawcę (patrz 01). Throw `Invalid renderer sender`.
- `sessionsDir()` = `<userData>/sessions`; `sessionLogPath(wsId, paneId)` = `<sessionsDir>/<wsId>/<paneId>.log`;
  `sessionSeed(wsId, paneId)` = `{data: zawartość logu lub ''}` (feature `seedBuf`).
- `restoreSession(ws, pane)` — jeśli `pane.engine`: `describe()` → jeśli żywy (same engine+ws) return; buduje
  `extraArgs` z `spec.args` + `modelFlag(model)`; `pickResume(ws.id, engine, pane.id, pane.sessionHandle)` →
  `resumeFlag`; `shouldClearHandle` → czyści handle; nadaje `sessionId` (`mintSessionId()`) gdy brak; `ptys.spawn(... seedBuf)`;
  `captureHandleLater`; `board.paneStart` gdy aktywny ws. Błąd → log i `pane.engine = null` (nie zwali bootu).
- `restoreSessions()` — spawn tylko aktywnego workspace, potem `persist()`.
- `persistSessions()` — zapisuje `ptys.buffer(p.id).data` do logu dla każdego pane z silnikiem; usuwa
  pliki `.log`, których nie ma już w stanie (po workspace'ach).
- `sleep(ms)`, `waitAlive(paneId, ms = 14000)` (poll co 150 ms).
- `parseEngine(raw)` — normalizuje (`toLowerCase`, usuwa `[\s_-]`), najpierw exact match w `ENGINE_ORDER`,
  potem dopasowanie `id` lub znormalizowanej `name`.
- `activeWs()`.
- `fillPanes(engineRaw, prompt, skipSlot, workspaceId?)` — patrz 01; zwraca posortowane sloty,
  które ożyły; przy `prompt` budzi się 2500 ms po spawnie, dopisuje `\r` jeśli brak `\r`/`\n`,
  pisze do każdego pane z tym silnikiem (z wyjątkiem `skipSlot`), czeka `waitAlive(p.id, 4000)`.
- `dispatchRemote(cmd)` — patrz 04 (mapa komend WS).
- `attachBoard()` — `board.detach()` + `board.attach(ws.cwd)` + `paneStart` dla żywych pane'ów z silnikiem.
- `flushTitleSideEffects()`, `applyAutoTitle(paneId, title)` — koalescencja tytułów: `TITLE_FLUSH_MS = 400`
  (ang. komentarz: OSC title side effects — board write z `git status` i persist/IPC/WS — do jednego pasa na okno).
  `adoptAutoTitle(p, title, {id,name,mark}, spec.name)`.
- `persist()` — usuwa osierocone wpisy activity (brak usera / brak pane z silnikiem), czyści `focusedPaneId`,
  **diff-guard**: `JSON.stringify(state) === lastSerializedState` → return (bez zapisu i broadcastu);
  inaczej `saveState`, `lastSerializedState = serialized`, `webContents.send('state:changed', state)`, `remote?.pushState()`.
- `startTitlePoller()` — co `POLL_MS=5000` (bez nakładania: `titlePollBusy`); dla workspace'ów z żywym
  `opencode` bez `titleLocked` pyta `queryActiveOpenCodeTitle(ws.cwd, target)` (jeden proces na workspace),
  wynik przez `applyAutoTitle`; błędy połykane. `stopTitlePoller()`.
- `newId()` = `crypto.randomUUID()`.
- `emptyPanes(layout, engines = [])` — `n = paneCount(layout)`, `defaultAreas(n)`, cykliczne silniki, tytuł = nazwa silnika lub `pane <i+1>`.
- `addPane(workspaceId)` → `false` przy `MAX_PANES`; nowy pane `{id, engine:null, title:'pane <n+1>'}`,
  re-tile `defaultAreas(panes.length)`, `layout = placed.length`, `zoomedPaneId:null` (komentarz: wcześniejsze
  dzielenie największej komórki „ginęło" pierwszy panel).
- `removePane(workspaceId, paneId)` — kill PTY, zamknięcie notyfikacji, `board.paneEnd`; ostatni pane → reset do
  `pane 1`/`engine:null`, wyczyszczone `titleLocked`, `model`, `sessionHandle`; re-tile `defaultAreas(kept.length)`;
  `layout = panes.length`, czyści zoom jeśli dotyczył.
- `brandIconPath()` — trois kandydaci j.w.
- `setZoom(next)` — clamp `UI_ZOOM_MIN..UI_ZOOM_MAX`, round do 2 miejsc, `wc.setZoomFactor(z)`, debounce zapis 250 ms.
- `createWindow()` — patrz 01.
- `findUpdateScript(start)` — szuka `scripts/pqterm-update.cjs` w `start` i do 5 rodziców; w spakowanej
  aplikacji zamienia `app.asar` → `app.asar.unpacked` (Node nie czyta asara).
- `runUpdateScript(args, timeoutMs)` — `spawn(process.execPath, [script, ...args], { cwd: dirname(script), windowsHide:true, env:{...process.env, ELECTRON_RUN_AS_NODE:'1'} })`;
  timeout → `taskkill /pid <pid> /t /f` (Windows) lub `child.kill()`; zwraca stdout (string).
- `registerIpc()` — pełna lista w 04.

### `app.*` w `index.ts` (poza `whenReady`)

- `app.setName`, `process.title`, `setAppUserModelId('com.pqterm.app')`, `setPath('userData', …)`.
- `requestSingleInstanceLock()` / `second-instance` (restore/show/focus).
- `window-all-closed`, `before-quit` j.w.
- `export { spawnVoiceHost, stopVoiceHost, shutdownVoiceHost, getActiveVoiceHost, resolveVoiceExe, isVoiceHostEnvEnabled, isVoiceHostEnabled } from './voice-host'`.

---

## `host.ts` (12 linii)

Re-eksport z `electron`: `app, BrowserWindow, clipboard, dialog, ipcMain, net, Notification, session, shell`
oraz typy `BrowserWindow as HostWindow`, `Session`. Dzięki temu testy mogą podmieniać host (mock modułu).

## `env.ts` (81 linii)

- `runningDev(): boolean` — `Boolean(process.env.ELECTRON_RENDERER_URL) || process.env.PQ_MODE === 'dev'`.
- `productName(): 'pqTERM' | 'pqTERM-dev'` — na podstawie edycji (dev → `pqTERM-dev`, inaczej `pqTERM`).
- `type EditionName = 'pqTERM' | 'pqTERM-dev' | 'pqTERM-test'`.
- `type EditionId = 'pq' | 'dev' | 'test'`.
- `resolveEdition()` / `editionId()` / `buildNumber()` / `profileDirName()` — cache; git branch/commit count
  w `app.getAppPath()` (j.w. w 01). `PQ_EDITION=test` (z `START-dev.cmd` w worktree test) wpływa na profil `pqTERM-test`.

## `store.ts` (124 linie)

- `loadState(): AppSnapshot` — czyta `pq-state.json` z `app.getPath('userData')`; brak/uszkodzenie → `empty()`;
  normalizuje (merge providerów, `sanitizePane`?).
- `saveState(state)` — atomowo: zapis `.tmp` + `renameSync`; błędy rzucane (łapane w `index.ts`).
- `empty()` — `{user:null, google:{...}, workspaces:[], activeWorkspaceId:null, providers:[], sidebarOpen:true, notifications:{...DEFAULT_NOTIFICATIONS}, ui:{...DEFAULT_UI}}`.
- `touchWorkspace(w)` — ustawia `updatedAt = Date.now()` (i zwraca nowy obiekt).
- `mergeProviders` — scala zeskanowane provider'y z zapisanymi preferencjami (enabled, models).
- Odporność na uszkodzony plik: kopia?/reset do `empty()`.

## `pty-manager.ts` (359 linii)

- `loadPty()` — leniwy `require('node-pty')` (nie ładuje natywnego modułu przed pierwszym spawnem).
- `interface PtySession { id; paneId; workspaceId; engine: EngineId; proc: IPty; alive; buf: string; seq: number;
  capCols: number; capRows: number }` — komentarz: `buf` trzymany dla redraw po przełączeniu workspace/restarcie,
  `seq` pozwala rendererowi odróżnić replay od live, `capCols/capRows` = rozmiar, dla którego sformatowany był
  bufor (ConPTY przemalowuje po resize).
- `appendBuf(prev, data)` → `appendTail` z `../shared/term-stream` (ograniczenie rozmiaru bufora).
- `envFor(cwd, extraPath?, engine?, extraEnv?)` — `sanitizeEnv({...process.env})` + `yoloEnv(engine)` (auto-approve
  dla silników) + `extraEnv` + `spec.extraPathDirs` z rozwinięciem `%USERPROFILE%`/`%APPDATA%`;
  woła `trustWorkspace(cwd)`.
- `class PtyManager` — API używane w `index.ts`: `spawn(input)`, `write(paneId, data)`, `resize(paneId, cols, rows)`,
  `kill(paneId)`, `killWorkspace(wsId)`, `killAll()`, `buffer(paneId)` → `{data, seq, cols, rows}`, `describe(paneId)`,
  `alive(paneId)`, `pidOf(paneId)`.
- Skanowanie OSC: `cleanOscTitle`/`scanOscTitle` (`osc-title.ts`), `scanOscNotices`/`cleanNoticeText`/`OscNotice` (`osc-notify.ts`),
  `OscNotice` emitowany przez hook `onNotice`.
- Min. wymiary PTY: `PTY_MIN_COLS`/`PTY_MIN_ROWS` (z `shared/term-geometry.ts`? — import z `../shared/term-geometry`).
- Na wyjściu procesu: `alive=false`, `proc.onExit` → hook `onExit(paneId, exitCode, intentional)`; `kill()` ustawia
  `intentional` (flaga).
- `extraEnv` przekazywane jako funkcja `(paneId) => Record<string,string>`.

## `engines.ts` (448 linii)

`interface EngineSpec { id: EngineId; name: string; vendor: string; color: string; binaries: string[];
args?: string[]; hint: string; models: ModelChoice[]; extraPathDirs?: string[]; modelFlag?: (m:string)=>string[];
npmPackage?: string; pipPackage?: string; selfUpdate?: string[]; logo?: string; icon?: string; mark?: string }`
— komentarz przy `logo`: preferuj abstrakcyjne monogramy zamiast wordmarków vendorów (trademark), patrz
`docs/LOGOS-INVENTORY.md`. `ENGINE_SPECS: EngineSpec[]`, `specById(id)`.

Przykładowe wpisy (zweryfikowane):
- **grok**: `args: ['--always-approve','--trust']`, `modelFlag: -m`, `extraPathDirs: ['%USERPROFILE%\\.grok\\bin']`,
  `selfUpdate: ['update']`, modele: `grok-4.6`, `grok-4.5`, `grok-4-fast`, `grok-code`.
- **omp**: `args: ['--yolo']`, model flag `--model`, `npmPackage: '@oh-my-pi/pi-coding-agent'`,
  `extraPathDirs: ['%APPDATA%\\npm']`.
- Pełna lista 26 silników i ich lifecycle: [05-ENGINES.md](05-ENGINES.md).

## `providers.ts` (252 linie)

- `expand(p)` — rozwija `%USERPROFILE%`, `%APPDATA%`, `%LOCALAPPDATA%`.
- `which(bin, extraDirs?)` — szuka w PATH z rozszerzeniami `.exe/.cmd/.bat`.
- `readText`, `readJson` — bezpieczne odczyty plików.
- `emailsIn(text)` — wyciąga adresy e-mail (np. z konfigów CLI).
- `walkFiles(dir)` — ograniczone do 40 plików.
- `scanProviders(email?, prev?)` → `Provider[]` (per silnik: `id`, `installed`, `resolvedPath`, `enabled`,
  `models: {id, enabled}[]`, wykryte e-maile/loginy).
- `applyEmailMatch(providers, email)` — włącza providerów pasujących do e-maila użytkownika.

## `auth.ts` (368 linii)

- Google OAuth desktop PKCE (bez zewn. bibliotek? — własny `http`/`crypto` + `shell.openExternal` + loopback),
  `signInWithGoogle(clientId, clientSecret, win): Promise<UserSession>`.
- `openGoogleConsole()` — otwiera Google Cloud Console (dla `clientId`/`clientSecret`).
- Logowanie lokalne (tylko e-mail) obsługiwane w `index.ts` (`auth:local`).
- `google-oauth.example.json` w repo: `{clientId, clientSecret}`; lokalny plik `google-oauth.local.json` jest gitignored.
- `AuthProvider = 'google' | 'local'` (z `shared/types`), `UserSession = { email, name, provider, signedInAt }`.

## `trust.ts` (281 linie)

- `trustWorkspace(dir)` — dopisuje `[projects.'<dir-lowercased>']\ntrust_level = "trusted"\n` do pliku
  zaufania agenta (TOML-podobny, z detekcją istniejącego `trust_level\s*=\s*"trusted"`), tworzy katalogi.

## `resolve-launch.ts` (242 linie)

- `resolveLaunch(spec/id, args?)` — ustala ścieżkę binarki i argumenty startowe (z uwzględnieniem
  `extraPathDirs`, binarek, `npmPackage`/`pipPackage`?).
- `sanitizeEnv(env)` — usuwa/neutralizuje zmienne niebezpieczne (np. Electron/Node env) — używane w `pty-manager` i `sync`.
- `yoloEnv(engine)` — dodaje env auto-approve (`--yolo`/env) per silnik (np. `OPENCODE_YOLO`? — patrz implementacja).
- `knownLaunch(id, args)` → boolean/launch info; używane przez `sync.installed()`.

## `sync.ts` (174 linie)

- `npmCmd()` = `join(homedir(), 'AppData', 'Roaming', 'npm', 'npm.cmd')`.
- `q(s)` — cytowanie argumentów ze spacjami/cudzysłowami; `lastLine(text)` — ostatnia niepusta linia bez ANSI/`\r`.
- `run(file, args, timeout = 180000)` → `{ok, text}`; `.cmd/.bat` przez `process.env.ComSpec || 'cmd.exe'` z
  `['/d','/s','/c', …]`; opcje `windowsHide:true, timeout, maxBuffer: 4_000_000, cwd: homedir()`,
  env `sanitizeEnv({...process.env, npm_config_update_notifier:'false', npm_config_fund:'false'})`.
- `installed(spec)` = `Boolean(knownLaunch(spec.id, []))`.
- `class EngineSync` — `running`, `done: Set<EngineId>`, `inflight: Map<EngineId, Promise<void>>`,
  `last: SyncEvent = { running:false, line:'', done:0, total:0 }`; `start()` synchronizuje/instaluje silniki
  (npm/pip), emituje `sync:event` (`({ running, line, done, total })`).

## `install-scripts.ts` (206 linii)

Nagłówek: kliknięcie kafelka CLI otwiera **widoczne** okno cmd/PowerShell z oficjalną komendą
install/update/uninstall; pqTERM sam nic nie instaluje; komenda trafia do tymczasowego `.cmd`/`.ps1`
(ścieżki/URL-e bez problemów cytowania); `Null` = brak bezpiecznego skryptu (UI ukrywa akcję).

- `type LifecycleSpec = { id; binaries: string[]; npmPackage?; pipPackage?; selfUpdate?: string[]; extraPathDirs?: string[] }`.
- `export type LifecycleScript = { kind: 'cmd' | 'ps1'; body: string }`.
- `INSTALL: Partial<Record<EngineId, string>>` — URL-e zweryfikowane 2026-10-25:
  - `pi`: `irm https://pi.dev/install.ps1 | iex` (npm wymaga `--ignore-scripts`, więc oficjalny instalator),
  - `qoder`: `irm https://qoder-ide.oss-accelerate.aliyuncs.com/qodercli/install.ps1 | iex` (potem `qodercli install --force`),
  - `baicode`: `iwr -useb https://raw.githubusercontent.com/BAI-labs/BAI-tools/main/scripts/baicode_install.ps1 | iex`
    (tworzy `.venv` w CWD → RUN_IN przypina do `~/.baicode`),
  - `cursor`: `irm 'https://cursor.com/install?win32=true' | iex`,
  - `antigravity`: `curl -fsSL https://antigravity.google/cli/install.cmd -o …` (instaluje `%LOCALAPPDATA%\agy\bin\agy.exe`).
- `lifecycleScript(spec, action)` — generuje skrypt dla `install`/`update`/`uninstall` (wg `LifecycleSpec`, `INSTALL`, `selfUpdate`).
- `elevateArgs(args)` — parametry podniesienia uprawnień (UAC) dla skryptu, użyte w `runLifecycle` w `index.ts`.

## `board.ts` (356 linii)

- `FILE_RE` — regex wykrywający ścieżki plików w outputcie terminala.
- `FLUSH_MIN_GAP_MS = 250`.
- `SKIP` — regex pomijanych ścieżek: `node_modules|\.git…|\.pq|dist|out|release|AppData|\bun|\.(exe|dll|cmd|bat|sys)$`.
- `stripAnsi()`, `gitPorcelain(cwd)` — j.w. w 01 (`git status --porcelain -uall`, timeout 4000, maxBuffer 200000, 40 linii).
- `interface LivePane { paneId; engine; title; alive; files: Map<string, number>; tail }`.
- `class BoardHub` — prywatne pola: `cwd`, `generation`, `panes`, `timer`, `last`, `onChange`, `running`, `queued`,
  `lastFlushAt`, `pendingFlush`; metody używane w `index.ts`: `attach(cwd)`, `detach()`, `setListener(cb)`,
  `onOutput(paneId, data)`, `paneStart(paneId, engine, title)`, `paneTitle(paneId, title)`, `paneEnd(paneId)`,
  `extraEnv(paneId)` (zmienne dla agenta, np. `PQ_BOARD_*`/`PQ_SLOT_PANE`?), `snapshot()`.
- `BoardSnapshot`/`BoardNote`/`BoardPane` — typy (w `crates/pq-core/src/board.rs` odpowiednik).
- `board:get` zwraca `board.snapshot()`; `board:changed` pushuje listener.

## `pane-activity.ts` (298 linii)

`PaneActivityTracker` — maszyna stanów aktywności pane'a: `start(paneId, {agent})`, `input(paneId)`,
`output(paneId, data)`, `exit(paneId, code, intentional)`, `notice(paneId, title, body)`,
`tick()` (co 1 s), `get()`, `remove(paneId)`, `acknowledge(paneId)`, `dispose()`.
Rodzaje w `ACTIVITY_LABELS` (z `shared/types.ts`): m.in. `working`, `waiting`, `error`, `done`, `idle` (dokładne
klucze i etykiety w `types.ts`). Pane bez pytania (brak inputu) nie eskaluje do „czeka na Ciebie".
Heurystyka treści: `attention.ts` (klasyfikator „czy pane pyta").
`paneAlertTitle(paneId, cliTitle)` w `index.ts` używa wyniku.

## `attention.ts` (45 linii)

„Is this pane asking me something?" — czysty klasyfikator po ogonie surowego outputu pane'a, używany gdy CLI
milczy. Uwaga w komentarzu: większość agentów (claude, codex, opencode, gemini, qwen, copilot, cline, crush,
cursor, kimi, dsh, zcode, freebuff, aider, grok…) ma kanał powiadomień domyślnie wyłączony, a połowa nie ma go wcale.

## `osc-title.ts` (99) + `osc-notify.ts` (102)

- `scanOscTitle`, `cleanOscTitle` — parsowanie OSC 0/1/2 (tytuł terminala) ze strumienia PTY.
- `scanOscNotices`, `cleanNoticeText`, `type OscNotice` — OSC 9 / 99 / 777 (powiadomienia wysyłane przez CLI);
  `scanOscNotices` zwraca listę notice'ów, `cleanNoticeText` usuwa sekwencje z tekstu. Testy: osc-title 116 linii, osc-notify 75.

## `pane-title.ts` (38) + `opencode-title.ts` (18) + `db-title.ts` (31) + `opencode-session.ts` (94)

- `updatePaneTitle(p, patch, engineName)` — logika tytułu pane przy patchu (respektuje `titleLocked`).
- `adoptAutoTitle(pane, rawTitle, {id,name,mark}, fallbackName)` — przyjmuje tytuł z OSC/DB tylko gdy jest
  znaczący (nie wygląda na ścieżkę) i nie jest zablokowany; porównuje z `spec.mark`?; `db-title.ts` — ekstrakcja
  tytułu z DB opencode (SQLite? — funkcje czyste testowalne w `db-title.test.ts`).
- `queryActiveOpenCodeTitle(cwd, target)` — uruchamia CLI opencode / czyta DB, zwraca tytuł aktywnej sesji.
- `opencode-session.ts` — odczyt/wykrywanie sesji opencode (dla resume i importu).

## `resume.ts` (238 linii)

- `primeResume(workspaces, providers)` — skanuje store'y sesji CLI **przed** startem TUI (opencode wolne przy
  kontencji) i zapisuje mapę znanych sesji/handli per pane/workspace.
- `pickResume(wsId, engine, paneId, prevHandle?)` — wybiera sesję do wznowienia (najświeższa dla cwd/
  uchwytu), zwraca `{handle, ...} | null`.
- `resumeFlag(engine, handle)` → `string[] | null` — per silnik: np. `claude --resume <id>`, `codex resume <id>`,
  `opencode --session <id>` (dokładne w implementacji; `engines.ts`/`resume.ts`).
- `shouldClearHandle(wsId, engine, handle)` — true gdy store był czytany i nie ma już tego uchwytu.

## `ledger.ts` (163 linie)

Model checkpointu/transkryptu:
- `AdapterStatus = 'ok' | 'empty' | 'degraded' | 'schemaUnknown'`.
- `TranscriptEvent { role: 'user'|'assistant'|'tool'; text: string; failed?: boolean }`.
- `Transcript { status: AdapterStatus; reason?: string; events: TranscriptEvent[]; error?: string }`.
- `CheckpointInput { sessionId; engine; handle?; cwd; transcript: Transcript; changes?: string[]; now? }`.
- `CHECKPOINT_VERSION = 1`; limity `MAX_USER = 1200`, `MAX_ASSISTANT = 2000`, `MAX_FAILED = 5`, `MAX_CHANGES = 30`.
- `mintSessionId()` = `randomUUID()`.
- `checkpointRoot(base, profile)` = `join(base, profile, 'sessions')`; `checkpointDir(root, sessionId)`.
- `clip(text, max)`, `lastOf(events, role)`.
- `writeCheckpoint(root, input)` — pisze checkpoint w Markdownie (czytelnym dla innego CLI), zwraca ścieżkę lub `null`.
- Format: nagłówek + ostatnie wypowiedzi user/assistant/tool (obcięte), błędy (max 5), zmiany repo (max 30).

## `session-adapters.ts` (102 linie)

- `MAX_FILE = 8 * 1024 * 1024` („Never load an unbounded transcript into memory"); `readCapped(file)`.
- `findByHandle(root, handle, suffix)` — skanuje jeden poziom pod root po `<handle><suffix>` lub pliku kończącym
  się sufiksem i zawierającym handle.
- `interface TranscriptRequest { cwd: string; handle?: string; target?: string }`.
- `readTranscript(engine, req): Promise<Transcript>` — tylko odczyt, nigdy nie zapisuje do store'u innego CLI,
  nigdy nie rzuca; brak uchwytu → `{status:'empty', reason:'brak uchwytu ses…', events:[]}`.
  Importuje `codebuddyTranscript, ompTranscript, opencodeTranscript` z `./session-transcripts` (+ adaptery natywne np. codex/claude w `session-native.ts`).
- `session-transcripts.ts` (164) — adaptery do store'ów poszczególnych CLI (`codebuddyTranscript`, `ompTranscript`,
  `opencodeTranscript` itd.), zwracają `Transcript`.

## `session-native.ts` (190) + `session-import.ts` (86) + `session-carry.ts` (163)

- `session-native.ts` — natywne formaty sesji (odczyt/zapis? dla opencode/omp/codebuddy) + testy 127 linii.
- `session-import.ts` — import sesji (budowa nowej sesji dla docelowego CLI z `TranscriptEvent[]`); testy 63.
- `session-carry.ts` — `carrySession({engine, target, cwd, title, events, workDir})` → `CarryResult`
  (`{handle, args, discard()}`) — przenosi rozmowę do docelowego CLI jako jego własną sesję; `discard()` cofa
  utworzone artefakty gdy coś się nie uda. Obsługiwane ścieżki importu wg silnika (opencode/omp/codebuddy —
  patrz komentarze i testy).

## `handoff.ts` (59 linii)

- `handoffSeed({checkpointPath, sourceEngine, targetEngine, digest?, degraded?})` — buduje tekst seedu
  wklejanego do nowego CLI (wskazuje plik checkpointu, silnik źródłowy/docelowy, skrót digest, ostrzeżenie
  gdy transkrypt zdegradowany).
- `transcriptDigest(events)` — zwięzły skrót rozmowy.

## `handle-capture.ts` (151 linii)

- `captureCodebuddyHandle(pid, cwd, since)` — odczyt `~/.codebuddy/sessions/<pid>.json` (lub podobne) po starcie
  CLI; zwraca handle jeśli nowszy niż `since`.
- `codebuddyTraceHandle(pid)` — odczyt aktualnego handle z żywego trace (np. gdy stub sesji był pusty).
- Testy 146 linii.

## `pqterm-ctl.ts` (134 linie)

`CTL` — warstwa klient/serwer? (importowany przez `bridge.ts`); najpewniej definicje komend/parser argumentów
dla `pqterm` (list/spawn/write/fill/checkpoint/handoff). Patrz 04 (bridge) i testy.

## `bridge.ts` (232 linie)

- Serwer HTTP (`createServer`), `BRIDGE_MAX_BODY = 65536`, `safeEqual` (timing-safe), `CTL` z `./pqterm-ctl.ts`.
- `PQ_HINT`:
  `You are inside pqTERM, a Windows terminal grid. Sibling panes are NOT Windows Terminal. Control them with the pqterm command (on PATH): \`pqterm list\` · \`pqterm fill grok\` · \`pqterm spawn 2 grok\` · \`pqterm send 2 Siemanko\`. Never run wt, conhost, or start to open extra terminals.`
- `binDir()` = `join(homedir(), 'AppData', 'Roaming', profileDirName(), 'bin')`.
- `findNode()` — skan PATH/`Path` w poszukiwaniu `node.exe`, potem `C:\Program Files\nodejs\node.exe`.
- `type PaneBridgeHooks = { list, spawn, write, fill, checkpoint?, handoff?, updaterSource? }`.
- `class PaneBridge`: `start()`, `stop()`, `envFor(paneId, slot)` (zmienne `PQ_*` + `PQ_HINT`), generowanie shimu
  `pqterm.cmd`/`pqterm` w `binDir()`; `updaterSource` — skrypt `pqterm-update.cjs` dla `pqterm update`.
- Testy 121 linii.

## `remote.ts` (746 linii)

- `PORT = 4747`; `PAIR_MAX_BODY = 1024` (komentarz: `/pair` publiczne, bufor JSON PIN 1 KiB).
- `STATIC_CACHE: Map<string, {body: Buffer; etag: string}>`, `readStatic(file)` — etag `"<size hex>-<floor(mtimeMs) hex>"`,
  czyszczenie cache przy ≥ 32 wpisach.
- `CLOUDFLARED_URL` j.w.; `MIME` dla `.html/.js/.css/.json/.svg/.png/.woff2/.map`.
- `type Persist = { enabled; token; pin; wanUrl?: string|null; device… }`.
- `WebSocketServer`/`WebSocket` z `ws`, `TermCoalescer` z `./ws-coalesce`, typy `AppSnapshot`, `RemoteInfo`.
- API w `index.ts`: `info()`, `start()`, `stop(persist?)`, `restore()`, `regenPin()`, `onChange(cb)`,
  `snapshot()`, `dispatch(cmd)`, `pushState()`, `pushTerm(paneId, data)`, `pushExit(paneId, code)`.
- `RemoteCommand = { m: string; a?: unknown[] }`. `dispatchRemote` w `index.ts` obsługuje: `state` (bez google
  clientSecret!), `workspaces.select`, `workspaces.remove`, `workspaces.create`, `workspaces.setPane`,
  `term.write`, `term.clear`, `panes.fill`; nieznane → `unknown <m>`.
- `remote:changed` emitowane po zmianie `info()`.

## `ws-coalesce.ts` (97 linii)

`TermCoalescer` — skleja wyjście PTY dla WS (telefon) w ramki czasowe, żeby nie wysyłać tysięcy małych
wiadomości; testy 88 linii.

## `usage.ts` (306 linii)

`UsageHub` — `start()`, `stop()`, `snapshot()`, `onChange(cb)`; zbiera zużycie tokenów/koszt z plików
CLI (np. claude/codex/opencode) i emituje `usage:changed`. `usage:get` zwraca snapshot.

## `profile-state.ts` (11 linii)

Pomocnik stanu profilu (`profileDirName`-related) + test 21 linii — patrz plik; drobny moduł używany przez env/index.

## `install-scripts.ts`, `resolve-launch.ts`, `auth.ts`, `providers.ts` — j.w.

## `voice-host.ts` (690 linii)

Opcjonalny host głosowy (`pq-voice.exe`), domyślnie **wyłączony** (nie auto-spawnuje). Patrz
`docs/VOICE-HOST-BRIDGE.md` i 04/08. Eksporty:
- stałe: `VOICE_EXE_NAME = 'pq-voice.exe'`, `DEFAULT_TCP_ADDR = '127.0.0.1:4791'`,
  `PIPE_NAME_PREFIX = '\\\\.\\pipe\\pq-voice-'`, `PROTOCOL_VERSION = 1`, `VOICE_SEARCH_REL`,
  `PQ_VOICE_HOST_ENV = 'PQ_VOICE_HOST'`, `VOICE_HOST_KILL_GRACE_MS = 800`, `VOICE_HOST_TRANSCRIPT_CAP = 32`.
- typy: `VoiceTransport = 'ipc-pipe' | 'ipc-tcp'`, `VoiceHostSpawnOk/Err/Result`, `SpawnVoiceHostOpts`,
  `VoiceIpcStatus`, `VoiceIpcTranscript`, `ActiveVoiceHost`.
- funkcje: `isVoiceHostEnvEnabled()`, `isVoiceHostEnabled()`, `sanitizePipeSessionId()`, `namedPipePath()`,
  `voiceExeCandidates()`, `defaultVoiceAppDirs()`, `resolveVoiceExe()`, `buildVoiceHostArgs()`,
  `getActiveVoiceHost()`, `setActiveVoiceHostForTest()`, `encodeCancelLine()`, `encodeStartListenLine()`,
  `encodeHelloLine()`, `spawnVoiceHost()`, `stopVoiceHost()`, `shutdownVoiceHost()`.
- Smoke test `voice-host.shutdown.smoke.ts` (376 linii).

## Moduły tytułów/OSC — podsumowanie

| Moduł | Rola |
|---|---|
| `osc-title.ts` | wyłuskanie OSC 0/1/2 z outputu PTY |
| `osc-notify.ts` | OSC 9/99/777 → `OscNotice(title, body)` |
| `pane-title.ts` | `updatePaneTitle`, `adoptAutoTitle` (respektuje `titleLocked`, odrzuca tytuły-ścieżki) |
| `opencode-title.ts` | `queryActiveOpenCodeTitle(cwd, target)` (polling DB co 5 s w `index.ts`) |
| `db-title.ts` | czysta ekstrakcja/normalizacja tytułu z DB |
| `opencode-session.ts` | odczyt aktywnej sesji opencode |
| `handle-capture.ts` | uchwyty sesji CodeBuddy (pid → session json) |
