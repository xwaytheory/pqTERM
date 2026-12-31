# pqTERM

Siatka terminali dla agentów AI na Windows. Workspace'y po lewej, 1–20 żywych TUI po prawej.

**Wersja: 2.0.0** (edycje: `pqTERM-pr` produkcja, `pqTERM-dev` testy)

## Nowości 2.0.0

- **Pełny Rust / Tauri 2, bez Electrona.** Aplikacja to teraz jeden `pq.exe` (GUI) + `pqterm.exe` (CLI) z Rust/Tauri 2. Electron (`src/main`, `src/preload`) jest usunięty.
- **Instalator `pqTERM-Setup-2.0.0.exe`** (NSIS, per-user, bez admina) — instaluje czystą edycję `pqTERM-pr` (profil `%AppData%\pqTERM-pr`), bez dev/test i bez repo. Pobierz z GitHub Releases.
- **Aktualizacje** (`pqterm update` / auto-updater) wskazują na `xwaytheory/pqTERM` i szukają `pqTERM-Setup-*.exe`.
- **SmartScreen:** instalator nie ma płatnego certyfikatu, więc przy pierwszym pobraniu Windows pokaże ostrzeżenie → „Więcej informacji → Uruchom mimo to”.

## Nowości 1.9.5

- **Plik upuszczony gdziekolwiek na okno.** Wcześniej DnD działał tylko nad pane'em z uruchomionym CLI; poza nim Chromium próbował otworzyć `file://`. Teraz okno zawsze przechwytuje upuszczenie, a ścieżki (cytowane, z trailing space, bez Entera) trafiają do pane'u pod kursorem → aktywnego → pierwszego żywego. Wiele plików i foldery też.

## Nowości 1.9.4

- **Podpis własny (self-signed), bez CA i bez kosztów.** `npm run dist` tworzy certyfikat `CN=pqTERM Self-Signed` w magazynie użytkownika (`Cert:\CurrentUser\My`), podpisuje nim `pqterm.exe` i instalator (`scripts/selfsign.cjs` + hooki `afterPack`/`afterAllArtifactBuild`). Klucz prywatny nie opuszcza maszyny, publiczny `.cer` jedzie w instalatorze.
- **Instalator ufa temu certyfikatowi.** `build/installer.nsh` po instalacji robi `certutil -user -addstore -f Root` i `TrustedPublisher`, więc Windows widzi wydawcę „pqTERM Self-Signed" i podpis jest `Valid` — bez okienka certyfikatu.
- **Pierwsze uruchomienie instalatora nadal wymaga „Uruchom mimo to"** (albo `Unblock-File`), bo certyfikat jest zaufany dopiero po instalacji. Każda kolejna aktualizacja przez `pqterm update` idzie już bez żadnego okna — plik pobiera node, więc nie ma Mark-of-the-Web.
- **`npm run sign`** — ręczne `ensure | sign <pliki> | trust | status <pliki>`.

## Nowości 1.9.3

- **Instalator dla klienta.** `npm run dist` daje `pqTERM-Setup-1.9.3.exe` (NSIS, per-user, bez admina) — instalacja jednym plikiem, bez repo, bez node'a i bez gita. Edycja kliencka to wyłącznie profil `pqTERM-pr`.
- **`pqterm update` działa też bez gita.** Na instalacji klienckiej komenda sprawdza najnowsze wydanie na GitHubie, pobiera instalator nowszej wersji i uruchamia go cicho (`/S /D=<katalog instalacji>`). W repo (dev/test/main) zostaje dotychczasowy fast-forward. Komenda `pqterm` w PATH działa nawet bez node.exe — odpala własny `pqterm.exe` z `ELECTRON_RUN_AS_NODE=1`.
- **Skrypt updatera jest poza asarem.** `scripts/pqterm-update.cjs` i `package.json` lądują w `resources\app.asar.unpacked`, więc node ma do nich dostęp w spakowanej aplikacji.

