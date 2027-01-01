# `#MojaveWithLove` (`MoLo`) — Agent & Engineering Guide

> **Single Source of Truth** for multi-account Google AI Pro rotation. Read this file and `docs/HANDOFF.md` before making changes.

## 1. Mission & Non-Negotiable Legal Rules
- **Project:** Standalone, legally clean companion launcher (`Tauri v2` + `Rust` + `React/TS`) and 32-bit `C++20 x86` runtime core (`MoLo.Core.dll`) for *Fallout: New Vegas*.
- **ZERO Bethesda Assets:** Never commit, copy, or redistribute `FalloutNV.exe`, `.esm`, `.esp`, `.bsa`, `.bik`, or any vanilla asset. Run `tools/verify-legal.ps1` before every commit.
- **Non-Destructive Game Folder:** Never write or modify files inside the user's Steam/GOG/Epic FNV directory. All `MoLo` configs, logs, dumps, and ephemeral session files live under `%LOCALAPPDATA%\MojaveWithLove\`.
- **Universal Editions & Any DLC Setup:** Equal support for `SteamPCR` (`22490`), `SteamWW` (`22380`), `GOG`, and `Epic`, from 0 DLCs (`FalloutNV.esm` + `FalloutNV_lang.esp`) to Ultimate Edition. Zero hardcoded single-version memory addresses; use `PatternScanner`.
- **SteamStub Purity:** Never patch or hook SteamStub DRM; never write `steam_appid.txt` into the game folder.

## 2. Monorepo Layout
- `apps/launcher/` — Tauri v2 desktop app (`src/` React 19 + strict TS, `src-tauri/` Rust 2021+ with `net/` NetCore, `fos.rs`, unconditional `UiGate`, `bridges/` VFS/Plugins/SaveAtlas, `molo-sdk` CLI)
- `core/` — C++20/C11 `Win32` (`x86`) `MoLo.Core.dll` (8-hook `ntdll`-VFS, W^X `HookSlab`, C11 `molo_plugin_v1.h` + C++20 `molo_sdk.hpp` SDK, `xnvse_bridge`), `molo-bootstrap-x86.exe` (with out-of-process 32-bit `dump-watcher`), `/MT` `molo_xnvse_shim.dll`, `Catch2` tests
- `examples/hello_molo_plugin/` — Reference C++20 Modder SDK plugin template (`CMakeLists.txt`, `molo-plugin.toml`, `plugin.cpp`)
- `shared/molo-net-proto/` — Sync, `#![forbid(unsafe_code)]`, 0-tokio canonical `MoLo Net v1` Fixed-LE wire codec, 34 B HMAC token/PoW, and profile sanitizer
- `shared/schemas/` — `ipc-v1.schema.json`, `ipc-v2.schema.json` (13-type Named Pipe JSON IPC v2), and `net-v1.md` (MoLo Net v1 binary wire & REST spec)
- `services/` — 4-file `molo-chat-server` (`src/{main,edge,hub,vault}.rs`, TLS 1.3 + WS + SQLite WAL + UDS `ctl`), `molo-net-loadgen` (8k TLS+WS proving ground), and Debian 12 `deploy/` configs
- `tools/` — PowerShell verification & build scripts (`verify-legal.ps1`, `build.ps1` with `-WithNet` / `-All`)
- `docs/` — Design specs (`docs/superpowers/specs/`), plans (`docs/superpowers/plans/`), coding standards (`docs/standards/coding-standards.md`), and live session handoff (`docs/HANDOFF.md`)

## 3. Verified Build & Test Commands (Windows PowerShell 5.1)
> **Critical:** Always use Visual Studio 18 CMake (`4.3.1-msvc1`), NOT Strawberry Perl's `cmake` on `PATH`.

```powershell
# Legal guardrail check
powershell -ExecutionPolicy Bypass -File tools/verify-legal.ps1

# C++20 x86 Core configure, build & Catch2 tests
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure

# Rust Launcher tests, clippy & formatting
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check

# Frontend TypeScript check, Vitest & production build
npm --prefix apps/launcher run typecheck
npm --prefix apps/launcher test
npm --prefix apps/launcher run build
```

## 4. Coding Standards Summary (Full doc: `docs/standards/coding-standards.md`)
- **C++20 `x86`:** `/W4 /permissive- /Zc:__cplusplus /EHsc`, strict RAII for Win32 handles, zero I/O or locks in `DllMain`, SEH (`__try`/`__except`) isolated in POD-only helper functions (no `C2712`), `#define WIN32_LEAN_AND_MEAN` + `#define NOMINMAX` before `<Windows.h>`.
- **Rust:** Zero `.unwrap()` / `.expect()` in production paths, `thiserror` typed errors, `clippy -D warnings` clean.
- **TypeScript:** `"strict": true`, `noUncheckedIndexedAccess: true`, zero `any`; UI copy in Russian under `src/i18n/ru.ts`.
- **Code Language:** Identifiers and comments in English; commit messages follow Conventional Commits (`feat(core): ...`, `feat(launcher): ...`, `feat(ui): ...`).

## 5. Multi-Account Google AI Pro Protocol (8 Accounts)
- **Before starting a session:** Read `GEMINI.md` and `docs/HANDOFF.md`.
- **Model Routing:**
  - `Orchestrator (Carbon)` / `Carbon` — Architecture, C++ memory/injection/hooks, complex debugging, final reviews.
  - `Neon (High)` — Heavy Rust/C++/TS feature work and code review.
  - `Hydrogen` — Unit test boilerplate, schema sync, localization tables, mechanical refactors.
