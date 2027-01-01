# MoLo Modder SDK Guide (`v0.4`)

`#MojaveWithLove` (`MoLo`) exposes a frozen, non-destructive plugin platform for *Fallout: New Vegas* (`SteamPCR 22490`, `SteamWW 22380`, `GOG`, `Epic`, 0 DLCs through Ultimate Edition, without requiring 4GB LAA or `xNVSE`).

## 1. Non-Negotiable Platform Rules
- **ZERO Bethesda Assets:** Never bundle vanilla `.esm`, `.esp`, `.bsa`, `.bik`, or `FalloutNV.exe`.
- **Non-Destructive Game Folder:** Never write to `<GameDir>` or `<Docs>\My Games\FalloutNV\Fallout.ini`. All plugin state lives inside `MoLoHostInfoV1::plugin_data_dir_utf8` (`%LOCALAPPDATA%\MojaveWithLove\profiles\<profile_id>\plugin-data\<plugin_id>\`).
- **Universal Editions:** Never hardcode single-version Gamebryo addresses. Always resolve code targets dynamically via `MoLoHostApiV1::pattern_find_in_text`.
- **No SteamStub Tampering:** Never write `steam_appid.txt` or patch `.bind`.

## 2. Two Plugin Tiers
1. **`tier = "data-only"` (recommended default — 0 VAS overhead, 0 native code):**
   - Declares `[[vfs_layers]]` mounted into `data` (`<GameDir>\Data\`), `docs_ini` (`<Docs>\My Games\FalloutNV\`), or `plugins_txt`.
   - Cannot crash `FalloutNV.exe` and requires no SHA-256 native approval.
   - Forbidden: overriding `Data\NVSE\Plugins\molo_xnvse_shim.dll`, NTFS Alternate Data Streams (`:`), path traversal (`..`), or symlinks/reparse points. Neighbor files such as `Data\NVSE\Plugins\my_mod.ini` are allowed.
2. **`tier = "native-x86"` (32-bit x86 DLL loaded in Phase 2):**
   - Implements the frozen C11 POD ABI (`core/include/molo/molo_plugin_v1.h`), optionally wrapped with header-only C++20 helpers (`core/include/molo/molo_sdk.hpp`).
   - Protected by anti-TOCTOU `FILE_SHARE_READ` + `GetFinalPathNameByHandleW` + SHA-256 pinning and loaded strictly with `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`.
   - Protected by POD SEH quarantine (`1` fault in `Query`/`Init` -> `failed`; `>= 3` runtime faults -> non-blocking `quarantined` + out-of-process 32-bit `dump-watcher` minidump; `MoLo.Core.dll` never loads `DbgHelp.dll`).

## 3. Canonical `molo-plugin.toml`
Place your plugin folder under `%LOCALAPPDATA%\MojaveWithLove\plugins\<plugin_id>\`:

```toml
id = "hello_molo_plugin"          # regex ^[a-z][a-z0-9_-]{2,31}$
version = "0.4.0"
api_version = 1                   # strictly 1 for molo_plugin_v1.h
min_core_version = "0.4.0"
tier = "native-x86"               # "data-only" | "native-x86"
entry = "hello_molo_plugin.dll"   # required for native-x86
priority = 100                    # deterministic (priority, id) order
supported_editions = ["SteamPCR", "SteamWW", "GOG", "Epic"]
dependencies = []
conflicts = []
requires_capabilities = []
capabilities = ["log", "ipc", "pattern_scan", "hooks_mid", "bridge_query"]
tick_budget_us = 250              # host-clamped <= 1000
ipc_rate_limit_per_sec = 20       # host-clamped <= 60
```

Available capabilities: `log`, `ipc`, `pattern_scan`, `hooks_mid`, `hooks_inline_unsafe`, `main_loop_tick`, `bridge_query`, `xnvse_bridge`. Ungranted capabilities are `NULL` in `MoLoHostApiV1`.

## 4. Developer CLI (`molo-sdk`) & `dev_mode`
```powershell
# Scaffold a new native-x86 plugin
.\apps\launcher\src-tauri\target\release\molo-sdk.exe new my_mod .\out

# Validate molo-plugin.toml before launching
.\apps\launcher\src-tauri\target\release\molo-sdk.exe validate-manifest .\examples\hello_molo_plugin\molo-plugin.toml

# Compute lowercase SHA-256 for trust pinning
.\apps\launcher\src-tauri\target\release\molo-sdk.exe hash .\core\build\Release\hello_molo_plugin.dll
```
Enable **«Режим разработчика (`dev_mode`)»** on your test profile under **«Плагины и данные»**: rebuilt DLLs are flagged yellow with a 1-click **«Переподтвердить SHA-256»** button while production profiles block untrusted hash mismatches outright.

## 5. Frozen C11 ABI & C++20 Wrapper (`molo_plugin_v1.h` + `molo_sdk.hpp`)
- Required `__cdecl` exports: `MoLoPlugin_Query`, `MoLoPlugin_Init`, `MoLoPlugin_Shutdown` (use `MOLO_DEFINE_PLUGIN(YourClass)` in C++20 so C++ exceptions never leak across the DLL boundary as raw SEH `0xE06D7363`).
- Use `hook_create_mid` as the safe default:
  - Preserves `GetLastError()` before and after callbacks.
  - Masks writable `eflags` to status bits (`0x000008D5` — protects `TF`/`DF`/`IF`).
  - Rolls back registers on SEH fault and quarantines after 3 faults without breaking chained hooks of other plugins.
  - Re-entrant calls (`hook_create_*`, `hook_destroy`, `ipc_register_handler`, `ipc_unregister_handler`, `register_tick`, `unregister_tick`) from inside any `MidHook` return `MOLO_ERR_WOULD_DEADLOCK` (`-5`).
- `hook_create_inline_unsafe` is reserved for entry-point calling-convention detours (`__cdecl`/`__stdcall`/`__thiscall`/`__fastcall`) through the permanent W^X `PAGE_EXECUTE_READ` 64 KiB slab (`<= 64` slots per plugin); `hook_destroy` is strictly disable-only.
- **Future M2–M5 Bridges (`query_bridge`):** `MoLoHostApiV1::query_bridge(host_ctx, bridge_id, min_abi_ver, out_abi_ver)` always returns `NULL` in `v0.4` and reserves the ABI slot for future host-owned bridges (`molo.render`, `molo.audio_dialogue`, `molo.anim_face`, `molo.vehicle`, `molo.save_graph`) with zero ABI breakage.

## 6. Reference Template
See [`examples/hello_molo_plugin/`](../../examples/hello_molo_plugin/) for a complete, buildable 32-bit C++20 example plugin.
