# 04 — IPC, protokoły i mostki

Wszystkie kanały IPC są rejestrowane w `registerIpc()` w `src/main/index.ts` (linie 1385–2090).
Wzorzec: `ipcMain.handle(channel, (_e, ...args) => …)` dla wywołań zwrotnych i `ipcMain.on(channel, …)`
dla wysyłek jednostronnych. Preload (`src/preload/index.ts`) eksponuje `window.pq.<grupa>.<metoda>`.

## 1. Kanały `ipcMain.on` (jednostronne, z renderera do main)

| Kanał | Argumenty | Działanie |
|---|---|---|
| `window:minimize` | — | `mainWindow.minimize()` |
| `window:maximize` | — | toggle: `isMaximized() ? unmaximize() : maximize()` |
| `window:close` | — | `mainWindow.close()` |
| `term:write` | `paneId, data` | `requireRenderer(e)` → `ptys.write(paneId, data)` |
| `term:resize` | `paneId, cols, rows` | `requireRenderer(e)` → `ptys.resize(paneId, cols, rows)` (clamp do `PTY_MIN_COLS/ROWS`) |

`term:write`/`term:resize` są `send` (bez odpowiedzi) — kolejność gwarantuje kanał IPC.

## 2. Kanały `ipcMain.handle` (invoke)

### Aplikacja / okno / aktualizacje

| Kanał | Wejście | Wyjście / zachowanie |
|---|---|---|
| `app:version` | — | `app.getVersion()` (string) |
| `app:info` | — | `{ mode: productName()==='pqTERM-dev' ? 'dev' : 'prod', name:'pqTERM', edition: editionId(), build: buildNumber(), version: app.getVersion() }` |
| `app:toggleSidebar` | — | flips `state.sidebarOpen` + `persist()` |
| `app:openUrl` | `url` | `requireRenderer`; ignoruje nie-`isHttpUrl`; `shell.openExternal(url)` |
| `update:check` | — | `requireRenderer`; `runUpdateScript(['--check'], 45000)`; parsuje **ostatnią** niepustą linię jako JSON `{notice?:{text?:string}|null}`; zwraca tekst jeśli długość `>0 && <400`, inaczej `null`; wszystkie błędy → `null` |
| `state:load` | — | cały `state` (`AppSnapshot`) |
| `open:google-console` | — | `openGoogleConsole()` (auth.ts) |

### Aktywność, powiadomienia, UI

| Kanał | Wejście | Zachowanie |
|---|---|---|
| `activity:get` | — | `requireRenderer`; `activity.get()` (mapa `paneId → PaneActivity`) |
| `activity:focus` | `workspaceId, paneId` | `requireRenderer`; oba `null` → `focusedPaneId = null`; inaczej walidacja (string ≤128, `'Invalid terminal focus'`), istniejący workspace, aktywny workspace; zapis `focusedPaneId` i ack aktywności |
| `notifications:set` | `settings` | `requireRenderer`; sanityzacja i zapis `state.notifications` (enabled/sound) — potem persist |
| `ui:set` | `patch` | `requireRenderer`; `sanitizeUi(patch, state.ui)` → zapis `state.ui` + persist (zmiana zoomu aplikuje się w oknie) |
| `board:get` | — | `board.snapshot()` (`BoardSnapshot | null`) |
| `sync:start` | — | `syncer.start()` |
| `sync:last` | — | `syncer.last` (`SyncEvent`) |
| `usage:get` | — | `usage.snapshot()` |

### Silniki i pane

| Kanał | Wejście | Zachowanie |
|---|---|---|
| `engines:lifecycle` | `id, action` | akcja musi być w `['install','update','uninstall']` inaczej `{ok:false,message:'nieznana akcja'}`; `runLifecycle` (patrz niżej); błędy → `{ok:false,message}` |
| `panes:switchEngine` | `{workspaceId,paneId,engine,withContext}` | walidacja `engine` (w `ENGINE_SPECS`) i obecności workspace/pane; wywołuje `handoffPane` → `{ok, checkpoint, reason?}`; błędne wejście → `{ok:false,checkpoint:null,reason:'…'}` |
| `panes:fill` | `{engine, prompt?, skipPaneId?}` | walidacja wejścia; wywołuje `fillPanes(engine, prompt, skipSlot)`; zwraca posortowane sloty (number[]) |
| `term:spawn` | `{paneId, workspaceId, engine, model?, cols?, rows?}` | waliduje workspace i że `paneId` istnieje **w tym workspace** (komentarz: sessionSeed/logi kluczowane po paneId, obcy id = path traversal w `sessionLogPath`); waliduje `model` (`MODEL_RE` lub null/undefined); → `ptys.spawn(...)` z `sessionSeedData`; zwraca `{id, replay, replaySeq, existed?, replayCols?, replayRows?}` |
| `term:buffer` | `paneId` | `{data, seq, cols?, rows?}` z `ptys.buffer` |
| `term:kill` | `paneId` | `requireRenderer` + walidacja stringa ≤128; `ptys.kill(paneId)` |
| `term:clipboardRead` | — | odczyt tekstu; jeśli brak: `readBuffer('clipboard')` z sygnaturą PNG (`89504e47…`) → zapis `workspace.cwd/.pq/drops/clipboard-<ts>.png` i zwrot **ścieżki względnej** do `cwd`; fallback `readImage().toPNG()` → zapis tam i zwrot **ścieżki absolutnej**; błędy logowane `[pqTERM] clipboard read failed:` |
| `term:clipboardReadImage` | — | jak wyżej dla obrazu (ścieżka pliku ze schowka) |
| `term:clipboardWrite` | `text` | `clipboard.writeText(text)` |

