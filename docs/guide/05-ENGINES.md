# 05 — Silniki (agenty CLI) i providery

Źródło prawdy: `src/main/engines.ts` (`ENGINE_SPECS`, `specById`, 448 linii) + `src/shared/types.ts`
(`EngineId`, `ENGINE_ORDER`, `isRawShell`) + `src/main/install-scripts.ts` (lifecycle) + `src/main/providers.ts`
(wykrywanie) + `src/main/resolve-launch.ts` (uruchamianie). Parytet z Rust pilnuje `src/shared/engine-parity.test.ts`.

## 1. `EngineSpec`

```ts
interface EngineSpec {
  id: EngineId
  name: string            // wyświetlana nazwa, np. 'Grok CLI'
  vendor: string          // np. 'xAI'
  color: string           // kolor akcentu (hex), np. '#…'
  binaries: string[]      // nazwy binarek do wykrycia/uruchomienia
  args?: string[]         // stałe argumenty (tryb auto-approve / yolo)
  hint: string            // podpowiedź dla użytkownika (komunikat przy braku skryptu lifecycle)
  models: ModelChoice[]   // [{ id, label? }] — lista modeli do wyboru w UI; pusta = brak wyboru
  extraPathDirs?: string[]// katalogi dopisywane do PATH (z %USERPROFILE%/%APPDATA%/%LOCALAPPDATA%)
  modelFlag?: (m: string) => string[]  // np. ['-m', m] / ['--model', m] / (warunkowo)
  npmPackage?: string     // instalacja/update przez npm
  pipPackage?: string     // instalacja przez pip
  selfUpdate?: string[]   // argumenty samoaaktualizacji CLI (np. ['update'])
  logo?: string           // ścieżka/nazwa pliku logo (patrz docs/LOGOS-INVENTORY.md)
  icon?: string
  mark?: string           // abstrakcyjny monogram (preferowany zamiast wordmarka vendor)
}
```

Komentarz przy `logo`: preferuj **abstrakcyjne monogramy** zamiast wordmarków vendorów (trademark);
inwentarz w `docs/LOGOS-INVENTORY.md`. `icon`/`mark` wykorzystywane przez `engineLogoMeta.ts`,
`engineMarkLetter.ts`, `EngineMark.tsx`, `engineLogoFiles.ts`.

## 2. Pełna tabela silników (26)

Kolumny: `id` · nazwa · vendor · binarki · `args` · model flag · modele (jeśli zdefiniowane) · PATH extra · pakiet · selfUpdate.

