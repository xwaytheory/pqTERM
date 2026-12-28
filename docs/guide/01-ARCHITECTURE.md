# 01 — Architektura

## 1. Czym jest pqTERM

Windows-first aplikacja desktopowa (Electron 33 + React 18 + xterm.js + node-pty,
TypeScript strict). Utrzymuje **siatkę pane'ów terminala** (grid), w której każdy
pane może uruchomić jeden z 26 CLI (agentów AI lub surowe powłoki) z osobnym PTY.
Aplikacja centralnie zarządza:

- workspace'ami (katalog roboczy + layout siatki + pane'y) w `src/main/store.ts`,
- sesjami PTY (`node-pty`, `src/main/pty-manager.ts`),
- backlogiem/aktywnością pane'ów, powiadomieniami (BEL/OSC/attention),
- mostkiem dla agentów (`pqterm` CLI + lokalny serwer HTTP w `bridge.ts`),
- zdalnym dostępem z telefonu (PWA `src/phone` + WebSocket/cloudflared w `remote.ts`),
- checkpointami sesji i przenoszeniem rozmów między CLI (`ledger.ts`, `handoff.ts`, `session-carry.ts`),
- panelem prostym „board" (git status + aktywność) — `board.ts`,
- zużyciem (usage) i synchronizacją silników (`usage.ts`, `sync.ts`).

Dodatkowo w repo jest **równoległy port do Tauri/Rust** (`src-tauri/`, `crates/`) —
nieukończony, eksperymentalny; patrz [08-RUST-TAURI.md](08-RUST-TAURI.md).

## 2. Model procesów Electron

```
┌─────────────────────────── main process (Node) ───────────────────────────┐
│ src/main/index.ts (2196 linii)                                            │
│  ├─ state (AppSnapshot) ←── store.ts (pq-state.json, atomowy zapis)       │
│  ├─ PtyManager (node-pty, bufory, OSC title/notice, env)                  │
│  ├─ PaneActivityTracker (aktywność, „czeka na Ciebie")                    │
│  ├─ BoardHub (git status + tail pane → board:changed)                     │
│  ├─ PaneBridge (HTTP + bin/pqterm.cmd + pqterm-ctl.ts)                    │
│  ├─ RemoteHub (WS 4747 + PWA static + /pair + cloudflared)                │
│  ├─ UsageHub, EngineSync, PaneActivityTracker                              │
│  ├─ auth.ts (Google OAuth PKCE + local), providers.ts (scan), trust.ts    │
│  ├─ resume.ts / session-*.ts / ledger.ts / handoff.ts / session-carry.ts   │
│  └─ voice-host.ts (opcjonalny pq-voice.exe, domyślnie OFF)                │
└───────────────▲───────────────────────────────────────────┬──────────────┘
                │ ipcMain.handle / ipcMain.on              │ webContents.send
                │ (kanały pq.*)                             │ state:changed, board:changed,
┌───────────────┴─────────────── preload ───────────────────▼──────────────┐
│ src/preload/index.ts (256 linii) — contextBridge.exposeInMainWorld('pq')  │
│  contextIsolation:true, nodeIntegration:false, sandbox:false (webUtils)   │
└───────────────▲───────────────────────────────────────────┬──────────────┘
                │ window.pq.*                               │
┌───────────────┴──────────── renderer (Chromium) ──────────▼──────────────┐
│ src/renderer/src/App.tsx → LoginScreen | DeckScreen                       │
│  ├─ Sidebar (workspace'y, pane'y, aktywność, remote/settings)             │
│  ├─ TerminalPane (xterm.js, DnD, klawiatura, replay bufora)              │
│  ├─ EngineSwitchMenu, ProvidersPanel, RemotePanel, SettingsModal,         │
│  │  NotificationsPanel, NewWorkspaceModal, Titlebar, ErrorBoundary        │
│  └─ lib/dropPaths.ts, lib/engineMarkLetter.ts, engineLogoMeta.ts          │
└───────────────────────────────────────────────────────────────────────────┘
```

Renderer jest **cienki**: renderuje `AppSnapshot`, wysyła intencje IPC. Main jest
autorytatywny — renderer nigdy nie jest źródłem prawdy o identyfikatorach
(workspace/pane/engine są walidowane w main; `requireRenderer` sprawdza nadawcę).

### Kontrakt bezpieczeństwa (`src/main/index.ts`)