- **Before rotating accounts:** Update `docs/HANDOFF.md` with current branch/commit, verified working state, next exact task, and any open quirks.

## 6. Current Milestone Status
- **Completed Milestones:**
  - `M0 (v0.1 Foundation)` — Merged to `main`, pushed to GitHub, live-verified on Steam FNV PCR (`601/601` files unchanged).
  - `M0.2 (v0.2 Engineering Launcher Suite)` — Merged to `main` (`ac769f4`), pushed to GitHub, live-verified with per-profile `molo.config.json` plumbing on Steam FNV PCR (`601/601` files unchanged).
  - `M0.3 (v0.3 Social Netcode)` — Completed & `pro`-reviewed on `feat/v0.3-social-netcode` (`89a0377`) per `v16` Consolidated Giga-Plan: `shared/molo-net-proto`, 4-file `molo-chat-server` (`159.8 MiB` RSS at `8,000/8,000` real TLS 1.3 + WS sessions in `2.22s`, `0` holes/dups, `50/50` slow-readers evicted, Signal DoS `0` kicks, live `mtime` TLS rotation `0` drops, `clean_shutdown=1` `100/100` WAL messages `0` lost, `0.1 us` avg `broadcast_lock`), client NetCore + `fos.rs` + unconditional `UiGate` + 3-channel chat & Companions UI (`VERIFIED_NO_CFG_DEV`), live-verified on Steam FNV PCR (`601/601` files unchanged, real CP1251 `.fos` parsed, `ReadOnly Fallout.ini` untouched), Debian 12 systemd/sysctl deploy configs.
  - `M0.4 (v0.4 System Bridges & Modder SDK)` — Completed & `pro`-reviewed on `feat/v0.4-system-bridges-sdk` (`b1ce941`, awaiting user merge approval to `main`) per `Approach A` Spec `v10` & Mega-Plan (Phases 0–4, all 20 TDD tasks + 5 CRITICAL / 10 IMPORTANT adversarial review fixes): `RunDirect` without `steam_appid.txt` + `relaunch_attach`/`steam_attach`, `STARTUPINFOEXW` handle whitelist, out-of-process 32-bit `dump-watcher` (`0` `dbghelp.dll` in `MoLo.Core.dll`), canonical `ipc-v2` (13 types, Dekker `IpcRouter`, `OutPriority::Plugin`), SafetyHook v0.6.9 + decoder-only Zydis v4.1.0 8-hook non-destructive `ntdll`-VFS (`ReadOnly Fallout.ini` virtualized), frozen C11 POD `molo_plugin_v1.h` + C++20 `molo_sdk.hpp` + permanent W^X `PAGE_EXECUTE_READ` `HookSlab` + `TickBudgetWatchdog` + anti-TOCTOU loader + `molo-sdk` CLI + `/MT` `molo_xnvse_shim.dll` (`0` `VCRUNTIME140.dll`), `molo_save_atlas` (`ReadDirectoryChangesW` watcher + PNG thumbnails + atomic `.nvse`-before-`.fos` restore + 50/512 MiB ring), `examples/hello_molo_plugin`, `docs/sdk/modder-sdk-guide.md`. **Verbatim §8 Master Verification: `33/33` Adversarial Gates (`A1..F4`) PASSED** (`LEGAL CHECK PASSED (187 paths)`, `29/29` CTest Release, `74/74` Rust + `clippy -D warnings` + `fmt --check`, `13/13` Vitest + `tsc` + `vite build` + `VERIFIED_NO_CFG_DEV`, `3/3` live SteamPCR `22490` smoke tests with `601/601` unchanged, `ReadOnly Fallout.ini` intact, and live `hello_molo_plugin` `ping -> pong`).
- **Upcoming Milestone (`M2`):** Render / Overlay Bridge (after merging `feat/v0.3-social-netcode` and `feat/v0.4-system-bridges-sdk` to `main` on user command).
- **v0.4 Spec & Mega-Plan:** `docs/superpowers/specs/2027-01-01-molo-system-bridges-sdk-design.md` (`v10`), `docs/superpowers/plans/2027-01-01-molo-v04-system-bridges-sdk-mega-plan.md`
- **One-Command Build & Verify (Full Monorepo + Net):** `powershell -NoProfile -ExecutionPolicy Bypass -File tools/build.ps1 -All`
- **8k TLS+WS Proving Ground:** `.\services\target\release\molo-net-loadgen.exe --conns 8000`
- **Live Steam PCR v0.4 Smoke Suite (`A1` + `F1` + Phase 2 VFS):** `cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml --test live_v04_smoke -- --ignored --nocapture`
- **Built Artifacts (gitignored):** `core/build/Release/MoLo.Core.dll`, `core/build/Release/molo-bootstrap-x86.exe`, `core/build/Release/molo_xnvse_shim.dll`, `core/build/Release/hello_molo_plugin.dll`, `apps/launcher/src-tauri/target/release/molo-launcher.exe`, `apps/launcher/src-tauri/target/release/molo-sdk.exe`, `services/target/release/molo-chat-server.exe`, `services/target/release/molo-net-loadgen.exe`
