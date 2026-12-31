# Fallout: New Vegas `#MojaveWithLove` (`MoLo`) — Platform Architecture & `v0.1` Foundation Design

**Date:** 2026-12-31
**Status:** Ready for User Approval (Builder Review Passed)
**Repository:** `https://github.com/IAmYourPlayboy/Fallout_New_Vegas_MojaveWithLove_MoLo`

---

## 1. Intent & Vision

`#MojaveWithLove` (`MoLo`) is a high-craft, legally clean, standalone companion platform and runtime engine enhancement framework for *Fallout: New Vegas*.

The goal is to elevate *Fallout: New Vegas* toward AAA polish (inspired by *Fallout: New Vegas Extended Edition*, the atmospheric visual beauty and smooth performance of *Mad Max*, PlayStation-grade first-person animation/facial craft, and original meta-systems like a visual Scenario Branching Tree and modular vehicles) while remaining **100% legal, non-destructive, and universally compatible** across every legitimate PC release of the game.

`v0.1` builds the rock-solid **Foundation Platform** — the external desktop application (`MoLo Launcher`), the universal multi-edition detector & diagnostics engine, the non-destructive game bootstrapper, the native 32-bit C++20 runtime core (`MoLo.Core.dll`), the live `App ↔ Engine` IPC bridge, and the modular subsystem seams that all subsequent flagship pillars will plug into cleanly without architectural rewrites.

---

## 2. Hard Legal Guardrails, Goals, Non-Goals & Anti-Goals

### 2.1 Non-Negotiable Legal & Copyright Guardrails
1. **Zero Bethesda/Obsidian/ZeniMax Assets or Binaries:** Not a single byte of copyrighted game files (`FalloutNV.exe`, `FalloutNV.esm`, `FalloutNV_lang.esp`, DLC `.esm`s, `.bsa` archives, vanilla textures, meshes, voices, or music) may EVER be committed to Git, stored in build artifacts, or redistributed in releases.
2. **Add-On Only:** `MoLo` strictly requires a legitimate, user-owned PC copy of *Fallout: New Vegas* already installed on disk. It reads game metadata and injects our original code at runtime in memory; it never ships modified copies of `FalloutNV.exe`.
3. **Clean Third-Party Licensing:** Any third-party library bundled in code must have an explicit permissive/compatible open-source license (`MIT`, `Apache-2.0`, `BSD`, `Zlib`, `MPL-2.0`) documented in `THIRD_PARTY_NOTICES.md`. Unlicensed third-party Nexus mods or assets are never bundled in the repository.

### 2.2 Goals (`v0.1` Foundation)
- **Universal Edition Support:** Equal first-class detection, diagnostics, and launch support for all PC editions:
  - Steam PCR / Eastern (`enplczru`, AppID `22490`) — verified baseline on dev machine (`FalloutNV.exe` 1.4.0.525, SHA-256 `40D5A7C967A1EC5DF1DC19C25F8DF3CA74480AA95E8755171567F1129A3001FA`)
  - Steam Worldwide (`22380`)
  - GOG (`Fallout: New Vegas Ultimate Edition`)
  - Epic Games Store
- **Any DLC & Language Combination:** Must operate cleanly on a bare base-game install with zero DLCs (e.g., `FalloutNV.esm` + `FalloutNV_lang.esp` only) as well as full Ultimate Edition installs.
- **Non-Destructive Launch:** Launch the game with `MoLo.Core.dll` loaded in-process without permanently modifying files inside the user's Steam/GOG/Epic directory.
- **Verified Live Bridge:** Bidirectional Windows Named Pipe IPC (`App ↔ Engine`) proving `MoLo.Core.dll` is alive inside `FalloutNV.exe`, reporting edition/capabilities/heartbeat, streaming structured logs, and answering an interactive `Ping`/`Pong` from the launcher UI.
- **Future-Proof Module Seams:** Define clean, versioned C++ runtime interfaces (`IMoLoModule` + stubbed render/dialogue/animation/vehicle/save-graph bridges) so flagship features plug in cleanly in Milestones 1–5.
- **Multi-Account AI Engineering Discipline:** Establish strict coding standards, quality gates, and repo-resident context (`GEMINI.md`, `docs/HANDOFF.md`) so development can seamlessly rotate across multiple Google AI Pro accounts without losing context or burning quota on re-explanation.

