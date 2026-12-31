# `#MojaveWithLove` (`MoLo`) — Agent & Engineering Guide

> **Single Source of Truth** for multi-account Google AI Pro rotation. Read this file and `docs/HANDOFF.md` before making changes.

## 1. Mission & Non-Negotiable Legal Rules
- **Project:** Standalone, legally clean companion launcher (`Tauri v2` + `Rust` + `React/TS`) and 32-bit `C++20 x86` runtime core (`MoLo.Core.dll`) for *Fallout: New Vegas*.
- **ZERO Bethesda Assets:** Never commit, copy, or redistribute `FalloutNV.exe`, `.esm`, `.esp`, `.bsa`, `.bik`, or any vanilla asset. Run `tools/verify-legal.ps1` before every commit.
- **Non-Destructive Game Folder:** Never write or modify files inside the user's Steam/GOG/Epic FNV directory. All `MoLo` configs, logs, dumps, and ephemeral session files live under `%LOCALAPPDATA%\MojaveWithLove\`.
- **Universal Editions & Any DLC Setup:** Equal support for `SteamPCR` (`22490`), `SteamWW` (`22380`), `GOG`, and `Epic`, from 0 DLCs (`FalloutNV.esm` + `FalloutNV_lang.esp`) to Ultimate Edition. Zero hardcoded single-version memory addresses; use `PatternScanner`.
- **SteamStub Purity:** Never patch or hook SteamStub DRM; never write `steam_appid.txt` into the game folder.

## 2. Monorepo Layout
- `apps/launcher/` — Tauri v2 desktop app (`src/` React 19 + strict TS, `src-tauri/` Rust 2021+)
- `core/` — C++20 `Win32` (`x86`) `MoLo.Core.dll` + `molo-bootstrap-x86.exe` + `Catch2` tests
- `shared/schemas/ipc-v1.schema.json` — Canonical Named Pipe JSON IPC v1 contract
- `tools/` — PowerShell verification & build scripts (`verify-legal.ps1`, `build.ps1`, `build-v01.ps1`)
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
  - `M0.2 (v0.2 Engineering Launcher Suite)` — Implemented on `feat/v0.2-launcher-suite`, built with `tools/build.ps1` (`VERIFIED_NO_CFG_DEV`), live-verified with per-profile `molo.config.json` plumbing on Steam FNV PCR (`601/601` files unchanged).
- **Upcoming Architecture Reference:** `docs/superpowers/specs/2027-01-01-adversarial-social-network-review.md` (Adversarial Network Architect blueprint for `v0.3` Global Chat + «Сообщники»).
- **v0.2 Spec & Plan:** `docs/superpowers/specs/2026-12-31-molo-v02-launcher-suite-design.md`, `docs/superpowers/plans/2026-12-31-molo-v02-launcher-suite.md`
- **One-Command Build & Verify:** `powershell -NoProfile -ExecutionPolicy Bypass -File tools/build.ps1`
- **Live Steam PCR Smoke Test:** `cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml --test live_pcr_smoke -- --ignored --nocapture`
- **Built Artifacts (gitignored):** `core/build/Release/MoLo.Core.dll`, `core/build/Release/molo-bootstrap-x86.exe`, `apps/launcher/src-tauri/target/release/molo-launcher.exe`
- **v0.1 Spec & Plan:** `docs/superpowers/specs/2026-12-31-molo-foundation-design.md`, `docs/superpowers/plans/2026-12-31-molo-v01-foundation.md`