## Nowości 1.9.2

- **Rozmowa przenosi się też do Groka.** Czwarty silnik z natywnym importem, obok OpenCode, CodeBuddy i omp: sesja z poprzedniego CLI otwiera się przez `grok -r <id>`, z modelem z `~/.grok/config.toml`.
- **omp naprawdę dostaje rozmowę.** Nazwa folderu projektu zachowuje wielkość liter — wcześniej `Desktop` zamieniało się w `--esktop`, a `omp -r` nie znajdował sesji i zostawał tylko seed.
- **Werdykt po przełączeniu znika.** Komunikat w sidebarze („rozmowa przeniesiona do…”, „nie zmieniono CLI…”) nie wisi już na stałe.

## Nowości 1.9.1

- **Handoff z kontekstem do CodeBuddy i omp.** Przełączenie CLI przenosi rozmowę do natywnego formatu sesji obu silników, a uszkodzony transkrypt nie trafia do importu.
- **Podpowiedź CodeBuddy mówi prawdę o YOLO.** `--dangerously-skip-permissions` nadal przepuszcza HIGH/CRITICAL (`rm -rf`, `git reset --hard`, force-push na main); pełny pass tylko w sandboxie (`CODEBUDDY_IS_SANDBOX=1`), a `trustAll` to wyłącznie zaufanie katalogu.

## Nowości 1.9.0

- **Ulubione silniki w SPAWN ENGINE.** Serce w prawym górnym rogu każdego kafelka dodaje CLI do paska nad siatką; kliknięcie chipa uruchamia silnik (shift+klik wypełnia wszystkie puste okna), a lista jest zapisywana w `pq-state.json`. Pasek zawija się do kolejnych rzędów, więc wszystkie ulubione pozostają widoczne, i ma 4 px więcej odstępu od nagłówka SPAWN ENGINE.

## Nowości 1.8.0

- **CodeBuddy Code w SPAWN ENGINE.** Kafelek Tencent Cloud z logo i własnym kolorem, oparty o oficjalne `@tencent-ai/codebuddy-code` (komendy `codebuddy` / `cbc`), z akcjami „Zainstaluj” / „Aktualizuj” / „Odinstaluj” i natywnym `codebuddy update`. Start od razu w YOLO: `--dangerously-skip-permissions` (oficjalny odpowiednik `bypassPermissions`) plus `trustAll` w `~/.codebuddy/settings.json`, więc nie pyta o zaufanie do katalogu.

## Nowości 1.7.0

- **Akcje nie zasłaniają już CLI.** „Aktualizuj” i „Odinstaluj” przeniesione z pełnej nakładki do stopki kafelka: status po lewej, cichy dock ikon 24×24 px po prawej. Logo, nazwa i vendor są zawsze widoczne, hover nie przesuwa layoutu, a kafelek bez zainstalowanego CLI nadal instaluje po kliknięciu.
- **Każdy CLI startuje bez pytań.** Pełny audyt flag: `opencode --auto` (stary `--yolo` był po cichu ignorowany), `hermes --yolo --accept-hooks`, `pi --approve`, `crush --yolo`, `aider --yes-always`, `antigravity --dangerously-skip-permissions`, `zcode --mode yolo`, `ori --approvals self-drive`, `freebuff --trust-agents`, `kimi --auto`, `cline --auto-approve true`, `qoder --yolo`, `cursor --yolo --approve-mcps`, `kilocode --auto`; Qwen i Claude dostają trwały wpis trust w `~/.qwen` i `~/.claude/settings.json`. Usunięte martwe zmienne env, których żadne CLI nie czytało.
- **`dsh` wreszcie startuje.** `--profile tui` nie istnieje w oficjalnym wydaniu; kafelek używa `--profile web` (lokalny serwer UI z URL-em w terminalu).
- **PowerShell bez blokady skryptów.** Pane startuje z `-ExecutionPolicy Bypass`.

