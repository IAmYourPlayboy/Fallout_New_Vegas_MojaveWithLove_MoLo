# MoLo `v0.2` Engineering Launcher Suite Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Account Rotation Handoff Note (READ FIRST):** This plan is written for a fresh Carbon/Neon session that has NO prior conversation memory. Before touching code, read `GEMINI.md`, `docs/HANDOFF.md`, and `docs/superpowers/specs/2026-12-31-molo-v02-launcher-suite-design.md`. Create a feature branch `feat/v0.2-launcher-suite` from `main` (`56ee218` or latest `main` after docs commit) — never implement directly on `main`.

**Goal:** Elevate `molo-launcher.exe` into a clean, modern, human-crafted (anti-AI-slop) desktop launcher suite (custom frameless window, 6-view navigation including offline-ready «Сообщники» & toggleable Global Chat dock with zero networking in `v0.2`, isolated profiles with real `molo.config.json` plumbing into `MoLo.Core.dll`, safe backup-protected `Fallout.ini`/`FalloutPrefs.ini` editor, read-only plugins/load-order inspector, enhanced live log console & Ping telemetry) while closing every deferred minor from the `v0.1` code review and keeping presentation cleanly decoupled for a future `poehali.dev` visual skin.

**Architecture:** Extends the verified `v0.1` monorepo (`Tauri v2` Rust backend + `React 19` strict TypeScript frontend + `C++20 x86` `MoLo.Core.dll` & `molo-bootstrap-x86.exe`). Rust owns profiles (`profiles.json`), safe INI parsing/backups (`FOLDERID_Documents` + `%LOCALAPPDATA%\MojaveWithLove\backups\ini`), read-only plugin inspection (`plugins.txt` + `Data/`), installation caching, and hardened IPC. C++ adds `CoreConfig` (`molo.config.json`) filtering logs and module attach toggles. React strictly separates headless hooks (`src/hooks/`) from semantic 2015–2018 utility views (`src/views/`) and a single token stylesheet (`src/styles/theme.css`).

**Tech Stack:**
- Backend: Rust `1.99.1`, Tauri v2, `windows 0.58`, `tokio`, `serde`/`serde_json`, `sha2`, `uuid`, `thiserror`, `tempfile`
- Frontend: React 19, TypeScript (`strict: true`, `noUncheckedIndexedAccess: true`), Vite, Vitest, `@testing-library/react`
- Engine Core (`x86`): C++20, MSVC (`Visual Studio 18 2026` `-A Win32`), CMake (`4.3.1-msvc1`), `nlohmann/json v3.11.3`, `Catch2 v3.7.1`