- `requireRenderer(event)` — odrzuca każde wywołanie, które nie pochodzi z
  `mainWindow.webContents` i jego głównej ramki (`event.senderFrame === event.sender.mainFrame`).
  Throw: `Invalid renderer sender`. Używane m.in. w `app:openUrl`, `update:check`,
  `activity:get`, `activity:focus`, `notifications:set`, `ui:set`, `panes:switchEngine`,
  `term:write`, `term:resize`, `term:buffer`, `term:kill`.
- `app:openUrl` i `setWindowOpenHandler` przepuszczają tylko `isHttpUrl(url)` (`http:`/`https:`),
  resztę otwierają przez `shell.openExternal` lub blokują; `will-navigate` poza
  `ELECTRON_RENDERER_URL`, `file://` i fallback `data:text/html` jest blokowane i otwierane w przeglądarce.
- `sandbox:false` jest wymagane dla `webUtils.getPathForFile` (DnD ścieżek) — nie zmieniać
  (komentarz w kodzie: contextIsolation:true, nodeIntegration:false, brak remote).
- `setPermissionRequestHandler` w `whenReady`: zgoda **tylko** na `media` (mikrofon).

### Preload (`window.pq`)

Szczegóły w [03-SHARED-AND-PRELOAD.md](03-SHARED-AND-PRELOAD.md). `invoke()` w preload
czyści komunikaty błędów z prefiksu `Error invoking remote method '[channel]': (Error: )?`
i zamienia słowo `electron` na `pq` w treści (`scrub`).

## 3. Drzewo repozytorium

```
C:\Users\pq\pqTERM\
├─ AGENTS.md / CLAUDE.md / GEMINI.md / CONVENTIONS.md   instrukcje dla agentów AI
├─ AUDIT.md                                              raport audytu
├─ README.md                                             główna dokumentacja użytkownika
├─ JAK-ZACZAC.md                                         instrukcja dla laika
├─ package.json / package-lock.json
├─ tsconfig.json, tsconfig.node.json
├─ pq.vite.config.ts, pq.renderer.vite.config.ts, phone.vite.config.ts
├─ install.ps1                                            instalator kliencki (PowerShell)
├─ START.cmd, START-dev.cmd, START-pr.cmd                launchery
├─ google-oauth.example.json
├─ .agents/ (skills), .claude/, .freebuff/, .github/, .pq/, .pq-signing/
├─ android/                                              natywny klient Android (Kotlin, APK w repo)
├─ build/                                                zasoby electron-buildera (ikony, installer.nsh)
├─ crates/                                               pq-core, pq-voice, pq-work (Rust workspace)
├─ docs/                                                 dokumentacja (istniejąca + guide/)
├─ host/                                                 zbudowany host: pqterm.exe + dist Electrona (gitignored)
├─ instances/                                            worktree'y: dev, test, wip, feat/engine-lifecycle (gitignored/poza repo.git)
├─ node_modules/
├─ out/                                                  bundlowany main/preload/renderer (gitignored)
├─ scripts/                                              14 skryptów narzędziowych (.cjs/.cmd/.py)
├─ src/
│  ├─ main/                                              proces główny Electrona (51 plików .ts)
│  ├─ preload/                                           mostek (3 pliki .ts)
│  ├─ renderer/                                          UI React + xterm (index.html, favicon, folder-check.tsx)
│  ├─ phone/                                             PWA telefonu (Vite, bez frameworka CSS)
│  ├─ shared/                                            czysta logika współdzielona (7 modułów + testy)
│  └─ android/                                           źródła Kotlin (współdzielone z android/)
├─ src-tauri/                                            port Tauri 2 (Rust + capabilities + tauri.conf.json)
└─ resources/brand/                                      ikony marki (pq-256/512.png, pq.ico, pq-desktop.ico, pq.svg, pq-master.jpg)
```

Pliki zależne od maszyny/ignorowane przez git (`.gitignore`): `node_modules`, `pq-state.json`,
`pq-state.json.tmp`, `out`, `dist`, `release`, `host`, `.pq`, `*.log`, `*.heapsnapshot`,
`.DS_Store`, `Thumbs.db`, `.env*`, `*.local.json`, `google-oauth.local.json`,
`android/.gradle`, `android/build`, `android/app/build`, `android/local.properties`,
`android/*.apk` (z wyjątkiem `!android/pq-debug.apk`), `android/emu-*`, `.pq/`,
`crates/target/`, `src-tauri/target/`, `src-tauri/gen/`, `.claude/` (bezwzględne symlinki),
`graphify-out/`, `__pycache__/`, `.pq-signing/` (klucz prywatny trzymany tylko w cert store).
`android/pq-debug.apk` (3 566 476 B) jest **celowo** w repo.