## Nowości 1.6.0

- **Kilo Code w SPAWN ENGINE.** Kafelek pokazuje stan CLI i akcje „Zainstaluj” / „Aktualizuj” / „Odinstaluj” oparte o oficjalne `@kilocode/cli` (komendy `kilocode` i `kilo`), z logo i własnym kolorem.

## Nowości 1.5.5

- **Naprawa „Aktualizuj nic nie robi” (regresja 1.5.4).** Launcher UAC był spawnowany jako `detached`, a taki proces PowerShell kończył się kodem 0, nie uruchamiając `Start-Process` — bez okna i bez błędu. Teraz launcher działa bez `detached`, a nieudane podniesienie uprawnień zwraca niezerowy kod i pokazuje komunikat w UI.

## Nowości 1.5.4

- **Akcje na kafelkach SPAWN ENGINE.** Najechanie na CLI pokazuje „Zainstaluj” (gdy go nie ma) albo „Aktualizuj” i „Odinstaluj” (gdy jest); każde uruchamia gotowy, oficjalny skrypt w osobnym oknie. Dodane m.in. instalatory Cursor, Antigravity i ori; silniki bez zweryfikowanego instalatora/deinstalatora pokazują tylko akcje, które realnie istnieją (żadnych zgadywanych komend).
- **Skrypty startują jako Administrator.** Instalacja, aktualizacja i deinstalacja idą przez `Start-Process -Verb RunAs` (UAC), więc działają także przy `npm run dev` uruchomionym bez podniesienia.

## Nowości 1.5.3

- **`pqterm update` z poziomu zainstalowanej komendy.** `pqterm` w `bin/` (pqTERM-pr/pqTERM-dev) zna `update` i `--check` — odpala skrypt aktualizacji z korzenia aplikacji (ścieżka zapisana w `bridge.json` przy starcie), a nie tylko steruje siatką. Instalator zawiera `scripts/pqterm-update.cjs`.

## Nowości 1.5.2

- **`pqterm update` w końcu aktualizuje.** Bez `remote.origin.fetch` w configu `git fetch` nie pobierał gałęzi, więc check zawsze mówił „brak zmian” — teraz fetch używa jawnych refspeców. Brudne pliki nieblokujące (untracked) nie blokują fast-forward, a wstrzymana przebudowa (np. ubity build) wznawia się przy następnym uruchomieniu. `.cmd`/`.bat` odpalane przez shell (Node ≥21 EINVAL), przebudowa wyzwalana zmianą lockfilea w korzeniu aplikacji.
- **Nag o przebudowie tylko dla swojego drzewa.** `pqterm update --check` przypomina o zaległej przebudowie tylko w obrębie instalacji, w której pracujesz — nie o śmieciach w obcych kopiach.

## Nowości 1.5.1