### 2.3 Non-Goals for `v0.1`
- No atmospheric shaders / DXVK / NVR visual pipeline yet (Milestone 2).
- No Courier voice playback, procedural 1st-person animations, or FaceGen morph engine yet (Milestone 3).
- No drivable vehicles yet (Milestone 4).
- No Scenario Branching Tree UI, Dear ImGui Creative Mode, World Sync backend, or `.esp` bugfix/translation/weight patches yet (Milestones 1 & 5).
- No multiplayer networking (explicitly deferred; incompatible with solo core scope unless bridged later with NV:MP).

### 2.4 Anti-Goals
- **Never hardcode single-version `FalloutNV.exe` memory addresses.** Every runtime hook must resolve through the signature/pattern scanner or `xNVSE` abstraction layer.
- **Never hard-depend on DLC `.esm` files** in the core launcher or `MoLo.Core.dll`.
- **Never silently corrupt the game installation** or scatter `MoLo` data files into `steamapps\common\...`.
- **Never build a monolithic DLL** where UI, rendering, audio, physics, and save management share global mutable state without interfaces.

---

## 3. Platform Roadmap (Multi-Milestone Decomposition)

`#MojaveWithLove` is a multi-milestone platform. Each major pillar receives its own focused design spec and implementation plan on top of `v0.1`:

| Milestone | Scope | Core Technical Seam Used |
| :--- | :--- | :--- |
| **M0 (`v0.1` — This Spec)** | **Foundation Platform:** Tauri/Rust Launcher, Universal Edition Detector, Clean Loader, C++20 `x86` `MoLo.Core.dll`, Named Pipe IPC, Module Host, Coding Standards | Base `IMoLoModule`, `PatternScanner`, `IpcClient` |
| **M1: Stability, QoL & Data** | DXVK/Borderless `Alt+Tab`, unused `V.A.T.S.` AP fix, exit autosave, Pip-Boy `X` fix, custom map markers, modular bugfix/weight/localization pipeline (supporting PCR `FalloutNV_lang.esp` & EN) | `IGameEventBus`, external `xNVSE`/data patch pipeline |
| **M2: Atmospheric Visual Engine ("Mad Max Horizon")** | D3D9/DXVK shader hook fed live Gamebryo camera/sun/depth/weather state from `MoLo.Core.dll`: physically-based Rayleigh/Mie atmospheric scattering, golden horizon fade, volumetric sun shafts, optimized distant LODs at high FPS | `IRenderBridge` (`Present`/`EndScene`/Depth/Sun hooks) |
| **M3: Voice, AAA 1st-Person Anim & Next-Gen Facial Engine** | Courier voice dialogue intercept & audio choreography; `kNVSE` + procedural spring-damper 1st-person transitions & true body rig; `NiGeomMorpherController` / FaceGen runtime morph & eye-saccade/emotion curve engine | `IAudioDialogueBridge`, `IAnimFaceBridge` |
| **M4: Modular Vehicle Subsystem** | Wheel raycast suspension, Ackermann steering, Havok integration, 1st/3rd person driving camera, pluggable JSON + `.nif` car variants | `IVehicleBridge` |
| **M5: Meta-Systems & Community API** | Visual **Scenario Branching Tree** (automated story-node save snapshots + JSON DAG), **Dear ImGui Creative Mode**, async **World/Progress Sync**, public JSON/C++ plugin SDK | `ISaveGraphBridge`, `IOverlayBridge`, Launcher Plugin API |
| **M6+: Content Expansions** | Witcher-style ambient NPC interactions, playable alternate-POV DLCs (Mr. House, etc.) | Built atop M1–M5 |

---

## 4. Approaches Considered & Chosen Stack

Three architectural stacks were evaluated against the user's Windows dev environment (Visual Studio 2022/18 MSVC, Rust `1.99.1`, .NET `9.0`, Node `24.19`) and quality goals:

| Approach | Summary | Trade-offs | Decision |
| :--- | :--- | :--- | :--- |
| **1. `Tauri v2` (`Rust` + `React/TS`) + `C++20 x86` Core DLL** | Lightweight native desktop app (~10 MB) with Rust backend for OS/Win32/discovery/IPC + React/TS UI for AAA launcher & future Scenario Tree canvas + native 32-bit C++20 DLL inside `FalloutNV.exe`. | 3 languages in monorepo (mitigated by strict shared JSON schemas in `shared/schemas/`). Best balance of native Windows reliability, tiny footprint, and rich visual UI. | **Selected** |
| **2. `.NET 9` (`C#` + `Avalonia`) + `C++20 x86` Core DLL** | C# desktop app (strong Windows/Mutagen `.esp` ecosystem) + C++20 DLL. | Larger self-contained runtime distribution; custom animated node graphs (Scenario Tree) are slower to craft than in web canvas/SVG. | Rejected |
| **3. Pure `C++20` (`Dear ImGui` or `Qt`) + `C++20 x86` Core DLL** | Single-language CMake monorepo. | `ImGui` launcher looks like a debug utility; `Qt` adds heavy build/licensing complexity on Windows. | Rejected |

---

## 5. Detailed Design of `v0.1` Foundation

### 5.1 Monorepo Structure

```text
MojaveWithLove/
├── GEMINI.md                         # Single source of truth for AI agents (8-account rotation)
├── THIRD_PARTY_NOTICES.md            # Open-source dependency attributions
├── .gitignore                        # Strict legal guard: blocks .esm/.esp/.bsa/.exe/.nif/.dds
├── apps/
│   └── launcher/                     # Tauri v2 desktop app
│       ├── src/                      # React 19 + TypeScript (strict) + Vite UI
│       └── src-tauri/                # Rust backend (discovery, diagnostics, process launcher, IPC server)
├── core/                             # C++20 x86 (32-bit Win32) runtime engine library -> MoLo.Core.dll
│   ├── CMakeLists.txt
│   ├── include/molo/                 # Public core & module interfaces (IMoLoModule, bridges, schemas)
│   ├── src/
│   │   ├── dllmain.cpp               # Safe entrypoint + xNVSE optional exports
│   │   ├── core_runtime.cpp          # Lifecycle, SEH crash guard, config loader
│   │   ├── memory/                   # PE inspector + IDA-style signature/pattern scanner
│   │   ├── ipc/                      # Windows Named Pipe client (length-prefixed JSON)
│   │   └── modules/                  # Module registry + built-in CoreHeartbeatModule
│   └── tests/                        # C++ unit tests (pattern scanner, IPC framing, PE utils)
├── shared/
│   └── schemas/                      # Versioned IPC JSON contracts (ipc-v1.schema.json)
├── tools/                            # Build/verify scripts & future data/localization automation
└── docs/
    ├── HANDOFF.md                    # Session handoff log for seamless account switching
    ├── standards/                    # Detailed C++ / Rust / TS / Git coding standards
    └── superpowers/specs/            # Design specifications
```

### 5.2 Subsystem 1: Universal Game Discovery & Diagnostics (`apps/launcher/src-tauri/src/discovery/`)

Automatically locates all installed copies of *Fallout: New Vegas* on Windows without user configuration (plus a manual folder picker fallback):

1. **Discovery Sources (deduplicated by canonical lowercase path):**
   - Windows Registry: `HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\FalloutNV` (`installed path`) and 64-bit view fallback.
   - Steam: `HKCU\Software\Valve\Steam` (`SteamPath`) → parse `steamapps/libraryfolders.vdf` → check every library for `appmanifest_22490.acf` (PCR) and `appmanifest_22380.acf` (WW).
   - GOG Galaxy: `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\1454587428` (`path`).
   - Epic Games: scan `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` for *Fallout: New Vegas* `InstallLocation`.
   - User-added custom paths persisted in `%LOCALAPPDATA%\MojaveWithLove\config.json`.