`runLifecycle(id, action)`:
- `spec = specById(id)`; `script = lifecycleScript(spec, action)`; brak → `{ok:false, message: "<name>: brak skryptu <action> — użyj oficjalnego instalatora. <hint>"}`.
- zapis tymczasowego skryptu w `join(tmpdir(),'pq-lifecycle')`: nazwa `<id>-<action>-<Date.now()>.<cmd|ps1>` (unikalna — cmd.exe czyta plik inkrementalnie).
- `spawn('powershell.exe', elevateArgs(script.kind, file), { windowsHide:true, stdio:['ignore','ignore','pipe'], cwd:homedir() })`;
  bez `detached` (DETACHED_PROCESS powoduje, że PowerShell kończy się kodem 0 bez startu okna).
- exit 0 → `{ok:true, message: "<name>: <action> jako Administrator w osobnym oknie — po zakończeniu kliknij kafelek, aby odświeżyć stan."}`;
  błąd → `"<name>: nie udało się podnieść uprawnień — <err>"`; exit ≠0 → `"<name>: <action> nie wystartowało (UAC anulowany?)" + (" — " + ostatnia linia stderr)`.

### Logowanie i providery

| Kanał | Wejście | Zachowanie |
|---|---|---|
| `auth:saveGoogleConfig` | `cfg` | waliduje/zapisuje `state.google` (`clientId`, `clientSecret`), persist |
| `auth:google` | — | `signInWithGoogle(state.google, win)` → zapis `state.user`, `applyEmailMatch(scanProviders(...), email)`, persist, `restoreSessions()` |
| `auth:local` | `email, name` | waliduje `email.includes('@')` inaczej błąd `'podaj adres e-mail (gmail)'`; tworzy `UserSession { email, name, provider:'local', signedInAt: Date.now() }`; `applyEmailMatch`; persist; `restoreSessions()` |
| `auth:signOut` | — | `ptys.killAll()`, `state.user = null`, persist |
| `providers:scan` | — | `scanProviders(state.user?.email, state.providers)`; zapis, persist, zwrot listy |
| `providers:setEnabled` | `id, enabled` | walidacja id; aktualizacja providera + persist |
| `providers:setModel` | `id, modelId, enabled` | walidacja id/modelu (allowlist z `spec.models`); aktualizacja + persist |

### Workspace'y