## 4. Stos technologiczny i wersje

| Obszar | Technologia |
|---|---|
| Desktop | Electron 33, electron-vite (`pq.vite.config.ts`), electron-builder (NSIS + MSI), rcedit |
| UI | React 18, TypeScript strict, Vite (`pq.renderer.vite.config.ts`) |
| Terminal | xterm.js (+ addony: fit, webgl/serialize w zależności od importów w `TerminalPane.tsx`), `node-pty` (ConPTY) |
| PWA telefon | Vite (`phone.vite.config.ts`), React 18, własny klient WebSocket (`src/phone/src/client.ts`), STT glue (`pqSttGlue.ts`) |
| Main process | Node (elektronowy), TypeScript, bez frameworka IPC — ręczne `ipcMain.handle/on` |
| Telefon/remote | pakiet `ws` (`WebSocketServer`), opcjonalnie `cloudflared` (pobierany z GitHuba) |
| STT | onnxruntime-web + whisper (w `pqSttGlue.ts` / `ANDROID-STT.md`) |
| Rust/Tauri | Tauri 2 (`src-tauri/tauri.conf.json`, `$schema https://schema.tauri.app/config/2`), crates: `pq-core`, `pq-voice`, `pq-work` |
| Android | Kotlin/Gradle (`android/`, `gradlew.bat`, `settings.gradle.kts`, `build.gradle.kts`, `sketch/`) |

## 5. Profile i ścieżki danych

`app.setPath('userData', join(app.getPath('appData'), profileDirName()))` —
`profileDirName()` pochodzi z `src/main/env.ts` i rozróżnia edycje:

| Edycja (`editionId()`) | `productName()` | Katalog profilu w `%APPDATA%` |
|---|---|---|
| `pq` (main / oficjalna) | `pqTERM` | `pqTERM` (uwaga: patrz `env.ts`) |
| `dev` (branch `dev`) | `pqTERM-dev` | `pqTERM-dev` |
| `test` (branch `test`) | `pqTERM-test` | `pqTERM-test` |

`resolveEdition()` (cache'owane) uruchamia `git rev-parse --abbrev-ref HEAD` i
`git rev-list --count HEAD` w `app.getAppPath()` (`windowsHide`):
- branch `dev` → edycja `dev`, `build` = liczba commitów,
- branch `test` → edycja `test`,
- inaczej → `pq`; bez gita (spakowana aplikacja) → `pq`, `build = 0`.
`runningDev()` = `Boolean(process.env.ELECTRON_RENDERER_URL) || process.env.PQ_MODE === 'dev'`.

Pliki w katalogu profilu (`%APPDATA%\<profil>`):

- `pq-state.json` — cały `AppSnapshot` (atomowo przez `.tmp` + `rename`), `store.ts`;
- `sessions/<workspaceId>/<paneId>.log` — scrollback ostatniej sesji pane (seed przy restore);
- `remote.json` — konfiguracja RemoteHuba (`enabled`, `token`, `pin`, `wanUrl`, urządzenia);
- `release-cache.json` (przez `pqterm-update.cjs` w `%APPDATA%\pqterm` lub profilu — patrz skrypt);
- `bin/` — `pqterm.cmd` / shim `pqterm` na PATH użytkownika (bridge + update);
- katalog `%LOCALAPPDATA%\<profil>\sessions\` — checkpointy (ledger) wg `checkpointRoot(process.env.LOCALAPPDATA || userData, profileDirName())`.

Dodatkowo `workspaces[].cwd/.pq/drops/` — zrzuty obrazów ze schowka (`clipboard-<ts>.png`).

## 6. Cykl życia aplikacji

### Start (`app.whenReady()` w `src/main/index.ts`)

1. `app.setName('pqTERM')`, `process.title = 'pqTERM'`, `app.setAppUserModelId('com.pqterm.app')`, ustawienie `userData`.
2. `app.requestSingleInstanceLock()` — bez locka `app.quit()`; `second-instance` przywraca i fokusuje okno.
3. Globalne handlery `uncaughtException` / `unhandledRejection` — logują z zamianą `electron`→`pqTERM`,
   ignorują znane błędy PTY: `pty that has already exited`, `Cannot resize a pty`, `AttachConsole failed`.
4. `setPermissionRequestHandler`: tylko `media`.
5. W trybie dev (`runningDev()`) `webRequest.onHeadersReceived` dodaje dla
   `http://localhost|127.0.0.1` nagłówki `Cross-Origin-Opener-Policy: same-origin` i
   `Cross-Origin-Embedder-Policy: credentialless` (wątki onnxruntime-web + pobieranie modeli HF).
6. `loadState()` → `scanProviders(email, providers)` → `saveState()`.
7. `registerIpc()`.
8. `createWindow()` — okno rusza od razu; reszta bootuje pod spodem.
9. Podłączenie listenerów: `board.onChange → 'board:changed'`, `usage.onChange → 'usage:changed'`,
   `remote.onChange → 'remote:changed'`.
10. `attachBoard()` — board dostaje cwd aktywnego workspace i żywe pane'y.
11. `await primeResume(workspaces, providers)` — skan store'ów sesji CLI **przed** startem TUI
    (opencode CLI jest wolne przy kontencji z działającymi serwerami opencode).
12. `restoreSessions()` — spawni tylko pane'y **aktywnego** workspace (lazy boot pozostałych
    przez `term:spawn` przy pierwszym wejściu w workspace).
