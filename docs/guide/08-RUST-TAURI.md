# 08 — Rust / Tauri (tor migracji, WIP)

Rust to **drugi, równoległy tor** (spike migracji z Electrona). Nie jest jeszcze officjalnym runtime'em
klienta — działa równolegle, ma własne testy i własny parytet typów. Zasada z `AGENTS.md`: nie „naprawiać"
dualnego toru Rust (`crates/` vs `src-tauri/`).

Status i plan: `docs/MIGRATION-RUST.md`, `docs/TAURI-SPIKE.md`, `docs/PARITY.md`, `docs/workbench.md`.
Kod: `crates/` (biblioteki i narzędzia CLI) + `src-tauri/` (aplikacja Tauri 2). Razem ≈ 12,7 tys. linii.

## 1. Workspace Cargo (`crates/`)

`crates/Cargo.toml`:
```toml
[workspace]
resolver = "2"
members = ["pq-core", "pq-work", "pq-voice"]
default-members = ["pq-work", "pq-voice"]

[workspace.package]
version = "1.9.5"   # UWAGA: komentarz w pliku wciąż mówi „1.1.8" — nieaktualny komentarz
edition = "2021"
license = "MIT"
authors = ["pq"]

[workspace.dependencies]
pq-core = { path = "pq-core" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
```
`crates/Cargo.lock` jest w repo i podlega `npm run check:version` (skrypt `check-version-sync.cjs`;
pinuje wersje zależności — globalny search/replace zepsuł kiedyś crate `toml`). `crates/target/` jest
gitignored.

### `crates/pq-core/` (biblioteka współdzielona; 17 plików, ~7,4 tys. linii)
Opis z `Cargo.toml`: „Shared types, version helpers, and updater stubs for pq Rust migration".
Zależności: `serde`, `serde_json`, `thiserror`. Katalog `fixtures/` z danymi testowymi.

