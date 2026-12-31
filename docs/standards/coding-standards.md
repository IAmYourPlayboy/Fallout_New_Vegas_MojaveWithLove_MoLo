# `#MojaveWithLove` (`MoLo`) — Coding Standards & Quality Gates

## 1. Legal & Repository Hygiene
1. **Zero Copyrighted Game Files:** No `.esm`, `.esp`, `.bsa`, `.bik`, `FalloutNV.exe`, `FalloutNVLauncher.exe`, or vanilla assets may ever be committed or redistributed. Enforced by `.gitignore` and `tools/verify-legal.ps1`.
2. **Non-Destructive Runtime:** Zero writes to the user's Steam/GOG/Epic game directory in `v0.1`. All persistent state, logs, crash dumps, and `active-session.json` live under `%LOCALAPPDATA%\MojaveWithLove\`.
3. **Conventional Commits:** `<type>(<scope>): <subject>` (e.g. `feat(core): ...`, `feat(launcher): ...`, `feat(ui): ...`, `fix(discovery): ...`, `docs(spec): ...`, `chore(build): ...`).
4. **Pre-Commit Verification:** Every commit must leave `verify-legal.ps1` and the relevant test suites (`ctest`, `cargo test` + `clippy` + `fmt`, `npm run typecheck` + `test` + `build`) green.

## 2. C++20 `x86` (`core/`)
- **Target Architecture:** Strictly 32-bit `Win32` (`x86`), enforced in `CMakeLists.txt` (`CMAKE_SIZEOF_VOID_P == 4`).
- **Compiler Flags:** MSVC `/std:c++20 /W4 /permissive- /Zc:__cplusplus /EHsc`. Zero warnings on project code.
- **Resource Safety:** Strict RAII wrappers (`UniqueHandle`, `std::unique_ptr`) for all Win32 handles, pipes, and dynamic allocations. No raw owning `new`/`delete`.
- **Win32 Header Discipline:** Always define `WIN32_LEAN_AND_MEAN` and `NOMINMAX` before `<Windows.h>`. Always use UTF-16 (`W` variants) Win32 APIs and explicit `CP_UTF8` conversions so Cyrillic paths never corrupt.
- **DllMain Safety:** Never perform blocking I/O, IPC, `LoadLibrary`, or locking inside `DllMain`. Spawn a single worker thread on `DLL_PROCESS_ATTACH` and signal shutdown on `DLL_PROCESS_DETACH`.
- **SEH Isolation:** Keep `__try`/`__except` in dedicated POD-only static helper functions with zero local objects requiring C++ unwinding (`C2712`).
- **Linking Model:** First-party milestones `M0–M5` link statically into `MoLo.Core.dll`. External third-party plugins (M5+) will use a dedicated `extern "C"` C-ABI facade (`molo_plugin_api.h`).
- **Formatting & Testing:** Enforced by `.clang-format` (4 spaces, 100 columns). All pure logic (pattern scanning, PE parsing, IPC framing, session handshake validation, module host lifecycle) must have `Catch2` unit tests runnable via `ctest` without launching the game.

## 3. Rust (`apps/launcher/src-tauri/`)
- **Tooling:** Rust edition 2021+, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`.
- **Error Handling:** Typed domain errors with `thiserror` (`MoLoError`). Zero `.unwrap()` or `.expect()` in production code paths (`#[cfg(test)]` only).
- **Concurrency & IPC:** Use `tokio::net::windows::named_pipe` in byte mode with strict 1 MiB frame bounds (`MAX_FRAME_BYTES = 1_048_576`).
- **Testing:** Unit tests required for PE LAA/version parsing, Steam VDF/ACF & Epic/GOG manifest parsing, DLC/language capability detection, IPC framing codec, config persistence, Named Pipe loopback, and launch state machine.

## 4. TypeScript & React (`apps/launcher/src/`)
- **Type Safety:** `"strict": true`, `"noUncheckedIndexedAccess": true`, zero `any`.
- **API Boundary:** Single typed wrapper module (`src/api/tauri.ts`) mirroring Rust Tauri commands/events and `shared/schemas/ipc-v1.schema.json`.
- **Localization:** All user-facing UI strings live in `src/i18n/ru.ts` (Russian primary) so additional languages can plug in cleanly.
- **Architecture:** Separate stateful IPC/Tauri hooks (`src/hooks/`) from presentational components (`src/components/`). All code identifiers and comments remain in English.

## 5. Multi-Account AI Workflow (8 Google AI Pro Accounts)
- Keep all project memory in Git (`GEMINI.md`, `docs/HANDOFF.md`, `docs/superpowers/specs/`).
- Update `docs/HANDOFF.md` before ending a session or rotating accounts.
- Match model tier to work: `Orchestrator (Carbon)` / `Carbon` for architecture & low-level Win32/C++ debugging; `Neon (High)` for heavy feature implementation; `Hydrogen` for mechanical tests and repetitive data tasks.
