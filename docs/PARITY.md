# Rust / Tauri 2 cutover status

**Status: cutover complete (2026-12-30, `dev`, checkpoint `2bb7096` + Zadanie #10).**

pqTERM runs on 100% Rust / Tauri 2. The Electron layer is removed: `src/main/`,
`src/preload/`, `pq.vite.config.ts`, `scripts/pq.cjs`, `scripts/rebuild.cjs`,
`scripts/stamp-host.cjs`, `scripts/sign-app.cjs`, and the Electron / node-pty / ws /
rcedit dependencies. `PqAPI` lives in `src/shared/pqApi.ts`.

Launchers run `pq.exe` built with `tauri/custom-protocol`; `pqterm.exe` sits beside
it (found via the exe directory prepended to `PATH`). `out/phone` is bundled as a
Tauri resource (`<resource>/_up_/out/phone`) and served by `src-tauri/src/remote.rs`.

## Deliberately kept

- `android/` — separate Android phone/STT app.
- `scripts/pqterm-update.cjs`, `scripts/sign-artifacts.cjs`, `scripts/selfsign.cjs`,
  `scripts/make-shortcuts.cjs`, `scripts/new-work.cjs` — Windows install/signing/shortcut tooling.
- `scripts/build-renderer.cjs`, `scripts/build-tauri.cjs`, `pq.renderer.vite.config.ts`,
  `phone.vite.config.ts` — UI builds.
- `scripts/check-version-sync.cjs`, `scripts/verify-night.cmd` — repo gates.
- `resources/`, `build/`, `host/` (gitignored binary copies) — distribution assets.
- `package-lock.json` was not regenerated (no `npm install`); Electron entries stay
  stale until the next install.

The table below is the historical Electron → Rust parity log (Electron column is no longer shipped).

Legend: **done** / **stub** / **planned** / **electron** (still Electron-only) / **n/a**

## Main modules (`src/main/*`)

| Module | Electron | Rust target | Status |
|--------|----------|-------------|--------|
| `env.ts` | live | `pq-core::env` | **done** (unit tests) |
| `store.ts` | live | `pq-core::store` | **done** lean load/save; provider ENGINE_SPECS merge **gap** |
| `host.ts` | live | Tauri/host facade | **n/a** replace later |
| `pty-manager.ts` | live | `pq-work` SessionRegistry | **stub registry** + `pty-spike` ConPTY; spawn env (TERM/PQ_*/PATH/yolo) via `pq-core` — **not** Electron cutover |
| `bridge.ts` | live | `pq-work::bridge` | **planned** |
| `engines.ts` | live | `pq-core::engines` | **done** |
| `providers.ts` | live | `pq-core::providers` | **stub** fixture I/O (no live home scan) |
| `resolve-launch.ts` | live | `pq-core::resolve_launch` | **partial** — paths + `yolo_env` + `build_pty_env` / sanitize; no OS spawn |
| `index.ts` | live | `pq-work` / Tauri | **planned** |
| `auth.ts` | live | `pq-core::auth` | **stub** sketch |
| `trust.ts` | live | `pq-work::trust` | **planned** (TS swallows errors) |
| `resume.ts` | live | `pq-core::resume` | **stub** types + fixture path I/O |
| `board.ts` | live | `pq-core::board` | **stub** sketch |
| `sync.ts` | live | `pq-core::sync` | **stub** types + order |
| `usage.ts` | live | `pq-core::usage` | **stub** types + pct |
| `remote.ts` | live | `pq-core::remote` | **stub** `:4747` types |

## Cross-cutting

| Area | Status |
|------|--------|
| Version constants | **stub** `pq-core::version` |
| Updater | **stub** FileManifestFetch + GitHub fixture (no network) |
| IPC protocol messages | **spike** JSON codec + Hello/Ack (`PROTOCOL_VERSION`) |
| `MemoryChannelStub` | **stub** (tests/demo) |
| `LocalTcpTransport` | **stub** spike + `--ipc-demo` e2e |
| `NamedPipeTransport` | **spike** Windows JSON-line + creator-owner ACL + Hello/Ack; stub off-Windows; `--ipc-pipe` |
| WebSocket transport | **planned** |
| Shared TS types serde twins | **partial** (store + board/remote/auth sketches) |
| STT desktop | Electron CURRENT tiny; Rust INTENT Large v3 **skeleton** (`--listen`, no download) |
| Electron pq-voice spawn | **opt-in sketch + listen-before-spawn + Hello/Ack + Cancel/StartListen + Status reader** (`net.Server` before spawn; honest send; language default pl) |
| Android STT | **wired** origin lock + gauntlet B (getUserMedia deny, mic retry) |
| Tauri shell | **spike doc only** (`docs/TAURI-SPIKE.md`) |
| Terminal DnD path quoting | **electron** — see [`docs/DND-ENGINE-MATRIX.md`](./DND-ENGINE-MATRIX.md) |

Updated: 2026-09-13 SessionRegistry spawn env (TERM/PQ_*/PATH/yolo) under pty-spike; still no Electron PTY cutover.