| plik | linie | zawartość |
|---|---|---|
| `lib.rs` | 94 | moduły, re-eksporty |
| `version.rs` | 14 | wersja/edycja (dwu-torowe notatki) |
| `auth.rs` | 367 | OAuth Google: stałe `OAUTH_LOOPBACK_HOST="127.0.0.1"`, `GOOGLE_AUTH_URL`, `GOOGLE_TOKEN_URL`, `GOOGLE_USERINFO_URL`, `ACCOUNT_CHOOSER_URL`, `OAUTH_CALLBACK_PATH="/callback"`, `OAUTH_SCOPES="openid email profile"`; `OAuthAuthorizeParams`, `OAuthTokenExchange`, `GoogleUserInfo`, `build_authorize_url`, `is_chooser_url`, `PkceChallenge`, `AuthIdentity`, `AuthError`, `pkce_challenge_from_seeds`, `session_from_identity`, `sign_in_with_google_stub` |
| `board.rs` | 338 | `BOARD_REL_PATH=".pq/board.json"`, `BOARD_MD_REL=".pq/BOARD.md"`, `FILE_STALE_MS=120_000`, `board_md_path`, `strip_ansi_basic`, `compute_overlap_notes`, `BoardRelation`, `BoardPane`, `BoardNote`, `BoardSnapshot`, `board_path`, `empty_board`, `load_board`, `save_board`, `BoardHubStub` |
| `engines.rs` | 344 | `EngineSpec` + `ENGINE_SPECS` (statyczna tablica), `spec_by_id`, `default_provider`, `merge_providers` — lustro `src/main/engines.ts` |
| `env.rs` | 140 | `running_dev`, `product_name`, `appdata_roaming`, `user_data_dir`, `user_data_dir_for`, `prod_user_data_dir` |
| `ipc.rs` | 1931 | protokół głosowy (JSON-lines): `PROTOCOL_VERSION=1`, `IpcMessage` (Hello/Ack/StartListen/Transcript/Cancel/Status), `VoiceState`, `IpcError`, `encode_line`, `decode_line`, `make_hello`, `make_ack`, `expect_hello`, `expect_ack`, `ack_for_hello`, `handshake_as_connector`, `handshake_as_listener`, `PIPE_SECURITY_SDDL="D:P(A;;GA;;;OW)(A;;GA;;;SY)"`, `PIPE_CONNECT_ATTEMPTS_DEFAULT=40`, `PIPE_CONNECT_RETRY_MS=50`, stuby `MemoryChannelStub`, `StubWorkClient`, `StubVoiceServer` |
| `providers.rs` | 525 | `ProviderProbe`, `ProviderIoError`, `emails_in`, `auth_candidate_paths(engine, home)`, `text_looks_authed(engine, text)`, `probe_from_auth_texts`, `probe_from_auth_map`, `load_auth_texts_from_paths`, `probe_from_auth_paths`, `FsAuthReader`, `probe_auth_candidates`, `merge_provider_probes`, `apply_email_match`, `empty_probes` — odpowiednik `providers.ts` |
| `remote.rs` | 261 | `DEFAULT_REMOTE_PORT=4747`, `CLOUDFLARED_WINDOWS_AMD64_URL`, `RemoteWsEvent`, `PairRateLimit`, `mime_for_ext`, `TunnelState`, `RemoteInfo`, `RemotePersist`, `RemoteCommand`, `RemoteHubStub` |
| `resolve_launch.rs` | 581 | `quote_arg`, `npm_dir`, `LaunchPlan`, `yolo_env`, `is_sanitize_drop_key`, `sanitize_env_keys`, `PtyEnvOpts`, `pty_path_extras`, `merge_path_prepend`, `build_pty_env`, `known_launch_candidates`, `known_launch`, `resolve_launch`, `FsExists` — port `resolve-launch.ts` |
| `resume.rs` | 329 | `SessionRef`, `ResumeSlot`, `resume_flag`, `ResumeIoError`, `sort_sessions_newest_first`, `sessions_from_json`, `sessions_from_ndjson`, `sessions_from_fixture`, `sessions_from_path`, `write_sessions_to`, `ResumeCache` |
| `store.rs` | 336 | `AuthProvider`, `UserSession`, `GoogleOAuthConfig`, `ModelChoice`, `ProviderInfo`, `PaneState`, `Workspace`, `AppSnapshot`, `empty_snapshot`, `StoreError`, `state_path`, `state_path_in`, `exists_state`, `exists_state_at`, `load_state`, `load_state_from`, `save_state`, `save_state_to`, `touch_workspace` |
| `stt.rs` | 378 | STT Whisper: `MODEL_ID="openai/whisper-large-v3"`, typy/konfiguracja lokalnego STT (szczegóły: `docs/ANDROID-STT.md`, `docs/WHISPER-LARGE.md`) |
| `sync.rs` | 137 | zdarzenia synchronizacji silników |
| `trust.rs` | 201 | port `trust.ts` (sekcja `pq:defaults` w AGENTS.md, zapisy zaufania CLI) |
| `updater.rs` | 383 | wersjonowanie, porównanie wersji, wybór instalatora, changelog |
| `usage.rs` | 149 | okna użycia/limity tokenów |

### `crates/pq-voice/` (303 linie, binarka `pq-voice.exe`)
Lokalny host głosu (STT): łączy się z Electronem przez nazwany potok (`\\.\pipe\pq-voice-…`) lub TCP
`127.0.0.1:4791`, protokół JSON-lines z `pq-core::ipc`. Źródło w `src/main/voice-host.ts` (690 linii) i
`src-tauri/src/bridge.rs`.

### `crates/pq-work/` (1496 linii, binarka robocza)
- `main.rs` (334) — CLI/entry, eksperymenty PTY.
- `pty_manager.rs` (1035) — port menedżera PTY (bufor, seq, spawn/kill/resize, env).
- `pty_spike.rs` (127) — wczesny spike ConPTY.

