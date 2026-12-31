# Fallout: New Vegas `#MojaveWithLove` (`MoLo`) — `v0.2` Engineering Launcher Suite Design

**Date:** 2026-12-31
**Status:** Approved Scope (Ready for Implementation on Fresh Account / Session)
**Base Milestone:** Builds directly atop `v0.1` Foundation on `main` (`56ee218`)
**Repository:** `https://github.com/IAmYourPlayboy/Fallout_New_Vegas_MojaveWithLove_MoLo`

---

## 1. Intent & Aesthetic Direction

Before building heavy engine-level milestones (M1 QoL hooks, M2 Atmospheric Renderer, M3 Voice/Anim/Face, M4 Vehicles, M5 Scenario Tree), `v0.2` turns `molo-launcher.exe` into a genuinely capable, rock-solid **desktop engineering utility** that feels great to use every day — and prepares a clean visual seam for an external UI skinning pass later (the user plans to restyle visuals via `poehali.dev`).

### Visual & UX Philosophy ("Clean Modern Hand-Crafted Desktop Utility — Zero AI-Slop")
- **Vibe:** Clean, contemporary, human-crafted desktop software — NOT dated 2016 retro, and NOT generic neural-network neon/purple-cyan gradients, heavy glassmorphism blur soup, or decorative SaaS bloat.
- **Palette & Geometry:** Calm modern zinc/slate dark surfaces (`#111214`, `#17191c`, `#1e2025`), crisp `1px` hairline borders (`#2a2d34`), restrained warm amber primary accent (`#e5a034`) + semantic emerald (`#3fb950`) / crimson (`#ef5350`) status indicators, clean `6px–8px` radii, crisp sans-serif (`Segoe UI Variable` / `Inter` / `Segoe UI`) + monospace (`Cascadia Code` / `JetBrains Mono`) for hashes, logs, and telemetry.
- **Strict Decoupling for `poehali.dev` Skinning:** All business logic, Tauri invocations, IPC subscriptions, and state management MUST remain isolated in `src/api/tauri.ts` and headless hooks (`src/hooks/use*.ts`), while all styling tokens live in a single semantic stylesheet (`src/styles/theme.css`). Presentational view components receive plain typed props so the entire visual layer can later be swapped or restyled without touching Rust, C++, or state hooks.

---

## 2. Goals, Non-Goals & Hard Constraints