13. `startTitlePoller()` (co 5 s pyta DB opencode o tytuł aktywnej sesji).
14. `setInterval(() => activity.tick(), 1000)`.
15. `runUpdateScript(['--ensure-cmd'], 15000)` — ensure shimu `pqterm` w PATH.
16. `usage.start()`.
17. `remote.restore()` — wznowienie remote, jeśli wcześniej włączone.

### Zamknięcie

- `window-all-closed`: `persistSessions()` (zapis buforów do `sessions/…log`, czyszczenie
  osieroconych plików), `ptys.killAll()`, `app.quit()` (poza macOS).
- `before-quit`: stop title pollera i timera aktywności, zamknięcie powiadomień pane,
  `usage.stop()`, `bridge.stop()`, `remote.stop()`, `flushTitleSideEffects()` (tytuły
  czekające <400 ms), `persistSessions()`, `ptys.killAll()`, `activity.dispose()`,
  `shutdownVoiceHost()` (no-op gdy voice-host nigdy nie był uruchomiony).

### Okno (`createWindow()`)

- `BrowserWindow`: 1440×900, min 980×640, `frame:false`, tło `#07080a`,
  `autoHideMenuBar:true`, `title:'pqTERM'`, ikona z `resources/brand/pq.ico`
  (szukana: `process.resourcesPath/brand/pq.ico`, `../../resources/brand/pq.ico`, `app.getAppPath()/resources/brand/pq.ico`),
  `show:false` (reveal na `ready-to-show` / `did-finish-load`, safety `setTimeout(reveal, 2500)`).
- `webPreferences`: `preload: ../preload/index.js`, `contextIsolation:true`, `nodeIntegration:false`,
  `sandbox:false`, `zoomFactor: state.ui.zoom`.
- `setWindowOpenHandler` → zewnętrzne `http(s)` w przeglądarce, zawsze `{action:'deny'}`.
- `will-navigate`: dozwolone tylko `ELECTRON_RENDERER_URL`, `file://`, `data:text/html;charset=utf-8,`.
- Zoom całego GUI: `zoom-changed` (Ctrl+wheel, krok ×1.1 / ×0.9) oraz `before-input-event`
  (Ctrl `+`/`=`/NumpadAdd → +0.1, `-`/`_`/NumpadSubtract → −0.1, `0`/Numpad0 → 1). Wartości
  clampowane `UI_ZOOM_MIN..UI_ZOOM_MAX`, zapis debounce 250 ms (`setZoom`), re-aplikacja po `did-finish-load`.
- `blur` / `did-start-loading` / `closed` → `focusedPaneId = null` (i zamknięcie powiadomień).
- Ładowanie: `ELECTRON_RENDERER_URL` (dev) albo `out/renderer/index.html`; brak pliku →
  awaryjna strona `data:text/html` informująca o braku UI.
- `setTitle('pqTERM')`; blokada zmiany tytułu przez CLI? Nie — tytuł okna jest stały.

## 7. Warstwa „shared" i dlaczego importy mają `.ts`

