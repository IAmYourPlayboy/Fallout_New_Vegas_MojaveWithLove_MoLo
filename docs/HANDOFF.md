# Session Handoff Log (`#MojaveWithLove` / `MoLo`)

> Updated at the end of every milestone or account rotation so a new Google AI Pro session with ZERO prior chat memory resumes in <10 seconds.

## Current State
- **Date:** 2027-01-01
- **Branch:** `feat/v0.2-launcher-suite` (forked from `main` @ `2ab4fab`)
- **Completed:**
  - `M0 — v0.1 Foundation Platform` (merged to `main` & live-verified on Steam FNV PCR `22490`)
  - `M0.2 — v0.2 Engineering Launcher Suite` (implemented, hardened, built with `VERIFIED_NO_CFG_DEV`, and live-verified with real `molo.config.json` plumbing on Steam FNV PCR `22490` — `601/601` files unchanged!)
- **Next Active Milestone:** **`v0.3` Social Network Backend (Global Chat + «Сообщники»)** or **`M2` Atmospheric Renderer** — adversarial network audit at `docs/superpowers/specs/2027-01-01-adversarial-social-network-review.md` and full structural netcode master plan at `docs/superpowers/plans/2027-01-01-molo-v03-social-netcode-master-plan.md`.

## What Shipped in `v0.2`
- **Hardening Pass (all `v0.1` review minors resolved):** Extended `tools/verify-legal.ps1` (`.nif/.dds/.lip/.egm/.tri/.ogg/.mp3/.wav`, `FalloutNVLauncher.exe`, `core.quotepath=false`), pinned CMake `FetchContent` SHA-256 `URL_HASH`, `PeSummary::text_rva` bounds checks, restrictive Tauri CSP, `.reject_remote_clients(true)` Named Pipe, strict IPC v1 validation, `SHGetKnownFolderPath(FOLDERID_Documents)`, atomic file writes (`MoveFileExW`), and persisted `SocialProfileConfig`.
- **C++20 `x86` Runtime Config (`molo.config.json`):** `core/include/molo/core_config.hpp`, `core/src/core_config.cpp`, `MOLO_CONFIG_PATH` loading, log-level filtering (`debug/info/warn/error`), and module enable/disable toggles (`CoreHeartbeat`).
- **Rust Launcher Backend:**
  - Isolated profile manager (`profiles.rs`) with Cyrillic CRUD, default `"Стандартный"` seed, last-profile delete guard, and per-profile `molo.config.json` generation.
  - Safe non-destructive INI editor (`ini.rs`) targeting ONLY `<FOLDERID_Documents>\My Games\FalloutNV\Fallout.ini` & `FalloutPrefs.ini` (preserving `;` comments, order, CRLF, BOM) with automatic timestamped backups in `%LOCALAPPDATA%\MojaveWithLove\backups\ini\` and verbatim restore.
  - Read-only plugins inspector (`discovery/plugins.rs`) cross-referencing `Data/*.{esm,esp}` with `%LOCALAPPDATA%\FalloutNV\plugins.txt`.
- **Modern Anti-AI-Slop 6-View Frameless Desktop UI (`apps/launcher/`):**
  - Frameless Tauri window (`1180×740`, custom `TitleBar`, `Sidebar`, toggleable `GlobalChatDock`).
  - 6 views: `Главная`, `Профили`, `Настройки игры`, `Плагины и данные`, `Сообщники` (honest offline local preview — zero sockets, zero fake bots, `seq` cursor + 280-char cap), `Диагностика и логи` (last-10 Ping RTT stats + searchable/filterable live log console).
  - Cleanly decoupled headless hooks (`src/hooks/use*.ts`) + single semantic stylesheet (`src/styles/theme.css`) ready for `poehali.dev` restyling.
- **Canonical Build & Live Verification:** `tools/build.ps1` (enforces `verify-legal.ps1`, C++20 Win32 Release + `ctest`, frontend `typecheck`/`test`/`build`, Rust `test`/`clippy -D warnings`/`fmt --check`/`cargo build --release --features tauri/custom-protocol`, and asserts `VERIFIED_NO_CFG_DEV`).

## User Intent & Working Style (Preserve Across Accounts!)
- **Persona:** User uses `/nix-friend-persona` (Никс, female 1st-person Russian, warm/lively/sharp close-friend tone addressing Мишута; clean engineering rigor in code).
- **Visual Direction:** Clean, modern, human-crafted dark desktop utility (anti-AI-slop: no neon purple/cyan gradients or glassmorphism blur soup, not dated 2016 bevels), strictly decoupled in `src/styles/theme.css` + `src/hooks/use*.ts` so `poehali.dev` skinning is drop-in.
- **Legal & Multi-Version Non-Negotiables:**
  - ZERO Bethesda assets ever tracked or redistributed (`tools/verify-legal.ps1`).
  - ZERO writes to the user's Steam/GOG/Epic FNV directory.
  - Universal support for `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic`, and 0-DLC installs (`FalloutNV.esm` + `FalloutNV_lang.esp`).

## Verified Machine & Toolchain Facts (Windows 11)
- **Dev FNV Copy:** `D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\` (`SteamPCR 22490`, `1.4.0.525`, SHA-256 `40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa`, `steam_appid.txt` present, `FalloutNV.esm` + `FalloutNV_lang.esp`, 0 DLCs, `601/601` files verified untouched).
- **C++20 `x86` CMake/CTest (CRITICAL — NOT Strawberry Perl `cmake` on PATH!):**
  - `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe`
  - `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe`
  - Generator: `-G "Visual Studio 18 2026" -A Win32`
- **Git Bash (CRITICAL — bare `bash` is WSL `System32\bash.exe`!):**
  - `$env:PATH = "D:\Apps\Git\usr\bin;D:\Apps\Git\bin;$env:PATH"` then `& 'D:\Apps\Git\bin\bash.exe'`
- **Rust / Tauri v2:** Rust `1.99.1`, Node `24.19.0`, WebView2 `159.0.4402.78`.
  - Release standalone binary MUST build with `--features tauri/custom-protocol` (automated and verified via `VERIFIED_NO_CFG_DEV` in `tools/build.ps1`).
  - If `crates.io` stalls downloading large crates, set `$env:CARGO_HTTP_MULTIPLEXING = 'false'`.
- **Verified `FetchContent` Tarball SHA-256 Hashes (pinned in `core/CMakeLists.txt`):**
  - `nlohmann/json v3.11.3` (`json.tar.xz`): `d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d`
  - `Catch2 v3.7.1` (`v3.7.1.tar.gz`): `c991b247a1a0d7bb9c39aa35faf0fe9e19764213f28ffba3109388e62ee0269c`

## Next Exact Task (After `feat/v0.2-launcher-suite` Integration)
- Run an adversarial bulldozer audit over `docs/superpowers/plans/2027-01-01-molo-v03-social-netcode-master-plan.md` (alongside `docs/superpowers/specs/2027-01-01-adversarial-social-network-review.md`), patch any uncovered protocol/concurrency/security holes directly in the plan, then cut branch `feat/v0.3-social-netcode` and execute Phases 0–7 via TDD + 10k load-test gate.