### 2.1 Non-Negotiable Rules (Inherited from `v0.1`)
- **Zero Bethesda Assets:** Never commit or bundle `.esm`, `.esp`, `.bsa`, `.bik`, `.nif`, `.dds`, `.lip`, `.egm`, `.tri`, `.ogg`, `.mp3`, `.wav`, `FalloutNV.exe`, or `FalloutNVLauncher.exe`. Enforced by `.gitignore` and strengthened `tools/verify-legal.ps1`.
- **Non-Destructive Game Directory:** ZERO files written into or modified inside the user's Steam/GOG/Epic FNV folder (`Fallout_default.ini` is NEVER touched!).
- **Universal Edition & Any-DLC Support:** Equal first-class behavior on `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, and `Epic`, from 0 DLCs (`FalloutNV.esm` + `FalloutNV_lang.esp`) to Ultimate Edition.
- **Russian Primary UI Copy:** Every user-visible string lives in `src/i18n/ru.ts`; all code identifiers and comments remain in English.

### 2.2 `v0.2` Goals
1. **Hardening & Zero Tech Debt (Close ALL `v0.1` Review Minors):** Eliminate every deferred minor across C++ `core/`, Rust `src-tauri/`, `tools/verify-legal.ps1`, and React/TS `src/`.
2. **Custom Frameless Desktop Shell & 6-View Navigation + Offline Social Seam:** Custom 38px native-feeling titlebar (`decorations: false` + drag region + Global Chat toggle + minimize/maximize/close) and fixed 210px left navigation rail switching cleanly between:
   - `Главная` (Overview & Quick Launch)
   - `Профили` (Isolated `MoLo` Profiles CRUD + Launch Config)
   - `Настройки игры` (Safe `Fallout.ini` / `FalloutPrefs.ini` Editor with automatic timestamped backup & 1-click restore)
   - `Плагины и данные` (Dense `.esm`/`.esp` table + `plugins.txt` active state + Installation Manager with custom folder removal)
   - `Сообщники` (Offline-ready presence & community hub: persisted `callsign` + `share_game_activity`, live local status synced with `MoLo.Core` bridge, honest offline state with zero fake bots and zero network sockets, plus integrated Global Chat panel)
   - `Диагностика и логи` (Full-height live log console with search/auto-scroll/clear, Ping RTT history stats, and `MoLo.Core` runtime module controls)
   - Plus a toggleable **Глобальный чат** dock (`GlobalChatDock.tsx`) accessible across views, backed by a `seq`-cursor local preview contract (`useSocialPreview.ts`) with ZERO network sockets/HTTP/WS dependencies in `v0.2`.
3. **Real Runtime Config Plumbing (`Launcher → MoLo.Core.dll`):** Per-profile `molo.config.json` (log level + per-module enabled map) passed to `MoLo.Core.dll` via `MOLO_CONFIG_PATH` env var + `active-session.json` and actually enforced inside `CoreRuntime` / `ModuleHost`!

### 2.3 Non-Goals for `v0.2`
- No in-game Direct3D/DXVK rendering hooks, shaders, `V.A.T.S.` hooks, or `xNVSE` script execution (Milestone 1 & 2).
- No `.esp` / `.esm` binary editing or mod downloading/installing from Nexus.
- No heavy custom illustrations, animated WebGL backgrounds, or decorative art (left to `poehali.dev` skinning pass later).

---

## 3. Detailed Subsystem Designs

### 3.1 `v0.1` Hardening Pass (Closing All Deferred Minors)
- **C++20 `core/`:**
  - Pin exact `URL_HASH SHA256=...` for `nlohmann_json` v3.11.3 (`d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d`) and `Catch2` v3.7.1 (`c991b247a1a0d7bb9c39aa35faf0fe9e19764213f28ffba3109388e62ee0269c`).
  - Rename `PeSummary::text_offset` → `text_rva` and guard `text_rva + text_size <= size_of_image` in `HostPatternScanner`.
  - Validate Win32 event handles in `NamedPipeClient`, reject `Connect()` while `reader_thread_.joinable()`, fast-fail on empty `Utf8ToWide`.
  - Validate `v == 1` on incoming messages in `CoreHeartbeatModule::HandleIncomingMessage`.
  - Check `GetEnvUtf8` `written == 0 || written >= needed`, propagate `BCryptHashData` errors via `Result<std::string>`, and log `active-session.json` validation failures once the logger initializes.
  - Strict CLI parsing and validated `wcstoul` (`--timeout-ms`) in `core/src/bootstrap/main.cpp`.
- **Rust `apps/launcher/src-tauri/`:**
  - Add `.reject_remote_clients(true)` on `ServerOptions` in `pipe_server.rs`.
  - Enforce schema bounds in `ipc/protocol.rs` (`pid >= 1`, 64-hex `exe_sha256`, allowed `level`/`status`/`edition` strings).
  - Use `std::ptr::read_unaligned` for `VS_FIXEDFILEINFO` in `discovery/pe.rs`.
  - Strip UTF-8 BOM (`\u{feff}`) in `discovery/vdf.rs` before parsing VDF/ACF/Epic JSON.
  - Resolve user `Documents` via Win32 `SHGetKnownFolderPath(FOLDERID_Documents)` (handles OneDrive redirection cleanly!), remove brittle path-substring `"gog"`/`"epic"` edition guesses, and cache discovered installations in `AppState` so `launch_game` reuses cached metadata instead of re-hashing every FNV install on each click.
  - Atomic file writes (`write .tmp` + `rename` / replace) for `config.json`, `profiles.json`, and `active-session.json`.
  - Normalize `/` and trailing slashes in `add_custom_installation`/`remove_custom_installation`; enforce `guard.state == Connected` inside `ping_engine`.
  - Configure restrictive CSP in `tauri.conf.json`: `"default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:"`.
- **Legal Guard (`tools/verify-legal.ps1`):**
  - Use `git -c core.quotepath=false ls-files` (handles Cyrillic paths cleanly) and block all copyrighted extensions listed in `.gitignore` (`.esm`, `.esp`, `.bsa`, `.bik`, `.nif`, `.dds`, `.lip`, `.egm`, `.tri`, `.ogg`, `.mp3`, `.wav`, `FalloutNV.exe`, `FalloutNVLauncher.exe`).

### 3.2 Isolated Profile Manager (`apps/launcher/src-tauri/src/profiles.rs`)
- Stored atomically at `%LOCALAPPDATA%\MojaveWithLove\profiles.json`.
- Auto-seeds a default `"Стандартный"` profile on first run if none exist.
- Data model (`MoLoProfile`):
  - `id: String` (UUID v4)
  - `name: String` (trimmed, 1–64 chars)
  - `installation_id: Option<String>` (bound FNV copy, or active selection)
  - `log_level: String` (`"debug" | "info" | "warn" | "error"`, default `"info"`)
  - `modules: BTreeMap<String, bool>` (e.g. `{ "CoreHeartbeat": true }`)
  - `extra_args: Vec<String>` (optional CLI flags passed to `FalloutNV.exe` when needed)
  - `launch_count: u64`, `last_launched_unix_ms: Option<u64>`
- Commands: `list_profiles`, `create_profile`, `update_profile`, `delete_profile` (cannot delete last remaining profile), `set_active_profile`.
- On `launch_game(installation_id, profile_id)`:
  - Writes `%LOCALAPPDATA%\MojaveWithLove\profiles\<profile_id>\molo.config.json` (`{ "log_level": ..., "modules": { ... } }`).
  - Passes `MOLO_CONFIG_PATH` via env var AND embeds `config_path` in `active-session.json`.
  - Increments `launch_count` and sets `last_launched_unix_ms` upon successful bootstrap.

### 3.3 `MoLo.Core.dll` Runtime Config Support (`core/include/molo/core_config.hpp`)
- Parses `molo.config.json` (if present & valid; falls back safely to defaults `{ log_level: "info", modules: {} }` on missing/malformed JSON while logging a warning).
- `FileAndIpcLogger` filters messages below configured `log_level` (`debug < info < warn < error`).
- `ModuleHost::AttachAll(const CoreConfig& cfg)` respects per-module overrides from `cfg.modules` (a module explicitly set to `false` stays `"disabled"` and does not execute `OnAttach`).

### 3.4 Safe Non-Destructive INI Editor (`apps/launcher/src-tauri/src/ini.rs`)
- Targets ONLY user INI files in `<FOLDERID_Documents>\My Games\FalloutNV\Fallout.ini` and `FalloutPrefs.ini` (NEVER the game install directory!).
- Line-preserving INI parser/serializer: preserves section order, comments (`;`), blank lines, and unknown keys untouched; updates existing keys in-place case-insensitively or appends cleanly to the target section.
- Before the first modification in a session (or if no backup exists), automatically creates a timestamped backup under `%LOCALAPPDATA%\MojaveWithLove\backups\ini\<timestamp>\` containing copies of both INI files.
- Structured settings DTO (`GameIniSettings`) mapped to canonical FNV keys:
  - `width: u32` (`[Display] iSize W` in `FalloutPrefs.ini`)
  - `height: u32` (`[Display] iSize H` in `FalloutPrefs.ini`)
  - `fullscreen: bool` (`[Display] bFull Screen` in `FalloutPrefs.ini`)
  - `vsync: bool` (`[Display] iPresentInterval` in `FalloutPrefs.ini`)
  - `world_fov: f32` (`[Display] fDefaultWorldFOV` in `Fallout.ini`)
  - `first_person_fov: f32` (`[Display] fDefault1stPersonFOV` in `Fallout.ini`)
  - `disable_mouse_accel: bool` (`[Controls] fForegroundMouseAccelBase=0`, `fForegroundMouseAccelTop=0`, `fForegroundMouseAccelFactor=0`, `fForegroundMouseBase=0` in `Fallout.ini`)
  - `skip_intro_video: bool` (`[General] SIntroMovie=` in `Fallout.ini`)
  - `background_audio: bool` (`[Audio] bPlayAudioInBackground` in `Fallout.ini`)
- Commands: `read_game_ini`, `save_game_ini`, `list_ini_backups`, `restore_ini_backup`.

### 3.5 Load Order / Plugins Inspector (`apps/launcher/src-tauri/src/discovery/plugins.rs`)
- Reads `%LOCALAPPDATA%\FalloutNV\plugins.txt` (if present) and cross-references with all `.esm` / `.esp` files in `<install_path>\Data\`.
- Returns structured `PluginEntry` rows (`filename`, `size_bytes`, `is_master`, `is_active`, `is_pcr_lang`, `dlc_tag`, `load_order_index`) — strictly read-only in `v0.2` (zero writes to `plugins.txt` or `Data/`).

### 3.6 Frameless Desktop Shell, 6-View UI & Offline Social Seam (`apps/launcher/src/`)
- `tauri.conf.json`: `"decorations": false`, `"width": 1180`, `"height": 740`, `"minWidth": 960`, `"minHeight": 620`.
- `capabilities/default.json`: add `core:window:allow-minimize`, `core:window:allow-toggle-maximize`, `core:window:allow-close`, `core:window:allow-start-dragging`.
- Local social identity persisted atomically inside `config.json` (`SocialProfileConfig { callsign: String, share_game_activity: bool }`, commands `get_social_profile` & `save_social_profile`, validated 2–24 chars).
- Zero network sockets, zero HTTP/WS crates, zero background timers, and zero fake bots in `v0.2`. The network relay architecture is reviewed separately by the Adversarial Network Architect (`docs/superpowers/specs/2027-01-01-adversarial-social-network-review.md`) for `v0.3`.
- Clean modular structure:
  - `src/styles/theme.css` — clean modern understated dark tokens (easy to replace wholesale with `poehali.dev` output).
  - `src/components/TitleBar.tsx` — custom frameless header (`data-tauri-drag-region`) + Global Chat dock toggle + window controls.
  - `src/components/Sidebar.tsx` — left nav rail (`Главная`, `Профили`, `Настройки игры`, `Плагины и данные`, `Сообщники`, `Диагностика и логи`) + live connection indicator footer.
  - `src/components/GlobalChatDock.tsx` — collapsible Global Chat drawer using monotonic `seq` cursor local preview buffer (280-char limit, clearable, honest offline badge).
  - `src/views/HomeView.tsx`, `ProfilesView.tsx`, `IniSettingsView.tsx`, `PluginsView.tsx`, `CompanionsView.tsx`, `DiagnosticsView.tsx`.
  - Headless hooks: `src/hooks/useMoLoBridge.ts`, `useProfiles.ts`, `useIniSettings.ts`, `usePlugins.ts`, `useSocialPreview.ts`.

---

## 4. Left to the Builder
- Exact Win32 `windows` crate feature addition (`Win32_UI_Shell` for `SHGetKnownFolderPath` + `FOLDERID_Documents` + `CoTaskMemFree`).
- Exact internal helper layout for `ini.rs` / `profiles.rs` and Vitest mocks for the 5 views.
- Exact `tools/build-v02.ps1` (or updating `tools/build-v01.ps1` → `tools/build.ps1` while keeping `build-v01.ps1` as a thin wrapper so existing scripts don't break).
