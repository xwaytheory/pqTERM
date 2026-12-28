# 06 — Sesje, transkrypty, checkpointy, handoff

Ten obszar w `src/main/` obsługują: `resume.ts`, `ledger.ts`, `session-adapters.ts`, `session-transcripts.ts`,
`session-native.ts`, `session-import.ts`, `session-carry.ts`, `handoff.ts`, `handle-capture.ts`,
`opencode-session.ts`, `opencode-title.ts`, `db-title.ts`, `pane-title.ts`, `osc-title.ts`, `osc-notify.ts`,
a spinają `index.ts` (`restoreSession`, `persistSessions`, `writePaneCheckpoint`, `handoffPane`) i `store.ts`
(pola `sessionId`, `parentSessionId`, `sessionHandle` w `PaneState`).

## 1. Cykl życia sesji PTY

1. **Spawn** (`term:spawn` lub `restoreSession`):
   - `pane.sessionId` jest nadawany, jeśli brak (`mintSessionId()` = `randomUUID()`). `sessionId` jest
     identyfikatorem logicznej sesji w pqTERM (nie musi równać się identyfikatorowi sesji CLI);
   - `pickResume(wsId, engine, paneId, pane.sessionHandle)` → jeśli znajdzie sesję do wznowienia:
     `resumeFlag(engine, handle)` daje flagę CLI (np. `--resume <handle>`), a stary `sessionId` staje się
     `parentSessionId` nowej sesji;
   - gdy `shouldClearHandle(...) === true` (store CLI był czytany i już nie zna uchwytu), `pane.sessionHandle`
     jest czyszczone — brak „wznowienia nieistniejącej sesji";
   - PTY startuje z `cols: 80, rows: 24` (restore) lub rozmiarem podanym przez renderer (term:spawn),
     z `seedBuf` = zawartość `sessions/<wsId>/<paneId>.log` (replay scrollback);
   - `captureHandleLater(paneId)` (dla CodeBuddy) próbuje 20× co 500 ms wyłapać `sessionHandle` z trace;
   - `board.paneStart`, `activity.start(paneId, {agent: !isRawShell(engine)})`.

2. **Praca**: output PTY → `onOutput`: `activity.output`, `board.onOutput`, `remote.pushTerm`;
   wejście użytkownika → `activity.input` + `lastInputAt.set(paneId, Date.now())` (chroni handoff przed
   zlaniem seedu z ręcznym pisaniem). Tytuły OSC i powiadomienia OSC → `applyAutoTitle` / `onNotice`.

3. **Wyjście**:
   - `intentional` (zabicie z pqTERM) → brak checkpointu;
   - nieoczekiwane (`!intentional` — crash, wyjście CLI) → `writePaneCheckpoint(paneId)` (automatyczny
     checkpoint z transkryptu + `git status` jako `changes`);
   - `activity.exit(paneId, code, intentional)`, `board.paneEnd`, `remote.pushExit`.

