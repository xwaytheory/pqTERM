# 07 — Renderer (React + xterm.js) i telefon (PWA + Android)

## 1. Struktura `src/renderer/`

```
src/renderer/
  index.html          (CSP + favicon + #root, 20 linii)
  folder-check.tsx    (harness do ręcznego sprawdzenia Sidebar — mock window.pq, 20 linii)
  favicon.ico / favicon.png
  assets/brand-mark.png, assets/engines/*
  src/
    main.tsx          (createRoot, 10 linii)
    App.tsx           (95 linii — boot, subskrypcje, accent)
    styles.css        (jeden arkusz dla całego UI)
    components/       EngineMark, EngineSwitchMenu, ErrorBoundary, NewWorkspaceModal,
                      NotificationsPanel, ProvidersPanel, RemotePanel, SettingsModal,
                      Sidebar, TerminalPane, Titlebar, engineLogoFiles, engineLogoMeta
    screens/          DeckScreen.tsx (888), LoginScreen.tsx (159)
    lib/              dropPaths.ts (74) + test 146, engineMarkLetter.ts (28) + test 32
```

Aliasy Vite (`pq.vite.config.ts` / `pq.renderer.vite.config.ts`): `@` → `src/renderer/src`,
`@shared` → `src/shared`, `@ort-wasm` → `node_modules/onnxruntime-web/dist` (dla STT w WebView/telefonie).
`optimizeDeps.exclude = ['onnxruntime-web', '@huggingface/transformers']`; plugin `pq-html` usuwa ` crossorigin`
z HTML (potrzebne przy `file://`). `build.assetsInlineLimit = 0`. Renderer builduje się do `out/renderer`.

CSP w `index.html`:
`default-src 'self' file:; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval' file:; style-src 'self' 'unsafe-inline' file:; img-src 'self' data: https: file:; connect-src 'self' https: ws: wss: file:; worker-src 'self' blob:;`
(z `wasm-unsafe-eval`, `worker-src blob:` dla WASM STT).

### `main.tsx`
Montuje `<App />` w `#root` (React 18 `createRoot`), importuje `styles.css`.

### `App.tsx` (95 linii)
- Stan: `snap: AppSnapshot | null`, `boot: string` (start `'connecting to main process…'`),
  `sync: SyncEvent` (start `{running:false, line:'', done:0, total:0}`), `updateText: string | null`.
- Efekt boot:
  ```ts
  const host = window.pq as PqAPI | undefined
  if (!host) { setBoot('brak mostu do main process · okno Tauri (tor portu) nie ma jeszcze mostka — odpal `npm run dev`'); return }
  setBoot('loading state…')
  const s = await host.state.load(); setSnap(s)
  off = host.state.onChange(setSnap)
  const last = await host.sync.last(); setSync(last)
  offSync = host.sync.onEvent(setSync)
  // catch → setBoot(String(err)); cleanup → off?.(); offSync?.()
  ```
  Komentarz: tylko preload Electrona wstrzykuje most; port Tauri używa renderera bez mostka (TODO).
- Efekt aktualizacji: jeśli `host.update?.check` istnieje → `check().then(text => !dead && text && setUpdateText(text))`
  (błąd połykany). `updateText` pokazywany jako pasek/powiadomienie o nowej wersji.
- Render: `boot` (jeśli brak `snap` lub błąd) → ekran boot; brak `snap.user` → `<LoginScreen snap={snap}/>`;
  inaczej `<DeckScreen snap={snap}/>` + ewentualny pasek `updateText`.