2. **Installation Passport (`GameInstallation` struct):**
   For each discovered folder containing `FalloutNV.exe`:
   - `id`: deterministic hash of canonical path
   - `edition`: `SteamPCR` | `SteamWW` | `GOG` | `Epic` | `Unknown` (resolved via `steam_appid.txt`, known SHA-256 fingerprint table, folder/store metadata, and PE characteristics)
   - `steam_app_id`: `Option<u32>` (`22490`, `22380`, or `None`)
   - `install_path`, `exe_path`
   - `exe_version`: parsed from Win32 `GetFileVersionInfoW` (e.g., `1.4.0.525`)
   - `exe_size_bytes`: `u64`
   - `exe_sha256`: lowercase hex string
   - `is_laa_4gb`: boolean parsed directly from the PE header (`IMAGE_FILE_HEADER.Characteristics & 0x0020`) — read-only inspection, never alters the exe
   - `xnvse`: `{ installed: bool, loader_present: bool, version: Option<String> }`
   - `capabilities`:
     - `has_base_esm`: `FalloutNV.esm` present
     - `has_pcr_lang_esp`: `FalloutNV_lang.esp` present
     - `dlcs`: detected subset of `[DeadMoney, HonestHearts, OldWorldBlues, LonesomeRoad, GunRunnersArsenal, CouriersStash]`
     - `all_plugins`: list of discovered `.esm`/`.esp` filenames in `Data/`
   - `health_checks`: list of typed diagnostics (`Ok`, `Warning`, `Error`) — e.g.:
     - Missing `Documents\My Games\FalloutNV\Fallout.ini` → advise running vanilla launcher once
     - `is_laa_4gb == false` → informational warning (2GB RAM ceiling; `v0.1` still launches fine, needed for heavy M2 graphics)
     - Unknown `exe_sha256` → warning that signature scanning will run in generic mode

### 5.3 Subsystem 2: Non-Destructive Clean Launch & DLL Bootstrap (`apps/launcher/src-tauri/src/launcher/`)