Pliki w `src/shared/*.ts` są importowane **bezpośrednio** przez `node --experimental-strip-types --test`
(np. `import { ... } from '../shared/grid.ts'`) oraz przez Vite/TS. Konwencja: w testach i
modułach shared importy mają jawne rozszerzenie `.ts` — **nie usuwać** go (README/AGENTS).
`grid.ts` jest czystą matematyką (bez DOM/Electrona) — nowa geometria należy tutaj, nie do komponentów.

## 8. Sposób komunikacji main ↔ renderer ↔ świat

| Kanał | Kierunek | Opis |
|---|---|---|
| IPC invoke/on | renderer ↔ main | kanały `pq.*` (patrz 04), walidacja wejścia w main |
| `state:changed` | main → renderer | cały `AppSnapshot` po każdej zmianie (diff-guard `lastSerializedState` w `persist()`) |
| `board:changed`, `usage:changed`, `remote:changed`, `sync:event` | main → renderer | dedykowane zdarzenia |
| `pty:data`, `pty:exit` (nazwy w preload `pty.onData/onExit`) | main → renderer | strumień terminala, seq/replay |
| WS `ws://…:4747/ws` | telefon ↔ main | JSON `{m, a}` + strumienie `term.data`, `state`, `activity` |
| HTTP `127.0.0.1:<port>/…` + `/pair` | PWA ↔ main | statyki PWA, parowanie PIN→token |
| HTTP bridge (port z `bridge.ts`, `PQ_PORT`/`bridge.port`) | agent/CLI `pqterm` → main | list/spawn/write/fill/checkpoint/handoff |
| Named pipe / TCP `127.0.0.1:4791` | `pq-voice.exe` ↔ main | JSON-lines (StartListen/Cancel/Hello/Status), domyślnie OFF |

## 9. Warstwy danych i przepływy

### Workspace i pane