## 2. Aplikacja Tauri (`src-tauri/`)

`Cargo.toml`: `name = "pq"`, `version = "1.9.5"` (synchronizowane z `package.json` przez `check:version`),
`default-run = "pq"`, lib `pq_lib` (`staticlib`, `cdylib`, `rlib`).
Zależności: `tauri = "2"`, `tauri-plugin-dialog = "2"`, `tauri-plugin-opener = "2"`,
`tauri-plugin-single-instance = "2"`, `serde`/`serde_json`, `tokio` (full), `tokio-tungstenite 0.26`,
`futures-util`, `reqwest 0.12` (rustls-tls, json, gzip), `portable-pty 0.8`, `regex`, `rand`,
`sha2`, `base64`, `uuid` (v4), `chrono`, `dirs 6`, `percent-encoding`, `thiserror 2`, `once_cell`,
`local-ip-address`, `open`.

`tauri.conf.json`: schemat Tauri 2, `productName: pqTERM`, `version: 1.9.5`, `identifier: io.pqterm.grid`,
`frontendDist: ../renderer`. `capabilities/` (uprawnienia), `icons/`, `gen/` (generowane, gitignored),
`build.rs` (`tauri-build`).

### `src/main.rs` (2 linie)
```rust
fn main() { pq_lib::run(); }
```

### `src/lib.rs` (178 linii)
- Atrybut `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` (brak konsoli w release).
- `#![allow(dead_code)]` — **celowo**: „Port scaffolding (spike): the Rust surface … lands ahead of the
  webview→Tauri bridge, so a chunk of it has no caller yet. Warnings for that are off ON PURPOSE; remove
  this allow once the renderer talks to Tauri and every item has a caller." (patrz `docs/workbench.md`).
- Moduły: `auth, board, bridge, cmd, engines, env, providers, pty, remote, resolve, resume, shared, store,
  sync, trust, update, usage`.