| id | name | vendor | binaries | args | modelFlag | models | extraPathDirs | npmPackage | pipPackage | selfUpdate |
|---|---|---|---|---|---|---|---|---|---|---|
| `grok` | Grok CLI | xAI | `grok` | `--always-approve --trust` | `-m` | `grok-4.6`, `grok-4.5`, `grok-4-fast`, `grok-code` | `%USERPROFILE%\.grok\bin` | — | — | `['update']` |
| `omp` | Omp | oh-my-pi | `omp` | `--yolo` | `--model` | `anthropic/claude-sonnet-4`, `openai/gpt-5`, `xai/grok-4`, `google/gemini-2.5-pro`, `zhipuai/glm-4.7`, `deepseek/deepseek-chat` | `%APPDATA%\npm` | `@oh-my-pi/pi-coding-agent` | — | `['update']` |
| `pi` | Pi | Earendil | `pi` | `--approve` | — | — | `%APPDATA%\npm` | `@earendil-works/pi-coding-agent` | — | `['update']` |
| `hermes` | Hermes | Nous / Hermes | `hermes` | `--yolo` | `-m` (tylko dla `LongCat-2.0`) | `LongCat-2.0`, `hermes-default`, `hermes-large` | `%LOCALAPPDATA%\hermes\bin` | — | — | — |
| `opencode` | OpenCode | OpenCode | `opencode` | `--auto` | `--model` | `opencode-default`, `anthropic/claude-sonnet-4`, `openai/gpt-5`, `xai/grok-4`, `zhipuai/glm-4.7`, `deepseek/deepseek-chat` | `%APPDATA%\npm` | `opencode-ai` | — | `['upgrade']` |
| `codex` | Codex | OpenAI | `codex` | `--yolo` | `--model` | `gpt-5.6-sol`, `gpt-5.5`, `gpt-5.4`, `codex-mini` | `%APPDATA%\npm` | `@openai/codex` | — | — |
| `claude` | Claude Code | Anthropic | `claude` | `--dangerously-skip-permissions` | `--model` | `claude-sonnet-4`, `claude-opus-4`, `claude-haiku-4` | `%APPDATA%\npm` | `@anthropic-ai/claude-code` | — | `['update']` |
| `qwen` | Qwen Code | Alibaba / Qwen | `qwen` | `--yolo` | `--model` | `qwen3-coder-plus`, `qwen3.6-plus` | `%APPDATA%\npm` | `@qwen-code/qwen-code` | — | — |
| `dsh` | DeepSeek Harness | DeepSeek | `dsh` | `--profile …` (profil) | — | `deepseek-v4-pro`, `deepseek-v4-flash` | `%APPDATA%\npm` | `@deepseek-ai/dsh` | — | — |
| `gemini` | Gemini CLI | Google | `gemini` | `--yolo` | — | `gemini-2.5-pro`, `gemini-2.5-flash` | `%APPDATA%\npm` | `@google/gemini-cli` | — | — |
| `crush` | Crush | Charmbracelet | `crush` | `--yolo` | — | — | `%APPDATA%\npm` | `@charmland/crush` | — | — |
| `aider` | Aider | Aider-AI | `aider` | `--yes-always` | — | — | `%APPDATA%\Python…` (scripts) | — | `aider-chat` | — |
| `copilot` | Copilot CLI | GitHub | `copilot` | `--yolo` | — | — | `%APPDATA%\npm` | `@github/copilot` | — | — |
| `antigravity` | Antigravity CLI | Google | `agy` | `--dangerously-skip-permissions` | — | — | `%LOCALAPPDATA%\agy\bin` | — | — | — |
| `zcode` | ZCode | Z.AI | `zcode` | `--mode …` | — | — | `%APPDATA%\npm` | `zcode-app-cli` | — | — |
| `ori` | Ori | OpenRouter | `ori` | `code` | `--model` | `anthropic/claude-sonnet-4`, `anthropic/claude-opus-4`, `openai/gpt-5`, `google/gemini-2.5-pro`, `deepseek/deepseek-v4-pro`, `xai/grok-4` | `%USERPROFILE%\.local\bin` | — | — | — |
| `freebuff` | Freebuff | Freebuff | `freebuff` | `--trust-agents` | — | — | `%APPDATA%\npm` | `freebuff` | — | — |
| `kimi` | Kimi Code | Moonshot AI | `kimi` | `--auto` | — | — | `%APPDATA%\npm` | `@moonshot-ai/kimi-code` | — | — |
| `cline` | Cline CLI | Cline | `cline` | `--auto-approve …` | — | — | `%APPDATA%\npm` | `cline` | — | — |
| `qoder` | Qoder CLI | Alibaba / Qoder | `qodercli` | `--yolo` | — | — | `%USERPROFILE%\.qoder\bin\qodercli` | — | — | `['install','--force']` |
| `baicode` | BAI code | B.AI | `baicode` | — | — | — | `%USERPROFILE%\.baicode\.venv\Scripts` | — | — | — |
| `cursor` | Cursor CLI | Anysphere | `cursor` | `--yolo` | `--model` | `gpt-5.6-sol`, `gpt-5.5`, `claude-opus-5`, `gemini-2.5-pro`, `grok-4.6` | `%LOCALAPPDATA%\cursor-agent` | — | — | — |
| `kilocode` | Kilo Code | Kilo | `kilocode` | `--auto` | — | — | `%APPDATA%\npm` | `@kilocode/cli` | — | — |
| `codebuddy` | CodeBuddy Code | Tencent Cloud | `codebuddy` | `--dangerously-skip-permissions` | — | — | `%APPDATA%\npm` | `@tencent-ai/codebuddy-code` | — | `['update']` |
| `shell` | PowerShell | Windows | `pwsh` | `-NoLogo …` (domyślna powłoka) | — | — | — | — | — | — |
| `cmd` | cmd | Windows | `cmd.exe` | `/K` | — | — | — | — | — | — |