**Spec:** [docs/superpowers/specs/2026-12-31-molo-v02-launcher-suite-design.md](file:///d:/Projects/MojaveWithLove/docs/superpowers/specs/2026-12-31-molo-v02-launcher-suite-design.md)

## Global Constraints

- **Legal zero-tolerance:** ZERO bytes of Bethesda/Obsidian/ZeniMax files (`.esm`, `.esp`, `.bsa`, `.bik`, `.nif`, `.dds`, `.lip`, `.egm`, `.tri`, `.ogg`, `.mp3`, `.wav`, `FalloutNV.exe`, `FalloutNVLauncher.exe`) may ever be tracked or bundled.
- **Non-destructive game folder:** ZERO writes to the user's Steam/GOG/Epic FNV directory (`Fallout_default.ini` is NEVER modified). INI edits apply strictly to `<FOLDERID_Documents>\My Games\FalloutNV\` with automatic timestamped backups in `%LOCALAPPDATA%\MojaveWithLove\backups\ini\`.
- **Universal editions & zero-DLC compatibility:** Equal support for `SteamPCR` (`22490`), `SteamWW` (`22380`), `GOG`, and `Epic`, from 0 DLCs (`FalloutNV.esm` + `FalloutNV_lang.esp`) to Ultimate Edition.
- **C++20 `x86` rigor:** MSVC `Win32` (`/W4 /permissive- /Zc:__cplusplus /EHsc /utf-8`), strict RAII, zero I/O or locks in `DllMain`, SEH isolated in POD-only helpers (`C2712`), `#define WIN32_LEAN_AND_MEAN` + `#define NOMINMAX`.
- **Rust & TS rigor:** Zero `.unwrap()`/`.expect()` outside `#[cfg(test)]`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`; TypeScript `"strict": true`, `noUncheckedIndexedAccess: true`, zero `any`; all UI strings in `src/i18n/ru.ts`.
- **Critical Environment Pitfalls (Verified on this Windows 11 host):**
  - Shell is **Windows PowerShell 5.1**: never use `&&`/`||`; use `; if ($LASTEXITCODE -eq 0) { ... }` or `$ErrorActionPreference = 'Stop'`.
  - **C++ CMake/CTest:** MUST use `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe` and `ctest.exe` with `-G "Visual Studio 18 2026" -A Win32` (NOT Strawberry Perl's `cmake` on `PATH`).
  - **Git Bash (for superpowers helper scripts):** `bash` on PATH is WSL (`C:\Windows\system32\bash.exe`); prepend `$env:PATH = "D:\Apps\Git\usr\bin;D:\Apps\Git\bin;$env:PATH"` and call `& 'D:\Apps\Git\bin\bash.exe'`.
  - **Release Tauri Build:** MUST pass `--features tauri/custom-protocol` on `cargo build --release` so `dist/` is embedded (verify NO `rustc-cfg=dev` in release build output!).
  - **Cargo downloads:** If crates.io stalls on HTTP/2, set `$env:CARGO_HTTP_MULTIPLEXING = 'false'`.

## Review Focus

The five input classes or failure modes most likely to bite a real user in `v0.2` (each pinned by a test in its owning task):

1. **Preserving comments, unknown keys, duplicate sections, and Windows CRLF/UTF-8 BOM in `Fallout.ini` / `FalloutPrefs.ini`:** Editing FOV or resolution must NEVER strip user comments (`;`), reorder unrelated sections, corrupt Cyrillic paths/values, or leave a half-written file on crash. *(Pinned in Task 4 tests.)*
2. **Missing or redirected `Documents\My Games\FalloutNV\` (OneDrive / fresh install before vanilla launcher ran):** `read_game_ini` must return a typed, friendly state (`ini_present: false`) without crashing; `save_game_ini` must create backup safely only for existing files and write atomically. *(Pinned in Task 4 tests.)*
3. **Malformed or missing `molo.config.json` / disabled `CoreHeartbeat` module:** `MoLo.Core.dll` must fall back to defaults safely on corrupt JSON, filter logs cleanly by level, and skip `OnAttach` for any module explicitly set to `false` without crashing or hanging shutdown. *(Pinned in Task 2 tests.)*
4. **Deleting the active profile, deleting the last remaining profile, or invalid profile names (empty/whitespace/too long):** Profile manager must reject deleting the final profile, reassign active profile if the current active one is deleted, and persist atomically with Cyrillic names intact. *(Pinned in Task 3 tests.)*
5. **Switching views while game bridge is active & live logs streaming:** Navigating between `Главная`, `Профили`, `Настройки игры`, `Плагины и данные`, and `Диагностика и логи` must NEVER lose live bridge connection status, Heartbeat count, Ping RTT history, or accumulated log stream. *(Pinned in Task 6 tests.)*

---

## File Map

- Hardening & Legal (Task 1): `tools/verify-legal.ps1`, `core/CMakeLists.txt`, `core/include/molo/pe_inspector.hpp`, `core/src/memory/pe_inspector.cpp`, `core/src/ipc/pipe_client.cpp`, `core/src/modules/heartbeat_module.cpp`, `core/src/core_runtime.cpp`, `core/src/bootstrap/main.cpp`, `core/tests/test_pe_inspector.cpp`, `apps/launcher/src-tauri/src/ipc/pipe_server.rs`, `apps/launcher/src-tauri/src/ipc/protocol.rs`, `apps/launcher/src-tauri/src/discovery/pe.rs`, `apps/launcher/src-tauri/src/discovery/vdf.rs`, `apps/launcher/src-tauri/src/discovery/scanner.rs`, `apps/launcher/src-tauri/src/config.rs`, `apps/launcher/src-tauri/src/launcher/bootstrap.rs`, `apps/launcher/src-tauri/src/commands.rs`, `apps/launcher/src-tauri/tauri.conf.json`
- C++ Runtime Config (Task 2): `core/include/molo/core_config.hpp`, `core/src/core_config.cpp`, `core/include/molo/module.hpp`, `core/src/module_host.cpp`, `core/src/core_runtime.cpp`, `core/include/molo/session_handshake.hpp`, `core/src/session_handshake.cpp`, `core/tests/test_core_config.cpp`
- Rust Profile Manager & Runtime Config Plumbing (Task 3): `apps/launcher/src-tauri/src/profiles.rs`, `apps/launcher/src-tauri/src/commands.rs`, `apps/launcher/src-tauri/src/launcher/bootstrap.rs`, `apps/launcher/src-tauri/src/lib.rs`
- Rust Safe INI Editor & Plugins Inspector (Task 4): `apps/launcher/src-tauri/Cargo.toml`, `apps/launcher/src-tauri/src/ini.rs`, `apps/launcher/src-tauri/src/discovery/plugins.rs`, `apps/launcher/src-tauri/src/discovery/mod.rs`, `apps/launcher/src-tauri/src/commands.rs`, `apps/launcher/src-tauri/src/lib.rs`
- Frameless Shell, Headless Hooks & API Layer (Task 5): `apps/launcher/src-tauri/tauri.conf.json`, `apps/launcher/src-tauri/capabilities/default.json`, `apps/launcher/src/api/tauri.ts`, `apps/launcher/src/i18n/ru.ts`, `apps/launcher/src/hooks/useMoLoBridge.ts`, `apps/launcher/src/hooks/useProfiles.ts`, `apps/launcher/src/hooks/useIniSettings.ts`, `apps/launcher/src/hooks/usePlugins.ts`, `apps/launcher/src/hooks/useSocialPreview.ts`, `apps/launcher/src/styles/theme.css`
- 6-View Modern Desktop UI, Offline Сообщники/Chat & Tests (Task 6): `apps/launcher/src/components/TitleBar.tsx`, `apps/launcher/src/components/Sidebar.tsx`, `apps/launcher/src/components/GlobalChatDock.tsx`, `apps/launcher/src/views/HomeView.tsx`, `apps/launcher/src/views/ProfilesView.tsx`, `apps/launcher/src/views/IniSettingsView.tsx`, `apps/launcher/src/views/PluginsView.tsx`, `apps/launcher/src/views/CompanionsView.tsx`, `apps/launcher/src/views/DiagnosticsView.tsx`, `apps/launcher/src/App.tsx`, `apps/launcher/src/main.tsx`, `apps/launcher/src/__tests__/App.test.tsx`, `apps/launcher/src/__tests__/Views.test.tsx`
- Build Pipeline, Live Verification & Handoff (Task 7): `tools/build.ps1`, `tools/build-v01.ps1`, `apps/launcher/src-tauri/tests/live_pcr_smoke.rs`, `docs/HANDOFF.md`, `GEMINI.md`

---

### Task 1: `v0.1` Hardening Pass — Close All Deferred Code Review Minors

**Files:**
- Modify: `tools/verify-legal.ps1`
- Modify: `core/CMakeLists.txt`
- Modify: `core/include/molo/pe_inspector.hpp`, `core/src/memory/pe_inspector.cpp`, `core/tests/test_pe_inspector.cpp`
- Modify: `core/src/ipc/pipe_client.cpp`, `core/src/modules/heartbeat_module.cpp`, `core/src/core_runtime.cpp`, `core/src/bootstrap/main.cpp`
- Modify: `apps/launcher/src-tauri/Cargo.toml` (add `Win32_UI_Shell` and `Win32_System_Com` features on `windows` crate for `SHGetKnownFolderPath` + `CoTaskMemFree`)
- Modify: `apps/launcher/src-tauri/tauri.conf.json` (set restrictive CSP)
- Modify: `apps/launcher/src-tauri/src/ipc/pipe_server.rs`, `apps/launcher/src-tauri/src/ipc/protocol.rs`
- Modify: `apps/launcher/src-tauri/src/discovery/pe.rs`, `apps/launcher/src-tauri/src/discovery/vdf.rs`, `apps/launcher/src-tauri/src/discovery/scanner.rs`
- Modify: `apps/launcher/src-tauri/src/config.rs`, `apps/launcher/src-tauri/src/launcher/bootstrap.rs`, `apps/launcher/src-tauri/src/commands.rs`

**Interfaces:**
- Produces:
  - `molo::memory::PeSummary::text_rva` (replaces `text_offset`)
  - `config::atomic_write_string(path: &Path, content: &str) -> Result<(), MoLoError>` (reused by Tasks 3 & 4)
  - `config::SocialProfileConfig { callsign: String, share_game_activity: bool }` + Tauri commands `get_social_profile`, `save_social_profile`
  - `discovery::scanner::resolve_documents_dir() -> Option<PathBuf>` (uses `SHGetKnownFolderPath(FOLDERID_Documents)`, reused by Task 4 `ini.rs`)
  - Cached installations inside `commands::AppState` (`installations_cache: Arc<Mutex<Vec<GameInstallation>>>`) refreshed on `discover_installations` / `add_custom_installation` / `remove_custom_installation`

- [ ] **Step 1: Write failing tests for hardening invariants**

Add tests BEFORE changing production code:
- `tools/verify-legal.ps1`: verify `-ExtraPaths @("assets/test.nif")` currently exits `0` (RED!) before extending banned patterns to match `.gitignore`.
- `core/tests/test_pe_inspector.cpp`: check `r1.value->text_rva == 0x00001000u`.
- `apps/launcher/src-tauri/src/ipc/protocol.rs`: test that `CoreHello` with `pid: 0` or invalid `exe_sha256: "not-hex"` or unknown `level: "verbose"` is rejected with `MoLoError::InvalidIpcFrame`.
- `apps/launcher/src-tauri/src/discovery/vdf.rs`: test that Epic `.item` JSON prefixed with UTF-8 BOM (`"\u{feff}{...}"`) parses cleanly.
- `apps/launcher/src-tauri/src/config.rs`: test `atomic_write_string` overwrites cleanly with zero leftover `.tmp` file.

- [ ] **Step 2: Run tests to verify RED**

Run:
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1 -ExtraPaths @("assets/test.nif")
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
```
Expected: `verify-legal.ps1` exits `0` (misses `.nif`), `cargo test` FAILS on new assertions.

- [ ] **Step 3: Implement all C++, Rust, Tauri CSP, and `verify-legal.ps1` hardening fixes**

Specific pinned values:
- `core/CMakeLists.txt`:
  - `nlohmann_json`: `URL_HASH SHA256=d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d`
  - `Catch2`: `URL_HASH SHA256=c991b247a1a0d7bb9c39aa35faf0fe9e19764213f28ffba3109388e62ee0269c`
- `apps/launcher/src-tauri/tauri.conf.json`: `"csp": "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:"`.
- `apps/launcher/src-tauri/src/ipc/pipe_server.rs`: add `.reject_remote_clients(true)` on `ServerOptions::new()`.
- `apps/launcher/src-tauri/src/discovery/pe.rs`: read `VS_FIXEDFILEINFO` via `std::ptr::read_unaligned`.
- `apps/launcher/src-tauri/src/discovery/scanner.rs`: remove substring `"gog"`/`"epic"` path guesses; rely on registry/hints/store marker files (`goggame-1454587428.info`, `EOSSDK-Win32-Shipping.dll`, `steam_appid.txt`, `steam_api.dll`).
- `apps/launcher/src-tauri/src/commands.rs`: normalize path separators & trailing slashes in `add_custom_installation` / `remove_custom_installation`; require `BridgeConnectionState::Connected` in `ping_engine`.
- `tools/verify-legal.ps1`: use `git -c core.quotepath=false ls-files` and block `\.(esm|esp|bsa|bik|nif|dds|lip|egm|tri|ogg|mp3|wav)$` plus `FalloutNV\.exe$` and `FalloutNVLauncher\.exe$`.

- [ ] **Step 4: Run full C++, Rust, and legal verification (GREEN)**

Run:
```powershell
$ErrorActionPreference = 'Stop'
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1 -ExtraPaths @("assets/test.nif")
# Above second call MUST exit 1!
```
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release -- /m
& $ctest --test-dir core/build -C Release --output-on-failure
cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check
```
Expected: All tests PASS, 0 warnings, `verify-legal.ps1` catches `.nif` with exit `1` and passes clean repo with exit `0`.

- [ ] **Step 5: Commit**

```powershell
git add tools/verify-legal.ps1 core/ apps/launcher/src-tauri/
git commit -m "fix(hardening): resolve all v0.1 deferred review minors across core, launcher, and legal guard"
```

---

### Task 2: C++20 `x86` Runtime Config (`molo.config.json`) in `MoLo.Core.dll`

**Files:**
- Create: `core/include/molo/core_config.hpp`
- Create: `core/src/core_config.cpp`
- Create: `core/tests/test_core_config.cpp`
- Modify: `core/CMakeLists.txt`
- Modify: `core/include/molo/module.hpp`, `core/src/module_host.cpp`
- Modify: `core/include/molo/session_handshake.hpp`, `core/src/session_handshake.cpp`
- Modify: `core/src/core_runtime.cpp`

**Interfaces:**
- Consumes: `molo::Result<T>`, `molo::ModuleHost`, `molo::SessionHandshake`.
- Produces:
  - `molo::LogLevel` enum (`Debug = 0, Info = 1, Warn = 2, Error = 3`) + `ParseLogLevel(std::string_view) -> LogLevel`
  - `molo::CoreConfig { LogLevel min_log_level = LogLevel::Info; std::unordered_map<std::string, bool> module_enabled; }`
  - `molo::ParseCoreConfig(std::string_view json_utf8) -> Result<CoreConfig>`
  - `molo::CoreConfig::IsModuleEnabled(std::string_view id, bool default_enabled) const -> bool`
  - `molo::ModuleHost::AttachAll(const CoreConfig& cfg)` (keeps default `AttachAll()` forwarding to `CoreConfig{}`)
  - `SessionHandshake::config_path` (optional string field read from `active-session.json` if `MOLO_CONFIG_PATH` env var is absent)

- [ ] **Step 1: Write failing Catch2 tests in `core/tests/test_core_config.cpp`**

Must pin Review Focus #3:
- Valid JSON `{"log_level":"debug","modules":{"CoreHeartbeat":false,"CustomMod":true}}` parses cleanly; `IsModuleEnabled("CoreHeartbeat", true) == false`, `IsModuleEnabled("Unknown", true) == true`.
- Malformed JSON returns `Result::Failure` without throwing; `CoreConfig{}` defaults to `LogLevel::Info`.
- `ModuleHost::AttachAll(cfg)` skips `OnAttach` for a module disabled in `cfg.modules` and marks its status `"disabled"`.

- [ ] **Step 2: Build and run `ctest` to confirm RED**

Run VS18 CMake build + `ctest` — expected FAIL.

- [ ] **Step 3: Implement `core_config.cpp`, extend `SessionHandshake`, `ModuleHost`, and `CoreRuntime`**

In `CoreRuntime::Run()`:
1. Resolve config path from `MOLO_CONFIG_PATH` env var or `SessionHandshake::config_path`.
2. Load & parse `molo.config.json` (on missing/invalid file, log a warning and use `CoreConfig{}`).
3. Apply `cfg.min_log_level` in `FileAndIpcLogger::Log(...)` so logs below threshold are filtered out cleanly.
4. Pass `cfg` to `module_host.AttachAll(cfg)`.

- [ ] **Step 4: Build all C++ targets and verify `ctest` 100% GREEN**

Run VS18 CMake build (all targets: `MoLo.Core.dll`, `molo-bootstrap-x86.exe`, `molo_core_tests`) + `ctest -C Release --output-on-failure`.
Expected: 100% PASS, 0 warnings under `/W4`.

- [ ] **Step 5: Commit**

```powershell
git add core/
git commit -m "feat(core): add molo.config.json runtime log level and module toggle support"
```

---

### Task 3: Rust Profile Manager & Runtime Config Plumbing (`apps/launcher/src-tauri/`)

**Files:**
- Create: `apps/launcher/src-tauri/src/profiles.rs`
- Modify: `apps/launcher/src-tauri/src/launcher/bootstrap.rs` (add optional `config_path: Option<String>` to `SessionHandshakeFile`, pass `MOLO_CONFIG_PATH` env var and optional `extra_args` to `molo-bootstrap-x86.exe` / `CoreRuntime`)
- Modify: `apps/launcher/src-tauri/src/commands.rs`
- Modify: `apps/launcher/src-tauri/src/lib.rs`

**Interfaces:**
- Consumes: `config::atomic_write_string` (Task 1), `molo.config.json` schema (Task 2).
- Produces (Tauri Commands):
  - `list_profiles() -> Result<ProfilesState, String>` (`{ active_profile_id: String, profiles: Vec<MoLoProfile> }`)
  - `create_profile(req: CreateProfileRequest) -> Result<MoLoProfile, String>`
  - `update_profile(req: UpdateProfileRequest) -> Result<MoLoProfile, String>`
  - `delete_profile(profile_id: String) -> Result<ProfilesState, String>`
  - `set_active_profile(profile_id: String) -> Result<ProfilesState, String>`
  - Updated `launch_game(installation_id: String, profile_id: Option<String>) -> Result<LaunchResult, String>` (writes `<data_dir>/profiles/<profile_id>/molo.config.json`, passes `MOLO_CONFIG_PATH`, updates `launch_count` + `last_launched_unix_ms`)

- [ ] **Step 1: Write failing unit tests in `apps/launcher/src-tauri/src/profiles.rs`**

Must pin Review Focus #4:
- First load on empty `data_dir` seeds default `"Стандартный"` profile (`log_level: "info"`, `modules: { "CoreHeartbeat": true }`).
- Create / clone / rename / update with Cyrillic profile name (`"Выживание (Хардкор)"`) persists atomically and reloads identically.
- Empty or whitespace-only name rejected with typed error.
- Deleting the last remaining profile rejected with typed error.
- Deleting the currently active profile when 2+ profiles exist succeeds and reassigns `active_profile_id` to a remaining profile.
- `write_profile_runtime_config(data_dir, profile)` writes valid JSON matching Task 2's `CoreConfig` schema.

- [ ] **Step 2: Run `cargo test` to verify RED**

Expected: FAIL.

- [ ] **Step 3: Implement `profiles.rs`, wire `MOLO_CONFIG_PATH` in `bootstrap.rs`, and expose commands in `commands.rs` + `lib.rs`**

- [ ] **Step 4: Run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt -- --check`**

Expected: 100% PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add apps/launcher/src-tauri/
git commit -m "feat(launcher): add isolated profile manager and per-profile molo.config.json plumbing"
```

---

### Task 4: Rust Safe Non-Destructive INI Editor & Read-Only Plugins Inspector

**Files:**
- Create: `apps/launcher/src-tauri/src/ini.rs`
- Create: `apps/launcher/src-tauri/src/discovery/plugins.rs`
- Modify: `apps/launcher/src-tauri/src/discovery/mod.rs`
- Modify: `apps/launcher/src-tauri/src/commands.rs`
- Modify: `apps/launcher/src-tauri/src/lib.rs`

**Interfaces:**
- Consumes: `discovery::scanner::resolve_documents_dir()`, `config::atomic_write_string` (Task 1).
- Produces (Tauri Commands):
  - `read_game_ini() -> Result<IniReadResponse, String>` (`{ ini_dir: String, fallout_ini_present: bool, fallout_prefs_present: bool, settings: GameIniSettings, backups: Vec<IniBackupInfo> }`)
  - `save_game_ini(settings: GameIniSettings) -> Result<IniReadResponse, String>` (creates automatic timestamped backup in `%LOCALAPPDATA%\MojaveWithLove\backups\ini\<ts>\` BEFORE modifying `<FOLDERID_Documents>\My Games\FalloutNV\Fallout.ini` and `FalloutPrefs.ini`; NEVER writes into the Steam/GOG/Epic game directory!)
  - `list_ini_backups() -> Result<Vec<IniBackupInfo>, String>`
  - `restore_ini_backup(backup_id: String) -> Result<IniReadResponse, String>`
  - `list_installation_plugins(installation_id: String) -> Result<Vec<PluginEntry>, String>` (`{ filename, size_bytes, is_master, is_active, is_pcr_lang, dlc_tag, load_order_index }`, read-only!)

- [ ] **Step 1: Write failing unit tests in `ini.rs` and `discovery/plugins.rs`**

Must pin Review Focus #1 & #2:
- `ini.rs`:
  - Preserves `;` comments, blank lines, unknown keys, section order, and CRLF line endings when updating `[Display] fDefaultWorldFOV`, `[Display] iSize W/H`, `[Controls] fForegroundMouseAccelBase`, `[General] SIntroMovie`, and appending a missing key to an existing or new section.
  - Handles UTF-8 BOM cleanly.
  - Missing `Fallout.ini` / `FalloutPrefs.ini` returns `fallout_ini_present = false` without panicking.
  - `save_game_ini_in_dir(...)` creates a backup before editing and `restore_ini_backup_in_dir(...)` restores original bytes verbatim.
- `discovery/plugins.rs`:
  - Cross-references fake `Data/` (`FalloutNV.esm`, `FalloutNV_lang.esp`, `DeadMoney.esm`, `CustomMod.esp`) with `plugins.txt` (case-insensitive, ignores `#` comment lines and blank lines), tagging `is_master`, `is_active`, `is_pcr_lang`, `dlc_tag`, and deterministic `load_order_index`.

- [ ] **Step 2: Run `cargo test` to verify RED**

Expected: FAIL.

- [ ] **Step 3: Implement `ini.rs`, `discovery/plugins.rs`, and register the 5 Tauri commands in `commands.rs` + `lib.rs`**

- [ ] **Step 4: Run `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt -- --check`**

Expected: 100% PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add apps/launcher/src-tauri/
git commit -m "feat(launcher): add backup-protected Fallout INI editor and read-only plugins inspector"
```

---

### Task 5: Frameless Desktop Shell, Headless Hooks & Decoupled Modern Theme Tokens (`apps/launcher/`)

**Files:**
- Modify: `apps/launcher/src-tauri/tauri.conf.json` (`"decorations": false`, `"width": 1180`, `"height": 740`)
- Modify: `apps/launcher/src-tauri/capabilities/default.json` (add `core:window:allow-minimize`, `core:window:allow-toggle-maximize`, `core:window:allow-close`, `core:window:allow-start-dragging`)
- Modify: `apps/launcher/src/api/tauri.ts` (typed wrappers for profiles, social profile, INI, backups, plugins, window minimize/maximize/close)
- Modify: `apps/launcher/src/i18n/ru.ts` (complete Russian dictionary for all 6 views + Global Chat dock — zero Russian strings left outside `ru.ts`!)
- Modify: `apps/launcher/src/hooks/useMoLoBridge.ts` (track last 10 Ping RTT samples + avg/min/max + clear logs + `launchSelected(profileId)` + zero hardcoded Russian strings)
- Create: `apps/launcher/src/hooks/useProfiles.ts`
- Create: `apps/launcher/src/hooks/useIniSettings.ts`
- Create: `apps/launcher/src/hooks/usePlugins.ts`
- Create: `apps/launcher/src/hooks/useSocialPreview.ts` (offline-only `seq`-cursor chat preview + persisted `callsign`/`share_game_activity` + live local status derived from `useMoLoBridge`, zero network calls/timers)
- Create: `apps/launcher/src/styles/theme.css` (clean modern understated human-crafted dark theme — anti-AI-slop, semantic CSS variables ready to swap via `poehali.dev`)

**Interfaces:**
- Consumes: All Rust commands from Tasks 1, 3, 4.
- Produces: Clean typed headless hooks (`useMoLoBridge`, `useProfiles`, `useIniSettings`, `usePlugins`, `useSocialPreview`) and `theme.css` consumed by Task 6 views.

- [ ] **Step 1: Update Tauri window config & capabilities and verify Rust builds cleanly**

Run: `cargo check --manifest-path apps/launcher/src-tauri/Cargo.toml`
Expected: Exit `0`.

- [ ] **Step 2: Implement typed API wrappers, complete `src/i18n/ru.ts`, headless hooks, and `src/styles/theme.css`**

Ensure zero `any`, `strict: true`, `noUncheckedIndexedAccess: true`, `.catch(() => {})` on clipboard calls, and proper `useEffect` cleanup for timers/listeners.

- [ ] **Step 3: Run TypeScript typecheck**

Run: `npm --prefix apps/launcher run typecheck`
Expected: Exit `0`, 0 errors.

- [ ] **Step 4: Commit**

```powershell
git add apps/launcher/
git commit -m "feat(ui): configure frameless window shell, headless domain hooks, and 2016-era utility theme"
```

---

### Task 6: 6-View Modern Desktop UI, Offline «Сообщники» & Global Chat Dock + Full Vitest Coverage

**Files:**
- Create: `apps/launcher/src/components/TitleBar.tsx`
- Create: `apps/launcher/src/components/Sidebar.tsx`
- Create: `apps/launcher/src/components/GlobalChatDock.tsx`
- Create: `apps/launcher/src/views/HomeView.tsx`
- Create: `apps/launcher/src/views/ProfilesView.tsx`
- Create: `apps/launcher/src/views/IniSettingsView.tsx`
- Create: `apps/launcher/src/views/PluginsView.tsx`
- Create: `apps/launcher/src/views/CompanionsView.tsx`
- Create: `apps/launcher/src/views/DiagnosticsView.tsx`
- Modify: `apps/launcher/src/App.tsx`, `apps/launcher/src/main.tsx`
- Modify: `apps/launcher/src/__tests__/App.test.tsx`
- Create: `apps/launcher/src/__tests__/Views.test.tsx`

**Interfaces:**
- Consumes: Headless hooks & `src/i18n/ru.ts` & `src/styles/theme.css` (Task 5).
- Produces: Complete 6-view frameless modern desktop app + toggleable Global Chat dock ready for standalone use and future `poehali.dev` restyling.

- [ ] **Step 1: Write failing Vitest tests in `src/__tests__/Views.test.tsx`**

Must pin Review Focus #5 and all new views:
- Switching across all 6 sidebar views (`Главная` → `Профили` → `Настройки игры` → `Плагины и данные` → `Сообщники` → `Диагностика и логи`) while `bridge:hello` + `bridge:heartbeat` + `bridge:log` arrive preserves live PID, Heartbeat count, and log entries without dropping state!
- `ProfilesView`: renders active profile, creates a new profile with Cyrillic name, toggles `CoreHeartbeat` / log level, disables delete when only 1 profile exists.
- `IniSettingsView`: displays current resolution/FOV/mouse-accel/skip-intro toggles, saves settings, lists backups, and triggers restore.
- `PluginsView`: renders dense table with `FalloutNV.esm`, `FalloutNV_lang.esp`, active/inactive badges, plus custom installation removal button (`removeCustomInstallation`).
- `CompanionsView` + `GlobalChatDock`: saves callsign, reflects live local status (`В лаунчере` → `В Мохаве · Steam PCR · PID 7744`), shows honest offline status without fake bots, and posts local preview messages with monotonic `seq` cursor and 280-char limit.
- `DiagnosticsView`: search filter + level filter + auto-scroll toggle + clear logs + Ping RTT average display.

- [ ] **Step 2: Run `npm --prefix apps/launcher test` to verify RED**

Expected: FAIL.

- [ ] **Step 3: Implement `TitleBar`, `Sidebar`, all 5 views, and wire `App.tsx` + `main.tsx`**

Design rules:
- Crisp 2015–2018 desktop utility ergonomics (compact rows, 1px borders, clear section dividers, monospace tabular data, zero bloated padding or decorative AI-slop cards).
- Cleanly remove obsolete unused components from `v0.1` if fully superseded (or reuse `DiagnosticsGrid`/`LogConsole` inside the new views with zero dead code).

- [ ] **Step 4: Run `typecheck`, `test`, and `build` (GREEN)**

Run:
```powershell
npm --prefix apps/launcher run typecheck
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
npm --prefix apps/launcher test
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
npm --prefix apps/launcher run build
```
Expected: 0 TS errors, 100% Vitest pass, clean `apps/launcher/dist/`.

- [ ] **Step 5: Commit**

```powershell
git add apps/launcher/
git commit -m "feat(ui): implement 5-view engineer utility launcher with profiles, INI editor, plugins, and diagnostics"
```

---

### Task 7: End-to-End `v0.2` Build, Live Steam PCR Config Plumbing Smoke Test & Handoff

**Files:**
- Create: `tools/build.ps1` (canonical build script supporting `v0.2+` and verifying NO `rustc-cfg=dev` in release output!)
- Modify: `tools/build-v01.ps1` (delegate cleanly to `tools/build.ps1` for backwards compatibility)
- Modify: `apps/launcher/src-tauri/tests/live_pcr_smoke.rs` (extend live smoke test to ALSO pass a real `molo.config.json` via `MOLO_CONFIG_PATH`, verify `CoreHello` + `Ping`→`Pong` + `Heartbeat`, verify 0 files changed in Steam PCR folder)
- Modify: `docs/HANDOFF.md` & `GEMINI.md`

- [ ] **Step 1: Write `tools/build.ps1` (including automatic `NO_CFG_DEV` assertion) and update `live_pcr_smoke.rs`**

- [ ] **Step 2: Run `tools/build.ps1` end-to-end**

Run:
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/build.ps1
```
Expected: Exit `0`, `LEGAL CHECK PASSED`, `ctest` 100% pass, Vitest 100% pass, Rust `cargo test` + `clippy -D warnings` + `fmt --check` pass, `molo-launcher.exe` built with `--features tauri/custom-protocol` and `VERIFIED_NO_CFG_DEV`.

- [ ] **Step 3: Run live non-destructive Steam PCR smoke test**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml --test live_pcr_smoke -- --ignored --nocapture
```
Expected: `LIVE STEAM PCR SMOKE PASSED: 601 files unchanged`, `CoreHello` + `Ping`→`Pong` + `Heartbeat` + `molo.config.json` honored, zero leftover `FalloutNV.exe` process.

- [ ] **Step 4: Update `docs/HANDOFF.md` and `GEMINI.md`, run `verify-legal.ps1`, and commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add tools/ apps/launcher/src-tauri/tests/live_pcr_smoke.rs docs/HANDOFF.md GEMINI.md
git commit -m "chore(build): add v0.2 build verification, live config plumbing smoke test, and handoff state"
```

- [ ] **Step 5: Run whole-branch code review (`research` subagent on `pro`), fix any Critical/Important in one TDD pass, and present the 3 branch-finish options to Мишута.**