- `#[tauri::command] fn ping() -> bool { true }`.
- `fn boot(app)`: osobną kopię `AppHandle` przekazuje do drugiego `spawn` (komentarz: „second task needs
  its own handle — `app` is moved into the first spawn below").
  1. `spawn`: `store::load_state()` → e-mail użytkownika → `providers::scan_providers(email, &snapshot.providers)`
     → zapis `providers` do stanu + `store::save_state` → `resume::prime_resume(&ws, &providers)`
     → `emit("providers:changed", json)` i `emit("boot:done", true)`.
  2. `spawn`: po 2 s `update::check_on_boot(app)` — sprawdzenie nowej wersji na GitHubie.
- `pub fn run()`: wczytuje stan, buduje `tauri::Builder`:
  - **`tauri_plugin_single_instance::init(...)` jako PIERWSZY plugin** (komentarz: „a second launch has to
    bail out before any other init (two instances = two servers on :4747 + split /pair token)"); druga
    instancja: `unminimize/show/set_focus` okna `main`.
  - `tauri_plugin_dialog::init()`, `tauri_plugin_opener::init()`,
  - `invoke_handler(tauri::generate_handler![...])` z komendami z `cmd.rs` (patrz niżej),
  - setup → `.manage(cmd::Pq { … })`, `boot(app.handle().clone())`.

### `src-tauri/src/cmd.rs` (515 linii) — komendy `#[tauri::command]`
Pełna lista (kolejność handlera):
`ping`, `app_version`, `app_info`, `window_minimize`, `window_maximize_toggle`, `window_is_maximized`,
`window_close`, `window_set_title`, `state_load`, `state_save`, `state_exists`, `providers_scan`,
`providers_get`, `providers_activate`, `providers_auth_config`, `providers_set_auth_config`,
`providers_list_accounts`, `providers_authorize`, `pty_spawn`, `pty_write`, `pty_resize`, `pty_kill`,
`pty_kill_all`, `pty_maxbuf`, `workspace_spawn`, `workspace_resume`, `board_set_active`,
`usage_update_panes`, `usage_reset`, `usage_tick`, `remote_info`, `remote_start`, `remote_*`,
`sync_register_session`, `sync_subscribe`, `sync_unsubscribe`, `sync_file_event`, `sync_route`, `sync_emit`,
`bridge_run_voice_command`, `shell_open_external`, `shell_open_path`, `update_ignore`,
`update_clear_ignored`, `update_check`/`update_download`/`update_apply` (rodzina), itd.

Typy: `Pq { state: Mutex<AppSnapshot>, … }`, `AppInfo`, payloady `PtySpawnPayload`, `PtyResizePayload`.
`app_info` zwraca edycję/wersję jak Electron (`mode`, `name`, `edition`, `build`, `version`).

### `src-tauri/src/shared.rs` (380 linii) — lustro `src/shared/types.ts`
- `enum EngineId` (Rust enum — parytet z TS pilnuje `engine-parity.test.ts` i testy w Rust),
- `ENGINE_ORDER`, `LAYOUTS: &[LayoutId] = &[1, 2, 4, 6, 9]` (**uwaga:** w TS `LAYOUTS = [1..9]`;
  w Rust wymienione tylko wybrane layouty — sprawdź `PARITY.md` przy zmianie),
- `layout_valid`, `pane_count`,
- `AuthProvider`, `UserSession`, `ModelChoice`, `ProviderInfo`, `PaneState`, `Workspace`, `PanePatch`,
  `GoogleOAuthConfig`, `AppSnapshot`, `SyncEvent`, `BoardRelation`, `BoardPane`, `BoardNote`,
- `clip_title(raw, max)`, `is_ctl`, `is_default_pane_title(title, engine_name)`,
  `looks_like_path_title(title)` — odpowiednik `pane-title.ts`.

### `src-tauri/src/pty.rs` (269 linii)
`PtyManager` + payloady `TermDataPayload` (`paneId`, `data`, `seq`), `TermExitPayload` (`paneId`, `code`),
`PtySize2d` (`cols`, `rows`). `portable-pty` zamiast `node-pty`; bufor/seq jak w `pty-manager.ts`.
Emitowane zdarzenia: `term:data`, `term:exit`.

### `src-tauri/src/engines.rs` (314)
`EngineSpec` (Rust), `ENGINE_SPECS: Lazy<Vec<EngineSpec>>`, `mc(id, name)` (ModelChoice), `spec_by_id`,
`default_provider`, `parse_engine`. Lustro `src/main/engines.ts` (modele, kolory, binarki, pakiety).

### `src-tauri/src/resolve.rs` (224)
`q(s)` (cytowanie), `first_existing`, `npm_dir`, `LaunchTarget`, `known_launch`, `yolo_env`, `resolve_launch`,
`sanitize_env`. Lustro `resolve-launch.ts`.

### `src-tauri/src/providers.rs` (336)
`expand`, `which`, `read_text`, `read_json`, `emails_in`, `walk_files`, `probe_grok`, `probe_claude`,
`probe_opencode`, `probe_hermes`, `probe_codex`, `probe_omp`, `probe_for`, `scan_providers`,
`apply_email_match`.

### `src-tauri/src/store.rs` (154)
`save_file`/`load_file` (ścieżki w `app_data_dir`), `empty`, `merge_providers`, `sanitize_pane`,
`load_state`, `save_state`, `exists_state`, `touch_workspace`.

### `src-tauri/src/resume.rs` (236)
`SessionRef`, `resume_flag`, `norm`, `resume_cache`, `key_of`, `omp_id_from_file`, `read_session_line`,
`omp_sessions(cwd)`, `pick_resume`. Wznowienie sesji po stronie Rust.

### `src-tauri/src/board.rs` (196)
`BoardPane`, `BoardNote`, `BoardSnapshot`, `Board`, `BoardManager`, `send`, `BoardStm`, `Board` hub —
odpowiednik `src/main/board.ts` (`.pq/board.json` + `.pq/BOARD.md`).

### `src-tauri/src/remote.rs` (503)
`DEFAULT_PORT = 4747`, `RelayHandle`, `RemoteInfo`, `RemoteManager`, `mime_of`, `bin_dir`,
`cloudflared_path`, `stop_tunnel`. Serwer HTTP/WS + tunel cloudflared jak w `remote.ts`.

### `src-tauri/src/sync.rs` (145)
`SyncEvent`, `SessionClient`, `SyncManager` — synchronizacja silników.

### `src-tauri/src/trust.rs` (152)
`now_sec`, `unique`, `git_root`, `slash`, `read_text`, `read_json`, `write_json`, `trust_grok`, `trust_claude`,
`trust_gemini`, `trust_codex`, `trust_workspace`. Zapisuje zgodę CLI na katalog roboczy (odpowiednik `trust.ts`).

### `src-tauri/src/update.rs` (285)
`UpdateInfo`, `ignore_file`, `read_ignored`, `write_ignored`, `is_ignored`, `ignore_version`,
`clear_ignored`, `norm_version`, `compare_versions`, `pick_installer`, `spawn_updater`,
`short_changelog`, `version_now`, `check_on_boot` (sprawdzanie po 2 s od startu).

### `src-tauri/src/usage.rs` (179)
`UsageWindow`, `UsageDelta`, `UsageManager` — śledzenie użycia tokenów/limitów.

### `src-tauri/src/auth.rs` (183)
`b64url`, `pkce_pair`, `GoogleAuthParams`, `AuthManager` (przepływ OAuth z otwarciem przeglądarki i
lokalnym callbackiem), `urlencode`, `blank_session`.

### `src-tauri/src/bridge.rs` (122)
`WhisperJob`, `BridgeManager`, `VoiceCommandResult`, `run_voice_command(command)`, `now_ms` —
most do hosta głosu (`pq-voice.exe`), jak `bridge.ts`/`voice-host.ts` w Electronie.

### `src-tauri/src/env.rs` (36)
`running_dev`, `product_name`, `app_data_dir`, `home_dir`, `app_bin_dir`.

### `src-tauri/src/lib.rs` + `commands.test.ts`
`src-tauri/src/commands.test.ts` (4859 B) — testy zgodności komend/typow; testy Rust w plikach oraz
`npm run test:unit` (testy TS nie kompilują Rusta). `src-tauri/gen/` i `src-tauri/target/` są gitignored.
`src-tauri/src/shared.rs` ma `#[derive(Serialize/Deserialize)]` na całym API.

## 3. Różnice Electron vs Tauri (skrót — pełna lista w `docs/PARITY.md`)

| Obszar | Electron | Tauri (WIP) |
|---|---|---|
| PTY | `node-pty` (ConPTY) | `portable-pty` |
| Okno | własna rama `frame:false`, `Titlebar.tsx` | Tauri window API + `window_*` komendy |
| Most do renderera | `src/preload/index.ts` (contextIsolation) | **brak mostka** — `App.tsx` pokazuje `brak mostu do main process · okno Tauri…` |
| Layouty | `LAYOUTS = [1..9]` | `LAYOUTS = &[1,2,4,6,9]` |
| Single instance | `app.requestSingleInstanceLock` | `tauri-plugin-single-instance` (pierwszy plugin) |
| Runtime | Node + Electron 33 | Rust (`pq` binarka) + system WebView |
| Moduły | 51 plików `.ts` w `src/main/` | 19 plików `.rs` w `src-tauri/src/` + 17 w `pq-core` |

Benchmarki/eksperymenty: `crates/pq-work` (`pty_spike.rs`, `pty_manager.rs`), `docs/PTY-MANAGER.md`,
`docs/PTY-SPIKE.md`, `docs/TAURI-SPIKE.md`.
