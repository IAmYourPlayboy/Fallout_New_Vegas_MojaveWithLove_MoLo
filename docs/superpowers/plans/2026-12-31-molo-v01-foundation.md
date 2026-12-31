# MoLo `v0.1` Foundation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build and verify the `v0.1` Foundation Platform of `#MojaveWithLove` (`MoLo`): a visually crafted Tauri v2 (Rust + React/TypeScript) desktop launcher that discovers and diagnoses any PC edition of *Fallout: New Vegas*, cleanly boots the game without altering the game folder via a 32-bit C++20 bootstrapper + `MoLo.Core.dll`, proves live `App ↔ Engine` IPC (`CoreHello`, `Heartbeat`, `Ping`/`Pong`, streaming logs), and establishes the repo's legal/coding/8-account AI workflow standards.

**Architecture:** A 64-bit Tauri v2 desktop app (`apps/launcher`) owns multi-edition discovery, PE/DLC diagnostics, profile storage (`%LOCALAPPDATA%\MojaveWithLove`), the Named Pipe IPC server, and the Mojave-styled UI. A 32-bit (`Win32`/`x86`) C++20 core (`core/`) builds two binaries: `molo-bootstrap-x86.exe` (spawns/attaches `FalloutNV.exe` cleanly with SteamStub fallback) and `MoLo.Core.dll` (edition-agnostic pattern scanner, SEH-guarded static module host with stubbed bridges for M1–M5, and `CoreHeartbeatModule`). Both sides share a length-prefixed UTF-8 JSON protocol defined in `shared/schemas/ipc-v1.schema.json`.

**Tech Stack:**
- Launcher Backend: Rust (`1.99.1`), Tauri v2, `windows`, `serde`/`serde_json`, `sha2`, `uuid`, `thiserror`, `tokio`
- Launcher UI: React 19, TypeScript (`strict: true`), Vite, Vitest
- Engine Runtime (`x86`): C++20, MSVC (`Visual Studio 18 2026` `-A Win32`), CMake (`4.3.1-msvc1`), `nlohmann/json`, `Catch2`
- Shell / Verification: Windows PowerShell 5.1, `ctest`, `cargo test`, `cargo clippy`, `npm test`

