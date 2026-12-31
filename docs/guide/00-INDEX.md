# pqTERM — dokumentacja szczegółowa (indeks)

Stan na podstawie kodu w `C:\Users\pq\pqTERM` (wersja produktu: **1.9.5** z `package.json`).
Ten katalog (`docs/guide/`) to **uzupełnienie** istniejących dokumentów w `docs/` — nie
duplikuje ich treści, tylko linkuje i dopisuje brakujące, najdrobniejsze fakty z kodu.

## Pliki w `docs/guide/`

| Plik | Co zawiera |
|---|---|
| [01-ARCHITECTURE.md](01-ARCHITECTURE.md) | Model procesów (Electron main/preload/renderer), drzewo katalogów, stos technologiczny, wersje, profile/ścieżki danych, start aplikacji (boot), cykl życia okna i aplikacji, single-instance, MCP-like bridge, migracja do Tauri/Rusta. |
| [02-MAIN-PROCESS.md](02-MAIN-PROCESS.md) | Moduł po module `src/main/*.ts`: eksporty, stałe, typy, zachowanie, zależności. `index.ts` (2196 linii) rozłożony na funkcje. |
| [03-SHARED-AND-PRELOAD.md](03-SHARED-AND-PRELOAD.md) | `src/shared/*` (typy, siatka, kolejność, URL-e, strumień terminala, geometria, przełączanie silników, `ui.ts`), `src/preload/*` i powierzchnia `window.pq`. |
| [04-IPC-AND-PROTOCOLS.md](04-IPC-AND-PROTOCOLS.md) | Pełna lista kanałów IPC (invoke/send/on), walidacja wejścia, `requireRenderer`, protokół WS/Hub telefonu (`remote.ts`), HTTP bridge + `pqterm` CLI, protokół voice-host. |
| [05-ENGINES.md](05-ENGINES.md) | 26 silników (`EngineId`), `EngineSpec` (binarki, argumenty, modele, ścieżki PATH, pakiety npm/pip, selfUpdate, lifecycle install/update/uninstall), wykrywanie providerów, dopasowanie e-mail, logowanie Google/local. |
| [06-SESSIONS-CHECKPOINTS.md](06-SESSIONS-CHECKPOINTS.md) | Sesje PTY, logi scrollback, `sessionHandle`, resume/primeResume/resumeFlag, transkrypty (`session-transcripts`, `session-adapters`), ledger/checkpointy, `handoff`, import sesji (`session-carry`), tytuły pane (OSC + DB opencode). |
| [07-RENDERER-AND-PHONE.md](07-RENDERER-AND-PHONE.md) | Renderer React (ekrany, komponenty, lib, skróty klawiszowe, DnD, logika xterm), PWA telefonu (`src/phone`), style/accent/UI, logotypy silników. |
| [08-RUST-TAURI.md](08-RUST-TAURI.md) | `src-tauri/` (komendy Tauri, moduły), `crates/pq-core`, `crates/pq-voice`, `crates/pq-work`, testy `commands.test.ts`, status migracji. |
| [09-BUILD-SCRIPTS-AND-OPS.md](09-BUILD-SCRIPTS-AND-OPS.md) | `package.json` skrypty, konfiguracje Vite/TS, każdy skrypt w `scripts/` (w tym `pqterm-update.cjs`, `check-version-sync.cjs`, `stamp-host.cjs`, `selfsign.cjs`, `new-work.cjs`, `make-shortcuts.cjs`), launchery `.cmd`, `install.ps1`, bramki jakości, worktrees dev→test→main. |

## Dokumenty już istniejące w `docs/` (czytaj razem z tymi)

| Plik | Rozmiar | Temat |
|---|---|---|
| `workbench.md` | ~187 KB | Dziennik pracy / protokół zmian (największe źródło historii decyzji) |
| `SESSION-HUB.md` | 8.9 KB | Hub sesji |
| `PTY-MANAGER.md` | 3.2 KB | PTY manager |
| `PTY-SPIKE.md` | 1.5 KB | Spike PTY |
| `PARITY.md` | 2.9 KB | Parytet Electron ↔ Tauri |
| `PORT-MAP.md` | 5.7 KB | Mapa portu do Rusta |
| `MIGRATION-RUST.md` | 13.5 KB | Migracja na Rusta |
| `TAURI-SPIKE.md` | 1.6 KB | Spike Tauri |
| `VOICE-HOST-BRIDGE.md` | 7.7 KB | Mostek voice-host |
| `LOGOS-INVENTORY.md` | 8.1 KB | Inwentarz logotypów silników |
| `DND-ENGINE-MATRIX.md` | 5.0 KB | Macierz drag&drop silników |
| `ANDROID-STT.md` | 3.9 KB | STT na Androidzie |
| `WHISPER-LARGE.md` | 2.5 KB | Whisper large |
| `BACKLOG-NIGHT.md`, `DAY-PLAN.md`, `NIGHT-REPORT-DRAFT.md`, `DIST-SMOKE.md` | — | Planowanie/praca nocna i smoke dystrybucji |
| `workbench.html` | 9.4 KB | Raport HTML workbencha |

## Najważniejsze liczby (zweryfikowane w kodzie)

- **26** identyfikatorów silników w `EngineId` (`src/shared/types.ts`), w tym 2 surowe powłoki (`shell`, `cmd`).
- **`src/main/`**: 51 plików `.ts` (w tym testy `*.test.ts` i `voice-host.shutdown.smoke.ts`); największy to `index.ts` (2196 linii).
- **`src/shared/`**: 7 modułów + testy (m.in. `grid.ts` 492 linie, `types.ts`).
- **`src/preload/`**: `index.ts` 256 linii, `index.d.ts` 9, `host.ts` 1.
- **`src/renderer/`**: `DeckScreen.tsx` 888, `TerminalPane.tsx` 1082, `Sidebar.tsx` 423; łącznie renderer+phone ≈ 5,4 tys. linii.
- **`src/phone/`**: `App.tsx` 477, `client.ts` 219, `pqSttGlue.ts` 97, `originsMatch.ts` 17, `styles.css` 231.
- **`scripts/`**: 14 plików (~1732 linie); największy `pqterm-update.cjs` (723).
- **Rust**: `src-tauri/src/*.rs` + `crates/pq-core`, `pq-voice`, `pq-work` — ok. 12,7 tys. linii (z artefaktami target).
- **Testy jednostkowe** (`npm run test:unit`): ok. 35 plików `*.test.ts` uruchamianych przez `node --experimental-strip-types --test` po `typecheck`.
- **Wersja**: `1.9.5` w `package.json`, `src-tauri/tauri.conf.json`, plikach Rust i README (pilnowane przez `npm run check:version`).