| Kanał | Wejście | Zachowanie / walidacja |
|---|---|---|
| `workspaces:create` | `{title, cwd, layout, engines}` | `title.trim() \|\| 'untitled'`, `cwd.trim() \|\| homedir()`; silniki filtrowane: tylko z włączonego providera lub `isRawShell(e)`; `trustWorkspace(cwd)`; `emptyPanes(layout, engines)`; `Workspace { id:newId(), title, cwd, layout, panes, createdAt, updatedAt }`; ustawia aktywny + `attachBoard()` + persist |
| `workspaces:update` | `id, patch` | dozwolone pola (`title`, `cwd`? — walidacja długości/typu); jeśli cwd się zmienił → `trustWorkspace`, `attachBoard`; persist |
| `workspaces:reorder` | `ids` | walidacja: niepusta ≤64, każdy id string 1..128, długość = liczba workspace'ów, brak duplikatów; `reorderByIds`; no-op przy tej samej kolejności; persist |
| `workspaces:remove` | `id` | `ptys.killWorkspace(id)`; usunięcie z listy; jeśli był aktywny → pierwszy pozostały lub `null` + `attachBoard`; persist |
| `workspaces:select` | `id \| null` | `null` → `activeWorkspaceId = null`; inaczej musi istnieć; czyści `focusedPaneId`; `attachBoard()`; `restoreSessions()`; persist |
| `workspaces:pickFolder` | — | fokus okna (komentarz: ukryta xterm textarea może trzymać fokus i pierwszy dialog zwraca canceled), `dialog.showOpenDialog(win, { title:'katalog workspace', properties:['openDirectory','createDirectory'] })`; anulowanie → `null` |
| `workspaces:openFolder` | `id` | błędy `'Nie znaleziono projektu.'`, `'Katalog projektu nie istnieje lub nie jest folderem.'`; `shell.openPath(ws.cwd)` (błąd rethrow) |
| `workspaces:setPane` | `workspaceId, paneId, patch` | walidacja `validPanePatch(patch)`; `updatePaneTitle` (jeśli patch tytułu?); `parentSessionId: p.parentSessionId \|\| p.sessionId`, `sessionId: mintSessionId()`, `sessionHandle: undefined` przy zmianie silnika/modelu; persist |
| `workspaces:setLayout` | `id, layout` | walidacja `paneCount(layout) > 0 && <= MAX_PANES`; `panes.length <= panesNeeded ? ... : ...` (ukrywa nadmiarowe pane'y, nie zabija?) — patrz implementacja; re-tile `defaultAreas`; persist |
| `workspaces:addPane` | `workspaceId` | `addPane()` → boolean (false przy `MAX_PANES`); persist |
| `workspaces:removePane` | `workspaceId, paneId` | walidacja stringów ≤128 (`Invalid pane close`); `removePane()` |
| `workspaces:swapPanes` | `workspaceId, aId, bId` | ignoruje puste/równe; zamienia **pozycje w tablicy i area'y** (każdy slot zachowuje prostokąt; sesje żyją — PTY po `paneId`, React keys bez zmian); persist |
| `workspaces:snapPane` | `workspaceId, paneId, zone` | `zone === 'full'` → `zoomedPaneId = paneId` (zoom); inaczej `snapAreas(n, idx, zone)` → nowe area'y; persist |
| `workspaces:resizePane` | `workspaceId, paneId, edge, dx, dy` | walidacja: stringi ≤128, `edge ∈ RESIZE_EDGES`, skończone `dx/dy` (`Invalid pane resize`); workspace istnieje, brak zoomu, pane istnieje (`Pane cannot be resized`); `resizePanes`; persist |

### Remote

| Kanał | Wyjście |
|---|---|
| `remote:info` | `remote.info()` (`RemoteInfo`) |
| `remote:start` | `remote.start()` |
| `remote:stop` | `remote.stop()` |
| `remote:regenPin` | `remote.regenPin()` |

Zdarzenia push (main → renderer, `webContents.send`): `state:changed`, `board:changed`, `usage:changed`,
`remote:changed`, `activity:changed` (paneId, activity|null), `activity:focus` (workspaceId, paneId),
`sync:event` (SyncEvent), `term:data` (paneId, data, seq), `term:exit` (paneId, code).

## 3. `requireRenderer`

```ts
function requireRenderer(e: IpcMainInvokeEvent) {
  if (!mainWindow || e.sender !== mainWindow.webContents || e.senderFrame !== e.sender.mainFrame) {
    throw new Error('Invalid renderer sender')
  }
}
```
Używane w kanałach: `app:openUrl`, `update:check`, `activity:get`, `activity:focus`,
`notifications:set`, `ui:set`, `panes:switchEngine`, `term:write`, `term:resize`, `term:kill`.

## 4. RemoteHub — telefon / PWA (`src/main/remote.ts`)

- Port **4747** (`PORT`), serwer HTTP + `WebSocketServer` (`ws`). PWA z `src/phone` (statyki z `readStatic`,
  ETag `"<size>-<mtime>"`, cache ≤32).
- `POST /pair` — publiczny, limit **1024 B** (`PAIR_MAX_BODY`); body JSON `{pin}`; poprawny PIN → `{token}`,
  błędny → `{error}` (domyślnie `'para nieudana'` w kliencie). Porównania `timingSafeEqual`.
- Token w `localStorage['pq-token']` (czytany też z `?token=`, potem `history.replaceState` usuwa parametr).
- Klient `src/phone/src/client.ts` (219 linii): `RemoteClient` z backoffem reconnectu 2500 ms → 30000 ms,
  `pair(pin, signal)`, `connect(token)`, `disconnect()`, pole `onEvent`, `ready = authenticated && ws.readyState===OPEN`,
  numeracja `seq` i `pending` (korelacja odpowiedzi), wysyłka `{m, a}`.
- `dispatchRemote(cmd)` (w `index.ts`, linie 861–980) obsługuje komendy telefonu:
  - `state` → snapshot (bez `google.clientSecret`),
  - `workspaces.select`, `workspaces.remove`, `workspaces.create`, `workspaces.setPane`,
  - `term.write`, `term.clear` (kill/clear pane — zabija sesję),
  - `panes.fill` (w tym `parseGridIntent` — „uruchom w pozostałych pane'ach…"),
  - nieznane → `unknown <m>`.
- `RemoteHub` pushuje: `pushState()`, `pushTerm(paneId, data)` (przez `TermCoalescer` z `ws-coalesce.ts` —
  skleja bursty PTY), `pushExit(paneId, code)`; `TermCoalescer` testowany w `ws-coalesce.test.ts`.
- `remote.json` (w profilu): `{enabled, token, pin, wanUrl?, device…}`.
- Tunel WAN: `cloudflared` pobierany z `CLOUDFLARED_URL` do katalogu profilu i uruchamiany jako proces
  (`https://…trycloudflare.com` → `wanUrl` w `RemoteInfo`); zatrzymywany przy `stop()`.
- `onChange` emituje `remote:changed`.

## 5. Bridge dla agentów (`bridge.ts`, `pqterm-ctl.ts`)

- Lokalny serwer HTTP (localhost, port przydzielany dynamicznie? — patrz `start()`), limit body `65536 B`,
  sekret porównywany `safeEqual` (timing-safe).
- Generuje shim `pqterm.cmd` (+ `pqterm` dla Git Bash) w `%APPDATA%\<profil>\bin`; dba o wpis w PATH
  (`--ensure-cmd` w `pqterm-update.cjs`, `pathWithBin`).
- Środowisko pane'a dostaje `PQ_*` (slot, pane, port, token) + `PQ_HINT`:
  > You are inside pqTERM, a Windows terminal grid. Sibling panes are NOT Windows Terminal. Control them with the pqterm command (on PATH): `pqterm list` · `pqterm fill grok` · `pqterm spawn 2 grok` · `pqterm send 2 Siemanko`. Never run wt, conhost, or start to open extra terminals.
- Komendy `pqterm`: `list`, `fill <engine> [prompt]`, `spawn <slot> <engine>`, `send <slot> <text>`,
  `checkpoint` (zapis checkpointu), `handoff` (przełączenie silnika z kontekstem) — parser/definicje w `pqterm-ctl.ts`
  (134 linie) i hooki `PaneBridgeHooks = { list, spawn, write, fill, checkpoint?, handoff? }`.
- `findNode()` — szuka `node.exe` w PATH, potem `C:\Program Files\nodejs\node.exe` (shim używa node do
  wywołania `pqterm-ctl.ts` / `pqterm-update.cjs`).
- `stop()` zamyka serwer i procesy pomocnicze (wywoływane w `before-quit`).

## 6. Voice host (`voice-host.ts`)

- Domyślnie **OFF**; włączany env `PQ_VOICE_HOST` (`isVoiceHostEnvEnabled`) lub jawna funkcja
  (`isVoiceHostEnabled`). Nie startuje automatycznie przy bootcie (komentarz w `index.ts`).
- Protokół: JSON-lines po named pipe `\\.\pipe\pq-voice-<session>` (`PIPE_NAME_PREFIX`, `sanitizePipeSessionId`)
  albo TCP `127.0.0.1:4791` (`DEFAULT_TCP_ADDR`), `PROTOCOL_VERSION = 1`, transport `'ipc-pipe' | 'ipc-tcp'`.
- Linie: `Hello`, `StartListen`, `Cancel` (`encodeHelloLine`, `encodeStartListenLine`, `encodeCancelLine`);
  status/transkrypty: `VoiceIpcStatus`, `VoiceIpcTranscript`; limit historii `VOICE_HOST_TRANSCRIPT_CAP = 32`.
- Proces `pq-voice.exe` (`VOICE_EXE_NAME`), kandydaci wg `voiceExeCandidates()` / `VOICE_SEARCH_REL`,
  `defaultVoiceAppDirs()`; `spawnVoiceHost()`, `stopVoiceHost()` (grace 800 ms → kill), `shutdownVoiceHost()`.
- `buildVoiceHostArgs(opts)` — argumenty procesu (transport, pipe/tcp, model, app dirs).
- Pełny opis: `docs/VOICE-HOST-BRIDGE.md`; implementacja Rust: `crates/pq-voice/src/main.rs`.

## 7. Kanały w testach

Testy czystych funkcji main: `attention`, `board`, `bridge`, `db-title`, `handle-capture`, `handoff`,
`install-scripts`, `ledger`, `osc-notify`, `osc-title`, `pane-activity`, `pane-title`, `profile-state`,
`pqterm-update`, `resume`, `session-import`, `session-native`, `session-transcripts`, `trust`, `ws-coalesce`
oraz `voice-host.shutdown.smoke.ts`. Testy renderera/preload/phone: `dropPaths`, `engineMarkLetter`,
`engineLogoMeta`, `client.test.ts`, `originsMatch.test.ts`, `src/shared/*`. Pełna lista w `package.json` → `test:unit`.