- **Powiadomienia działają dla wszystkich CLI.** BEL, OSC 9, OSC 99 i OSC 777 (łącznie z pakietem Warp od omp/hermes) trafiają do alertu; dodatkowo pqTERM rozpoznawa zatrzymane pytanie („Do you want to proceed?”, `[y/n]`, `❯ 1. Yes`) albo puste pole na końcu tury agenta — działa też dla CLI, które w ogóle nic nie wysyłają (qwen, copilot, cline, crush, kimi, cursor…). Sama cisza nadal nie uruchamia alertu, tylko zmienia status w pasku pane.
- **CLI wreszcie gadają.** Pane podaje im terminal, który potrafi powiadamiać: claude i codex dostają OSC 9, opencode i omp swój protokół, omp dodatkowo bogate zdarzenia (pytanie, zgoda, koniec tury). Trzy CLI mają jeszcze własny wyłącznik domyślnie na off — opisane w Ustawieniach → Powiadomienia.
- **Terminale startują jako Administrator.** `host\pqterm.exe` ma manifest `highestAvailable`, więc każde okno (shell, cmd, dowolny CLI) wchodzi podniesione. Na maszynie z `ConsentPromptBehaviorAdmin=0` podniesienie jest ciche — bez pytania UAC. Sprawdź w dowolnym oknie: `whoami /groups` → linia `S-1-16-12288`.
- **Pułapka przy uruchamianiu z node.** Bramkowanego exe nie odpali `node` ani .NET (`ERROR_ELEVATION_REQUIRED`), więc `npm run dev` / `npm start` celowo zostają niepodniesione — podniesiona jest tylko kopia `host\`, którą uruchamia `START-pr.cmd`, skrót i podwójne kliknięcie.
- **Bonus: pairing z telefonem.** Podniesiony proces może dodać regułę firewalla (`netsh advfirewall`), więc parowanie działa bez ręcznej reguły.

Na razie **prywatne**. Publicznie wyjdzie dopiero gdy zdecydujesz.

---

---

## Rust / Tauri 2 (stan: produkcja od 2.0.0)

Aplikacja działa w całości na Rust / Tauri 2 (`src-tauri/`, `crates/`). Opisy Electrona poniżej są historyczne.

- Plan: [docs/MIGRATION-RUST.md](docs/MIGRATION-RUST.md)
- Workspace: crates/ (pq-work, pq-voice, pq-core)
- Night backlog (installer MSI/EXE, logo, DnD, gauntlet): [docs/BACKLOG-NIGHT.md](docs/BACKLOG-NIGHT.md) · [docs/LOGOS-INVENTORY.md](docs/LOGOS-INVENTORY.md) · [docs/workbench.md](docs/workbench.md)
- Build szkicu:

`at
cd crates
cargo build
`

Nie usuwaj / nie łam src/, package.json, host/ — Phase 1 ich nie zastępuje.

---

## Instalacja kliencka (bez okna SmartScreen)

Jedna linia w konsoli — pobiera najnowsze wydanie przez PowerShell (bez Mark-of-the-Web), odblokowuje plik i instaluje cicho:

```powershell
irm https://raw.githubusercontent.com/xwaytheory/pqTERM/main/install.ps1 | iex
```

Bez Node.js, bez gita, bez repo; profil to wyłącznie `%AppData%\pqTERM-pr`. Katalog instalacji zmienisz przez `-Dir`, a samo pobranie bez instalacji przez `-NoRun`:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/xwaytheory/pqTERM/main/install.ps1))) -Dir C:\Apps\pqTERM
```

Ręcznie pobrany `pqTERM-Setup-*.exe` (np. `pqTERM-Setup-2.0.0.exe`) pokaże SmartScreen (plik z internetu, bez certyfikatu) — wtedy „Więcej informacji → Uruchom mimo to” raz. Instalator jest per-user (`currentUser`) i instaluje wyłącznie edycję `pqTERM-pr` (`pq.exe` + `pqterm.exe`).

## Nowy komputer (instalacja od zera)