**Spec:** [docs/superpowers/specs/2026-12-31-molo-foundation-design.md](file:///d:/Projects/MojaveWithLove/docs/superpowers/specs/2026-12-31-molo-foundation-design.md)

## Global Constraints

- **Legal zero-tolerance:** ZERO bytes of Bethesda/Obsidian/ZeniMax files (`FalloutNV.exe`, `.esm`, `.esp`, `.bsa`, `.bik`, vanilla textures/meshes/audio) may ever be committed or bundled; every third-party dependency must have an explicit compatible open-source license in `THIRD_PARTY_NOTICES.md`.
- **Non-destructive game folder:** Zero files are written into or modified inside the user's Steam/GOG/Epic game directory during `v0.1`. All `MoLo` runtime state, configs, logs, and crash dumps live under `%LOCALAPPDATA%\MojaveWithLove\`.
- **Universal edition & DLC support:** First-class support for `SteamPCR` (`22490`), `SteamWW` (`22380`), `GOG`, and `Epic`, and for any DLC subset including zero DLCs (`FalloutNV.esm` + `FalloutNV_lang.esp` only). Zero hardcoded single-version `FalloutNV.exe` memory addresses.
- **SteamStub DRM purity:** Never patch or hook SteamStub DRM; never write `steam_appid.txt` into the game folder. Use direct `CREATE_SUSPENDED` launch when safe and `steam://rungameid/<appid>` + attach + `active-session.json` fallback otherwise.
- **C++20 `x86` rigor:** MSVC `Win32` (`/W4 /permissive- /Zc:__cplusplus /EHsc`), strict RAII for Win32 handles, zero blocking I/O/IPC/locks in `DllMain`, `clang-format` clean, static linking for first-party M0–M5 modules inside `MoLo.Core.dll`.
- **Rust & TS rigor:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, zero `.unwrap()`/`.expect()` in production Rust paths; TypeScript `"strict": true`, `noUncheckedIndexedAccess: true`, zero `any`.
- **Language & copy:** Code identifiers and comments in English; UI copy in Russian primary (isolated in `src/i18n/ru.ts` for clean localization).
- **Tooling path (verified on this machine):** C++ x86 builds MUST use Visual Studio 18 CMake at `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe` (and `ctest.exe` in the same folder) with `-G "Visual Studio 18 2026" -A Win32` (NOT Strawberry Perl's `cmake` on `PATH`).

## Review Focus

The five failure modes most likely to bite a real user that must be explicitly pinned by automated tests:

1. **Non-ASCII / Cyrillic paths and spaces** (e.g., `D:\Игры\Fallout New Vegas enplczru` or Cyrillic `%LOCALAPPDATA%`): UTF-8 ↔ UTF-16 path round-trips across Rust, `molo-bootstrap-x86.exe`, `active-session.json`, and `MoLo.Core.dll` must preserve paths without mojibake or `LoadLibraryW` failure. *(Pinned in Task 3 & Task 5 tests.)*
2. **Oversized, zero-length, or truncated IPC frames** (`len == 0`, `len > 1 MiB`, EOF mid-payload): both C++ and Rust framing codecs must reject invalid frames cleanly with typed errors and never allocate unbounded memory, panic, or hang. *(Pinned in Task 2 & Task 4 tests.)*
3. **Corrupt, truncated, or non-PE `FalloutNV.exe` / missing `Data` directory:** PE LAA/version reader and installation scanner must emit structured `HealthCheck::Error` entries instead of panicking. *(Pinned in Task 4 tests.)*
4. **Stale/expired or mismatched `active-session.json` during SteamStub fallback:** `MoLo.Core.dll` must ignore expired handshakes (`now > expires_at_unix_ms`) and sessions targeting a different exe path instead of hijacking an unrelated session pipe. *(Pinned in Task 3 tests.)*
5. **Double-launch races and early game exit before `CoreHello`:** Rust launch coordinator must reject concurrent launches with a typed `AlreadyRunning` error, abort cleanly when the game exits before handshake or times out (25s), remove `active-session.json`, and restore state to `Disconnected`/`Error`. *(Pinned in Task 5 tests.)*

---

## File Map

- Governance & Contracts: `.gitignore`, `.clang-format`, `THIRD_PARTY_NOTICES.md`, `GEMINI.md`, `docs/HANDOFF.md`, `docs/standards/coding-standards.md`, `shared/schemas/ipc-v1.schema.json`, `tools/verify-legal.ps1`, `tools/build-v01.ps1`
- C++20 `x86` Core (`core/`):
  - `core/CMakeLists.txt`
  - `core/include/molo/pattern_scanner.hpp`, `core/src/memory/pattern_scanner.cpp`
  - `core/include/molo/pe_inspector.hpp`, `core/src/memory/pe_inspector.cpp`
  - `core/include/molo/ipc_framing.hpp`, `core/src/ipc/ipc_framing.cpp`
  - `core/include/molo/bridges.hpp`, `core/include/molo/module.hpp`, `core/include/molo/session_handshake.hpp`
  - `core/src/session_handshake.cpp`, `core/src/ipc/pipe_client.cpp`, `core/src/modules/heartbeat_module.cpp`, `core/src/core_runtime.cpp`, `core/src/dllmain.cpp`
  - `core/src/bootstrap/main.cpp` (`molo-bootstrap-x86.exe`)
  - `core/tests/test_pattern_scanner.cpp`, `core/tests/test_pe_inspector.cpp`, `core/tests/test_ipc_framing.cpp`, `core/tests/test_session_handshake.cpp`, `core/tests/test_module_host.cpp`
- Rust Backend (`apps/launcher/src-tauri/`):
  - `Cargo.toml`, `tauri.conf.json`, `build.rs`, `capabilities/default.json`
  - `src/main.rs`, `src/lib.rs`, `src/error.rs`, `src/config.rs`
  - `src/discovery/mod.rs`, `src/discovery/pe.rs`, `src/discovery/vdf.rs`, `src/discovery/scanner.rs`
  - `src/ipc/mod.rs`, `src/ipc/protocol.rs`, `src/ipc/pipe_server.rs`
  - `src/launcher/mod.rs`, `src/launcher/bootstrap.rs`, `src/commands.rs`
- React/TypeScript UI (`apps/launcher/`):
  - `package.json`, `tsconfig.json`, `vite.config.ts`, `vitest.config.ts`, `index.html`
  - `src/main.tsx`, `src/App.tsx`, `src/api/tauri.ts`, `src/i18n/ru.ts`, `src/hooks/useMoLoBridge.ts`
  - `src/styles/mojave.css`
  - `src/components/TopBar.tsx`, `src/components/InstallationsPanel.tsx`, `src/components/DiagnosticsGrid.tsx`, `src/components/LaunchBridgePanel.tsx`, `src/components/LogConsole.tsx`, `src/components/ModulesDrawer.tsx`
  - `src/__tests__/App.test.tsx`

---

### Task 1: Repository Governance, Legal Guardrails, AI Workflow & Shared IPC Schema

**Files:**
- Create: `.gitignore`
- Create: `.clang-format`
- Create: `THIRD_PARTY_NOTICES.md`
- Create: `GEMINI.md`
- Create: `docs/HANDOFF.md`
- Create: `docs/standards/coding-standards.md`
- Create: `shared/schemas/ipc-v1.schema.json`
- Create: `tools/verify-legal.ps1`

**Interfaces:**
- Produces: `shared/schemas/ipc-v1.schema.json` (canonical v1 IPC envelope & payload contract consumed by Tasks 2, 3, 4, 5, 6); `tools/verify-legal.ps1` (exit 0 when clean, exit 1 with offending path list if any banned game asset/binary is tracked or staged).

- [ ] **Step 1: Write `.gitignore`, `.clang-format`, and `THIRD_PARTY_NOTICES.md`**

`.gitignore` must ignore build dirs (`core/build/`, `apps/launcher/dist/`, `apps/launcher/node_modules/`, `apps/launcher/src-tauri/target/`, `apps/launcher/src-tauri/resources/runtime/`) AND strictly block copyrighted game asset extensions (`*.esm`, `*.esp`, `*.bsa`, `*.bik`, `FalloutNV.exe`, `FalloutNVLauncher.exe`, `*.nif`, `*.dds`, `*.lip`, `*.egm`, `*.tri`, `*.ogg`, `*.mp3`, `*.wav`) with a comment noting custom future original assets will be explicitly allow-listed per directory.
`.clang-format`: LLVM-based, `IndentWidth: 4`, `ColumnLimit: 100`, `Standard: c++20`.
`THIRD_PARTY_NOTICES.md`: documents intended OSS licenses (`Tauri`, `React`, `Vite`, `nlohmann/json`, `Catch2`, `windows-rs`, `tokio`, `serde`, `sha2`, `uuid`, `thiserror`).

- [ ] **Step 2: Write `shared/schemas/ipc-v1.schema.json`**

Define JSON Schema (Draft 2020-12) for envelope `{ v: 1, type, ts_ms, payload }` and all 6 message types with exact field names from Spec §5.5:
- `CoreHello`: `{ pid, core_version, edition, exe_sha256, is_laa_4gb, xnvse_active, modules: [{ id, version, status }] }`
- `Heartbeat`: `{ uptime_ms, active_modules }`
- `LogEvent`: `{ level, module, message }`
- `Ping`: `{ nonce, sent_ts_ms }`
- `Pong`: `{ nonce, sent_ts_ms, core_uptime_ms }`
- `CoreShutdown`: `{ reason }`

- [ ] **Step 3: Write `GEMINI.md`, `docs/HANDOFF.md`, and `docs/standards/coding-standards.md`**

`GEMINI.md` (~120–150 lines) must capture: project vision, legal zero-tolerance rules, monorepo map, verified build/test commands (explicitly including the VS18 CMake full path `-G "Visual Studio 18 2026" -A Win32`), current milestone (`v0.1`), and the 8-account Google AI Pro model-routing & handoff protocol (`docs/HANDOFF.md`).
`docs/standards/coding-standards.md` codifies Spec §6.1–6.3 in full.
`docs/HANDOFF.md` records initial session state (`M0 / v0.1` starting).

- [ ] **Step 4: Write `tools/verify-legal.ps1` and test both pass & catch paths**

`tools/verify-legal.ps1` inspects `git ls-files` (tracked & staged files) and fails with exit code `1` if any path matches banned extensions (`\.(esm|esp|bsa|bik)$`, `FalloutNV\.exe$`, `FalloutNVLauncher\.exe$`) or exceeds `10 MiB`.

Run verification:
```powershell
powershell -ExecutionPolicy Bypass -File tools/verify-legal.ps1
```
Expected: Exit code `0` and output `LEGAL CHECK PASSED`.

Also verify the catch path in a temporary test (stage a dummy `test.esm`? Better: pass an optional `-ExtraPaths @("Data/FalloutNV.esm")` parameter to `verify-legal.ps1` specifically so the guard itself is unit-testable without polluting git!):
```powershell
powershell -ExecutionPolicy Bypass -File tools/verify-legal.ps1 -ExtraPaths @("Data/FalloutNV.esm")
```
Expected: Exit code `1` and error mentioning `Data/FalloutNV.esm`.

- [ ] **Step 5: Validate JSON schema syntax and commit**

Run:
```powershell
node -e "JSON.parse(require('fs').readFileSync('shared/schemas/ipc-v1.schema.json','utf8')); console.log('SCHEMA OK')"
git config user.name "IAmYourPlayboy"
git config user.email "IAmYourPlayboy@users.noreply.github.com"
git add .gitignore .clang-format THIRD_PARTY_NOTICES.md GEMINI.md docs/ shared/ tools/verify-legal.ps1
git commit -m "chore(repo): initialize governance, legal guardrails, specs, and ipc-v1 schema"
```
Expected: `SCHEMA OK` and clean commit on `main`.

---

### Task 2: C++20 `x86` Core — Pattern Scanner, PE Inspector & IPC Framing (`core/`)

**Files:**
- Create: `core/CMakeLists.txt`
- Create: `core/include/molo/pattern_scanner.hpp`
- Create: `core/src/memory/pattern_scanner.cpp`
- Create: `core/include/molo/pe_inspector.hpp`
- Create: `core/src/memory/pe_inspector.cpp`
- Create: `core/include/molo/ipc_framing.hpp`
- Create: `core/src/ipc/ipc_framing.cpp`
- Test: `core/tests/test_pattern_scanner.cpp`
- Test: `core/tests/test_pe_inspector.cpp`
- Test: `core/tests/test_ipc_framing.cpp`

**Interfaces:**
- Produces:
  - `molo::memory::ParsePattern(std::string_view ida_pattern) -> std::expected<BytePattern, std::string>` (or `std::optional` / `Result` if MSVC C++20 without C++23 `<expected>` — use a small `molo::Result<T>` struct `{ std::optional<T> value; std::string error; }` so it compiles cleanly under strict `/std:c++20`!)
  - `molo::memory::FindPattern(std::span<const uint8_t> haystack, const BytePattern& pattern) -> std::optional<size_t>`
  - `molo::memory::PeSummary { uint32_t timestamp; uint32_t size_of_image; bool is_laa_4gb; size_t text_offset; size_t text_size; }`
  - `molo::memory::InspectPeBuffer(std::span<const uint8_t> bytes) -> molo::Result<PeSummary>`
  - `molo::ipc::kMaxFrameBytes = 1024 * 1024` (1 MiB)
  - `molo::ipc::EncodeFrame(std::string_view json_utf8) -> molo::Result<std::vector<uint8_t>>`
  - `molo::ipc::DecodeFrameHeader(std::span<const uint8_t, 4> header) -> molo::Result<uint32_t>` (rejects `0` and `> kMaxFrameBytes`)
  - `molo::ipc::ReadFrameFromBuffer(std::span<const uint8_t> buf, size_t& consumed) -> molo::Result<std::string>`

- [ ] **Step 1: Set up `core/CMakeLists.txt` with `Win32` (`x86`) guard, `/W4 /permissive- /Zc:__cplusplus /EHsc`, `FetchContent` for `nlohmann_json` & `Catch2`, and static library `molo_core_lib` + test executable `molo_core_tests`**

Enforce `if(NOT CMAKE_SIZEOF_VOID_P EQUAL 4)` fatal error so nobody ever accidentally compiles `core/` as 64-bit!

- [ ] **Step 2: Write failing unit tests in `core/tests/test_pattern_scanner.cpp`, `test_pe_inspector.cpp`, `test_ipc_framing.cpp`**

Must include:
- `test_pattern_scanner.cpp`: exact match, wildcard `??` / `?`, not found, invalid hex token rejected, pattern longer than haystack returns `std::nullopt`.
- `test_pe_inspector.cpp`: synthetic valid minimal PE32 buffer with `IMAGE_FILE_LARGE_ADDRESS_AWARE` (`0x0020`) set vs cleared, `.text` section extracted; truncated buffer & bad `MZ`/`PE\0\0` signature return typed error (never crash).
- `test_ipc_framing.cpp` *(pins Review Focus #2)*: valid round-trip encode/decode, `length == 0` rejected, `length == kMaxFrameBytes + 1` rejected, truncated payload (`available < declared_len`) returns typed error without UB or huge allocation.

- [ ] **Step 3: Run CMake configure/build to verify tests fail before implementation**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release --target molo_core_tests
```
Expected: FAIL (missing implementation symbols/files).

- [ ] **Step 4: Implement `pattern_scanner`, `pe_inspector`, and `ipc_framing` in `core/src/`**

Keep every function pure and bounds-checked over `std::span<const uint8_t>` so unit tests run directly without touching game memory.

- [ ] **Step 5: Build and run `ctest` to verify all tests pass**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_core_tests
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: 100% PASS with zero warnings under `/W4`.

- [ ] **Step 6: Commit**

```powershell
git add core/
git commit -m "feat(core): add x86 pattern scanner, PE inspector, and IPC framing with Catch2 tests"
```

---

### Task 3: C++20 `x86` Core — Module Host, Extension Seams, `MoLo.Core.dll` & `molo-bootstrap-x86.exe`

**Files:**
- Create: `core/include/molo/bridges.hpp`
- Create: `core/include/molo/module.hpp`
- Create: `core/include/molo/session_handshake.hpp`
- Create: `core/src/session_handshake.cpp`
- Create: `core/src/ipc/pipe_client.cpp`
- Create: `core/src/modules/heartbeat_module.cpp`
- Create: `core/src/core_runtime.cpp`
- Create: `core/src/dllmain.cpp`
- Create: `core/src/bootstrap/main.cpp`
- Modify: `core/CMakeLists.txt` (add `MoLo.Core` shared DLL target + `molo-bootstrap-x86` executable target + new tests)
- Test: `core/tests/test_session_handshake.cpp`
- Test: `core/tests/test_module_host.cpp`

**Interfaces:**
- Consumes: `molo::memory::InspectPeBuffer`, `molo::memory::FindPattern`, `molo::ipc::EncodeFrame`, `molo::ipc::DecodeFrameHeader` (Task 2), `shared/schemas/ipc-v1.schema.json` (Task 1).
- Produces:
  - `core/build/Release/MoLo.Core.dll`: exports `NVSEPlugin_Query` & `NVSEPlugin_Load` (optional interop) + safe `DllMain` worker bootstrapper; reads `MOLO_PIPE_NAME`/`MOLO_SESSION_ID`/`MOLO_DATA_DIR`/`MOLO_EDITION` env vars or falls back to `%LOCALAPPDATA%\MojaveWithLove\runtime\active-session.json`; sends `CoreHello`, 2s `Heartbeat`, `LogEvent`, `Pong` (in reply to `Ping`), and `CoreShutdown`.
  - `core/build/Release/molo-bootstrap-x86.exe`: CLI contract:
    - Direct mode: `molo-bootstrap-x86.exe --mode direct --exe <utf8_path> --workdir <utf8_path> --dll <utf8_path> [--steam-appid <id>]` → spawns suspended, injects DLL via native 32-bit `LoadLibraryW`, resumes, prints JSON `{"ok":true,"pid":1234,"mode":"direct"}` to stdout, exits `0`.
    - Steam attach fallback mode: `molo-bootstrap-x86.exe --mode steam-attach --appid <id> --exe <utf8_path> --dll <utf8_path> --timeout-ms 25000` → triggers `ShellExecuteW("open", "steam://rungameid/<id>")`, polls running 32-bit processes for exact canonical `expected_exe_path`, injects DLL via `LoadLibraryW`, prints JSON `{"ok":true,"pid":1234,"mode":"steam-attach"}` to stdout, exits `0`.
    - On any failure prints `{"ok":false,"error":"..."}` to stdout and exits non-zero.

- [ ] **Step 1: Write failing tests `core/tests/test_session_handshake.cpp` and `core/tests/test_module_host.cpp`**

Must include:
- `test_session_handshake.cpp` *(pins Review Focus #1 & #4)*:
  - Valid JSON handshake parsed cleanly with Cyrillic/spaces path (`D:\Игры\Fallout New Vegas enplczru\FalloutNV.exe`) matching case-insensitively.
  - Expired handshake (`now_unix_ms > expires_at_unix_ms`) rejected with typed error.
  - Mismatched `expected_exe_path` rejected with typed error.
  - Malformed JSON rejected cleanly.
- `test_module_host.cpp`:
  - Registers mock `IMoLoModule`, verifies `OnAttach` called in order, `CoreContext` returns `nullptr` for unimplemented M2–M5 stub bridges (`IRenderBridge*`, `IAudioDialogueBridge*`, `IAnimFaceBridge*`, `IVehicleBridge*`, `ISaveGraphBridge*`), `OnDetach` called in reverse order.
  - SEH fault test: a module throwing a Win32 access violation inside `OnAttach` is caught by the SEH guard, marked `failed`, and does not crash the test process.

- [ ] **Step 2: Run build to confirm tests fail**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_core_tests
```
Expected: FAIL.

- [ ] **Step 3: Implement `bridges.hpp`, `module.hpp`, `session_handshake`, `pipe_client`, `heartbeat_module`, `core_runtime`, `dllmain`, and `molo-bootstrap-x86`**

Key invariants:
- `DllMain` ONLY calls `DisableThreadLibraryCalls` and creates one background thread on `DLL_PROCESS_ATTACH`, and signals shutdown event on `DLL_PROCESS_DETACH`.
- All Win32 `HANDLE`s wrapped in a `UniqueHandle` RAII class.
- All CLI arguments and paths in `molo-bootstrap-x86.exe` converted via `MultiByteToWideChar(CP_UTF8, ...)` / `WideCharToMultiByte(CP_UTF8, ...)` (using `GetCommandLineW` / `CommandLineToArgvW` so Cyrillic paths never pass through ANSI `char* main`!).
- `MoLo.Core.dll` computes host exe SHA-256 via Windows CNG (`bcrypt.dll`) and checks `GetModuleHandleW(L"nvse_1_4.dll") != nullptr` for `xnvse_active`.
- Rolling file logger writes to `%LOCALAPPDATA%\MojaveWithLove\logs\molo-core.log` AND forwards `LogEvent` to the IPC pipe when connected.

- [ ] **Step 4: Build all C++ targets (`MoLo.Core.dll`, `molo-bootstrap-x86.exe`, `molo_core_tests`) and run `ctest`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: `MoLo.Core.dll` and `molo-bootstrap-x86.exe` produced in `core/build/Release/`, all `ctest` cases PASS.

- [ ] **Step 5: Commit**

```powershell
git add core/
git commit -m "feat(core): implement MoLo.Core.dll module host, Named Pipe client, and x86 bootstrapper"
```

---

### Task 4: Tauri v2 + Rust Backend — Universal Game Discovery, PE Diagnostics & IPC Codec

**Files:**
- Create: `apps/launcher/src-tauri/Cargo.toml`
- Create: `apps/launcher/src-tauri/build.rs`
- Create: `apps/launcher/src-tauri/tauri.conf.json`
- Create: `apps/launcher/src-tauri/capabilities/default.json`
- Create: `apps/launcher/src-tauri/src/error.rs`
- Create: `apps/launcher/src-tauri/src/discovery/mod.rs`
- Create: `apps/launcher/src-tauri/src/discovery/pe.rs`
- Create: `apps/launcher/src-tauri/src/discovery/vdf.rs`
- Create: `apps/launcher/src-tauri/src/discovery/scanner.rs`
- Create: `apps/launcher/src-tauri/src/ipc/mod.rs`
- Create: `apps/launcher/src-tauri/src/ipc/protocol.rs`
- Create: `apps/launcher/src-tauri/src/lib.rs` (minimal placeholder for Task 4 compilation)
- Create: `apps/launcher/src-tauri/src/main.rs`

**Interfaces:**
- Consumes: `shared/schemas/ipc-v1.schema.json` (Task 1).
- Produces:
  - `discovery::Edition` enum (`SteamPCR`, `SteamWW`, `GOG`, `Epic`, `Unknown`)
  - `discovery::GameInstallation` struct (all fields from Spec §5.2.2, `Serialize`/`Deserialize`)
  - `discovery::inspect_installation(path: &Path, source_hint: Option<Edition>) -> Result<GameInstallation, MoLoError>`
  - `discovery::discover_all(custom_paths: &[PathBuf]) -> Vec<GameInstallation>`
  - `ipc::protocol::IpcEnvelope`, `IpcMessage` enum matching all 6 v1 types, `encode_frame(&IpcEnvelope) -> Result<Vec<u8>, MoLoError>`, `decode_frame_from_reader<R: Read>(r: &mut R) -> Result<IpcEnvelope, MoLoError>`

- [ ] **Step 1: Initialize `apps/launcher/src-tauri` Cargo crate and Tauri v2 config**

Configure `Cargo.toml` with `tauri = "2"`, `tauri-plugin-dialog = "2"`, `serde`, `serde_json`, `sha2`, `uuid`, `thiserror`, `tokio`, `windows` (features: `Win32_Storage_FileSystem`, `Win32_System_Pipes`, `Win32_System_Registry`, `Win32_Foundation`, `Win32_Storage_FileSystem`, `Win32_System_Threading`). Include `tempfile` under `[dev-dependencies]`.

- [ ] **Step 2: Write failing unit tests in `discovery/pe.rs`, `discovery/vdf.rs`, `discovery/scanner.rs`, and `ipc/protocol.rs`**

Must include:
- `discovery/pe.rs` *(pins Review Focus #3)*: parses valid synthetic PE32 with LAA bit on/off; returns `Err(MoLoError::InvalidExecutable)` on truncated/corrupt non-PE file (never panics).
- `discovery/vdf.rs`: parses Valve `libraryfolders.vdf` (both old and new formats with escaped Windows backslashes), parses `appmanifest_22490.acf` & `appmanifest_22380.acf`, parses Epic `.item` JSON manifest.
- `discovery/scanner.rs` *(pins Review Focus #3)*: inspects a temp directory containing fake `FalloutNV.exe` (synthetic PE32) + `steam_appid.txt` (`22490`) + `Data/FalloutNV.esm` + `Data/FalloutNV_lang.esp` (0 DLCs) → identifies `Edition::SteamPCR`, `has_base_esm = true`, `has_pcr_lang_esp = true`, `dlcs = []`, `is_laa_4gb = false`, emits LAA warning; inspects directory with missing `Data/` → emits `HealthCheck::Error` without panicking; deduplicates duplicate paths case-insensitively.
- `ipc/protocol.rs` *(pins Review Focus #2)*: round-trips all 6 v1 envelope variants; rejects `len == 0`, `len == 1_048_577` (> 1 MiB), and truncated stream with typed `MoLoError::InvalidIpcFrame`.

- [ ] **Step 3: Run `cargo test` to verify tests fail**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
```
Expected: FAIL.

- [ ] **Step 4: Implement `error.rs`, `discovery/*`, and `ipc/protocol.rs`**

Include the verified Steam PCR SHA-256 fingerprint (`40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa`) in the known edition table alongside `steam_appid.txt` detection. Zero `.unwrap()` / `.expect()` outside `#[cfg(test)]`.

- [ ] **Step 5: Run `cargo test`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings`**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml; if ($LASTEXITCODE -eq 0) { cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings }; if ($LASTEXITCODE -eq 0) { cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check }
```
Expected: 100% PASS, zero warnings.

- [ ] **Step 6: Commit**

```powershell
git add apps/launcher/src-tauri/
git commit -m "feat(launcher): add universal FNV discovery, PE diagnostics, and IPC v1 codec"
```

---

### Task 5: Rust Backend — Named Pipe Server, Clean Launch Coordinator & Tauri Commands

**Files:**
- Create: `apps/launcher/src-tauri/src/config.rs`
- Create: `apps/launcher/src-tauri/src/ipc/pipe_server.rs`
- Create: `apps/launcher/src-tauri/src/launcher/mod.rs`
- Create: `apps/launcher/src-tauri/src/launcher/bootstrap.rs`
- Create: `apps/launcher/src-tauri/src/commands.rs`
- Modify: `apps/launcher/src-tauri/src/lib.rs`
- Modify: `apps/launcher/src-tauri/src/ipc/mod.rs`

**Interfaces:**
- Consumes: `discovery::*`, `ipc::protocol::*` (Task 4), `molo-bootstrap-x86.exe` CLI & `active-session.json` schema (Task 3).
- Produces (Tauri IPC Commands & Events for Task 6 UI):
  - Commands:
    - `discover_installations() -> Result<Vec<GameInstallation>, String>`
    - `add_custom_installation(path: String) -> Result<GameInstallation, String>`
    - `remove_custom_installation(path: String) -> Result<(), String>`
    - `get_bridge_state() -> BridgeSnapshot`
    - `launch_game(installation_id: String) -> Result<LaunchResult, String>`
    - `ping_engine() -> Result<PingResult, String>`
    - `open_logs_dir() -> Result<(), String>`
  - Events emitted to frontend:
    - `bridge:status` (`{ state: "offline"|"launching"|"connected"|"disconnected"|"error", pid?: number, message?: string }`)
    - `bridge:hello` (`CoreHelloPayload`)
    - `bridge:heartbeat` (`{ uptime_ms, active_modules, count }`)
    - `bridge:log` (`LogEventPayload`)
    - `bridge:pong` (`{ nonce, rtt_ms, core_uptime_ms }`)

- [ ] **Step 1: Write failing unit tests in `config.rs`, `ipc/pipe_server.rs`, and `launcher/bootstrap.rs`**

Must include:
- `config.rs`: persists & reloads `selected_installation_id` and `custom_paths` (including Cyrillic paths — *pins Review Focus #1*) inside a temp dir.
- `ipc/pipe_server.rs`: real loopback Windows Named Pipe test on a random `\\.\pipe\MoLo_Test_<uuid>` verifying bidirectional `CoreHello` receive and `Ping` → `Pong` round-trip.
- `launcher/bootstrap.rs` *(pins Review Focus #1 & #5)*:
  - Chooses `direct` mode when `steam_appid.txt` exists or edition is GOG/Epic/LAA; chooses `steam-attach` fallback when edition is `SteamWW`/`SteamPCR` AND `steam_appid.txt` is absent (never writes to game folder!).
  - Writes `active-session.json` with UTF-8 Cyrillic paths and removes it cleanly on session teardown.
  - Rejects concurrent `launch_game` call while state is `Launching` or `Connected` with `MoLoError::AlreadyRunning`.
  - Transitions cleanly from `Launching` → `Error` and cleans up pipe + handshake file when mock spawner fails or `CoreHello` times out.

- [ ] **Step 2: Run `cargo test` to verify failure**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
```
Expected: FAIL.

- [ ] **Step 3: Implement `config.rs`, `ipc/pipe_server.rs`, `launcher/bootstrap.rs`, `commands.rs`, and wire `lib.rs`**

Resolve `MoLo.Core.dll` and `molo-bootstrap-x86.exe` from Tauri bundled resources first, falling back to `core/build/Release/` in dev mode so `npm run tauri dev` works effortlessly during development.

- [ ] **Step 4: Run `cargo test`, `cargo clippy`, and `cargo fmt --check`**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml; if ($LASTEXITCODE -eq 0) { cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings }; if ($LASTEXITCODE -eq 0) { cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check }
```
Expected: 100% PASS, zero warnings.

- [ ] **Step 5: Commit**

```powershell
git add apps/launcher/src-tauri/
git commit -m "feat(launcher): add Named Pipe IPC server, clean launch coordinator, and Tauri commands"
```

---

### Task 6: Mojave-Crafted Desktop UI (`apps/launcher/src/`) — React + Strict TypeScript

**Files:**
- Create: `apps/launcher/package.json`
- Create: `apps/launcher/tsconfig.json`
- Create: `apps/launcher/vite.config.ts`
- Create: `apps/launcher/vitest.config.ts`
- Create: `apps/launcher/index.html`
- Create: `apps/launcher/src/main.tsx`
- Create: `apps/launcher/src/api/tauri.ts`
- Create: `apps/launcher/src/i18n/ru.ts`
- Create: `apps/launcher/src/hooks/useMoLoBridge.ts`
- Create: `apps/launcher/src/styles/mojave.css`
- Create: `apps/launcher/src/components/TopBar.tsx`
- Create: `apps/launcher/src/components/InstallationsPanel.tsx`
- Create: `apps/launcher/src/components/DiagnosticsGrid.tsx`
- Create: `apps/launcher/src/components/LaunchBridgePanel.tsx`
- Create: `apps/launcher/src/components/LogConsole.tsx`
- Create: `apps/launcher/src/components/ModulesDrawer.tsx`
- Create: `apps/launcher/src/App.tsx`
- Test: `apps/launcher/src/__tests__/App.test.tsx`

**Interfaces:**
- Consumes: Tauri commands & events exported by Task 5 (`discover_installations`, `add_custom_installation`, `remove_custom_installation`, `get_bridge_state`, `launch_game`, `ping_engine`, `open_logs_dir`, `bridge:*` events).
- Produces: Complete polished Mojave-amber dark desktop UI in Russian (`#MojaveWithLove · MoLo v0.1`).

**Visual Craft Requirements (User Priority — "визуально всё надрочить"):**
- Signature **Mojave Sunset / Obsidian Amber** palette (deep charcoal-obsidian surfaces `#0c0b0a` / `#151311`, warm desert amber accents `#f5a623` / `#ffb84d`, subtle burnt-copper borders, phosphor-emerald connected telemetry `#3ddc84`, rust-crimson error states `#ef5350`).
- Atmospheric header hero banner with subtle desert horizon amber gradient glow, crisp monospace telemetry counters (PID, Heartbeat ticks, Ping RTT in ms, SHA-256 copy-to-clipboard button), smooth CSS micro-transitions, custom scrollbars, tactile primary **"ЗАПУСТИТЬ FALLOUT: NEW VEGAS"** CTA button, and clean 2-column desktop dashboard layout (left: Installations + Diagnostics + Modules; right: Live Engine Bridge + Interactive Ping + Live Streaming Log Console).

- [ ] **Step 1: Scaffold `apps/launcher` Vite + React 19 + TypeScript (strict) + Vitest + `@tauri-apps/api` + `@tauri-apps/plugin-dialog`**

Install dependencies via `npm install --prefix apps/launcher`. Ensure `tsconfig.json` enables `"strict": true` and `"noUncheckedIndexedAccess": true`.

- [ ] **Step 2: Write failing UI tests in `apps/launcher/src/__tests__/App.test.tsx`**

Mock `src/api/tauri.ts` and assert:
- Renders discovered `Steam PCR (22490)` installation with `FalloutNV.esm`, `FalloutNV_lang.esp`, `0 DLC`, `4GB LAA: Нет`, copyable SHA-256, and health warning pill.
- Clicking **"Запустить Fallout: New Vegas"** calls `launchGame(id)` and displays `Запуск...` / disables double click.
- Receiving `bridge:hello` + `bridge:heartbeat` updates status badge to `Подключено · PID`, shows active `CoreHeartbeat` module, and enables **"Ping движок"** button.
- Clicking **"Ping движок"** displays returned latency (`ms`) and live logs render in `LogConsole`.

- [ ] **Step 3: Run `npm test` to verify failure**

Run:
```powershell
npm --prefix apps/launcher test
```
Expected: FAIL.

- [ ] **Step 4: Implement typed API layer, Russian i18n dictionary, `useMoLoBridge` hook, Mojave CSS design system, and all UI components**

Zero `any`. Every Russian string centralized in `src/i18n/ru.ts`.

- [ ] **Step 5: Run typecheck, unit tests, and production frontend build**

Run:
```powershell
npm --prefix apps/launcher run typecheck; if ($LASTEXITCODE -eq 0) { npm --prefix apps/launcher test }; if ($LASTEXITCODE -eq 0) { npm --prefix apps/launcher run build }
```
Expected: 0 TypeScript errors, all Vitest tests PASS, clean `apps/launcher/dist/` bundle.

- [ ] **Step 6: Commit**

```powershell
git add apps/launcher/
git commit -m "feat(ui): build Mojave-styled launcher UI with diagnostics, live bridge, and log console"
```

---

### Task 7: End-to-End Build Script, Full Tauri Compilation & Live Steam PCR Verification

**Files:**
- Create: `tools/build-v01.ps1`
- Modify: `docs/HANDOFF.md`
- Modify: `GEMINI.md` (record verified `v0.1` status & artifact locations)

**Interfaces:**
- Consumes: `core/` build outputs (Tasks 2–3), `apps/launcher/` Rust & frontend (Tasks 4–6), `tools/verify-legal.ps1` (Task 1).
- Produces: Repeatable one-command build & verification script `tools/build-v01.ps1` + verified live test against `D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\`.

- [ ] **Step 1: Write `tools/build-v01.ps1`**

Single script that:
1. Runs `tools/verify-legal.ps1`.
2. Builds `core/` (`Win32` Release via VS18 CMake) and runs `ctest`.
3. Copies `core/build/Release/MoLo.Core.dll` and `core/build/Release/molo-bootstrap-x86.exe` into `apps/launcher/src-tauri/resources/runtime/` (gitignored!).
4. Runs `npm --prefix apps/launcher run typecheck`, `test`, and `build`.
5. Runs `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo build --release` for `apps/launcher/src-tauri/`.

- [ ] **Step 2: Run `tools/build-v01.ps1` end-to-end**

Run:
```powershell
powershell -ExecutionPolicy Bypass -File tools/build-v01.ps1
```
Expected: Exit code `0`, every test suite green, `molo-launcher.exe`, `MoLo.Core.dll`, and `molo-bootstrap-x86.exe` built cleanly.

- [ ] **Step 3: Live verification against installed Steam PCR (`D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\`)**

1. Snapshot file list + timestamps of `D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\` before launch.
2. Run a live smoke verification (via launcher or automated Rust integration test against the real PCR installation) confirming:
   - Auto-detection finds `SteamPCR (22490)`, `1.4.0.525`, SHA-256 `40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa`, `FalloutNV.esm`, `FalloutNV_lang.esp`.
   - Launching injects `MoLo.Core.dll` into `FalloutNV.exe`, receives `CoreHello`, `Heartbeat`, and `Ping` → `Pong` RTT over Named Pipe, and writes `%LOCALAPPDATA%\MojaveWithLove\logs\molo-core.log`.
3. Snapshot `D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\` after exit and assert **zero files added, deleted, or modified**.

- [ ] **Step 4: Update `docs/HANDOFF.md` and `GEMINI.md`, run final `verify-legal.ps1`, and commit**

```powershell
powershell -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add tools/build-v01.ps1 docs/HANDOFF.md GEMINI.md
git commit -m "chore(build): add v0.1 end-to-end build pipeline and update handoff state"
```
Expected: Clean `git status`, `LEGAL CHECK PASSED`, ready to push to `origin/main` when Мишута gives the word.