- Akcent (`data-accent`?) ustawiany na `<html>` (komentarz: „Accent lives on `<html>` so it reaches every screen
  (login included) and every modal without prop drilling…").

### `screens/LoginScreen.tsx` (159 linii)
- Zawartość zależna od `snap.google`: przycisk Google (`pq.auth.google()`), formularz e-mail + nazwa
  (`pq.auth.local(email, name)`), zapis konfiguracji OAuth (`pq.auth.saveGoogleConfig`), odnośnik do Google
  Console (`open:google-console` przez invoke lub `pq.app.openUrl`).
- Błędne poświadczenia/brak @ pokazywane inline (main zwraca `'podaj adres e-mail (gmail)'`).

### `screens/DeckScreen.tsx` (888 linii)
Główny ekran po zalogowaniu — zarządza siatką pane'ów, aktywnością, powiadomieniami, usage, sync, zoomem,
drag&drop, resize i snap.

Stałe:
- `RESIZE_LABEL: Record<ResizeEdge, string>` (etykiety uchwytów zmiany rozmiaru),
- `ZONE_LABEL: Record<SnapZone | 'none', string>` (etykiety stref snapowania),
- `FRAME_SNAP_PX = 28` — margines „ramki" okna, w którym drop oznacza snap do krawędzi,
- `NO_HOVER: Hover = { zone: null, zoneStyle: null, paneId: null, haloStyle: null, preview: null }`,
- `rectStyle(r: PaneArea, rect: DOMRect)` — zamiana area'y znormalizowanej na piksele.

Zadania:
- Pobiera `pq.activity.get()`, subskrybuje `pq.activity.onChange`, `pq.activity.onFocus`; fokus pane wysyła
  `pq.activity.focus(workspaceId, paneId)`;
- `pq.usage.get()` + `pq.usage.onChange`;
- `pq.sync.start()` w toprze/na żądanie; pasek postępu z `SyncEvent`;
- `pq.workspaces.addPane`, `removePane`, `resizePane`, `snapPane`, `swapPanes`, `update`;
- `pq.app.toggleSidebar()` (skrót), `pq.auth.signOut()`;
- drag&drop plików z `pq.files.pathFor` → `dropPaths.formatDroppedPaths`/`pickDropTarget`;
- `pq.panes.fill` („wyślij do pozostałych pane") i `pq.terminals.write`;
- renderuje `Sidebar`, `Titlebar` (rama okna), siatkę pane'ów (`TerminalPane`), modale (`NewWorkspaceModal`,
  `SettingsModal`, `RemotePanel`), panel powiadomień (`NotificationsPanel`), `ProvidersPanel`;
- zoom pojedynczego pane'a (`workspace.zoomedPaneId`, snap zone `'full'`);
- nakładki hover (`Hover`) dla uchwytów resize i stref snap.

### `components/TerminalPane.tsx` (1082 linie — największy komponent)
- memoizowany (`export default memo(TerminalPane, (a,b) => …)`).
- Tworzy `Terminal` z `@xterm/xterm` + `FitAddon`; kolory/tło z motywu globalnego (akcent `--pq-accent`),
  czcionka z `FONT_LABEL` (Cascadia Mono / Consolas / JetBrains Mono / IBM Plex Mono), kursor (`bar`/`block`/`underline`),
  scrollback (`SCROLLBACKS = [1000, 4000, 10000]`).
- Spawn: `pq.terminals.spawn({paneId, workspaceId, engine, model, cols, rows})` → `{id, replay, replaySeq,
  existed?, replayCols?, replayRows?}`; replay trafia do xterm, a `stream.dropUntil = res.seq` chroni przed
  przetworzeniem starych fragmentów; komentarz: „Never shift() here: a dropped chunk tears the escape sequence
  that follows" (filtrowanie `onData` z `seq`).
- Zapis: `pq.terminals.write(paneId, data)`; resize: `pq.terminals.resize(paneId, cols, rows)` po `FitAddon.fit()`
  i `ResizeObserver` (debounce).
- `pq.terminals.buffer(paneId)` do odzyskania zawartości przy powrocie do workspace.
- `pq.terminals.onData`/`onExit` — subskrypcje z cleanupem; exit → stan „exited"/restart picker.
- Schowek: `pq.terminals.clipboardRead`, `clipboardReadImage`, `clipboardWrite` (Ctrl+V/C, prawy przycisk),
  drop plików: `pq.files.pathFor(file)` → `formatDroppedPaths` (cmd/pwsh/posix quoting).
- Picker silnika (SPAWN ENGINE) gdy `pane.engine === null`: `pq.providers.scan`, `pq.engines.lifecycle(id, action)`,
  `pq.workspaces.setPane` (ustawienie silnika/tytułu/modelu).
- `EngineSwitchMenu` (193 linie): przełączenie silnika w żywym pane — `pq.panes.switchEngine({workspaceId,
  paneId, engine, withContext})`, pokazuje wynik `{ok, checkpoint, reason}` (np. `rozmowa przeniesiona do…`,
  `wpisałeś już tekst — seed pominięty…`).
- Akcje lifecycle: `ACTION_LABEL` (install/update/uninstall) i `ActionIcon`; `Heart` (ulubione),
  `UsageChip` (użycie tokenów z `UsageMap`), `resetLeft(ms)` (odliczanie do resetu limitów),
  tytuł pane z edycją (blokada `titleLocked`), wskaźnik aktywności z `ACTIVITY_LABELS`.
- Prawy przycisk: menu kontekstowe (kopiuj/wklej, wyczyść, zabij, zamknij, przełącz silnik, zmień tytuł,
  pełny ekran/zoom), skróty klawiszowe (m.in. Ctrl+Shift+C/V, Shift+Enter, Ctrl+C — zależnie od platformy).
- `data-pane-id`, `role="group"`, `aria-label` dla dostępności.

### `components/Sidebar.tsx` (423 linie)
- Lista workspace'ów (drag-reorder → `pq.workspaces.reorder`), aktywny (`pq.workspaces.select`),
  menu kontekstowe/ikony: otwórz folder (`pq.workspaces.openFolder`), usuń (`pq.workspaces.remove`),
  ustawienia workspace (tytuł/cwd, `workspaces:update`), dodaj/usuń pane (`addPane`/`removePane`),
  lista pane'ów z aktywnością, przełącznik silnika (`pq.panes.switchEngine`), otwieranie folderu,
  drag handle `nodrag`, wyszukiwarka `search`, licznik aktywności (`activity-count`),
  stan fazy aktywności (`phase(i)` → CSS), `pq.board.get()`/`onChange` (pliki zmienione w repo per pane).
- Klasy/aria: `side-head`, `row`, `chev`, `name`, `activity-count`, `meta`, `iconx ws-gear`, `iconx side-remove`,
  `cwd`, `iconx folder-open`, `engine-switch`, `pane-label`, `engine-switching`, `coord`, `empty-side`,
  `aria-label="dodaj okno CLI"`, `aria-label="ulubione silniki"`, `aria-label="zamknij okno CLI"`.
- `folder-check.tsx` renderuje Sidebar w przeglądarce z mockiem (`window.calls`, `window.failFolder`) do
  sprawdzania błędów otwierania folderu.

### `components/Titlebar.tsx` (51 linii)
- `pq.app.minimize()`, `maximize()`, `close()`; pokazuje `pq.app.info()` (edycja/wersja) i treść `updateText`?
  (jeśli dotyczy). Okno bez ramy systemowej (`frame:false`), więc pasek jest własny; obszar przeciągania
  z `-webkit-app-region: drag` (klasa `nodrag` wyłącza).

### `components/SettingsModal.tsx` (238 linii)
Zakładki `TABS`: `look` (wygląd), `term` (terminal), `notify` (powiadomienia), `engines` (silniki),
`phone` (telefon). Komentarz: cały config żyje w main (`state.ui`) — brak przycisku „zapisz"; kontrolki
renderują się ze snapshotu i stosują natychmiast przez `pq.ui.set`, a `state:changed` odświeża widok.
- `ACCENT_LABEL`: `mono` → szarość, `mint` → mięta, `blue` → błękit, `amber` → bursztyn.
- `CURSOR_LABEL`: `bar` kreska, `block` blok, `underline` podkreślenie.
- `FONT_LABEL`: `cascadia`, `consolas`, `jetbrains`, `ibmplex`.
- `SCROLLBACKS = [1000, 4000, 10000]`.
- Zakładki wbudowują `NotificationsPanel`, `ProvidersPanel`, `RemotePanel`.

### `components/NotificationsPanel.tsx` (59)
Przełączniki `notifications.enabled` i `notifications.sound` → `pq.notifications.set(settings)`.

### `components/ProvidersPanel.tsx` (83)
Lista providerów (`ProviderCard`): status zainstalowania, e-mail, przełącznik `enabled` (`pq.providers.setEnabled`),
modele z checkboxami (`pq.providers.setModel(id, modelId, enabled)`), przycisk rescan (`pq.providers.scan`),
akcje lifecycle (`pq.engines.lifecycle`).

### `components/RemotePanel.tsx` (127)
Telefon: `pq.remote.info()`, `start()`, `stop()`, `onChange`, wyświetla PIN, URL LAN/WAN, token QR?
(`RemoteInfo`), przycisk regen PIN; zamykany `onClose`.

### `components/NewWorkspaceModal.tsx` (203)
Tworzenie/edycja workspace: tytuł, katalog (`pq.workspaces.pickFolder`), wybór siatki `GRID_CHOICES`
(1..MAX_PANES) z `LayoutGlyph`, wybór silników do slotów, `pq.workspaces.create` lub `update` + `setLayout`.

### `components/EngineSwitchMenu.tsx` (193)
Menu przełączania silnika w pane: cele z/bez kontekstu (`switchTargets`, `canSwitchWithContext` z
`@shared/engineSwitch`), obsługa stanu `ok`/`loading`/`error`.

### `components/EngineMark.tsx` (90) + `engineLogoFiles.ts` (25) + `engineLogoMeta.ts` (64) + `lib/engineMarkLetter.ts` (28)
- `EngineMark` — logo/monogram silnika: tło `hexToRgba(spec.color, alpha)`, obraz z `engineLogoFiles`,
  fallback litera z `letterFromName`/`markForEngine` (`lib/engineMarkLetter.ts`).
- `engineLogoMeta.ts` — metadane plików logo (rozmiary, warianty); test 32 linie.
- `engineMarkLetter.test.ts` — 32 linie; `engineLogoMeta.test.ts` — 32.

### `components/ErrorBoundary.tsx` (40)
Łapie błędy renderu React i pokazuje komunikat zamiast białego ekranu (reset stanu).

### `lib/dropPaths.ts` (74, test 146)
- `type PathShell = 'cmd' | 'pwsh' | 'posix'`; `PathShellHostHint`; `pathShellForPane(hint)` — wybiera powłokę
  docelowego pane'a (`cmd`/`pwsh`/`posix`).
- `quotePath(p, shell)` — cytowanie ścieżek (spacje, cudzysłowy) wg powłoki.
- `formatDroppedPaths(paths, shell)` — składa listę ścieżek dla upuszczenia na terminal.
- `pickDropTarget(panes, point/rect…)` — wybór pane'a pod kursorem (typy generyczne `{id, engine|null}`).
- Testy `dropPaths.test.ts` (146 linii) pokrywają cytowanie cmd/pwsh/posix i wybór celu.

### Styl (`styles.css`)
Jeden plik CSS na całość: zmienne motywu (akcent na `<html>`), klasy layoutu (sidebar, deck, pane, titlebar,
modale), wyszukiwarki, wsparcie dla `data-pane-id`. Motywy akcentu zmieniane przez `data-accent` lub zmienną
`--pq-accent` (patrz `App.tsx`/`DeckScreen`).

## 2. Przepływ danych renderer ↔ main

- Snapshot (`state`) przychodzi raz z `state:load` i potem `state:changed` (po każdej zmianie).
- Renderer jest **cienki**: nie trzyma prawdy o workspace'ach/pane'ach; wysyła intencje (`workspaces:*`,
  `panes:*`, `term:*`), a main waliduje i odsyła nowy snapshot.
- Streaming terminali: `term:data (paneId, data, seq)`; `seq` rośnie monotonicznie (buffer ma `seq`),
  `TerminalPane` ignoruje dane o `seq <= dropUntil` po replay.
- Exit: `term:exit (paneId, code)`.
- Aktywność: `activity:changed (paneId, activity|null)`, przyciąganie fokusu `activity:focus (workspaceId, paneId)`.
- Zmiany w repo: `board:changed (BoardSnapshot)` (pliki, pane, tail).
- Użycie: `usage:changed (UsageMap)`.
- Remote: `remote:changed (RemoteInfo)`.
- Synchronizacja: `sync:event (SyncEvent)`.

## 3. Telefon (`src/phone/`, PWA + Android WebView)

```
src/phone/
  index.html       (17)
  src/main.tsx     (10)
  src/App.tsx      (477)
  src/client.ts    (219) + client.test.ts (148)
  src/originsMatch.ts (17) + originsMatch.test.ts (36)
  src/pqSttGlue.ts (97)
  src/styles.css   (231)
```

Build: `phone.vite.config.ts` (`root: src/phone`, `outDir: out/phone`, alias `@shared`). W trybie `dev`
`pq.cjs` uruchamia `vite build --watch` dla telefonu — statyki są serwowane przez `RemoteHub` z `out/phone`
(ETag + cache).

### `client.ts` (219) — `RemoteClient`
- `readToken()`: token z `?token=` (potem `history.replaceState` usuwa z URL) lub `localStorage['pq-token']`.
- `pair(pin, signal)`: `POST ./pair` z JSON `{pin}` → `{token?, error?}`; domyślny błąd `'para nieudana'`.
- `connect(token)`: WebSocket `ws://<host>/ws`, autoryzacja tokenem, reconnect z backoffem **2500 ms → 30000 ms**.
- `onEvent` — callback zdarzeń: `{e:'connection', ready}` (ustawia `connected`), `{e:'state', snapshot}`,
  `{e:'term', paneId, data}`, `{e:'exit', …}`; koperta komend `{m, a}` z `seq`/korelacją odpowiedzi.
- `ready` — getter: autoryzowany i WS w stanie OPEN.
- Metody: `write(paneId, text)` (jak `term.write`), `fill(...)`, `selectWorkspace(...)` itd.
- Testy `client.test.ts` (148) — mock WebSocket/fetch (`pair`, backoff, token w URL/localStorage).

### `App.tsx` (477)
- Fazy: `'boot' | 'pin' | 'app'`; stan: `pin`, `err`, `snap`, `wsId`, `paneId`, `creating`, `line`, `connected`,
  `pairing = useRef<AbortController>`.
- `client.onEvent`: `connection` → `setConnected(msg.ready)`, `state` → `setSnap` + `setPhase('app')`,
  `term` → `window.dispatchEvent(new CustomEvent('pq-term', { detail:{ id, data } }))` (nasłuchiwany przez
  terminal w telefonie).
- Boot: `client.connect()` → jeśli zwróci snapshot → `setSnap`, `phase='app'`; brak tokenu → `phase='pin'`.
- Ekran PIN: wpisanie PIN → `client.pair(pin, signal)` → token → connect; błędy z `pair` w `err`.
- Ekran aplikacji: wybór workspace/pane, xterm w WebView, pasek wpisywania (`line` → `write(paneId, line + '\r')`),
  przycisk `creating` (nowy workspace), przełączanie pane'ów, `LAYOUTS`/`isRawShell` z `@shared/types`.
- STT: `isNativePqStt()` (most `window.PqStt` z Androida — `ping() === 'ok'`); `attachPqSttGlue` podłącza
  `sendCommand` (wysyła finalny tekst jak wpisany: `write(paneId, text + '\r')`), `startPqSttListen`,
  `stopPqSttListen`; przycisk `mic` (`className={sttListening ? 'mic on' : 'mic'}`), placeholder
  `pane.engine ? (sttHint || 'prompt / mic') : 'najpierw spawn'`. Partiale są tylko UI — nigdy przez WS.

### `pqSttGlue.ts` (97)
- `isNativePqStt()` — `typeof window.PqStt?.ping === 'function' && ping() === 'ok'` (desktop/browser bez mostu → false,
  bez fallbacku Web Speech — „honest").
- `attachPqSttGlue(handlers, sendCommand)` — rejestruje `window.pqStt` z `onPartial/onFinal/onError/onStatus`;
  final → `sendCommand(text)`.
- `startPqSttListen()` / `stopPqSttListen()` — wołają `window.PqStt.startListen()/stopListen()`.
- Typ `PqSttHandlers`; `declare global` z `PqStt` (`startListen/stopListen/cancel/ping`).
- Szczegóły natywnego mostu: `docs/ANDROID-STT.md`, `android/.../PqSttBridge.kt`.

### `originsMatch.ts` (17, test 36)
`originsMatch(pageUrl, allowedBase)` — porównuje **scheme + host** (port ignorowany? — komentarz „Scheme +
authority match"; implementacja porównuje `protocol` i `host` po lowercase; `host` w `URL` zawiera port, więc
porównywane są razem z portem), odrzuca `about:blank`/`about:*`, puste i niepoprawne URL-e. Lustrzana kopia
logiki `PqSttBridge.originsMatch` w Androidzie (dokumentacja: `docs/ANDROID-STT.md`).

### `styles.css` (231)
Styl mobilny (pionowy układ, paleta ciemna, przyciski dotykowe ≥44 px, pasek wpisywania, `mic`, `mic.on`).

## 4. Android (`android/`)

Projekt Gradle (`settings.gradle.kts`, `build.gradle.kts`, `app/`, `gradle/`, `gradlew.bat`, `sketch/`).
Aplikacja WebView ładuje PWA z `RemoteHub` (po `pair`/tokenie), wstrzykuje most `PqStt` (rozpoznawanie mowy
natywne Androida; `PqSttBridge.kt`, `originsMatch`). W repo leży gotowy `android/pq-debug.apk`
(3 566 476 B, wyjątek od reguły `.gitignore` `android/*.apk` → `!android/pq-debug.apk`). Szczegóły:
`docs/ANDROID-STT.md`; katalogi `android/.gradle`, `android/build`, `android/app/build`, `android/local.properties`
są gitignored.