1. Zainstaluj [Node.js LTS](https://nodejs.org/) i [Git](https://git-scm.com/).
2. Zaloguj się do GitHuba (`gh auth login` albo Git Credential Manager przy `git clone`).
3. Sklonuj repo:

```bat
git clone https://github.com/xwaytheory/pqTERM.git
cd pqTERM
npm install
npm run dev
```

4. Zaloguj się w aplikacji (Google lub lokalnie). Workspace'y i logowanie **nie** jadą w gicie — są w `%AppData%\pqTERM-dev`. Na nowym PC logujesz się od nowa i wskazujesz foldery projektów.

---

## Dwa środowiska

| | **pqTERM-dev** | **pqTERM-pr** |
|---|---|---|
| start | `npm run dev` | `START-pr.cmd` (lub skrót na pulpicie) |
| plik | `START-dev.cmd` | `START-pr.cmd` |
| dane | `%AppData%\pqTERM-dev` | `%AppData%\pqTERM-pr` |
| po co | łamiesz produkt | codziennie odpalasz agentów |

**W produkcji** (`pqTERM-pr`):
- `host/pqterm.exe` to skopiowany Electron podpisany rcedit jako "pqTERM"
- UI buduje się raz (`npm run build`), potem `START-pr.cmd` odpala bez serwera dev

Nie commituj z katalogu, z którego leci akurat `npm run dev` w tym samym drzewie co agenty — trzymaj **klon gita** jako cwd workspace'u.

---

## Struktura projektu

```
pq/
├── src/
│   ├── main/          # Electron main process (TypeScript)
│   │   ├── index.ts       # entry: okna, IPC, remote, sesje, board, usage
│   │   ├── auth.ts        # logowanie Google (AccountChooser + OAuth2 PKCE)
│   │   ├── engines.ts     # definicje agentów AI (binarki, modele, args)
│   │   ├── store.ts       # stan app: %AppData%/pq*/pq-state.json
│   │   ├── pty-manager.ts # node-pty: spawn/clear/write pane
│   │   ├── bridge.ts      # PaneBridge IPC — spawn/write/fill panes
│   │   ├── remote.ts      # WebSocket server (port 4747) — phone control
│   │   ├── resume.ts      # wznowienie sesji agenta (sessionHandle)
│   │   ├── board.ts       # .pq/board.json — koordynacja agentów w workspace
│   │   ├── usage.ts       # budżetowanie tokenów/okien resetu
│   │   ├── sync.ts        # EngineSync — postęp synchronizacji agentów
│   │   ├── providers.ts   # auto-detect CLI agentów + dopasowanie email
│   │   ├── resolve-launch.ts # rozwiązywanie komend launch
│   │   ├── trust.ts       # zaufane ścieżki/sygnatury
│   │   ├── host.ts        # re-export z electron
│   │   └── env.ts         # runningDev() / productName()
│   ├── renderer/      # React UI (xterm.js grid)
│   │   └── src/
│   │       ├── App.tsx
│   │       ├── main.tsx
│   │       ├── components/
│   │       ├── lib/
│   │       ├── screens/
│   │       └── styles.css
│   ├── preload/       # contextBridge API
│   │   └── index.ts
│   ├── phone/         # web app dla telefonu (Vite)
│   │   └── index.html + src/
│   ├── shared/        # współdzielone typy TS
│   │   └── types.ts
│   └── android/       # Kotlin/APK (edge-to-edge, safe-area, mic permission)
├── scripts/
│   ├── pq.cjs         # dev/build/preview orchestrator
│   ├── rebuild.cjs    # electron-builder install-app-deps + stamp-host; postinstall: rebuild + build
│   ├── stamp-host.cjs # kopiuje electron dist → host/, rcedit → pqterm.exe
│   └── make-shortcuts.cjs # skróty .lnk na pulpicie (PowerShell)
├── host/              # ⭐ skompilowany Electron podpisany jako "pqTERM" (gitignore)
├── out/               # build output (gitignore)
├── resources/         # zasoby
├── .pq/               # board.json + BOARD.md (gitignore, per workspace)
├── package.json
├── pq.vite.config.ts  # renderer vite config
├── phone.vite.config.ts
├── tsconfig.json
├── START.cmd          # → START-dev.cmd
├── START-dev.cmd      # dev: npm install (→ rebuild + build) → npm run dev
└── START-pr.cmd       # prod: npm install (→ rebuild + build) → stamp-host → host/pqterm.exe
```

---

## Komendy npm

| Komenda | Opis |
|---|---|
| `npm run dev` | Tryb dev (vite watch + electron, dane w `%AppData%\pqTERM-dev`) |
| `npm run build` | Zbuduj renderer + phone do `out/` |
| `npm run preview` | Podgląd produkcji z dev serwerem |
| `npm run start` | Alias: `npm run preview` |
| `npm run rebuild` | `electron-builder install-app-deps` + `stamp-host` |
| `npm run stamp` | Tylko stamp-host (skopiuj electron → host/) |
| `npm run shortcuts` | Utwórz skróty na pulpicie: `1 - pqTERM pr.lnk`, `2 - pqTERM dev.lnk`, `3 - pqTERM test.lnk` (ikona z `resources/brand/pq.ico`) |
| `npm run dist` | Installery NSIS+MSI → `release/` (nadpisuje target; `build.win.target` zostaje `dir` dla stamp-host) |
| `npm run test:unit` | Testy jednostkowe (m.in. `quotePath` / DnD) |
| `npm postinstall` | Automatycznie po `npm install`: `rebuild` + `build` (tworzy `out/`) |

---

## Packaging (Windows)

- **Daily / portable:** `npm run stamp` / `START-pr.cmd` → `host/pqterm.exe` (`build.win.target: "dir"`).
- **Installers:** `npm run dist` → NSIS Setup + MSI in `release/` (`appId: com.pqterm.app`, stable MSI `upgradeCode`).
- Brand icons: `resources/brand/pq.ico`, `pq-256.png`, `pq-512.png` (not `pq.png`), all derived from `resources/brand/pq-master.jpg` by `python scripts/brand-import.py` (Pillow, manual step). `pq.svg` is the legacy mark.
- Builds are **unsigned** — expect SmartScreen warnings until a signing cert is configured (`publisherName` placeholder in `package.json`; not a real cert).
- `npm run dist` smoke: run when convenient; **do not claim** NSIS/MSI exist until `release/` artifacts are present. Daily path remains `stamp` → `host/pqterm.exe`.

## Engines (agenty AI)

Aplikacja wykrywa automatycznie zainstalowane CLI agentów. Każdy engine ma: binarkę, domyślne args, kolory, modele.

| ID | Nazwa | Vendor | Binarka | Args |
|---|---|---|---|---|
| `grok` | Grok CLI | xAI | `grok` | `--always-approve --trust` |
| `omp` | Omp | oh-my-pi | `omp` | `--yolo` |
| `pi` | Pi | Earendil | `pi` | — |
| `hermes` | Hermes | Nous | `hermes` | — |
| `opencode` | OpenCode | OpenCode | `opencode` | `--yolo` |
| `codex` | Codex | OpenAI | `codex` | `--yolo` |
| `claude` | Claude Code | Anthropic | `claude` | `--dangerously-skip-permissions` |
| `qwen` | Qwen Code | Alibaba | `qwen` | `--yolo` |
| `dsh` | DeepSeek Harness | DeepSeek | `dsh` | `--profile tui` |
| `gemini` | Gemini CLI | Google | `gemini` | `--yolo --skip-trust` |
| `crush` | Crush | Charmbracelet | `crush` | — |
| `aider` | Aider | Aider-AI | `aider` | `--yes` |
| `copilot` | Copilot CLI | GitHub | `copilot` | `--yolo` |
| `shell` | PowerShell | Windows | `pwsh` | `-NoLogo` |

**Modele**: większość engine'u obsłużym przez `--model <id>` (OpenRouter-compatible). Hermes ma własne (`hermes-default`, `hermes-large`).

---

## Logowanie

- **Google AccountChooser** (domyślnie, brak clientId) — modalne okno loguje przez `accounts.google.com/AccountChooser`
- **Google OAuth2 PKCE** (z `clientId` + opcjonalnie `clientSecret`) — redirect na `http://127.0.0.1:<port>/callback`
- **Local** — wpisanie ręcznie emaila (np. gmail)

Stan logowania + konfiguracja Google zapisane w `%AppData%\pq*\pq-state.json`.

---

## Remote (telefon)

- WebSocket server na porcie **4747** (lub skonfigurowanym)
- Phone: otwórz w przeglądarce `http://<IP-pc>:4747/` — wymaga PIN
- Tunel WAN: automatyczny **cloudflared** (pobierany z GitHub releases do `%AppData%\pq*\bin\cloudflared.exe`)
- Tailscale: jeśli zainstalowany, używa jego IP
- Stan: `%AppData%\pq*\remote.json` (token, pin, wanUrl, deviceId)

---

## Android

- Projekt w `android/` (Kotlin, Gradle)
- Budowanie: `cd android && gradlew assembleDebug`
- APK: `android/pq-debug.apk` (w repo, bo ma `!android/pq-debug.apk` w .gitignore)
- Edge-to-edge, safe-area insets, mic permission, retry screen, back=background

---

## Layouty (siatka pane)

| Layout | Panes | Grid |
|---|---|---|
| 1 | 1 | 1×1 |
| 2 | 2 | 2×1 |
| 3 | 3 | 3×1 |
| 4 | 4 | 2×2 |
| 6 | 6 | 3×2 |
| 9 | 9 | 3×3 |

Pane może być **zoomed** (rozciągnięty na całą siatkę, reszta w tle).

Liczba okien nie jest przywiązana do tabelki: **`+`** w nagłówku każdego okienka dokłada
puste okno ze SPAWN ENGINE i układa wszystkie od nowa (limit 20).
**`×`** zamyka okno na prawdę: sesja CLI kończy się, kratka znika, `layout` maleje i pozostałe
okna dostają nowe rozmiary. Ostatniego okna nie da się usunąć — zostaje jako puste (idle).

---

## Stan aplikacji (gdzie)

| Co | Gdzie |
|---|---|
| Stan app | `%AppData%\pq*\pq-state.json` |
| Logowanie Google | tam samo (google.clientId/clientSecret) |
| Remote | `%AppData%\pq*\remote.json` |
| Sesje PTY (logi) | `%AppData%\pq*\sessions\<workspaceId>\<paneId>.log` |
| Tunel cloudflared | `%AppData%\pq*\bin\cloudflared.exe` |
| Board koordynacji | `<workspace cwd>/.pq/board.json` + `BOARD.md` |

---

## Koordynacja agentów

W cwd workspace'u: `.pq/BOARD.md`. Agenty mają czytać tablicę zanim wejdą w te same pliki.

`BoardHub` śledzi:
- Które pliki otworzyli agenty
- Status pane (alive/dead)
- Git diff
- Relacje między agentami (independent/related/overlap)

---

## Build produkcji (release)

```bat
cd %USERPROFILE%\pqTERM
npm install
npm run build
npm run stamp
:: host/pqterm.exe gotowy
START-pr.cmd
```

Albo jednym strzałem:
```bat
START-pr.cmd
```

**Uwaga**: `scripts/stamp-host.cjs` używa `rcedit` do podpisania `electron.exe` → `pqterm.exe` (zmiana ProductName, FileDescription, wersja z `package.json`). Wymaga `node_modules/rcedit/bin/rcedit-x64.exe`.

---

## Skróty pulpitu

```bat
npm run shortcuts
```

Tworzy na pulpicie:
- `pqTERM-dev.lnk` → `START-dev.cmd`
- `pqTERM-pr.lnk` → `host/pqterm.exe <root>`

---

## Technologie

- **Electron 33** (Node.js + Chromium)
- **React 18** + **TypeScript 5.7**
- **xterm.js** (terminal grid)
- **node-pty** (pseudoterminal)
- **ws** (WebSocket)
- **Vite 5** (renderer/phone build)
- **electron-vite** (main/preload build)
- **electron-builder** (deps rebuild)

---

## Start tutaj

```bat
cd %USERPROFILE%\pqTERM
npm install
npm run build
npm run stamp
:: host/pqterm.exe gotowy
START-pr.cmd
```
