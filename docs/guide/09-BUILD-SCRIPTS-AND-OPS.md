# 09 — Build, skrypty, dystrybucja, operacje

## 1. Skrypty npm (`package.json`)

| skrypt | co robi |
|---|---|
| `dev` | `node scripts/pq.cjs dev` — Electron dev z hot reloadem (profil `pqTERM-dev`, Vite watch dla `phone`) |
| `build` | `node scripts/pq.cjs build` — production bundle do `out/` (main + preload + renderer) + `out/phone` |
| `preview` | `node scripts/pq.cjs preview` |
| `start` | `node scripts/pq.cjs start` |
| `rebuild` | `node scripts/rebuild.cjs` — `electron-builder install-app-deps.js` (przebudowa natywnych modułów, m.in. `node-pty`) → `stamp-host.cjs` |
| `stamp` | `node scripts/stamp-host.cjs` — tworzy/aktualizuje `host\pqterm.exe` z `node_modules\electron\dist\electron.exe` |
| `shortcuts` | `node scripts/make-shortcuts.cjs` — skróty na pulpicie |
| `postinstall` | `node scripts/rebuild.cjs && node scripts/pq.cjs build` |
| `dist` | `node scripts/selfsign.cjs ensure && npm run build && electron-builder --win nsis msi` |
| `new-work` | `node scripts/new-work.cjs` — zarządzanie worktree |
| `typecheck` | `tsc --noEmit -p tsconfig.json && tsc --noEmit -p tsconfig.node.json` |
| `check:version` | `node scripts/check-version-sync.cjs` |
| `test:unit` | `npm run typecheck && node --experimental-strip-types --test "src/**/*.test.ts"` (≈35 plików; testy importują moduły z jawnym `.ts`) |