1. **Profile & Runtime Directory (`%LOCALAPPDATA%\MojaveWithLove\`):**
   - `config.json` — launcher settings & selected installation
   - `runtime\MoLo.Core.dll` — shipped alongside the launcher (or located next to launcher exe in dev/release builds)
   - `logs\launcher.log`, `logs\molo-core.log`
   - `dumps\` — SEH crash minidumps if a `MoLo` module ever faults
   - **Zero files are written into the user's Steam/GOG/Epic game folder during `v0.1`.**

2. **Bootstrap Sequence (SteamStub-Safe & Non-Destructive):**
   - Generate unique `session_id` (UUID v4) and start the Named Pipe IPC server at `\\.\pipe\MoLo_IPC_<session_id>` *before* spawning the game.
   - Write an ephemeral handshake file `%LOCALAPPDATA%\MojaveWithLove\runtime\active-session.json` (containing `session_id`, `pipe_name`, `edition`, `expected_exe_path`, `expires_at_unix_ms`) in addition to passing `MOLO_SESSION_ID`, `MOLO_PIPE_NAME`, `MOLO_DATA_DIR`, and `MOLO_EDITION` as environment variables. This guarantees `MoLo.Core.dll` can locate the IPC pipe even if a process restart strips inherited environment variables.
   - **Primary Launch Mode (Direct `CREATE_SUSPENDED`):** Used for GOG, Epic, LAA/4GB-patched executables, and Steam copies where `steam_appid.txt` is already present on disk (verified present out-of-the-box on Steam PCR `22490`). Sets `SteamAppId` env var for Steam editions, spawns `FalloutNV.exe` suspended via `molo-bootstrap-x86.exe`, injects `MoLo.Core.dll` via native 32-bit `LoadLibraryW`, and resumes the game.
   - **SteamStub Relaunch Fallback (Never Hooks DRM, Never Writes to Game Folder):** On unpatched Steam editions lacking `steam_appid.txt` (e.g., some clean `SteamWW 22380` installs) where SteamStub exits the directly spawned process and relaunches `FalloutNV.exe` via `Steam.exe`: `MoLo` **never patches or hooks SteamStub DRM** and **never writes `steam_appid.txt` into the game folder**. Instead, `molo-bootstrap-x86.exe` detects that `steam_appid.txt` is absent (or that the direct child exited within 5s with a Steam relaunch), triggers a clean Steam launch via `steam://rungameid/<appid>`, waits for the newly spawned `FalloutNV.exe` matching `expected_exe_path`, and attaches `MoLo.Core.dll` into it via `LoadLibraryW`; `MoLo.Core.dll` reads `active-session.json` to connect back to the Named Pipe.
   - **`xNVSE` Handling in `v0.1`:** In `v0.1`, `molo-bootstrap-x86.exe` launches `FalloutNV.exe` directly and does **not** chain-load `nvse_loader.exe` (keeping `v0.1` minimal and avoiding fragile two-stage loader interception). If the user's copy already auto-loads `xNVSE` (e.g., via 4GB Patch), `MoLo.Core.dll` detects `nvse_1_4.dll` in-process and reports `xnvse_active: true`; otherwise `Discovery` distinguishes `xnvse_installed` (files on disk) from `xnvse_active` (loaded in process). Automatic `xNVSE` chain-loading is explicitly scheduled for Milestone 1 when script-extender features are introduced.
   - Await `CoreHello` on the Named Pipe (timeout 25s, with actionable error reporting if the game exits early or the Steam client is offline/not running).

3. **Critical Engineering Detail (64-bit Launcher → 32-bit Game Injection):**
   - Because `MoLo Launcher` (Tauri/Rust) is a **64-bit (`x86_64`)** process and `FalloutNV.exe` is a **32-bit (`x86` / WOW64)** process, calling `GetProcAddress(kernel32, "LoadLibraryW")` inside the 64-bit launcher returns a **64-bit address** that would crash the 32-bit game!
   - **Mandated Solution:** Build a tiny, single-purpose **32-bit (`Win32`/`x86`) C++ helper binary `molo-bootstrap-x86.exe`** inside `core/` (compiled alongside `MoLo.Core.dll` with the exact same `x86` MSVC toolchain). The 64-bit Rust launcher spawns `molo-bootstrap-x86.exe` with the target game exe path, working directory, DLL path, and IPC pipe env vars; `molo-bootstrap-x86.exe` creates `FalloutNV.exe` suspended, resolves native 32-bit `kernel32!LoadLibraryW`, injects `MoLo.Core.dll`, resumes the game, prints the spawned `PID` to stdout, and exits cleanly.
   - This eliminates every WOW64 PEB-walking fragility and works identically across Windows 10 and Windows 11.

### 5.4 Subsystem 3: `MoLo.Core.dll` Runtime Engine (`core/`, C++20 `x86`)

1. **Dual Entry Compatibility:**
   - **Standalone Bootstrap (`DllMain`):** On `DLL_PROCESS_ATTACH`, calls `DisableThreadLibraryCalls` and spawns a single lightweight worker thread (`CoreRuntime::Start`) — **never performs I/O, IPC, or locking inside `DllMain`** (strict Windows loader-lock safety).
   - **Optional `xNVSE` Interop:** Exports `NVSEPlugin_Query` and `NVSEPlugin_Load` (guarded with an atomic `already_initialized` flag) so if a user later loads via `xNVSE`, `MoLo.Core.dll` attaches cleanly to `xNVSE` interfaces without double-initializing.

2. **Version-Agnostic Memory & Pattern Scanner (`core/memory/`):**
   - Inspects the host process module (`GetModuleHandleW(nullptr)`) to discover `.text` section bounds, PE `TimeDateStamp`, and `IMAGE_FILE_LARGE_ADDRESS_AWARE` bit.
   - Implements a fast, unit-tested **IDA-style byte pattern scanner** (e.g., `"55 8B EC 83 EC ??"`) with wildcard support and safe bounds checking.
   - All future game hooks (Milestones 1–5) register named signatures with optional per-edition fallbacks (`SteamPCR`, `SteamWW`, `GOG`, `Epic`) — zero raw hardcoded addresses in module logic.

3. **Modular Host, Linking Model & Extension Seams (`core/include/molo/`):**
   - **Linking Model (Explicit Decision):** All first-party platform milestones (**M0–M5**: Core, QoL, Atmospheric Renderer, Voice/Anim/Face, Vehicles, Scenario Tree, Creative Mode) are developed as isolated **C++20 static libraries** linked into the single `MoLo.Core.dll` binary (same compiler/CRT, safe idiomatic C++20 internal interfaces, zero DLL-boundary ABI fragility). External user-authored community plugins introduced in **M5** will load through a separate, explicitly versioned **pure C-ABI plugin facade (`molo_plugin_api.h` — `extern "C"`, explicit struct sizes/versions, `const char*`, explicit alloc/free)** layered on top of `MoLo.Core.dll`.
   - **`IMoLoModule` (Internal C++20 Interface for M0–M5 Static Modules):**
     ```cpp
     struct ModuleInfo {
         std::string id;
         std::string version;
         bool default_enabled;
     };
     class IMoLoModule {
     public:
         virtual ~IMoLoModule() = default;
         virtual ModuleInfo GetInfo() const = 0;
         virtual bool OnAttach(CoreContext& ctx) = 0;
         virtual void OnDetach() = 0;
     };
     ```
   - **`CoreContext` exposes stable internal service locators** for first-party static modules (with optional bridge pointers returning `nullptr` until implemented in their respective milestones):
     - `ILogger& Logger()` — structured file + IPC log sink
     - `IIpcClient& Ipc()` — send/subscribe JSON messages to Launcher
     - `IPatternScanner& Memory()` — edition-safe signature lookup
     - `const HostInfo& Host()` — detected edition, PID, SHA-256, LAA flag, `xnvse_active` status
     - **Reserved Optional Bridge Slots (Stub Interfaces in `v0.1`):** `IRenderBridge*`, `IAudioDialogueBridge*`, `IAnimFaceBridge*`, `IVehicleBridge*`, `ISaveGraphBridge*` — returning `nullptr` until registered by M2–M5 static modules.
   - **SEH Fault Isolation:** Every `OnAttach`/`OnDetach` call is wrapped in a Win32 SEH boundary (`__try`/`__except`) that logs the faulting module + exception code and writes a minidump to `%LOCALAPPDATA%\MojaveWithLove\dumps\` instead of leaving silent crashes.

4. **Built-in `v0.1` Module — `CoreHeartbeatModule`:**
   - Connects to the Launcher Named Pipe (`MOLO_PIPE_NAME`).
   - Sends `CoreHello` immediately upon attach.
   - Emits `Heartbeat` every `2000 ms` with uptime, PID, and active module list.
   - Responds to `Ping` messages from the Launcher with `Pong` (echoing `nonce` + core monotonic timestamp) to prove live round-trip communication.
   - Sends `CoreShutdown` on clean process exit.

### 5.5 IPC Protocol Contract (`shared/schemas/ipc-v1.schema.json`)

- **Transport:** Windows Named Pipe (`\\.\pipe\MoLo_IPC_<session_id>`), byte-stream mode, full duplex, single client per session.
- **Framing:** 4-byte little-endian unsigned length prefix (`uint32_t`, max payload 1 MiB) followed by UTF-8 JSON body.
- **Envelope:**
  ```json
  {
    "v": 1,
    "type": "CoreHello | Heartbeat | LogEvent | Ping | Pong | CoreShutdown",
    "ts_ms": 1735671600000,
    "payload": {}
  }
  ```
- **Message Payloads (`v1`):**
  - `CoreHello`: `{ pid, core_version, edition, exe_sha256, is_laa_4gb, xnvse_active, modules: [{ id, version, status }] }`
  - `Heartbeat`: `{ uptime_ms, active_modules }`
  - `LogEvent`: `{ level: "debug|info|warn|error", module, message }`
  - `Ping`: `{ nonce, sent_ts_ms }`
  - `Pong`: `{ nonce, sent_ts_ms, core_uptime_ms }`
  - `CoreShutdown`: `{ reason }`

### 5.6 `MoLo Launcher` UI (`v0.1`)

Focused, crisp Mojave-amber dark desktop interface with 3 panels:
1. **Game Installations & Diagnostics:**
   - Dropdown of all auto-discovered FNV copies + "Добавить папку вручную" button + "Пересканировать".
   - Diagnostics Grid showing: Edition badge (`Steam PCR · 22490` / `Steam WW · 22380` / `GOG` / `Epic`), Exe version & short SHA-256 (copyable), `4GB LAA` status pill, `xNVSE` status pill, discovered `.esm`/`.esp` & DLC pills, and Health Check alerts.
2. **Launch & Live Engine Bridge:**
   - Primary **"Запустить Fallout: New Vegas"** button (disabled while launching/running).
   - Live status indicator (`Не запущена` → `Запуск...` → `Подключено · PID XXXX` → `Отключено`).
   - Interactive **"Ping движок"** button showing live round-trip latency in ms (`Pong: 1.4 ms`) and Heartbeat counter.
   - Live scrolling log console fed directly by `LogEvent` messages from `MoLo.Core.dll` + button to open `%LOCALAPPDATA%\MojaveWithLove\logs`.
3. **Architecture & Modules Overview:**
   - Displays `CoreHeartbeat` (`v0.1 · Active`) and locked roadmap slots for upcoming milestones (`Atmospheric Renderer`, `Voice & Facial Engine`, `Vehicles`, `Scenario Tree`, `Creative Mode`) so the launcher reflects the platform's modular design from day one.

---

## 6. Coding Standards, Quality Gates & 8-Account AI Workflow

These rules will be materialized into `GEMINI.md` and `docs/standards/coding-standards.md` once this design is approved.

### 6.1 Language-Specific Standards
- **C++20 (`core/`):**
  - Target: `Win32` (`x86`), MSVC C++20 (`/W4 /permissive- /Zc:__cplusplus /EHsc`).
  - Strict RAII for all Win32 resources (`HANDLE`, `HMODULE`, pipes) — zero raw `new`/`delete` or leaked handles.
  - Zero blocking I/O, locks, or `LoadLibrary` calls inside `DllMain`.
  - Formatting enforced via `.clang-format` (Google/LLVM clean style, 4-space indent, 100-col limit).
  - Unit tests (`CTest` + `Catch2`) required for all non-game-dependent logic: pattern scanner, PE header parser, IPC length-prefixed framing, config loader.
- **Rust (`apps/launcher/src-tauri/`):**
  - Edition 2021+, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`.
  - Typed domain errors via `thiserror`; zero `.unwrap()` / `.expect()` in runtime code paths (tests only).
  - Unit tests required for Steam VDF parser, Epic/GOG manifest parsers, PE LAA reader, capability scanner, and IPC framing codec.
- **TypeScript & React (`apps/launcher/src/`):**
  - `"strict": true`, `noUncheckedIndexedAccess: true`, zero `any`.
  - Single typed API layer (`src/api/tauri.ts`) mirroring Rust commands and `shared/schemas/ipc-v1.schema.json`.
  - Clean separation: presentational components vs. state/IPC hooks.
- **Comments & Naming:**
  - All code identifiers and code comments in **English** (consistent with international open-source standards); UI copy localized (Russian primary in `v0.1`, structured via i18n dictionary so English toggles cleanly).
  - Comment *why* (invariants, Win32/Gamebryo quirks), never *what*.

### 6.2 Git & Repository Hygiene
- **Conventional Commits:** `feat(core): ...`, `feat(launcher): ...`, `fix(discovery): ...`, `docs(spec): ...`, `chore(ci): ...`.
- **Legal Pre-Commit / CI Guard:** `.gitignore` and a `tools/verify-legal.ps1` script reject any tracked file matching copyrighted game extensions (`.esm`, `.esp`, `.bsa`, `.bik`, `FalloutNV.exe`, etc.) or unexpected large binaries.
- **Verification Before Every Commit:** All Rust tests + Clippy, TypeScript typecheck, and C++ x86 build + CTest must pass before committing.

### 6.3 Multi-Account Google AI Pro Workflow (8 Accounts)
- **`GEMINI.md` (Repo Root):** Compact (~150 lines) always-fresh project bible: architecture map, legal rules, exact build/test commands, current milestone, and model-routing guide.
- **`docs/HANDOFF.md`:** Updated at the end of every milestone/session with: current commit, what works, next exact task, and known quirks. Switching from Account #1 to Account #2 takes <10 seconds with zero re-explaining.
- **Model Routing Discipline:**
  - `Orchestrator (Carbon)` / `Carbon` → architecture, C++ memory/injection/hooks, complex debugging, spec review.
  - `Neon (High)` → heavy Rust/C++/TS feature implementation & code review.
  - `Hydrogen` → boilerplate tests, schema sync, localization tables, mechanical refactors.

---

## 7. Left to the Builder

The following implementation details are intentionally left to the implementation plan / builder:
- Exact crate minor versions (`windows`, `serde`, `tokio`, `sha2`, `uuid`, `tauri`) and npm package versions.
- Exact C++ dependency wiring (`nlohmann/json`, `Catch2` via CMake `FetchContent`).
- Exact visual CSS palette values, icons, and layout polish (within the dark Mojave/amber aesthetic).
- Exact internal helper function/file splits inside each documented module.
- Exact `tools/verify-legal.ps1` implementation details.