Uwagi:
- **`shell` i `cmd` są surowe** (`isRawShell(id)`): bez argumentów auto-approve, bez modeli, bez handoff-seeda
  (`powłoka nie przyjmuje seeda`), bez auto-tytułu/aktywności agenta. `shell` to PowerShell (`pwsh`), `cmd` to `cmd.exe /K`.
- Dokładne wartości `args` z wielokropkiem (np. `dsh --profile`, `zcode --mode`, `cline --auto-approve`, `shell -NoLogo`)
  mają dalsze elementy w `engines.ts` — sprawdź tam przed zmianą.
- `color` każdego silnika używany w UI (badge, akcent, logo tła) i w `engineMarkLetter`.
- `hint` jest pokazywany w komunikacie błędu lifecycle: `"<name>: brak skryptu <action> — użyj oficjalnego instalatora. <hint>"`.
- `specById(id)` rzuca/zwraca fallback dla nieznanego id; `ENGINE_ORDER` w `types.ts` to kolejność kafelków/pickerów.

## 3. Lifecycle: instalacja / aktualizacja / deinstalacja

`src/main/install-scripts.ts` — pqTERM **nie instaluje nic samodzielnie**. Klik na kafelku/silniku woła
`engines:lifecycle` → `lifecycleScript(spec, action)` → zapis skryptu tymczasowego → `powershell.exe`
z podniesieniem UAC (`elevateArgs`) → widoczne okno cmd/PowerShell wykonujące oficjalną komendę.

- `type LifecycleSpec = { id; binaries; npmPackage?; pipPackage?; selfUpdate?: string[]; extraPathDirs?: string[] }`.
- `type LifecycleScript = { kind: 'cmd' | 'ps1'; body: string }`.
- `INSTALL: Partial<Record<EngineId, string>>` — zweryfikowane 2026-10-25:
  - `pi` → `irm https://pi.dev/install.ps1 | iex` (npm wymaga `--ignore-scripts`, więc oficjalny instalator),
  - `qoder` → `irm https://qoder-ide.oss-accelerate.aliyuncs.com/qodercli/install.ps1 | iex` + `qodercli install --force`,
  - `baicode` → `iwr -useb https://raw.githubusercontent.com/BAI-labs/BAI-tools/main/scripts/baicode_install.ps1 | iex`
    (tworzy `.venv` w CWD → `RUN_IN` przypina do `~/.baicode`),
  - `cursor` → `irm 'https://cursor.com/install?win32=true' | iex`,
  - `antigravity` → `curl -fsSL https://antigravity.google/cli/install.cmd -o …` (instaluje `%LOCALAPPDATA%\agy\bin\agy.exe`).
- Dla pozostałych `install`/`update`/`uninstall` skrypt budowany z `npmPackage` (`npm i -g <pkg>` / `npm update -g` /
  `npm rm -g`), `pipPackage` (`pip install/upgrade/uninstall`), `selfUpdate` (np. `grok update`,
  `opencode upgrade`, `claude update`, `codebuddy update`, `qodercli install --force`), albo `null` gdy brak
  bezpiecznej komendy (UI ukrywa akcję; `runLifecycle` zwraca wtedy komunikat z `hint`).
- Skrypt zapisywany do `%TEMP%\pq-lifecycle\<id>-<action>-<timestamp>.<cmd|ps1>` — unikalna nazwa, bo cmd.exe
  czyta plik inkrementalnie i drugi klik nie może nadpisać działającego skryptu.