Uwaga: `*.test.ts` / `*.smoke.ts` są wyłączone z obu `tsconfig*` (AGENTS.md: nie „poprawiać" importów `.ts`).

## 2. `scripts/` — inwentarz (14 plików, ~1732 linie)

### `pq.cjs` (42) — launcher dev/build
- Czyta `node_modules/electron/path.txt` → `hostName`; oczekuje `node_modules/electron/dist/pqterm.exe`.
- Jeśli brak pliku lub `hostName !== 'pqterm.exe'` → uruchamia `scripts/stamp-host.cjs`.
- Spawnuje Vite w trybie watch dla `phone.vite.config.ts` (statyki telefonu w `out/phone`) — tylko w `dev`.
- Następnie `node_modules/electron-vite/bin/electron-vite.js` z `process.argv.slice(2)` i `-c pq.vite.config.ts`.

### `stamp-host.cjs` (190) — branding `host\pqterm.exe`
- Wersja z `package.json` (komentarz: „audit C12: literals here had drifted…"), nie z literału.
- Źródła: `node_modules/electron/dist/electron.exe`, `rcedit` (`node_modules/rcedit/bin/rcedit-x64.exe`),
  ikona `resources/brand/pq.ico`, wyjście `host/pqterm.exe` i `node_modules/electron/dist/pqterm.exe`.
  Błędy: `'[pqTERM] host binary missing — npm install first'`, `'[pqTERM] rcedit missing'`.
- `findMt()` — szuka `mt.exe` w Windows Kits 10 (`Program Files (x86)\Windows Kits\10\bin\<ver>\x64\mt.exe`).
- `elevate(exe, level)` — edytuje manifest (UAC `requestedExecutionLevel`), bo pane'y to dzieci ConPTY i nie
  mogą być podniesione same: „elevation needs ShellExecute runas, which hands back no pty handle".
  Brak `mt.exe` → log `'[pqTERM] mt.exe not found (Windows SDK) — panes stay unelevated'`
  (// ponytail: użyć `win.requestedExecutionLevel` electron-buildera, gdy podpisywanie będzie gotowe).
- `rcedit` stempluje wersję produktu/ikonę; potem `writeFileSync(path.txt, 'pqterm.exe')` (gdy plik zablokowany →
  `'[pqTERM] path.txt locked — …'`), `elevate(srcExe, 'asInvoker')`, na końcu tworzy junction
  `host/resources/app -> <repo root>` (żeby dwuklik na `host\pqterm.exe` odpalił pqTERM, a nie demo Electrona;
  log `'[pqTERM] host app link →'` lub `'[pqTERM] host app link present — skipped'`).
- Log końcowy: `'[pqTERM] host stamped →'`, `'[pqTERM] dev host →'`.

### `rebuild.cjs` (14)
`electron-builder/install-app-deps.js` → po sukcesie `stamp-host.cjs`; propaguje kod wyjścia.

### `build-renderer.cjs` (15)
Uruchamia `node node_modules/vite/bin/vite.js build|"" --config pq.renderer.vite.config.ts` (`watch` jako
arg → `spawn`, inaczej `spawnSync`).

### `selfsign.cjs` (100) — podpisywanie własnym certyfikatem
- Certyfikat w `Cert:\CurrentUser\My`, subject **`CN=pqTERM Self-Signed`**, typ `CodeSigningCert`,
  `KeyUsage DigitalSignature`, ważność 10 lat, EKU `1.3.6.1.5.5.7.3.3` (Code Signing).
- Publiczny `.cer` eksportowany do `.pq-signing/pqterm-selfsigned.cer` (katalog gitignored) — trafia do
  instalatora, gdzie `build/installer.nsh` importuje go do magazynów `Root` + `TrustedPublisher`.
- Funkcje: `ensure()` → `{ thumbprint, cer }` (błąd `'nie udało się ustalić odcisku certyfikatu: …'`),
  `sign(files)` → `Set-AuthenticodeSignature -HashAlgorithm SHA256` (`'nie ma czego podpisać'`),
  `trust()` → `certutil -user -addstore -f Root|TrustedPublisher <cer>`,
  `status(file)` → `(Get-AuthenticodeSignature).Status` (`Valid` dopiero po dodaniu certyfikatu do Root).
- CLI: `node scripts/selfsign.cjs ensure | sign <pliki> | trust | status <pliki>`.
- Eksporty: `{ ensure, sign, trust, status, CER, SUBJECT }`.

### `sign-app.cjs` (9) — hook electron-buildera `afterPack`
Podpisuje `join(context.appOutDir, 'pqterm.exe')` **zanim** NSIS zapakuje go do instalatora; log
`[pqsign] afterPack <exe>`.

### `sign-artifacts.cjs` (9) — hook `afterAllArtifactBuild`
Podpisuje wszystkie `*.exe` z `buildResult.artifactPaths` (instalator NSIS i MSI jeśli powstanie); log
`[pqsign] afterAllArtifactBuild <n> plik(ów)`; zwraca `[]`.

### `make-shortcuts.cjs` (77) — skróty pulpitu
- `stable` = katalog nadrzędny wspólnego git-dir (`dirname(git rev-parse --git-common-dir)`),
  `devRoot = <stable>/instances/dev`, `testRoot = <stable>/instances/test`,
  `exe = <stable>/host/pqterm.exe`, ikona `resources/brand/pq-desktop.ico`,
  `devCmd`, `testCmd` = `START-dev.cmd` w worktree.
- Brak `host\pqterm.exe` → `'[pqTERM] stamp host first'` (exit 1).
- PowerShell + `WScript.Shell`: najpierw usuwa stare skróty (`pq-prod.lnk`, `pq-dev.lnk`, `pqTERM-pr.lnk`,
  `pqTERM-dev.lnk`, `1 - pqTERM Oficjalna.lnk`, `1 - pqTERM Oficjalna (START-pr).lnk`, `2 - pqTERM DEV.lnk`,
  `3 - pqTERM TEST.lnk`), potem tworzy:
  1. `1 - pqTERM pr.lnk` → `host\pqterm.exe` z argumentem `"<stable>"`, cwd `stable`,
     opis `'pqTERM pr — oficjalna (profil pqTERM-pr)'`,
  2. `2 - pqTERM dev.lnk` → `instances\dev\START-dev.cmd`, opis `'pqTERM dev (profil pqTERM-dev)'`,
  3. `3 - pqTERM test.lnk` → `instances\test\START-dev.cmd`, opis `'pqTERM test (worktree test)'`.
- `psQuote` — pojedyncze cudzysłowy (PowerShell nie escapuje `\` jak JSON). Log `'[pqTERM] shortcuts ready'`.

### `new-work.cjs` (84) — worktree
`node scripts/new-work.cjs <create|list|remove> [branch]`.
- `trees = join(dirname(resolve(root, git('rev-parse','--git-common-dir'))), 'instances')`.
- Błędna nazwa gałęzi → `'[new-work] bad branch name (use feat/foo, fix/bar, …)'` (dozwolone prefiksy
  `feat/`, `fix/` itd. — patrz regex w skrypcie).
- `remove` usuwa katalog worktree, gałąź zostaje: `'[new-work] removed: <dir> (branch kept — delete with: git branch -D <name>)'`.
- Użycie w AGENTS.md: `node scripts/new-work.cjs create <branch>` → `%USERPROFILE%\pqTERM\instances\<branch>`
  (slash w nazwie = podkatalog).

### `check-version-sync.cjs` (238) — bramka wersji
Cel (komentarz): dwie klasy błędów:
1. rozjechanie wersji produktu między `package.json` / `crates` / `src-tauri` / `stamp-host` / `README` / lockami;
2. ślepy search/replace w `Cargo.lock` podmieniający wersję **zależności** (incydent 2026-09-15, commit `11b420b`:
   bump 1.1.6→1.1.7 przepisał crate `toml` na `1.1.7+spec-1.1.0`, co zamroziło tor Tauri).

- `LOCAL_CRATES = new Set(['pq', 'pq-core', 'pq-work', 'pq-voice'])`.
- `STATIC_ALLOWED` — zależności z rejestru, które legalnie mają wersję produktu (każda z komentarzem
  potwierdzenia przez `cargo info` / `cargo metadata`): `scopeguard@1.2.0`, `downcast-rs@1.2.1`,
  `stable_deref_trait@1.2.1`, `uds_windows@1.2.1`, `byteorder@1.5.0`, `http@1.5.0`, `lazy_static@1.5.0`,
  `autocfg@1.5.1`, `crc32fast@1.5.1`, `blocking@1.7.0`, `zeroize@1.9.0`, `indexmap@1.9.3`.
- `PQ_VERSION_ALLOW="pkg@ver,…"` — escape hatch (tylko dla zweryfikowanych pakietów).
- Sprawdzane miejsca: `package.json`, `crates/Cargo.toml`, `src-tauri/Cargo.toml`, `stamp-host.cjs` (akceptowany
  wzorzec `require('.../package.json').version` — od C12), `src-tauri/tauri.conf.json`, `README.md`
  (wzorzec `**Wersja: x.y.z**`), inne pliki wersji.
- `crates/Cargo.lock` i `src-tauri/Cargo.lock`: lokalne crate'y muszą mieć wersję produktu; obce z wersją
  produktu a nie na liście → błąd „wygląda jak ślad globalnego replace; sprawdź checksum lub dodaj PQ_VERSION_ALLOW”.
- Na końcu `cargo metadata --locked` w `crates/` i `src-tauri/` (jeśli cargo dostępne); błąd →
  `'<dir>: cargo metadata --locked nie przechodzi — <tail>'`.
- Wyjście: `FAIL: check-version-sync (<n>)` + lista problemów (exit 1) albo
  `OK: check-version-sync (product <ver>; 2 locki, cargo|bez cargo)`.

### `verify-night.cmd` (72) — nocna bramka
Uruchamia po kolei i raportuje `OK:`/`FAIL:`/`SKIP:`:
1. `npm run check:version`,
2. `cargo test --workspace` w `crates/` (brak `crates\Cargo.toml` → FAIL),
3. `cargo check` w `src-tauri/` (brak `Cargo.toml` → SKIP),
4. `npm run test:unit` (brak skryptu → SKIP).
Na końcu `=== verify-night FAIL ===` (exit 1) lub `=== verify-night ALL OK ===` (exit 0). Bez `dist`,
bez pobierania modeli.

### `brand-import.py` (119) — pochodne brandingu (ręczny krok)
- Master: `resources/brand/pq-master.jpg` (czarny baner z logo pq). Jedno źródło → taskbar icon, favicon,
  ikony Tauri i mark in-app nie mogą się rozjechać.
- Wymaga Pillow (`pip install pillow`) — nie jest zależnością projektu; assety są commitowane, nie budowane.
- Progi `BRIGHT = 50`, `MIN_RUN = 4`, `PAD = 0.35` (logo zajmuje 1 − 2·PAD kafla = 30%); uruchomienie:
  `python scripts/brand-import.py` z roota repo.

### `rust-smoke.cmd` (40)
Szybki test dymny toru Rust (kompilacja/uruchomienie `cargo` w `crates/`; szczegóły w pliku).

### `sign-app.cjs` / `sign-artifacts.cjs`
Patrz wyżej; podpięte w konfiguracji electron-buildera (`build/`).

## 3. Launchery `.cmd` w root

- `START.cmd` — `cd /d "%~dp0"` i `call START-dev.cmd`.
- `START-dev.cmd` — `title pqTERM-test`; jeśli brak `node_modules` → `npm install`; `set PQ_EDITION=test`
  (profil `pqTERM-test`, patrz `env.ts profileDirName C9`); `call npm run dev`. Używany w worktree `test`
  i `dev` (`instances/*/START-dev.cmd`).
- `START-pr.cmd` — `title pqTERM-pr`; instaluje zależności i buduje UI jeśli brak; stempluje host jeśli brak
  `host\pqterm.exe` lub `host\ffmpeg.dll`; `set PQ_MODE=prod`, `set ELECTRON_RENDERER_URL=`; uruchamia
  `start "pqTERM-pr" "%~dp0host\pqterm.exe" "%~dp0."` (oficjalna kopia, profil `pqTERM-pr`).

## 4. Instalator kliencki (`install.ps1`, 36 linii)

„pqTERM - instalacja kliencka bez okna SmartScreen" — plik **celowo bez polskich znaków** (Windows PowerShell 5.1
czyta `.ps1` bez BOM jako ANSI). Użycie:
```
irm https://raw.githubusercontent.com/xwaytheory/pqTERM/main/install.ps1 | iex
```
Parametry: `-Dir <katalog>` (domyślnie `$env:USERPROFILE\pqTERM`), `-NoRun`.
1. Jeśli w `$Dir` jest `.git` → `throw` („to kopia z gita (instalacja sprzed 1.9.3). Usun ja albo podaj inny
   -Dir, np. -Dir C:\Apps\pqTERM. Profil w %AppData%\pqTERM-pr zostaje bez zmian.") — bo stara kopia z gita
   przestawiłaby `pqterm update` na tryb gitowy.
2. `GET https://api.github.com/repos/xwaytheory/pqTERM/releases/latest` (User-Agent `pqTERM-install`) →
   asset `pqTERM-Setup-*.exe` (błąd `'najnowsze wydanie nie ma instalatora pqTERM-Setup-*.exe'`).
3. Pobiera do `%TEMP%`, `Unblock-File` (usuwa MOTW). `-NoRun` → kończy.
4. `Start-Process <setup> -ArgumentList '/S', "/D=$Dir" -Wait` (cicha instalacja NSIS), sprawdza `pqterm.exe`
   (błąd `"po instalacji brak $exe"`), usuwa setup, uruchamia `pqterm.exe`.

Opis w README: „Instalacja kliencka (bez okna SmartScreen)", „Nowy komputer (instalacja od zera)".

## 5. Aktualizacje (`scripts/pqterm-update.cjs`, 723 linie)

Codzienna aktualizacja z GitHuba (`xwaytheory/pqTERM`). Komentarz: „Daily copies follow GitHub. wip keeps its
index; feat/* stays isolated."
- `DAILY = new Map([['.', 'main'], ['instances/dev', 'dev'], ['instances/test', 'test']])`.
- `originOk(url)` — URL git musi pasować do `/github\.com[:/]xwaytheory\/pqTERM$/i` (po trim, bez końcowego `/`
  i `.git`).
- `--ensure-cmd` → `ensureCmd()`: tworzy `bin/pqterm.cmd` (shim) i dopisuje katalog do PATH użytkownika;
  `shimBody(node, script, runAsNode=false)` buduje treść `.cmd`; `pathWithBin` — bezpieczna modyfikacja PATH.
- `--check` → `check()`: `releaseCheck()` przez `RELEASES_API` z cache
  (`releaseCacheFile()`/`readReleaseCache`/`writeReleaseCache`, TTL `CHECK_TTL_MS = 6*60*60*1000`,
  `SETUP_NAME = /^pqTERM-Setup-(\d+\.\d+\.\d+)\.exe$/i`); zwraca `{ notice }` lub JSON — używane przez Electron
  (`update:check` parsuje ostatnią linię). `noticeFromCounts`:
  - `behind <= 0` → `null`;
  - `ahead > 0` → `Ta kopia rozjechała się z GitHub (<branch>). pqterm update jej nie zaktualizuje.`;
  - inaczej: `Jest wersja <remote> (tu <local>). GitHub ma 1 nowszy commit | N nowszych commitów (<branch>).
    Zamknij pqTERM i w cmd wpisz: pqterm update`.
- `update` → `update()`:
  1. parsuje `git worktree list --porcelain` (`parseWorktrees`, `normRel`, `selectWorktrees`);
  2. planuje fast-forward (`planFastForward`) tylko dla `main`/`dev`/`test` z `DAILY`; `wip-snapshot` zostaje
     z własnym indeksem (nieruszany), `feat/*` izolowane;
  3. `treeAction`: `install` gdy zmienił się `package.json`/lock (`wantsInstall`); `build` (npm run build)
     w stabilnym katalogu; jeśli pracują otwarte pliki/„pending" — zapisuje `pendingFile()`
     (`PENDING_TEXT = 'Aktualizacja została przerwana przed przebudową. Zamknij pqTERM i w cmd wpisz: pqterm update'`);
  4. aktualizacja wydania (spakowany klient, `isGitInstall` false): `releaseUpdate()` pobiera
     `pqTERM-Setup-<ver>.exe` (`httpGet`/`httpDownload` z limitem przekierowań `depth`) i uruchamia cicho
     `/S /D=<install dir>`; `appRootFromScript`/`stableRoot` ustalają katalog instalacji.
- Struktura pliku (linie): `parseWorktrees` 19, `normRel` 35, `selectWorktrees` 40, `planFastForward` 52,
  `wantsInstall` 66, `treeAction` 74, `noticeFromCounts` 80, `pathWithBin` 94, `shimBody` 101,
  `parsePending` 106, `formatPending` 117, `PENDING_TEXT` 121, `RELEASES_API` 126, `SETUP_NAME` 127,
  `CHECK_TTL_MS` 128, `versionParts` 130, `versionNewer` 134, `setupAsset` 145, `releaseNotice` 155,
  `isGitInstall` 161, `appRootFromScript` 171, `releaseCacheFile` 178, `readReleaseCache` 182,
  `writeReleaseCache` 190, `httpGet` 197, `httpDownload` 220, `latestRelease` 244, `releaseCheck` 251,
  `releaseUpdate` 266, `git` 313, `stableRoot` 320, `readVersion` 325, `pendingFile` 341, `main()` i eksporty
  w końcówce.
- `main()`: `--ensure-cmd` → `ensureCmd()`, `--check` → `check()`, `update` → `update()`, inaczej help
  `'pqterm update   — pobiera main, dev i test z GitHuba i przebudowuje oficjalną kopię'`.
- Testy: `src/main/pqterm-update.test.ts` (175 linii) — `originOk`, `parseWorktrees`, `selectWorktrees`,
  `planFastForward`, `wantsInstall`, `treeAction`, `noticeFromCounts`, `pathWithBin`, `shimBody`.
- `module.exports` (testowalne): `originOk, parseWorktrees, selectWorktrees, planFastForward, wantsInstall,
  treeAction, noticeFromCounts, pathWithBin, shimBody` i in.

### Jak działa aktualizacja w aplikacji
- `findUpdateScript()` w `index.ts` szuka `bin/pqterm.cmd`/`scripts/pqterm-update.cjs` w katalogu instalacji
  (spakowana) lub repo (git).
- `update:check` → `runUpdateScript(['--check'], 45_000)` → parsuje ostatnią niepustą linię jako JSON
  `{ notice?: { text?: string } | null }` → zwraca tekst tylko gdy `0 < len < 400`. `updateText` w `App.tsx`
  pokazuje pasek z komunikatem; `Titlebar`/`DeckScreen` mogą go renderować.
- `pqterm update` w cmd (przez shim z `bin/` w PATH) robi pełny update (git) lub instalator (spakowany).
- `remote`/`update` nie pobierają się same — tylko sprawdzanie przy starcie (`update:check` po `state:load`).

## 6. Dystrybucja i podpisywanie

- `npm run dist` = `selfsign.cjs ensure` → `npm run build` → `electron-builder --win nsis msi`.
- Konfiguracja electron-buildera w `build/` (`build/installer.nsh` importuje `.pq-signing/pqterm-selfsigned.cer`
  do Root + TrustedPublisher; hooki `afterPack`/`afterAllArtifactBuild` → `sign-app.cjs`/`sign-artifacts.cjs`).
- Wyniki trafiają do `dist/` / `release/` (gitignored). Nie robić `dist` bez polecenia (AGENTS.md).
- Self-signed certyfikat: patrz `selfsign.cjs`; użytkownik może `node scripts/selfsign.cjs trust` aby status
  `Valid`, albo instalator robi import w `installer.nsh`.
- `docs/DIST-SMOKE.md` — smoke test dystrybucyjny.

## 7. Profile i dane (przypomnienie — szczegóły w 01)

| profil | katalog `%APPDATA%` | jak startuje |
|---|---|---|
| `pq` (prod) | `pqTERM-pr` | `START-pr.cmd` / skrót `1 - pqTERM pr.lnk` / `host\pqterm.exe <stable>` |
| `dev` | `pqTERM-dev` | `START-dev.cmd` w `instances/dev` (`npm run dev`) |
| `test` | `pqTERM-test` | `START-dev.cmd` w `instances/test` (`PQ_EDITION=test`) |

Pliki w profilu: `pq-state.json` (stan aplikacji), `sessions/<workspaceId>/<paneId>.log` (scrollback),
`remote.json` (PIN/token/port zdalny), `release-cache.json` (cache sprawdzania wydań), `bin/pqterm.cmd`.
Checkpointy sesji: `%LOCALAPPDATA%\<profil>\sessions\<sessionId>\…` (`ledgerRoot()`).
Drop/CLIP: `<workspace.cwd>/.pq/drops/clipboard-<ts>.png`; board: `<cwd>/.pq/board.json` + `.pq/BOARD.md`.

## 8. Bramki (gates) i rytuał

Z `AGENTS.md`:
1. Praca dzienna w `%USERPROFILE%\pqTERM\instances\dev` (gałąź `dev`).
2. Bramki przed „done": `npm run test:unit` (zawiera `typecheck`), `npm run check:version`,
   `scripts/verify-night.cmd` (version + cargo test + cargo check src-tauri + unit), `npm run build`.
3. Promocja: `dev` → commit → `git -C instances/test merge dev` (rozwiąż na `test`, odpal bramki) →
   po akceptacji człowieka `git -C %USERPROFILE%\pqTERM merge test` + `node scripts/stamp-host.cjs` + `npm run build`.
4. Nie robić `git push`, `npm run dist`, bump wersji bez polecenia. Wersja `1.9.5` musi być zsynchronizowana
   (patrz `check-version-sync.cjs`); bumperty dotykające wersji → `npm run check:version`.
5. Zmiana protokołu board/agentów → wpis w `docs/workbench.md`.

## 9. Worktree i instancje

- Bare hub: `%USERPROFILE%\pqTERM\repo.git`; stabilny working tree: `%USERPROFILE%\pqTERM` (`main`).
- Worktree: `instances/dev` (`dev`), `instances/test` (`test`), `instances/wip` (`wip-snapshot`, zachować staged
  index), `instances/feat/engine-lifecycle` (`feat/engine-lifecycle`), nowe przez
  `node scripts/new-work.cjs create <branch>`.
- Każdy worktree ma własne `node_modules/`; `host/` i `out/` są lokalnymi artefaktami (gitignored) w worktree.
- Tylko jedna instancja dev/test Electrona naraz (single-instance porty/blokady); `npm install` przy działającym
  pq może trafić w blokady plików Windows — zamknąć instancje.

## 10. Inne pliki operacyjne

- `.pq-signing/` — certyfikat self-signed (gitignored).
- `.pq/` — katalog roboczy/board w repo (gitignored).
- `host/` — `pqterm.exe` + `resources/app` junction (gitignored).
- `out/` — bundlowane `main`, `preload`, `renderer`, `phone` (gitignored).
- `resources/brand/` — `pq-master.jpg` (140 703 B), `pq-256.png`, `pq-512.png`, `pq.ico` / `pq-desktop.ico`
  (9 620 B), `pq.svg` (357 B); inwentarz: `docs/LOGOS-INVENTORY.md`.
- `android/pq-debug.apk` (3 566 476 B) — jedyny APK w repo (wyjątek `.gitignore`).
- `google-oauth.example.json` — wzór konfiguracji OAuth; `google-oauth.local.json` gitignored.
- `docs/workbench.md` (≈187 KB) — dziennik/board; `docs/workbench.html` (9,4 KB) — podgląd;
  `docs/NIGHT-REPORT-DRAFT.md`, `docs/BACKLOG-NIGHT.md`, `docs/DAY-PLAN.md` — planowanie nocy;
  `docs/guide/*` — ten przewodnik.