`Workspace = { id, title, cwd, layout: LayoutId (=liczba pane'ów), panes: PaneState[], createdAt, updatedAt, zoomedPaneId? }`.
`PaneState` zawiera m.in. `id, engine: EngineId | null, title, titleLocked?, model?, area?, sessionId?, parentSessionId?, sessionHandle?`.
`emptyPanes(layout, engines)` tworzy `paneCount(layout)` pane'ów z `defaultAreas(n)`, przypisując
silniki cyklicznie (`engines[i % engines.length]`) lub `null` (picker „SPAWN ENGINE").
`MAX_PANES` limit (w `types.ts`), `paneCount(layout)` mapuje `LayoutId` na liczbę okien.

### Pane lifecycle

1. Utworzenie workspace (`workspaces:create`) → `trustWorkspace(cwd)` (AGENTS.md z sekcją
   `<!-- pq:defaults -->`, zaufanie w pliku TOML agenta) → `emptyPanes` → persist.
2. Uruchomienie silnika: renderer `term:spawn` → `ptys.spawn` (node-pty ConPTY) →
   `state` aktualizowany (engine, title, model, sessionId/sessionHandle) → `board.paneStart` → renderer dostaje `replay`.
3. Wejście: `term:write` → `ptys.write`; rozmiar: `term:resize` → `ptys.resize` (min. `PTY_MIN_COLS`/`PTY_MIN_ROWS`).
4. Wyjście procesu: `onExit` → `activity.exit`, `board.paneEnd`, `remote.pushExit`,
   nieoczekiwane → `writePaneCheckpoint(paneId)`.
5. Zamknięcie pane: `workspaces:removePane` (lub `term:clear` w remote) → kill PTY, re-flow siatki.

### Aktywność i powiadomienia

`PaneActivityTracker` dostaje `start/input/output/exit/notice` i co 1 s `tick()`. Wynik:
`activity:get` (mapa `paneId → {kind, unread,...}`, etykiety `ACTIVITY_LABELS`), badge'e w Sidebar,
`activity:focus` potwierdza odczyt (acknowledge; wymaga zgodności z aktywnym workspace i zoomem).
Powiadomienia systemowe (`new Notification`) przez `notifyPane`, z guardami
`state.notifications.enabled`/`sound`, deduplikacja per pane `paneNotifications`.
`PaneActivityTracker`/`osc-notify.ts`/`attention.ts` klasyfikują „czy pane pyta użytkownika"
(większość CLI ma powiadomienia domyślnie wyłączone; połowa nie ma ich wcale).

### Board (`board.ts`)

`BoardHub` nasłuchuje outputu pane'ów (regex ścieżek `FILE_RE`), trzyma `tail` i listę plików
(`LivePane`), co najwyżej raz na `FLUSH_MIN_GAP_MS=250` (debounce) wysyła snapshot
(board:changed) oraz zapisuje notatki/„board" do pliku? — patrz 02 (dokładny opis w module).
`gitPorcelain(cwd)` uruchamia `git status --porcelain -uall` (timeout 4000 ms, maxBuffer 200 000,
pierwsze 40 linii, filtr `SKIP`).

### Remote (`remote.ts`)

`RemoteHub` na porcie **4747** serwuje PWA z `src/phone` (zbudowana do `out/phone`? — statyki przez
`readStatic` z ETag i cache 32 wpisów), endpoint `POST /pair` (limit **1024 B**, PIN → token),
WebSocket dla telefonu. Snapshot stanu przez `snapshot()`/`dispatch(cmd)` (`dispatchRemote` w `index.ts`),
komendy: `state`, `workspaces.select/remove/create/setPane`, `term.write`, `term.clear`, `panes.fill`.
`pushTerm/pushExit/pushState` rozsyłają zdarzenia. Opcjonalny tunel WAN `cloudflared`
(`CLOUDFLARED_URL = https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe`).
Szczegóły w 04.

### Bridge dla agentów (`bridge.ts`, `pqterm-ctl.ts`)

Lokalny serwer HTTP + generowany shim `pqterm` (w `%APPDATA%\<profil>\bin`). Pozwala agentowi
w jednym pane sterować innymi: `pqterm list`, `pqterm fill grok`, `pqterm spawn 2 grok`,
`pqterm send 2 Siemanko` (oraz checkpoint/handoff). `PQ_HINT` wstrzykiwany do środowiska agenta.
`BRIDGE_MAX_BODY = 65536`, porównanie sekretu `safeEqual` (timing-safe). Szczegóły w 04.

### Sesje i przełączanie silników

`term:spawn` i `restoreSession` wołają `pickResume` → `resumeFlag` (per-silnik argument wznawiania),
`shouldClearHandle` gdy store nie zna już uchwytu. `panes:switchEngine` → `handoffPane`:
checkpoint (przed zabiciem starego CLI) → opcjonalny import rozmowy do docelowego CLI
(`carrySession` dla wspieranych: opencode/omp/codebuddy? — patrz 06) → spawn → seed z checkpointem
jeśli import się nie udał; `withContext:false` = czysta sesja. Szczegóły w 06.

## 10. Migracja do Tauri/Rusta — skrót

`src-tauri/` to port 2. generacji (Tauri 2, `identifier: io.pqterm.grid`, `frontendDist: ../out/renderer`),
`crates/pq-core` zawiera logikę wspólną (auth, board, engines, env, ipc, providers, remote, resolve_launch,
resume, store, stt, sync, trust, updater, usage, version), `crates/pq-voice` to osobny proces STT,
`crates/pq-work` to spike PTY managera. Renderer jest współdzielony: `App.tsx` wykrywa brak
`window.pq` (Tauri nie ma jeszcze mostka) i pokazuje komunikat zamiast się wywalić.
Status i mapowanie: `docs/PARITY.md`, `docs/PORT-MAP.md`, `docs/MIGRATION-RUST.md`, `docs/TAURI-SPIKE.md`
oraz [08-RUST-TAURI.md](08-RUST-TAURI.md).

## 11. Zasady repozytorium (z `AGENTS.md`)

1. Praca w `instances\dev` (branch `dev`); promocja: `dev` → `test` (merge w `instances\test`,
   testy + typecheck tam) → po akceptacji człowieka `main` + `npm run build` + `node scripts/stamp-host.cjs`.
   **Żadna zmiana nie ląduje od razu na `main`**; żadnego `git push`/`npm run dist`/bumpa wersji bez polecenia.
2. Worktree: `node scripts/new-work.cjs create <branch>` → `%USERPROFILE%\pqTERM\instances\<branch>`.
   Layout: main w `%USERPROFILE%\pqTERM` (stable), hub bare `repo.git`, worktree w `instances\`.
3. Bramki: `npm run test:unit`, `npm run typecheck`, `npm run check:version`, `scripts/verify-night.cmd`.
   Zmiana protokołu board wymaga wpisu w `docs/workbench.md`.
4. Pomocniczo aktywne skille: `ponytail` (minimalizm kodu) i `i-have-adhd` (styl odpowiedzi),
   opcjonalnie superpowers/ui-ux/graphify (patrz `AGENTS.md`). Wyłączenie: `stop ponytail` / `stop adhd mode` / `normal mode`.