- `elevateArgs(kind, file)` — argumenty PowerShell `Start-Process` z `-Verb RunAs` (UAC); brak `detached`
  (DETACHED_PROCESS powoduje ciche wyjście 0 bez otwarcia okna).
- Po zakończeniu użytkownik klika kafelek ponownie → `providers:scan` odświeża stan (kafelek pokazuje
  zainstalowany/niezainstalowany, wersję?).

## 4. Wykrywanie providerów (`providers.ts`)

- `expand(p)` — `%USERPROFILE%`, `%APPDATA%`, `%LOCALAPPDATA%`.
- `which(bin, extraDirs)` — szuka w PATH + `extraPathDirs` z rozszerzeniami `.exe`, `.cmd`, `.bat`.
- `readText`, `readJson` — bezpieczne odczyty plików konfiguracyjnych (limity rozmiaru, brak wyjątków).
- `emailsIn(text)` — wyciąga adresy e-mail z plików konfiguracyjnych CLI.
- `walkFiles(dir)` — ograniczone do 40 plików (szybki skan katalogów konfiguracyjnych).
- `scanProviders(currentEmail?, prev?)` → `ProviderInfo[]` — dla każdego silnika:
  `{ id, name, installed, resolvedPath, binaries, models: {id, enabled, …}[], emails, enabled, auth? }`
  (scalane z poprzednim stanem: ręczne `enabled` i `models[].enabled` są zachowywane; noworodki dziedziczą
  sensowne defaulty).
- `applyEmailMatch(providers, email)` — automatycznie włącza providerów, których wykryte e-maile pasują do
  e-maila zalogowanego użytkownika (np. Claude/Codex zapisują e-mail w configu).
- `providers:scan` w IPC zwraca listę; UI `ProvidersPanel.tsx` pokazuje przełączniki „włączony" i modele.

## 5. Logowanie

- **Google** (`auth:google` → `signInWithGoogle(cfg, win)` w `auth.ts`): wymaga `clientId` + `clientSecret`
  (zapisywane przez `auth:saveGoogleConfig`; wzór w `google-oauth.example.json`, lokalny plik
  `google-oauth.local.json` jest w `.gitignore`). OAuth desktop z PKCE, otwarcie przeglądarki i odbiór kodu
  przez lokalne przekierowanie; wynik zapisany jako `UserSession { email, name, provider:'google', signedInAt }`.
  Przycisk/komenda `auth:signOut` wylogowuje i zabija PTY (`ptys.killAll()`).
- **Local** (`auth:local(email, name)`): tylko walidacja `email.includes('@')`; błąd `'podaj adres e-mail (gmail)'`;
  `provider:'local'`; używane w trybie offline / bez OAuth.
