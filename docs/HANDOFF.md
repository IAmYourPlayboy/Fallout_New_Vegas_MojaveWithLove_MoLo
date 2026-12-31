# Session Handoff Log (`#MojaveWithLove` / `MoLo`)

> Updated at the end of every milestone or account rotation so a new Google AI Pro session with ZERO prior chat memory resumes in <10 seconds.

## Current State
- **Date:** 2026-12-31
- **Branch:** `main` (pushed to `origin/main` at `https://github.com/IAmYourPlayboy/Fallout_New_Vegas_MojaveWithLove_MoLo`)
- **Completed:** `M0 — v0.1 Foundation Platform` (**MERGED TO `main` & LIVE-VERIFIED** on Steam FNV PCR `22490`)
- **Next Exact Milestone:** **`v0.2` Engineering Launcher Suite (Курс А)** — Spec & Plan written and approved; ready to implement on a fresh feature branch `feat/v0.2-launcher-suite`.

## User Intent & Working Style (Preserve Across Accounts!)
- **Persona:** User uses `/nix-friend-persona` (Никс, female 1st-person Russian, warm/lively/sharp close-friend tone addressing Мишута; clean engineering rigor in code).
- **Visual Direction for `v0.2`:** Do NOT over-engineer flashy art or SaaS gradients — user will spend budget on `poehali.dev` later for final visual styling. Target a **crisp, fast 2015–2018 engineer-built desktop utility** vibe (MO2 / Steam 2016 / RivaTuner: flat dark graphite, sharp 1px borders, dense functional layouts) with **strict separation of headless hooks (`src/hooks/`) from view components (`src/views/`) and a single token stylesheet (`src/styles/theme.css`)** so `poehali.dev` skinning is drop-in!
- **Legal & Multi-Version Non-Negotiables:**
  - ZERO Bethesda assets ever tracked or redistributed (`tools/verify-legal.ps1`).
  - ZERO writes to the user's Steam/GOG/Epic FNV directory (INI editor touches ONLY `<FOLDERID_Documents>\My Games\FalloutNV\` with automatic backup in `%LOCALAPPDATA%\MojaveWithLove\backups\ini\`).
  - Universal support for `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic`, and 0-DLC installs (`FalloutNV.esm` + `FalloutNV_lang.esp`).

## Verified Machine & Toolchain Facts (Windows 11)
- **Dev FNV Copy:** `D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\` (`SteamPCR 22490`, `1.4.0.525`, SHA-256 `40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa`, `steam_appid.txt` present, `FalloutNV.esm` + `FalloutNV_lang.esp`, 0 DLCs, 601 files verified untouched).
- **C++20 `x86` CMake/CTest (CRITICAL — NOT Strawberry Perl `cmake` on PATH!):**
  - `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe`
  - `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe`
  - Generator: `-G "Visual Studio 18 2026" -A Win32`
- **Git Bash (CRITICAL — bare `bash` is WSL `System32\bash.exe`!):**
  - `$env:PATH = "D:\Apps\Git\usr\bin;D:\Apps\Git\bin;$env:PATH"` then `& 'D:\Apps\Git\bin\bash.exe'`
- **Rust / Tauri v2:** Rust `1.99.1`, Node `24.19.0`, WebView2 `159.0.4402.78`.
  - Release standalone binary MUST build with `--features tauri/custom-protocol` (otherwise Tauri compiles with `cfg(dev)` pointing at `localhost:1420`!).
  - If `crates.io` stalls downloading large crates, set `$env:CARGO_HTTP_MULTIPLEXING = 'false'`.
- **Verified `FetchContent` Tarball SHA-256 Hashes (for `v0.2` Task 1):**
  - `nlohmann/json v3.11.3` (`json.tar.xz`): `d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d`
  - `Catch2 v3.7.1` (`v3.7.1.tar.gz`): `c991b247a1a0d7bb9c39aa35faf0fe9e19764213f28ffba3109388e62ee0269c`

## Next Exact Task (Account #2 Carbon)
1. Read `GEMINI.md`, this file, `docs/superpowers/specs/2026-12-31-molo-v02-launcher-suite-design.md`, and `docs/superpowers/plans/2026-12-31-molo-v02-launcher-suite.md`.
2. Cut branch `feat/v0.2-launcher-suite` from `main`.
3. Execute Tasks 1–7 of `docs/superpowers/plans/2026-12-31-molo-v02-launcher-suite.md` (TDD RED→GREEN, verify with `tools/build.ps1` + live `live_pcr_smoke`, run whole-branch code review, fix Critical/Important in one TDD pass, and present merge options).
