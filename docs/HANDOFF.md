# Session Handoff Log (`#MojaveWithLove` / `MoLo`)

> Updated at the end of every milestone or account rotation so a new Google AI Pro session with ZERO prior chat memory resumes in <10 seconds.

## Current State
- **Date:** 2027-01-01
- **Branch:** `feat/v0.4-system-bridges-sdk` @ `b1ce941` (built on top of reviewed `feat/v0.3-social-netcode` @ `89a0377`; awaiting user confirmation to merge -> `main` & push)
- **Completed:**
  - `M0 — v0.1 Foundation Platform` (merged to `main` & live-verified on Steam FNV PCR `22490`)
  - `M0.2 — v0.2 Engineering Launcher Suite` (merged to `main` @ `ac769f4`, pushed to GitHub, live-verified `601/601` unchanged)
  - `M0.3 — v0.3 Social Netcode` (`feat/v0.3-social-netcode` @ `89a0377`, Phases 0–6 + whole-branch `pro` adversarial review & remediation complete):
    - **Block 1 (`shared/molo-net-proto` + `shared/schemas/net-v1.md`):** sync `#![forbid(unsafe_code)]`, 0-tokio Fixed-LE 10-opcode WS codec, 34 B HMAC token + Base64URL + PoW (`molo-pow-v1:`), profile sanitizer (`5/5` tests).
    - **Block 2 (`services/molo-chat-server`, strictly 4 files `src/{main,edge,hub,vault}.rs`):** `mimalloc`, UDS `ctl`, `$NOTIFY_SOCKET` `READY=1`/`WATCHDOG=1`, bundled SQLite WAL + 4 RO pool + `degraded_enospc` `Condvar` + Zero-TOCTOU `SIGTERM` drain, 3 channels + raid shield + `Box<SignalDeliver>`, TLS 1.3 `ArcSwap` `mtime`/`SIGHUP` hot-swap, 4 `hyper 1.x` REST routes, 1-task cancel-safe `fastwebsockets 0.10` (`size_of_val <= 4096`), `NetFaultProxy` chaos suite (`12/12` tests).
    - **Block 3 (`apps/launcher/`):** refactored `v0.2` (`state.rs`, `commands/*`, `api/*`, `styles/*`), hardened `ReadOnly` INI / phantom DLCs / lock-free `single-instance` / 3-state `ExitRequested`, client NetCore (`net/{mod,ws,os_watch,state,actor}.rs`) + non-blocking `fos.rs` (`FO3SAVEGAME` `[u16 LE][0x7C][bytes][0x7C]` CP1251/1250/1252, `FILE_SHARE_DELETE`), unconditional `UiGate` (sole `app.emit` point, `BridgeSnapshot.state_rev`), lossless `u64` decimal-string Tauri IPC, CSP `connect-src ipc: http://ipc.localhost`, `useSocial.ts`, 3-channel `GlobalChatDock`, `CompanionsView`, `TitleBar`, `ReadOnly` INI confirmation.
    - **Block 4 (Proving Ground & Debian 12 Deploy):** `molo-net-loadgen --conns 8000` PASSED (`8000/8000` TLS 1.3+WS in `2.22s`, Server RSS `159.8 MiB <= 700 MiB`, `0` holes/dups, `50/50` slow-readers evicted, Signal DoS `0` kicks, live `mtime` TLS rotation `0` drops, `clean_shutdown=1` `100/100` WAL messages, `0.1 us` avg `broadcast_lock`); live SteamPCR `live_pcr_smoke` `2/2` PASSED; `services/deploy/{99-molo-net.conf,molo-chat-server.service,README.md}`.
  - `M0.4 — v0.4 System Bridges & Modder SDK` (`feat/v0.4-system-bridges-sdk` @ `b1ce941`, Phases 0–4 / all 20 TDD tasks + whole-branch `pro` adversarial review & 5 CRITICAL / 10 IMPORTANT remediation complete):
    - **Phase 0 (Foundation & Launch Hardening):** `RunDirect` without `steam_appid.txt` + `relaunch_attach`/`steam_attach`, `STARTUPINFOEXW` `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` whitelist, out-of-process 32-bit `dump-watcher` (`CrashMailbox` CAS unwind on dead watcher/timeout, `0` `dbghelp.dll` in `MoLo.Core.dll`), non-blocking `DllMain` + unified async `WriteLoop` (`OutPriority::Ctrl/Plugin/Log`), hardened Named Pipe + `atomic_write_bytes` + unconditional `UiGate` with strictly monotonic `state_rev` across all 9 `bridge:*` events.
    - **Phase 1 (`ipc-v2` & Bridge Plumbing):** Canonical `shared/schemas/ipc-v2.schema.json` (13 message types, 256 KiB v2 / 64 KiB `plugin.msg` caps enforced on both Rust & C++), Dekker `IpcRouter` + async `WorkerLoop` offload for `plugin.msg` + unified `tls_guard.hpp`, `IpcBridgeActivitySource` (30 s fallback to `FosActivitySource`), TS `useMoLoBridge` rev guard.
    - **Phase 2 (Non-Destructive 8-Hook `ntdll`-VFS):** SafetyHook v0.6.9 + decoder-only Zydis v4.1.0 + Zycore v1.5.1, all 8 `ntdll` hooks (`NtCreateFile`, `NtOpenFile`, `NtQueryAttributesFile`, `NtQueryFullAttributesFile`, `NtQueryDirectoryFile`, `NtQueryDirectoryFileEx`, `NtSetInformationFile`, `NtClose`), cached `QueryDosDeviceW` `\Device\HarddiskVolumeN\` normalization, immortal `OverwritePathState` pool, 2-handle anti-zombie whiteouts, 2×2 rename + cross-volume fallback, `vfs_manifest.rs` + `molo_ini_vfs_preset` (virtualized `ReadOnly Fallout.ini`).
    - **Phase 3 (Modder SDK & Virtual `xNVSE` Bridge):** Frozen pure C11 POD ABI `molo_plugin_v1.h` (`/TC /std:c11 /W4 /WX`) + header-only C++20 `molo_sdk.hpp`, permanent W^X `PAGE_EXECUTE_READ` 64 KiB `HookSlab` (quota 64, chaining, `LastError` preservation + lock-free `GlobalQuarantineRing`), `TickRegistry` + `TickBudgetWatchdog`, `CAbiPluginAdapter` anti-TOCTOU loader (`_resetstkoflw()` + quarantine parity), `plugins_manifest.rs` + `molo-sdk` CLI (`validate-manifest | hash | new`) + `dev_mode` 1-click re-trust in `PluginsView.tsx`, `/MT` `molo_xnvse_shim.dll` (`0 VCRUNTIME140.dll`) + `XnvseBridgeState` + `LdrRegisterDllNotification`.
    - **Phase 4 (`molo_save_atlas` & Reference Plugin):** `SaveAtlasService` (persistent `Arc<SaveAtlasService>` + `ReadDirectoryChangesW` watcher + safe RFC-2083 PNG `thumb_data_url` + strict 64-hex `node_id` check + atomic `.nvse`-before-`.fos` `replace_existing = false` + 50/512 MiB ring) + `SaveAtlasView.tsx`, `examples/hello_molo_plugin/`, `docs/sdk/modder-sdk-guide.md`.
    - **Verbatim §8 Master Verification (`ALL 33 ADVERSARIAL GATES PASSED (A1..F4)!`):** `LEGAL CHECK PASSED (187 paths scanned)`, `29/29` CTest Release (`0` failed), `0` `dbghelp.dll` in `MoLo.Core.dll`, `/MT` (`0` `VCRUNTIME140.dll`) in `molo_xnvse_shim.dll`, `74/74` Rust tests + `clippy -D warnings` + `fmt --check`, `13/13` Vitest + `tsc --noEmit` + `vite build` + `VERIFIED_NO_CFG_DEV`, `3/3` live SteamPCR `22490` smoke tests (`f1_full_pcr_stack` with live `hello_molo_plugin` `ping -> pong` + `vfs_hits=23` + `phase1_ms=2`, `a1_rundirect_pcr`, `live_phase2_readonly_ini_and_601_files`, `601/601` game files & `ReadOnly Fallout.ini` SHA-256 `988235ee...` untouched).
- **Next Active Task:**
  - Integrate `feat/v0.3-social-netcode` and `feat/v0.4-system-bridges-sdk` into `main` & push to GitHub upon explicit user approval, then begin `M2` (Render / Overlay Bridge).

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

## Verified Machine & Toolchain Facts (Windows 11 `10.0.26200.0`)
- **Dev FNV Copy (read-only verified on disk):**
  - `D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\` (`SteamPCR 22490`, `1.4.0.525`, `characteristics = 0x0102` NO 4GB LAA / 2 GB VAS ceiling, active `.bind` SteamStub, GPU `Intel(R) UHD Graphics 730`, SHA-256 `40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa`, `FalloutNV.esm` + `FalloutNV_lang.esp`, 0 DLCs, `601/601` files verified untouched).
  - `D:\Документы\My Games\FalloutNV\Fallout.ini` (`20 020 B`, Cyrillic `D:` path via `FOLDERID_Documents`) has **`ReadOnly` (`-ar---`)** attribute and uses `fDefaultFOV=75.0000` (no `fDefaultWorldFOV`).
  - `D:\Документы\My Games\FalloutNV\Saves\*.fos` (`3.6–4.6 MB`): `FO3SAVEGAME` header + RGB24 preview; `CP1251` strings even though header field says `"ENGLISH"`.
  - `%LOCALAPPDATA%\FalloutNV\plugins.txt` lists 20 entries (18 missing/phantom DLCs) while `Data\` only has 2 files.
  - `C:\Windows\SysWOW64\ntdll.dll` (`10.0.26100.10068`): verified 16-byte WOW64 syscall stubs (`mov eax, imm32 (5 B); mov edx, imm32; call edx; ret imm16; nop`); `NtClose` has flags `0x0003000F` in upper `eax` word.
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

## Next Exact Task (Ready for Code Execution)
1. **Branch Integration (on user confirmation):** Merge `feat/v0.4-system-bridges-sdk` (which contains `feat/v0.3-social-netcode` + `v0.4`) into `main` and push `origin/main`.
2. **Next Milestone (`M2` — Render / Overlay Bridge):** Design & implement the D3D9/DXVK-safe Render Bridge & in-game overlay on top of the frozen `v0.4` Modder SDK & `ipc-v2` bridge.