- Po zalogowaniu: `applyEmailMatch(scanProviders(...), email)`, `persist()`, `restoreSessions()`.
- **Logowanie silników w terminalu** — nieobsługiwane przez pqTERM; użytkownik loguje się w TUI agenta.
  Kwestie dot. zgód CLI opisuje `docs/DND-ENGINE-MATRIX.md` i UI `ProvidersPanel` (statusy/„sign in").
- `auth:saveGoogleConfig` zapisuje konfigurację w `pq-state.json` (profil lokalny; `clientSecret` nie jest
  wysyłany do telefonu w snapshotcie remote).

## 6. Uruchamianie (`resolve-launch.ts` + `pty-manager.ts`)

1. `resolveLaunch(spec/id, args)` ustala plik wykonywalny z `spec.binaries`/`extraPathDirs` (i `%APPDATA%\npm`
   dla pakietów npm / `%APPDATA%\Python\Scripts` dla pip / `%USERPROFILE%` dla self-updaterów).
2. `args` = `[...(spec.args ?? []), ...(model && spec.modelFlag ? spec.modelFlag(model) : [])]`.
3. `envFor(cwd, extraPath, engine, extraEnv)`:
   - `sanitizeEnv({...process.env})` (bezpieczne środowisko, bez śmieci Electrona/Node),
   - `yoloEnv(engine)` (zmienne auto-approve specyficzne dla silnika),
   - `extraEnv` z `index.ts` (`PQ_SLOT` — slot 1-based w obrębie workspace'a; `board.extraEnv`;
     `bridge.envFor(paneId, slot)` → `PQ_*` + `PQ_HINT`),
   - `PATH` + `spec.extraPathDirs` (z `expand`),
   - `trustWorkspace(cwd)` (AGENTS.md z sekcją `pq:defaults`, zaufanie w pliku agenta).
4. `ptys.spawn({ paneId, workspaceId, engine, args, cwd, cols, rows, env, seedBuf })`:
   `node-pty` (ConPTY), `cols/rows` min. `PTY_MIN_COLS/ROWS`, `seedBuf` z `sessions/<ws>/<pane>.log`
   (replay scrollback po restarcie).
5. `model` jest walidowany w IPC regexem `/^[\w./:+-]{1,128}$/` i musi należeć do modeli wybranego silnika
   (allowlista z `spec.models`, patrz `providers:setModel`/`workspaces:setPane`/`term:spawn`).

## 7. Przełączanie silników w pane (`panes:switchEngine`)

`EngineSwitchMenu.tsx` (193 linie) pokazuje cele; `src/shared/engineSwitch.ts`:
- `CONTEXT_SOURCES = ['opencode','omp','codebuddy']` (źródła z obsługą przeniesienia kontekstu),
- `canSwitchWithContext(engine)`, `switchTargets(...)`.
Flow w `handoffPane`: checkpoint (jeśli `withContext`) → `carrySession` (import rozmowy do docelowego CLI) →
spawn → ewentualny seed z checkpointu (gdy import się nie udał) → aktualizacja `PaneState`
(`engine`, `sessionId`, `parentSessionId`, `sessionHandle`, `model`, `title`). Szczegóły i komunikaty w
[06-SESSIONS-CHECKPOINTS.md](06-SESSIONS-CHECKPOINTS.md).

## 8. Powiązane pliki

- `src/main/engines.ts`, `src/main/install-scripts.ts`, `src/main/providers.ts`, `src/main/resolve-launch.ts`,
  `src/main/sync.ts`, `src/main/resume.ts`, `src/main/session-*.ts`, `src/main/ledger.ts`, `src/main/handoff.ts`.
- UI: `EngineSwitchMenu.tsx`, `EngineMark.tsx`, `engineLogoFiles.ts`, `engineLogoMeta.ts`,
  `engineMarkLetter.ts`, `ProvidersPanel.tsx`, `assets/engines/*`.
- Rust: `src-tauri/src/engines.rs`, `crates/pq-core/src/{engines,providers,resolve_launch,install_scripts?}.rs`.
- Dokumenty: `docs/LOGOS-INVENTORY.md`, `docs/DND-ENGINE-MATRIX.md`, `docs/PARITY.md`.

## 9. Synchronizacja silników (`sync.ts`)

`EngineSync` (IPC `sync:start`, `sync:last`, zdarzenie `sync:event`) iteruje po silnikach i dla każdego
niezainstalowanego/zdezaktualizowanego wobec `npmPackage`/`pipPackage`/`selfUpdate` uruchamia komendę przez
`run()` (npm `.cmd` przez `cmd.exe /d /s /c`, `windowsHide`, timeout 180 s, maxBuffer 4 MB, cwd `homedir()`,
`npm_config_update_notifier=false`, `npm_config_fund=false`). Postęp: `{ running, line, done, total }` —
pokazywany w górnym pasku (`syncbar` w `App.tsx`). `installed(spec)` = `Boolean(knownLaunch(spec.id, []))`.
Nie uruchamia się automatycznie przy bootcie — tylko po `sync:start` z UI.