4. **Zamknięcie aplikacji**: `persistSessions()` zapisuje bufor PTY (`ptys.buffer(p.id).data`) do
   `<userData>/sessions/<workspaceId>/<paneId>.log` i usuwa pliki osierocone (dla nieistniejących już pane'ów/
   workspace'ów). `sessionSeed(wsId, paneId)` czyta ten plik (brak/błąd → `''`).

5. **Restart**: `restoreSessions()` spawnuje tylko pane'y **aktywnego** workspace z `engine != null`.
   Pozostałe workspace'y startują leniwie przy pierwszym `workspaces:select` (`term:spawn` z renderera).
   Błąd pojedynczego spawnu jest łapany i logowany — pane zostaje `idle` (`engine:null`), boot nie pada
   („Stale engine id (CLI uninstall / lista speców się zmieniła) albo padnięty spawn nie mogą zwalić całego bootu").

## 2. Pola sesji w `PaneState`

| Pole | Znaczenie |
|---|---|
| `sessionId` | Identyfikator bieżącej sesji logicznej (UUID). Nowa przy zmianie silnika/modelu (`workspaces:setPane`), nowa przy handoffie. |
| `parentSessionId` | Poprzednia sesja (łańcuch przełączeń). Ustawiane, gdy nowa sesja powstała z checkpointu/wznowienia: `parentSessionId: p.parentSessionId \|\| p.sessionId` przy patchu, `parentSessionId: p.sessionId` w handoffie. |
| `sessionHandle` | Uchwyt sesji w CLI (ID znane CLI), używany do resume i ponownego odczytu transkryptu. Ustawiany przy spawnie/import/handoff; czyszczony przy `shouldClearHandle`. |
| `model` | Wybrany model (podlega `MODEL_RE`, `string \| null \| undefined`). |
| `title`, `titleLocked` | Tytuł pane i blokada auto-tytułu (OSC/DB opencode). |

`workspaces:setPane`: zmiana `engine` lub `model` → `parentSessionId: p.parentSessionId || p.sessionId`,
nowy `sessionId`, `sessionHandle: undefined` (nowa sesja). Patch przechodzi przez `validPanePatch` (silnik z
`ENGINE_SPECS` lub null; model z `MODEL_RE` lub null; stringi; `titleLocked` boolean).

## 3. Wznowienie sesji (`resume.ts`, 238 linii)

- `primeResume(workspaces, providers)` — **przed** startem TUI (w `whenReady`, po `attachBoard` i przed
  `restoreSessions`) skanuje store'y sesji CLI (dlaczego: „opencode CLI jest wolne przy kontencji z działającymi
  serwerami opencode"). Buduje mapę znanych sesji per cwd/uchwyt/silnik.
- `pickResume(wsId, engine, paneId, prevHandle?)` → `ResumePick | null` (wybiera sesję do wznowienia:
  preferuje podany `prevHandle`, w innym wypadku najświeższą pasującą dla cwd/pane).
- `resumeFlag(engine, handle)` → `string[] | null` — argumenty CLI wznawiające sesję (per silnik, np.
  `--resume <handle>` dla claude/codex itd.; silniki bez wsparcia zwracają `null`).
- `shouldClearHandle(wsId, engine, handle)` → boolean — gdy store CLI dla danego cwd/silnika był czytany
  i nie zawiera już `handle`, czyścimy go (uniknięcie błędu „session not found").
- Testy: `resume.test.ts` (104 linie).

## 4. Checkpointy (`ledger.ts`, 163 linie)

Cel: zapisać zwięzły, czytelny dla **innego** CLI plik Markdown z ostatnią rozmową i zmianami w repo.

- `AdapterStatus = 'ok' | 'empty' | 'degraded' | 'schemaUnknown'`.
- `TranscriptEvent { role: 'user' | 'assistant' | 'tool'; text: string; failed?: boolean }`.
- `Transcript { status: AdapterStatus; reason?: string; events: TranscriptEvent[]; error?: string }`.
- `CheckpointInput { sessionId; engine; handle?; cwd; transcript: Transcript; changes?: string[]; now?: number }`.
- Stałe: `CHECKPOINT_VERSION = 1`; limity: `MAX_USER = 1200` znaków, `MAX_ASSISTANT = 2000`, `MAX_FAILED = 5`
  (liczba nieudanych wywołań/tooli), `MAX_CHANGES = 30` (linii zmian git).
- `mintSessionId() = randomUUID()`.
- `checkpointRoot(base, profile) = join(base, profile, 'sessions')`; `checkpointDir(root, sessionId)`;
  w `index.ts`: `ledgerRoot() = checkpointRoot(process.env.LOCALAPPDATA || app.getPath('userData'), profileDirName())`.
- `clip(text, max)` — obcina z wielokropkiem; `lastOf(events, role)` — ostatnie zdarzenie danej roli.
- `writeCheckpoint(root, input)` — renderuje i zapisuje plik Markdown (nagłówek z silnikiem, sesją,
  uchwytem, cwd, wersją; ostatnie wypowiedzi user/assistant, nieudane próby, `changes`), zwraca ścieżkę lub `null`.
- Testy: `ledger.test.ts` (88 linii).

### Kiedy powstaje checkpoint

1. Automatycznie przy nieoczekiwanym wyjściu CLI (`onExit` z `intentional=false`).
2. Przed przełączeniem silnika (`panes:switchEngine` z `withContext:true` → `handoffPane`).
3. Z komendy `pqterm checkpoint` (bridge) / `handoff` (bridge) — hooki `PaneBridgeHooks`.

`writePaneCheckpoint(paneId)`:
- wymaga `pane.engine` i `pane.sessionId`; jeśli brak → `null`;
- kandydaci na uchwyt: `pane.sessionHandle` + (dla `codebuddy` z żywym pid) `codebuddyTraceHandle(pid)`;
  brak jakiegokolwiek → `null` („pusty checkpoint wyglądałby jak kontekst");
- `readTranscript(engine, {cwd, handle, target: provider?.resolvedPath})`; preferuje kandydata z niepustymi
  `events`; aktualizuje `pane.sessionHandle`, jeśli wybrany inny;
- `changes: await repoChanges(cwd)` — `git status --porcelain --untracked-files=no` (timeout 5000,
  `windowsHide`, maxBuffer 1 MiB), pierwsze 40 linii, nigdy nie rzuca;
- zapis: `writeCheckpoint(ledgerRoot(), { sessionId, engine, handle, cwd, transcript, changes })`.

## 5. Transkrypty (`session-adapters.ts`, `session-transcripts.ts`, `session-native.ts`)

### `session-adapters.ts` (102 linie)
- `MAX_FILE = 8 * 1024 * 1024` — „Never load an unbounded transcript into memory"; `readCapped(file)` czyta z limitem.
- `findByHandle(root, handle, suffix)` — skanuje **jeden poziom** pod `root` w poszukiwaniu `<handle><suffix>`
  lub pliku kończącego się sufiksem i zawierającego `handle`.
- `interface TranscriptRequest { cwd: string; handle?: string; target?: string }`.
- `readTranscript(engine, req): Promise<Transcript>` — **tylko odczyt**, nigdy nie zapisuje do store'u innego
  CLI, nigdy nie rzuca wyjątku. Brak uchwytu → `{ status:'empty', reason:'brak uchwytu ses…', events:[] }`.
  Dla silników bez adaptera → odpowiedni status (`degraded`/`schemaUnknown`/`empty` z powodem).
- Importy: `codebuddyTranscript, ompTranscript, opencodeTranscript` z `./session-transcripts`; adaptery
  natywne w `session-native.ts`; typy z `./ledger`; `resolveLaunch` z `./resolve-launch`.

### `session-transcripts.ts` (164 linie, testy 99)
Adaptery czytające formaty sesji:
- `opencodeTranscript` — store opencode (JSON/JSONL? — patrz implementacja; sesje w `~/.local/share/opencode`
  lub `%APPDATA%`/profilu opencode),
- `ompTranscript` — sesje Omp (`@oh-my-pi/pi-coding-agent`),
- `codebuddyTranscript` — sesje CodeBuddy (Tencent),
- (inne wg pliku).
Wszystkie zwracają `Transcript` z mapowaniem ról `user`/`assistant`/`tool` i `failed` dla błędów.

### `session-native.ts` (190 linii, testy 127)
Natywne odczyty/zapis sesji (m.in. dla silników, których formatów nie da się wczytać adapterem ogólnym),
oraz budowa plików sesji w formacie docelowego CLI.

### `session-import.ts` (86 linii, testy 63)
Import transkryptu do docelowego CLI — buduje sesję w formacie CLI z `TranscriptEvent[]` (używane przez
`session-carry.ts`).

### `session-carry.ts` (163 linie)
- `carrySession({engine, target, cwd, title, events, workDir})` → `CarryResult` z `{ handle, args, discard() }`
  (lub brak wsparcia → `null`/status). Tworzy sesję docelowego CLI (np. opencode/omp/codebuddy), tak by
  `args` wznowiły ją od razu (`--session <handle>` itp.).
- `discard()` cofa utworzone artefakty (gdy spawn się nie uda lub użytkownik anuluje).
- W `index.ts` wywoływane w `handoffPane` tylko gdy `withContext && transcript.status === 'ok' && events.length > 0`;
  wynik `carried.handle` → `pane.sessionHandle`, `carried.args` → argumenty spawnu.
- Testy pośrednio przez `session-import.test.ts` / `session-native.test.ts`.

## 6. Handoff / przełączenie silnika (`handoffPane` w `index.ts` + `handoff.ts`)

### `handoff.ts` (59 linii, testy 29)
- `handoffSeed({checkpointPath, sourceEngine, targetEngine, digest?, degraded?})` — buduje tekst seedu
  wklejanego do nowego CLI: wskazuje plik checkpointu, silnik źródłowy i docelowy, opcjonalny skrót rozmowy
  (`transcriptDigest(events)`), ostrzeżenie gdy transkrypt był `degraded`/`empty`.
- `transcriptDigest(events)` — zwięzły skrót (ostatnie wypowiedzi/role) dla promptu.

### `handoffPane(paneId, engine, { withContext })` — przebieg i komunikaty
1. Walidacje: `nie ma takiego pane`, `to CLI już działa w tym oknie`, `przełączanie tego okna już trwa`
   (lock `switchingPanes`), `okno jest puste — uruchom silnik z pickera`, `silnik niezainstalowany`.
2. Jeśli `withContext`: `writePaneCheckpoint(paneId)` → ścieżka checkpointu (może być `null`).
3. Ponowne sprawdzenie stanu (użytkownik mógł coś zmienić w międzyczasie).
4. Jeśli `withContext && checkpoint && transcript.status === 'ok' && events.length > 0`:
   `carrySession(...)` → import rozmowy do nowego CLI. `importedHandle` i `importedArgs`.
5. `kill` starego PTY (intencjonalnie — bez auto-checkpointu), `mintSessionId()`, `spawn` nowego CLI
   (z `importedArgs`).
6. Jeśli nowy proces nie żyje (`waitAlive`): pane wraca do `idle` (`engine:null, title:'idle'`),
   zwrot `{ ok:false, checkpoint, reason:'nowy CLI nie wystartował — stare CLI zostało zatrzymane' }`.
7. Aktualizacja `PaneState`: `engine`, `sessionId: nextSessionId`, `parentSessionId: p.sessionId`,
   `sessionHandle: importedHandle ?? undefined`, `model: undefined`, `title` = zachowany tytuł zadania
   (jeśli `titleLocked` lub tytuł ≠ nazwa starego silnika) albo nazwa nowego silnika.
8. Jeśli `importedHandle`: zwrot `{ ok:true, checkpoint, reason:'rozmowa przeniesiona do <nazwa>' }` — **bez seedu**
   (nowe CLI już ma rozmowę).
9. Bez kontekstu (`withContext:false`): `{ ok:true, checkpoint:null }` (czysta sesja).
10. Gdy trzeba seed: `waitForPrompt(paneId, 25 s)` czeka na gotowość promptu (pierwsza zmiana bufora, potem
    4 s od pierwszej zmiany i 1,5 s ciszy; poll co 120 ms). Wyniki:
    - raw shell → `powłoka nie przyjmuje seeda — kontekst: <checkpoint>`;
    - brak promptu (timeout) → `checkpoint zapisany, ale CLI nie odpowiedział — wklej seed ręcznie: <checkpoint>`;
    - pane zmienił silnik/sesję w trakcie → `pane zmienił się w trakcie — seed pominięty`;
    - użytkownik pisał (`lastInputAt > spawnAt`) → `wpisałeś już tekst — seed pominięty, kontekst: <checkpoint>`;
    - sukces zapisu `seed + '\r'` (lub `seed + '\n'` jeśli taka konwencja) → `nie udało się przenieść rozmowy — nowy CLI dostał seed`.
11. `finally`: zwolnienie `switchingPanes`, `persist()` i powiadomienie renderera.

`EngineSwitchMenu.tsx` pokazuje opcje „z kontekstem" (dla źródeł z `CONTEXT_SOURCES` = `opencode`, `omp`,
`codebuddy` — `canSwitchWithContext`) oraz „czysta sesja" (`withContext:false`).

## 7. Tytuły pane

- **OSC** (`osc-title.ts`): `scanOscTitle` wyłuskuje sekwencje OSC 0/1/2 z surowego strumienia PTY;
  `cleanOscTitle` normalizuje (usuwa ścieżki/znaczniki).
- `applyAutoTitle(paneId, title)` w `index.ts` — koalescencja przez `TITLE_FLUSH_MS = 400` ms
  (`pendingTitlePanes`, `titleFlushTimer`, `flushTitleSideEffects()`): side-effecty tytułu (board, persist, IPC, WS)
  lecą jednym pasem na okno, żeby nie spamować `state:changed` przy każdym OSC.
- `adoptAutoTitle(pane, rawTitle, spec, fallbackName)` (`pane-title.ts`): przyjmuje tytuł tylko gdy nie jest
  zablokowany (`titleLocked`), nie jest ścieżką/pusty i różni się od nazwy silnika; inaczej zachowuje bieżący.
- `opencode-title.ts` / `db-title.ts` / `opencode-session.ts`: poller co 5 s (`startTitlePoller`,
  `POLL_MS = 5000`, bez nakładania `titlePollBusy`) dla workspace'ów z żywym `opencode` bez `titleLocked`
  pyta `queryActiveOpenCodeTitle(cwd, target)` (czyta DB sesji opencode); wynik → `applyAutoTitle`.
- `titleLocked` ustawiane z UI (edycja nazwy pane) — blokuje auto-tytuły; czyszczone przy `removePane`
  ostatniego pane'a.
- Tytuł okna (`BrowserWindow.setTitle`) pozostaje `pqTERM` — nie jest podmieniany przez tytuły pane.

## 8. Uchwyty CodeBuddy (`handle-capture.ts`, 151 linii, testy 146)

- `captureCodebuddyHandle(pid, cwd, since)` — szuka w store CodeBuddy pliku sesji powiązanego z `pid`
  i nowszego niż `since` (okno startu), zwraca `sessionHandle` lub `null`.
- `codebuddyTraceHandle(pid)` — odczyt handle z żywego trace/pliku procesu (ratunek, gdy stub sesji był pusty;
  komentarz w `index.ts`: „codebuddy stub sessions can be empty until a conversation starts").
- Używane w `captureHandleLater` (poll 20×500 ms) i `writePaneCheckpoint` jako dodatkowy kandydat na handle.
- `captureHandleLater` wywoływane po starcie PTY w `index.ts` (dla `codebuddy`) i po `restoreSession`.

## 9. Powiązane: `opencode-session.ts` (94 linie)

Odczytywanie aktywnych sesji opencode dla danego cwd (używane przez `resume.pickResume` i
`opencode-title.queryActiveOpenCodeTitle`). Logika czysta/testowalna — patrz testy `db-title.test.ts`,
`session-*`.

## 10. Tabele szybkiej orientacji

| Chcę… | Funkcja / plik |
|---|---|
| nowy identyfikator sesji | `mintSessionId()` (`ledger.ts`) |
| ścieżka katalogu checkpointów | `ledgerRoot()` (`index.ts`) → `checkpointRoot(base, profile)` |
| zapisać checkpoint | `writePaneCheckpoint(paneId)` (`index.ts`) / `writeCheckpoint(root, input)` |
| odczytać transkrypt CLI | `readTranscript(engine, {cwd, handle, target})` (`session-adapters.ts`) |
| przenieść rozmowę do innego CLI | `carrySession(...)` (`session-carry.ts`) |
| zbudować seed handoffu | `handoffSeed(...)` (`handoff.ts`) |
| przełączyć silnik w pane | `handoffPane(paneId, engine, {withContext})` + IPC `panes:switchEngine` |
| wznowić sesję przy starcie | `primeResume`, `pickResume`, `resumeFlag`, `shouldClearHandle` (`resume.ts`) |
| zapisać scrollback na dysk | `persistSessions()` → `sessions/<ws>/<pane>.log`; odczyt `sessionSeed` |
| uchwyt sesji CodeBuddy | `captureCodebuddyHandle`, `codebuddyTraceHandle` (`handle-capture.ts`) |
| tytuł z OSC / DB opencode | `scanOscTitle` + `applyAutoTitle`; `queryActiveOpenCodeTitle` (poll 5 s) |
