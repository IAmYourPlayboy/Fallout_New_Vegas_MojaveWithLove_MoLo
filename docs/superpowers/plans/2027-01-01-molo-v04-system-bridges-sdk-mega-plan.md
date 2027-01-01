# `#MojaveWithLove` (`MoLo`) `v0.4` — System Bridges & Modder SDK Mega-Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Построить трёхслойную системную шину `MoLo ↔ OS/VFS ↔ FalloutNV.exe` и замороженный C-ABI Modder SDK (Approach A), сначала обкатав на ней собственные фичи (`molo_ini_vfs_preset`, `molo_save_atlas` и `examples/hello_molo_plugin/`) и починив все 11 подтверждённых багов живого `v0.2`, а затем открыв ровно тот же ABI сторонним моддерам без единой записи в папку игры.

**Architecture:** Approach A состоит из трёх изолированных слоёв: Слой 1 — 2-фазный синхронный запуск (`STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, Phase 1 барьер ДО `ResumeThread`) и собственный 8-хуковый `ntdll`-VFS (`SafetyHook` + decoder-only `Zydis`) с 100% неразрушающим `overwrite\` + `whiteout` + 2×2 rename и out-of-process 32-битным `dump-watcher`; Слой 2 — неблокирующий 3-очередной Named Pipe протокол `ipc-v2` (13 типов) со стыком в `v0.3` (`UiGate` + `IpcBridgeActivitySource`); Слой 3 — замороженный C POD ABI `molo_plugin_v1.h`, header-only C++20 `molo_sdk.hpp`, pre-emitted постоянный W^X `64 KiB` `SafetyHook` slab с `query_bridge` слотом под M2–M5 (`bridges.hpp`), anti-TOCTOU SHA-256 pinning и опциональный `/MT` виртуальный `molo_xnvse_shim.dll`.

**Tech Stack:** C++20 `Win32 x86` (MSVC `/W4 /permissive- /Zc:__cplusplus /EHsc /utf-8`, VS 18 CMake `4.3.1-msvc1` `-G "Visual Studio 18 2026" -A Win32`, `SafetyHook` + decoder-only `Zydis`, `nlohmann/json v3.11.3`, `Catch2 v3.7.1`), Rust `1.99+` + `Tauri v2` + `tokio` + `windows 0.58` (`Win32_Security`, `Win32_Security_Authorization`, `Win32_System_IO`) + `toml 0.8`, React 19 + strict TypeScript (`"strict": true`, `noUncheckedIndexedAccess: true`), Windows PowerShell 5.1.

**Spec:** [2027-01-01-molo-system-bridges-sdk-design.md](file:///d:/Projects/MojaveWithLove/docs/superpowers/specs/2027-01-01-molo-system-bridges-sdk-design.md) (`v10`, `CRITICAL=0, IMPORTANT=0`) и стык `v0.3`: [2027-01-01-molo-v03-social-netcode-master-plan.md](file:///d:/Projects/MojaveWithLove/docs/superpowers/plans/2027-01-01-molo-v03-social-netcode-master-plan.md) (`v16`, `CRITICAL=0, IMPORTANT=0, MINOR=0`).

## Global Constraints

- **ZERO Bethesda Assets:** ни одного `.esm`, `.esp`, `.bsa`, `.bik`, `.nif`, `.dds`, `.lip`, `.egm`, `.tri`, `.ogg`, `.mp3`, `.wav`, `FalloutNV.exe`, `FalloutNVLauncher.exe` в репозитории; `powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1` обязателен перед каждым коммитом.
- **Non-Destructive Game Folder:** `0` записей и `0` модификаций внутри каталога игры (`Steam/GOG/Epic`); все конфиги, кэши, логи, дампы, `overwrite\` и `vfs-manifest-<session_id>.json` живут строго в `%LOCALAPPDATA%\MojaveWithLove\`.
- **SteamStub Purity:** никогда не патчить/не хукать `.bind` секцию SteamStub и никогда не писать `steam_appid.txt` в папку игры.
- **Universal Editions & 2 GB VAS:** равная поддержка `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic`, от `0` DLC (`FalloutNV.esm` + `FalloutNV_lang.esp`) до Ultimate Edition, при `characteristics = 0x0102` (без 4GB LAA — жёсткий потолок **2 ГБ VAS**) и без требования `xNVSE`; `0` захардкоженных адресов движка (только `PatternScanner`).
- **Windows Toolchain & PowerShell 5.1:** всегда использовать VS18 CMake/CTest (`C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe` и `ctest.exe`), НЕ Strawberry Perl `cmake`; в PowerShell 5.1 не использовать `&&` / `||`.
- **Strict Coding Standards:** C++20 `/W4 /permissive- /Zc:__cplusplus /EHsc`, `WIN32_LEAN_AND_MEAN` + `NOMINMAX` до `<Windows.h>`, POD-only SEH функции (без `C2712`), `0` I/O/locks/wait в `DllMain`; Rust — `0` `.unwrap()`/`.expect()` в production, `clippy --all-targets -- -D warnings`, `cargo fmt --check`; TS — `0` `any`, русские строки UI в `src/i18n/ru.ts`.
- **Strict `REJECT_BLOAT` (не возвращаться!):** запрещены `usvfs` (GPLv3), Windows `ProjFS`, `MinHook`/`Detours`, encoder/formatter `Zydis`, хуки сверх 8 NT-функций (`NtCreateSection`, `NtReadFile`, `NtQueryInformationFile`, `FileBasicInformation`, `NtDuplicateObject`), виртуализация реестра, JIT-трамплины для `hook_create_inline_unsafe`, mTLS на локальном Named Pipe, SQLite для `save_atlas`, `FreeLibrary` на сторонних DLL, внутрипроцессный `DbgHelp.dll`, Lua/JS VFS, сторонние `.exe`-плагины и `register_bridge` в `v0.4`.

## Review Focus

Пять классов отказов и крайних входных условий, вытекающих из спеки `v10`, которые легко пропустить на happy-path юнитах и которые жёстко закреплены конкретными задачами и адверсариальными тестами:

1. **Двуххэндловое удаление файла в `overwrite\` (`FILE_DELETE_ON_CLOSE` + второй открытый хэндл):** без общей refcounted `OverwritePathState` и защёлки `delete_pending = true` на закрытии первого хэндла файл нижнего слоя «воскресает» зомби при закрытии второго хэндла → закреплено в `Task 2.4` и тесте `B4`.
2. **Cross-volume (`D:\ ↔ C:\`) `FileRenameInformation(Ex)` с `ReplaceIfExists = TRUE` и ошибкой удаления `src`:** наивный откат удаляет уже существовавший `dst`, а наивный `Case 4` branch 2 оставляет ключ `src` в path-таблице `overwrite\` и алиасит будущий файл с `%TEMP%` → закреплено в `Task 2.5` и тестах `B5`, `B6`.
3. **Унаследованный старый `MOLO_SESSION_ID` / `MOLO_INIT_HANDLES` после self-relaunch SteamStub:** без приоритетной проверки `expected_pid == GetCurrentProcessId()` (включая чтение `Phase1State.expected_pid` в `steam_attach` ДО сверки `MOLO_SESSION_ID`!) дочерний процесс отклоняет новый `active-session.json` или пытается ждать мусорные хэндлы → закреплено в `Task 0.2` и тестах `A2`, `A3`.
4. **Re-entrant teardown и AB-BA deadlock из `hook_create_mid` / `IpcRouter` / `Tick` + порча `LastError` и системных флагов `EFLAGS`:** без единого TLS-списка `g_hook_frame_tls_slot` (запрет при ЛЮБОМ фрейме `MID_HOOK`), маски `eflags = 0x000008D5` и двойного `SetLastError(saved_err)` (ДО `callback` и на ОБОИХ выходах!) плагины вешают игру или ломают Win32/Gamebryo → закреплено в `Task 3.2` и тестах `D2`, `D3`.
5. **Переполнение стека `0xC00000FD`, шторм одновременных фолтов и внезапная смерть `dump-watcher`:** без `alignas(8) std::atomic<uint64_t>` `seq`/`done_seq`, прямого копирования `EXCEPTION_RECORD32`/`CONTEXT32` в `CrashMailbox`, проверки `_resetstkoflw() == 0` и `rc != WAIT_OBJECT_0` break цикл ожидания зависает или роняет процесс повторным фолтом → закреплено в `Task 0.3` и тестах `C2`, `C3`.

---

## §0. Полная матрица трассируемости находок (`v1 → v10` + 11 багов живого `v0.2`)

| ID | Источник (Раунд / § спеки) | Суть находки / жёсткий инвариант | Задачи | Адверсар. тесты |
|---|---|---|---|---|
| `F01` | `v0.2` Bug #1; §0.3, §1.1 | Безусловное чтение `active-session.json`; приоритет `expected_pid` (JSON и `Phase1State.expected_pid` в `steam_attach`) ДО сверки `MOLO_SESSION_ID`; игнор `MOLO_INIT_HANDLES` при заданном `crash_shm_name`; перенос `PatternScanner`/`ComputeFileSha256Hex`/плагинов в Phase 2; POD SEH на PE > 4096 B; синхронизация `core_version` в `module.hpp:33` | `Task 0.2`, `Task 3.4` | `A1`, `A2`, `A3` |
| `F02` | `v0.2` Bug #2; R1–R7, `v8–v10` §1.1 | Phase 0 `RunDirect` gate без `steam_appid.txt` + `select_launch_mode`; `relaunch_attach` держит `LaunchGuard` в `Launching`, генерирует новый `session_id`/`pipe_name` + `expected_pid`, инжектит через `--mode attach-pid --pid <pid>`; в `steam-attach` сам `bootstrap` спавнит `dump-watcher` и пишет `watcher_pid`/`expected_pid` в `Phase1State` ДО `InjectDll32`; `OpenProcess` проверяет образ `molo-bootstrap-x86.exe` | `Task 0.1`, `Task 0.2` | `A1`, `A2`, `A3` |
| `F03` | R3–R7, `v8–v10` §1.1 | `STARTUPINFOEXW` (`bInheritHandles=TRUE`, `EXTENDED_STARTUPINFO_PRESENT`, `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), `DuplicateHandle(hGameInheritable)`, `dump-watcher` получает хэндлы ТОЛЬКО через CLI (0 `MOLO_INIT_HANDLES` в env), оба потомка сразу сбрасывают `HANDLE_FLAG_INHERIT`, Phase 1 барьер ДО `ResumeThread`, раздельные `hWatcherProcess` и `watcher_pid` | `Task 0.2`, `Task 0.3` | `A4` |
| `F04` | `v0.2` Bug #3 & #4; `v8` §0.3, §2.2 | Единый async `WriteLoop` владеет И Named Pipe, И `molo-core.log`; на `pending_shutdown` timeout `WriteExact` режется остатком `200 ms`; все `nlohmann::json::parse` -> `parse(..., nullptr, false)` и `dump` -> `dump(-1, ' ', false, replace)` (0 `std::terminate` на битом UTF-8) | `Task 0.4` | `A5`, `E2`, `E3` |
| `F05` | `v0.2` Bug #5; `v8–v9` §0.3, §2.2 | Замена UAF `SetMessageHandler` на `IpcRouter` с `active` + `in_flight_count` ожиданием + `worker_queue(256)` и `game_tick_queue(64)` (`<= 250 µs/frame`) + TLS-защита от self-deadlock | `Task 1.2` | `D3`, `E2` |
| `F06` | `v0.2` Bug #6; `v8` §0.3, §2.1–2.2 | `pipe_server.rs`: 3 bounded-очереди (`ctrl 128/256 KiB`, `plugin 128/64 KiB`, `log 256`), `try_send` на входящих `plugin`/`log`, `biased;` `select!` + per-flush cap `<= 16`, `.first_pipe_instance(true)` + `.max_instances(1)` + explicit user-SID DACL, PID/image verify и `disconnect()` retry ДО `tokio::io::split`, немедленный resolve `pending_pings` ДО `ctrl_tx.send().await` | `Task 0.5`, `Task 1.1` | `E1`, `E2`, `E3` |
| `F07` | `v0.2` Bug #7; `v8` §0.3, §1.2, §4 | `DllMain(DLL_PROCESS_DETACH)` при ЛЮБОМ `lpReserved` — строго non-blocking (`g_vfs_armed.store(false, release)` + `SetEvent`), 0 `join()`/`200 ms`/`DetachAll()`; `LdrUnregisterDllNotification` + `200 ms` drain -> `core.shutdown` строго вне `DllMain` (`kMessage_ExitGame`); `!pRtlDllShutdownInProgress()` на входе всех 8 NT-хуков; immortal VFS state | `Task 0.4`, `Task 2.1`, `Task 3.4` | `A5`, `F3` |
| `F08` | `v0.2` Bug #8; R5–R7, `v8–v10` §0.3, §3.4 | Удаление `dbghelp` из `molo_core_lib` (`core/CMakeLists.txt:53`); 32-bit out-of-process `dump-watcher` (`LOAD_LIBRARY_SEARCH_SYSTEM32`); `2048 B hSharedMem` (`128 B Phase1State` + `CrashMailbox`), `alignas(8) std::atomic<uint64_t> seq/done_seq`, `{IDLE..DUMPING}`, прямое копирование `EXCEPTION_RECORD32`/`CONTEXT32`, `_resetstkoflw() == 0` guard, `auto-reset hCrashReq/hCrashDone`, `while (done_seq < my_seq)` + `rc != WAIT_OBJECT_0` break, `ClientPointers=FALSE`, `local_er.ExceptionRecord=nullptr`, `NumberParameters<=15`, regex `module_id`, ротация `<= 2/mod`, `<= 8 total` | `Task 0.3` | `C1`, `C2`, `C3`, `C4` |
| `F09` | `v0.2` Bug #9; §0.3, §4 | Удаление неиспользуемых `NVSEPlugin_*` из `MoLo.Core.dll`; виртуальный `/MT` `molo_xnvse_shim.dll` (`GetModuleHandleW`+`GetProcAddress`, `GetPluginHandle()`, `isEditor==0`, `QueryInterface!=nullptr`, sync `RegisterListener` в `NVSEPlugin_Load`, `g_phase2_ready`, `main_loop_tick` на первом реальном `kMessage_MainGameLoop`, `kMessage_ExitGame` clean shutdown) | `Task 0.4`, `Task 3.4` | `F3` |
| `F10` | `v0.2` Bug #10; `v8` §0.3, §5 | `Cargo.toml`: `Win32_Security`, `Win32_Security_Authorization`, `Win32_System_IO`, `toml 0.8`; `atomic_write_bytes(..., replace_existing: bool)` с `file.sync_all()` | `Task 0.5` | `E1`, `F2` |
| `F11` | `v0.2` Bug #11; `v8` §0.3, §2.3 | `BridgeSnapshot.state_rev: u64` + `capabilities`/`vfs_status`/`plugin_statuses`/`save_events(32)`; `UiGate` инициализируется безусловно даже при `net_enabled = false`; `IpcBridgeActivitySource` (`30 s` fallback -> `FosActivitySource`) | `Task 0.5`, `Task 1.3` | `E4`, `E5` |
| `F12` | R1–R7, `v8–v10` §1.2 | Безусловный редирект всех creating dispositions (`FILE_CREATE`, `FILE_OPEN_IF`, `FILE_OVERWRITE_IF`, `FILE_SUPERSEDE`) на несуществующих защищённых путях в `overwrite\` независимо от `DesiredAccess`; пер-профильный `overwrite\Data\NVSE\` (никогда `runtime\vfs-dirs\`); `FILE_CREATE` collision; `FILE_OPEN+DELETE` whiteout check ДО снятия `DELETE`; `FILE_OVERWRITE` -> `FILE_OVERWRITE_IF` без CoW | `Task 2.2` | `B1`, `B3` |
| `F13` | `v8–v10` §1.2 | Отказ от eager CoW на `MAXIMUM_ALLOWED` (0 копирования `.esm`/`.bsa`); во всех 3 защищённых зонах (кроме `Saves\`) явная замена `MAXIMUM_ALLOWED` -> `FILE_GENERIC_READ | FILE_EXECUTE | READ_CONTROL | SYNCHRONIZE`, снятие `DELETE | FILE_WRITE_ATTRIBUTES | FILE_WRITE_EA | WRITE_DAC | WRITE_OWNER` (+ dir write flags на существующих каталогах защищённых зон); сброс `FILE_ATTRIBUTE_READONLY` на виртуальных INI | `Task 2.2`, `Task 2.3` | `B2`, `F1` |
| `F14` | `v8–v10` §1.2 | `OverwritePathState` из преаллоцированного immortal-пула (`wchar_t folded_path[1024], open_count, delete_pending`, `0` аллокаций под `g_vfs_srwlock`), защёлка `opened_delete_on_close -> delete_pending = true`, unhooked `orig_NtQueryAttributesFile` вне `SRWLOCK` на `open_count 1->0`; эмуляция `FileDispositionInformation/Ex(64)` на защищённых хэндлах + POSIX whiteout + rollback; `NtClose` erase строго ДО `orig_NtClose` | `Task 2.1`, `Task 2.4` | `B3`, `B4`, `B9` |
| `F15` | R4–R7, `v8–v10` §1.2 | Полная матрица 2×2 Non-Destructive Rename (`FileRenameInformation/Ex(65)`): свежий буфер с `RootDirectory = nullptr`, merged VFS `ReplaceIfExists` проверка (исключая `folded(src)==folded(dst)`), `ByteOffset=0` чтение из `FileHandle` / reopen, `FileDispositionInformation(TRUE)` удаление `src`, безопасный откат ТОЛЬКО нового `dst`, 3 явные ветки `Case 4` (`overwrite\` -> `overwrite\` switch key; `overwrite\` -> `%TEMP%` delete `src` key & detach; cross-volume keep `src` + `whiteout_committed=true`), `Saves\*.fos.tmp -> *.fos` | `Task 2.5` | `B5`, `B6` |
| `F16` | R2–R7 §1.2 | `NtQueryDirectoryFile/Ex`: refcounted `DirHandleState`/`DirSnapshot` + per-handle `SRWLOCK`, 8 классов (вкл. `38`, `60`, `63` `FILE_ID_128`), 8-байтный `NextEntryOffset`, `STATUS_BUFFER_OVERFLOW`/`STATUS_INFO_LENGTH_MISMATCH`/`STATUS_NO_SUCH_FILE`/`STATUS_NO_MORE_FILES`, DOS-маски + sticky pattern, `QueryFlags`, `Event`, POD SEH на user buffer, 32-слотовое POD-кольцо телеметрии | `Task 2.1`, `Task 2.3` | `B7`, `B9` |
| `F17` | R2–R7, `v8–v9` §1.2, §3.1 | `RootDirectory != nullptr` (таблица хэндлов -> `FILE_TYPE_DISK` + `GetFinalPathNameByHandleW` вне `SRWLOCK`), 8.3 `GetLongPathNameW` (Win32-нормализация существующего родительского префикса + лист), `TlsAlloc()` с save/restore `LastError`, `wchar_t[1024]`, `RtlDowncaseUnicodeString`, защита `Data\NVSE\Plugins\molo_xnvse_shim.dll` (но разрешение соседних `*.ini`), запрет NTFS ADS `:` и reparse points в `[[vfs_layers]]` | `Task 2.1`, `Task 2.6`, `Task 3.3` | `B8` |
| `F18` | `v8–v9` §2.1 | Канонический `ipc-v2` (ровно 13 типов, включая `log.event`, `core.fault`, `plugin.msg` с обязательным non-null `plugin_id`), `v: 1` compat (`1 MiB`) + `v: 2` (`262_144 B` / `65_536 B`), `min_ipc_version: 1, max_ipc_version: 2` | `Task 1.1` | `E2`, `E3` |
| `F19` | `v8–v10` §3.1–3.3 | 2 пользовательских тира (`data-only`, `native-x86`) + 3-файловый сплит (`molo-plugin.toml` / `molo.config.json` / `vfs-manifest-<session_id>.json`, C++ не парсит TOML); канонический C11/C++20 `molo_plugin_v1.h` (`#pragma pack(push, 8)`, `__cdecl`, `MoLoBool=uint8_t`, `uint32_t edition`, `MoLoHostInfoV1` с `plugin_data_dir_utf8` и БЕЗ `pipe_name_utf8`, `pattern_find_in_text`, `register_tick`, `register_capability_listener`, `query_bridge` слот под M2–M5 `molo.*`) + header-only `molo_sdk.hpp` + `CAbiPluginAdapter` | `Task 3.1`, `Task 3.3` | `D1` |
| `F20` | R4–R7, `v8–v10` §3.4 | Постоянный pre-emitted W^X `64 KiB` slab (`2048 × 32 B`, `PAGE_EXECUTE_READ`, `<= 64` слотов/плагин -> `MOLO_ERR_OUT_OF_SLOTS`, 21 B стаб, `static_assert` на `atomic<uint8_t>`); `hook_create_mid` snapshot/rollback + маска `eflags = 0x000008D5` + `saved_err` восстановлен ДО `callback` и на ОБОИХ выходах + ISO C++20 Dekker `seq_cst`; `hook_create_inline_unsafe` disable-only `hook_destroy`; детерминированный chaining `(priority, id)` | `Task 3.2` | `D2`, `D4` |
| `F21` | `v9–v10` §3.4 | Единая TLS-защита `g_hook_frame_tls_slot` (`MID_HOOK`, `IPC`, `TICK`): наличие ЛЮБОГО фрейма `MID_HOOK` (защита от AB-BA!) или совпадение `(frame_kind, slot_ptr)` возвращает `MOLO_ERR_WOULD_DEADLOCK`; неблокирующий SEH авто-карантин (`1` Query/Init -> `failed`, `>= 3` runtime -> `quarantined` + `core.fault`); Tick-Budget Watchdog (`QPC`, `> 2 ms` за 60 кадров -> `10 Hz` + `budget_exceeded`, `> 500 ms` hang) | `Task 1.2`, `Task 3.2` | `D3`, `D6` |
| `F22` | `v8` §3.1 | Anti-TOCTOU `FILE_SHARE_READ` + `GetFinalPathNameByHandleW` + `SHA-256` pinning + `LoadLibraryExW(LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)`; профильный opt-in `dev_mode` (жёлтый бейдж + 1-клик re-trust) и CLI `molo-sdk` (`validate-manifest | hash | new`) | `Task 3.3` | `D5` |
| `F23` | `v8` §5 | `molo_save_atlas` (built-in Rust поверх расширенного `v0.3 fos.rs`): RGB24 `cache\thumbs\<sha256>.png` с fuzz-лимитами (`w/h ∈ 1..=4096`, `<= 48 MiB`, `declared <= remaining`) + `CP1251/1250/1252`; откат пишет `<new>.nvse` ПЕРЕД `<new>.fos` с `atomic_write_bytes(..., replace_existing = false)` + `sync_all()` + suppression-сет; `FILE_SHARE_READ|WRITE|DELETE` + debounced `ReadDirectoryChangesW` без `*.tmp`; `save-atlas.json`; SHA-256 кэш `max 50 / 512 MiB`; рёбра `xnvse | header_monotonic | unlinked` | `Task 4.1` | `F2` |
| `F24` | `v8` §5 | 3-целевой dogfooding: `molo_ini_vfs_preset` (`data-only` + Layer 1 на `ReadOnly Fallout.ini`), `molo_save_atlas` (built-in Rust), и реальный C++20 шаблон `examples/hello_molo_plugin/` (полный C-ABI + SEH-карантин + `dump-watcher`) + гайд моддера | `Task 2.6`, `Task 4.1`, `Task 4.2` | `F1`, `F2`, `F4` |

---

## §1. Полная карта файлов (File Map)

### 1.1 C++20 `Win32 x86` Core (`core/`)
- `[Modify]` `core/CMakeLists.txt` — удалить `dbghelp` из `molo_core_lib` (строка 53); добавить `FetchContent` с pinned SHA-256 `URL_HASH` для `SafetyHook` и decoder-only `Zydis` (`ZYDIS_BUILD_TOOLS=OFF`, `ZYDIS_BUILD_EXAMPLES=OFF`, `ZYDIS_NO_ENCODER=ON`, `ZYDIS_NO_FORMATTER=ON`); добавить таргеты `molo_xnvse_shim` (`/MT`), `molo_vfs_tests`, `molo_sdk_tests`, `hello_molo_plugin`.
- `[Create]` `core/include/molo/phase1_shared.hpp` — POD-контракт `2048 B hSharedMem`: `Phase1State` (`128 B`, раздельные `expected_pid`, `watcher_pid`, `hWatcherProcess`, `Phase1Status`, `phase1_duration_ms`, `vfs_rules_count`) + `CrashMailbox` (`alignas(8) std::atomic<uint64_t> seq/done_seq`, `CrashState {IDLE..DUMPING}`, `EXCEPTION_RECORD32`, `CONTEXT32`, `faulting_tid`, `module_id[33]`, `dropped_crash_dumps`).
- `[Create]` `core/include/molo/ipc_router.hpp` + `[Create]` `core/src/ipc/ipc_router.cpp` — потокобезопасный `IpcRouter` (`active` + `in_flight_count`, `worker_queue(256)`, `game_tick_queue(64)`, TLS-фрейм `IPC`, маршрутизация 13 типов `ipc-v2`).
- `[Create]` `core/include/molo/vfs_manifest.hpp` + `[Create]` `core/src/vfs/vfs_manifest.cpp` — парсер `runtime\vfs-manifest-<session_id>.json` (non-throwing `nlohmann::json::parse(..., nullptr, false)`).
- `[Create]` `core/include/molo/vfs_path.hpp` + `[Create]` `core/src/vfs/vfs_path.cpp` — `TlsAlloc()` `g_vfs_tls_slot`, `wchar_t[1024]`, `RtlDowncaseUnicodeString`, `RootDirectory` + `FILE_TYPE_DISK`, Win32-нормализованный 8.3 `GetLongPathNameW`, классификатор 4 зон, immortal `SRWLOCK`-таблицы и преаллоцированный пул `OverwritePathState`.
- `[Create]` `core/include/molo/vfs_hooks.hpp` + `[Create]` `core/src/vfs/vfs_hooks.cpp` — 8 `SafetyHook`-хуков 32-bit `ntdll.dll` (`NtCreateFile`, `NtOpenFile`, `NtQueryAttributesFile`, `NtQueryFullAttributesFile`, `NtQueryDirectoryFile`, `NtQueryDirectoryFileEx`, `NtSetInformationFile` [disposition + 2×2 rename], `NtClose`) + 32-слотовое POD-кольцо телеметрии + пассивный наблюдатель `Saves\`.
- `[Create]` `core/include/molo/molo_plugin_v1.h` — замороженный чистый C11/C++20 POD ABI (`#pragma pack(push, 8)`, `__cdecl`, `MoLoBool`, `uint32_t edition`, `MoLoHostInfoV1`, `MoLoHostApiV1` со слотом `query_bridge`, `MOLO_ERR_*`).
- `[Create]` `core/include/molo/molo_sdk.hpp` — header-only C++20 обёртка поверх `molo_plugin_v1.h` (RAII-гарды + `try/catch` макрос 3 экспортов).
- `[Create]` `core/include/molo/hook_slab.hpp` + `[Create]` `core/src/sdk/hook_slab.cpp` — постоянный W^X `64 KiB` slab (`2048 × 32 B`, `PAGE_EXECUTE_READ`), `hook_create_mid` (snapshot/rollback, `eflags` mask `0x000008D5`, `LastError`, Dekker `seq_cst`), `hook_create_inline_unsafe` (disable-only), TLS `g_hook_frame_tls_slot` (`MID_HOOK`/`IPC`/`TICK`).
- `[Create]` `core/include/molo/cabi_plugin_adapter.hpp` + `[Create]` `core/src/sdk/cabi_plugin_adapter.cpp` — `CAbiPluginAdapter : IMoLoModule`, anti-TOCTOU `FILE_SHARE_READ` + `GetFinalPathNameByHandleW` + `SHA-256` + `LoadLibraryExW(LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)`, SEH авто-карантин + Tick-Budget Watchdog.
- `[Create]` `core/src/bootstrap/dump_watcher.cpp` — out-of-process 32-bit `dump-watcher` (`--mode dump-watcher`, CLI-хэндлы, `LOAD_LIBRARY_SEARCH_SYSTEM32`, `ClientPointers=FALSE`, ротация `<= 2/mod`, `<= 8 total`).
- `[Create]` `core/src/xnvse_shim/shim_main.cpp` — `/MT` виртуальный `molo_xnvse_shim.dll`.
- `[Modify]` `core/src/bootstrap/main.cpp` — `STARTUPINFOEXW` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, `--mode attach-pid --pid <pid>`, `--mode dump-watcher` диспатч, Phase 1 wait ДО `ResumeThread`, спавн `dump-watcher` в `steam-attach` с записью `Phase1State.expected_pid` и `watcher_pid`.
- `[Modify]` `core/include/molo/module.hpp`, `core/src/module_host.cpp`, `core/src/core_runtime.cpp`, `core/src/dllmain.cpp`, `core/src/ipc/pipe_client.cpp`, `core/src/modules/heartbeat_module.cpp`, `core/src/session_handshake.cpp` — починка багов #1–#9 `v0.2` (Phase 1/Phase 2, async `WriteLoop`, non-throwing JSON, non-blocking `DllMain`, `LdrRegisterDllNotification`, интеграция `IpcRouter`, VFS и `CrashMailbox`).
- `[Create]` `core/tests/test_phase1_crash_mailbox.cpp`, `core/tests/test_ipc_router.cpp`, `core/tests/test_vfs_path.cpp`, `core/tests/test_vfs_hooks.cpp`, `core/tests/test_hook_slab.cpp`, `core/tests/test_cabi_sdk.cpp`, `core/tests/test_c11_abi.c`, `core/tests/test_xnvse_shim.cpp` — юнит- и стресс-тесты C++/C11.

### 1.2 Контракт IPC (`shared/schemas/`)
- `[Create]` `shared/schemas/ipc-v2.schema.json` — каноническая схема 13 типов `ipc-v2` + правила совместимости с `v: 1`.

### 1.3 Rust Launcher (`apps/launcher/src-tauri/`)
- `[Modify]` `apps/launcher/src-tauri/Cargo.toml` — добавить `Win32_Security`, `Win32_Security_Authorization`, `Win32_System_IO` в `windows = "0.58"` и `toml = "0.8"`; добавить бинарник `molo-sdk` (`src/bin/molo_sdk.rs`).
- `[Modify]` `apps/launcher/src-tauri/src/config.rs` — `atomic_write_bytes(path, bytes, replace_existing: bool)` с `file.sync_all()`.
- `[Modify]` `apps/launcher/src-tauri/src/ipc/pipe_server.rs` + `src/ipc/protocol.rs` — user-SID DACL, `.max_instances(1)`, PID/image verify и `disconnect()` ДО `split`, 3 bounded-очереди + `biased;` `select!` (cap `<= 16`), 13 типов `ipc-v2` + `v: 1` compat.
- `[Modify]` `apps/launcher/src-tauri/src/launcher/bootstrap.rs` + `src/commands.rs` + `src/lib.rs` — `RunDirect` default + `relaunch_attach` (новый `session_id`, `expected_pid`, `--mode attach-pid`), `BridgeSnapshot.state_rev`, безусловный `UiGate` даже при `net_enabled = false`, команды `get_bridge_state`, Save Atlas и Plugin Trust (`dev_mode`).
- `[Create]` `apps/launcher/src-tauri/src/bridges/activity_source.rs` — `IpcBridgeActivitySource` поверх `v0.3 trait ActivitySource` (`30 s` fallback -> `FosActivitySource`).
- `[Create]` `apps/launcher/src-tauri/src/bridges/vfs_manifest.rs` — компилятор `molo_ini_vfs_preset` + `plugins/<id>/molo-plugin.toml` -> `runtime/vfs-manifest-<session_id>.json`.
- `[Create]` `apps/launcher/src-tauri/src/bridges/plugins_manifest.rs` — парсер/валидатор `molo-plugin.toml`, топологическая сортировка `(priority, id)`, граф зависимостей/конфликтов, SHA-256 pinning и `dev_mode` re-trust.
- `[Create]` `apps/launcher/src-tauri/src/bridges/save_atlas.rs` + `[Modify]` `apps/launcher/src-tauri/src/fos.rs` — расширение `fos.rs` (RGB24 `cache/thumbs/<sha256>.png` + `*.nvse` + fuzz-лимиты) + `molo_save_atlas` (`save-atlas.json`, `ReadDirectoryChangesW`, suppression-сет, SHA-256 кольцо `max 50 / 512 MiB`, откат `.nvse` до `.fos`).
- `[Create]` `apps/launcher/src-tauri/src/bin/molo_sdk.rs` — компактный CLI `molo-sdk` (`validate-manifest | hash | new`).
- `[Create]` `apps/launcher/src-tauri/tests/live_v04_smoke.rs` — живые `--ignored` smoke-тесты на `SteamPCR 22490` (`601/601` + `ReadOnly Fallout.ini` + `hello_molo_plugin` + `dump-watcher`).

### 1.4 Frontend UI (`apps/launcher/src/`), эталонный плагин и доки
- `[Modify]` `apps/launcher/src/hooks/useMoLoBridge.ts` + `src/types/ipc.ts` + `src/i18n/ru.ts` — `state_rev`, `capabilities`, `vfs_status`, `plugin_statuses`, `save_events`, жёлтый бейдж `dev_mode` + 1-клик re-trust.
- `[Create]` `apps/launcher/src/views/SaveAtlasView.tsx` + `[Modify]` `apps/launcher/src/views/PluginsView.tsx` — дерево сохранений «корни дерева» и управление `data-only` / `native-x86` плагинами.
- `[Create]` `examples/hello_molo_plugin/CMakeLists.txt`, `molo-plugin.toml`, `plugin.cpp` — реальный C++20 `native-x86` эталонный плагин-шаблон.
- `[Create]` `docs/sdk/modder-sdk-guide.md` — документация для сторонних моддеров.

---

## Фаза 0 — Эмпирический Gate `RunDirect` и Hardening 11 багов живого `v0.2`

### Task 0.1: Phase 0 Gate (`RunDirect` без `steam_appid.txt`) + `select_launch_mode` и `relaunch_attach`

**Files:**
- Modify: `apps/launcher/src-tauri/src/launcher/bootstrap.rs:14-105,215-310`
- Modify: `apps/launcher/src-tauri/src/commands.rs`
- Test: `apps/launcher/src-tauri/src/launcher/bootstrap.rs` (unit tests) + `apps/launcher/src-tauri/tests/live_pcr_smoke.rs`

**Interfaces:**
- Consumes: `crate::discovery::{Edition, GameInstallation}`, `crate::config::atomic_write_string`
- Produces:
  - `pub enum LaunchMode { Direct, RelaunchAttach { pid: u32 }, SteamAttach }`
  - `pub struct SessionHandshakeFile { pub session_id: String, pub pipe_name: String, pub edition: String, pub expected_exe_path: String, pub expires_at_unix_ms: u64, pub config_path: Option<String>, pub min_ipc_version: u32, pub max_ipc_version: u32, pub vfs_manifest_path: Option<String>, pub launch_mode: String, pub expected_pid: Option<u32>, pub crash_shm_name: Option<String>, pub crash_req_event: Option<String>, pub crash_done_event: Option<String>, pub watcher_pid: Option<u32> }`
  - `pub fn select_launch_mode(inst: &GameInstallation) -> LaunchMode`
  - `pub fn check_steam_active_process() -> Result<u32, MoLoError>` (проверка `HKCU\Software\Valve\Steam\ActiveProcess`: `ActiveUser != 0`, процесс жив, образ `Steam.exe`)
  - `pub async fn orchestrate_launch_with_relaunch_fallback(...) -> Result<LaunchResult, MoLoError>`

- [ ] **Step 1: Write the failing unit tests**

В `apps/launcher/src-tauri/src/launcher/bootstrap.rs` добавить тесты:
```rust
#[test]
fn select_launch_mode_prefers_direct_for_all_editions_including_steam_without_appid_txt() {
    assert_eq!(select_launch_mode(&fake_inst(Edition::SteamPCR, false, false)), LaunchMode::Direct);
    assert_eq!(select_launch_mode(&fake_inst(Edition::SteamWW, false, false)), LaunchMode::Direct);
    assert_eq!(select_launch_mode(&fake_inst(Edition::GOG, false, false)), LaunchMode::Direct);
    assert_eq!(select_launch_mode(&fake_inst(Edition::Epic, false, false)), LaunchMode::Direct);
}

#[test]
fn relaunch_plan_generates_fresh_session_id_and_expected_pid_while_keeping_guard_launching() {
    let mut guard = LaunchGuard::new();
    guard.try_begin_launch().expect("launching");
    let first = SessionHandshakeFile::new_direct("sid-1", r"\\.\pipe\molo-1", "SteamPCR", r"D:\FNV\FalloutNV.exe", 99999);
    let fallback = SessionHandshakeFile::for_relaunch_attach(&first, "sid-2", r"\\.\pipe\molo-2", 4242, 7777, "Local\\molo-shm-2", "Local\\molo-req-2", "Local\\molo-done-2");
    assert_ne!(fallback.session_id, first.session_id);
    assert_ne!(fallback.pipe_name, first.pipe_name);
    assert_eq!(fallback.expected_pid, Some(4242));
    assert_eq!(fallback.watcher_pid, Some(7777));
    assert_eq!(fallback.launch_mode, "relaunch_attach");
    assert_eq!(guard.state, BridgeConnectionState::Launching);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml launcher::bootstrap::tests`
Expected: FAIL (`select_launch_mode` возвращает `SteamAttach` для `SteamWW(false, false)` и `SessionHandshakeFile::for_relaunch_attach` не существует).

- [ ] **Step 3: Implement `LaunchMode`, `SessionHandshakeFile`, `check_steam_active_process`, `select_launch_mode` and `orchestrate_launch_with_relaunch_fallback`**

В `apps/launcher/src-tauri/src/launcher/bootstrap.rs` и `commands.rs`:
- Обновить `select_launch_mode` — всегда возвращать `LaunchMode::Direct` по умолчанию (после подтверждения Phase 0 Gate на SteamPCR).
- Реализовать `check_steam_active_process()` через `HKCU\Software\Valve\Steam\ActiveProcess` (`ActiveUser != 0`, `OpenProcess` + `WaitForSingleObject(0) == WAIT_TIMEOUT`, `QueryFullProcessImageNameW` заканчивается на `\steam.exe`).
- В `orchestrate_launch_with_relaunch_fallback`: если `Direct` выходит `< 5 s`, удерживать `LaunchGuard` в `Launching`, закрыть старый pipe server и обновить `active_pipe`, `2–3 s` опрашивать `FindProcessByExactPath` (исключая старый PID), сгенерировать НОВЫЙ `session_id` и НОВЫЙ `pipe_name`: при найденном новом PID -> спавнить `dump-watcher` (ждать readiness строку JSON через `BufRead::read_line` с `flush` и немедленно закрыть read-end stdout, НИКОГДА `cmd.output()`!), записать `active-session.json` (`expected_pid`, `watcher_pid`, `launch_mode = "relaunch_attach"`) и запустить `--mode attach-pid --pid <new_pid>`; иначе -> записать `launch_mode = "steam_attach"` с именами `crash_shm_name`/`crash_req_event`/`crash_done_event` и запустить `--mode steam-attach`.

- [ ] **Step 4: Run unit tests + empirical live Phase 0 Gate on SteamPCR 22490**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml launcher::bootstrap::tests
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml --test live_pcr_smoke -- --ignored --nocapture
```
Expected: unit tests PASS; live smoke подтверждает запуск `SteamPCR 22490` без `steam_appid.txt` и `601/601` файлов игры без изменений.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add apps/launcher/src-tauri/src/launcher/bootstrap.rs apps/launcher/src-tauri/src/commands.rs apps/launcher/src-tauri/tests/live_pcr_smoke.rs
git commit -m "feat(launcher): prefer RunDirect with relaunch_attach fallback and Steam ActiveProcess preflight"
```

---

### Task 0.2: `STARTUPINFOEXW` Handle Whitelist, `--mode attach-pid`, `Phase1State` Barrier & Phase 1/Phase 2 Core Split

**Files:**
- Create: `core/include/molo/phase1_shared.hpp`
- Modify: `core/src/bootstrap/main.cpp`
- Modify: `core/src/core_runtime.cpp`
- Modify: `core/src/session_handshake.cpp`
- Modify: `core/include/molo/module.hpp:31-42`
- Test: `core/tests/test_phase1_crash_mailbox.cpp`

**Interfaces:**
- Consumes: `molo::SessionHandshake` (`session_handshake.hpp`)
- Produces:
  - `enum class molo::Phase1Status : uint32_t { Pending = 0, Ok = 1, VfsUnavailable = 2, FatalError = 3 };`
  - `struct alignas(8) molo::Phase1State { uint32_t struct_size; uint32_t status; uint32_t expected_pid; uint32_t watcher_pid; uint64_t watcher_process_handle; uint32_t phase1_duration_ms; uint32_t vfs_rules_count; char error_utf8[88]; };` (`static_assert(sizeof(Phase1State) == 128)`)
  - CLI `molo-bootstrap-x86.exe --mode direct|attach-pid|steam-attach|dump-watcher`
  - `bool molo::ValidateSessionForCurrentProcess(const SessionHandshake& hs, const Phase1State* phase1_shm, std::string_view env_session_id, uint32_t current_pid, std::string_view current_exe_utf8, uint64_t now_unix_ms)`

- [ ] **Step 1: Write the failing C++20 Catch2 tests**

В `core/tests/test_phase1_crash_mailbox.cpp`:
```cpp
TEST_CASE("Phase1State layout and expected_pid overrides stale MOLO_SESSION_ID") {
    STATIC_REQUIRE(sizeof(molo::Phase1State) == 128);
    STATIC_REQUIRE(offsetof(molo::Phase1State, expected_pid) != offsetof(molo::Phase1State, watcher_pid));
    molo::SessionHandshake hs{};
    hs.session_id = "new-sid";
    hs.expected_exe_path = R"(D:\FNV\FalloutNV.exe)";
    hs.expires_at_unix_ms = 999999999999ULL;
    hs.crash_shm_name = R"(Local\molo-shm-new)";
    molo::Phase1State shm{};
    shm.struct_size = sizeof(shm);
    shm.expected_pid = 5150;
    // Even if child inherited stale MOLO_SESSION_ID="old-sid", Phase1State.expected_pid == current_pid MUST accept!
    REQUIRE(molo::ValidateSessionForCurrentProcess(hs, &shm, "old-sid", 5150, R"(D:\FNV\FalloutNV.exe)", 1000));
    REQUIRE_FALSE(molo::ValidateSessionForCurrentProcess(hs, &shm, "old-sid", 9999, R"(D:\FNV\FalloutNV.exe)", 1000));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release --target molo_core_tests
```
Expected: FAIL (`phase1_shared.hpp` и `ValidateSessionForCurrentProcess` не определены).

- [ ] **Step 3: Implement `phase1_shared.hpp`, `bootstrap/main.cpp` and `core_runtime.cpp` Phase 1/2 split**

- В `core/src/bootstrap/main.cpp`:
  - `--mode direct`: создать 4 анонимных inheritable объекта (`hPhase1Done`, `hSharedMem` **`2048 B`**, `hCrashReq` auto-reset, `hCrashDone` auto-reset); спавнить `FalloutNV.exe` с `CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT`, `bInheritHandles = TRUE`, `PROC_THREAD_ATTRIBUTE_HANDLE_LIST = [hPhase1Done, hSharedMem, hCrashReq, hCrashDone]` (stdout НЕ наследуется!), передать значения через `MOLO_INIT_HANDLES` в явном `lpEnvironment`; сделать `DuplicateHandle(cur, game_pi.hProcess, cur, &hGameInheritable, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | SYNCHRONIZE, TRUE, 0)`, спавнить `--mode dump-watcher --target-pid <pid> --shm-handle <h> --req-event <h> --done-event <h> --game-handle <h>` с `bInheritHandles = TRUE | EXTENDED_STARTUPINFO_PRESENT` и списком `[hSharedMem, hCrashReq, hCrashDone, hGameInheritable]` БЕЗ `MOLO_INIT_HANDLES` в env, закрыть `hGameInheritable`, дублировать `hWatcherProcess` (`SYNCHRONIZE`, `bInheritHandle = FALSE`) в `game_pi.hProcess` и записать в `Phase1State.watcher_process_handle` ДО `ResumeThread`; инжектить `MoLo.Core.dll`, ждать `WaitForMultipleObjects([hPhase1Done, game_pi.hProcess], 10000)` ДО `ResumeThread` (`FatalError`/timeout -> `TerminateProcess`; `VfsUnavailable` -> `ResumeThread` с degraded флагом).
  - `--mode attach-pid --pid <pid>`: прямая инжекция в найденный процесс `relaunch_attach` без повторного запуска Steam.
  - `--mode steam-attach`: после нахождения PID игры спавнить `dump-watcher --target-pid <pid>` с именованными объектами из `active-session.json`, дождаться readiness event, записать `Phase1State.expected_pid = pid` и `Phase1State.watcher_pid = watcher_pid` ДО `InjectDll32`.
- В `core/src/core_runtime.cpp` и `core/include/molo/module.hpp:33`:
  - Синхронизировать `HostInfo::core_version = "0.4.0"`.
  - Безусловно читать `active-session.json`; если `expected_pid` отсутствует в JSON, но задан `crash_shm_name`, СНАЧАЛА открыть `crash_shm_name` и проверить `Phase1State.expected_pid == GetCurrentProcessId()` ДО сверки `MOLO_SESSION_ID`; всегда игнорировать `MOLO_INIT_HANDLES`, если задан `crash_shm_name`.
  - Проверять образ `watcher_pid` через `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, FALSE, watcher_pid)` + `QueryFullProcessImageNameW` (`molo-bootstrap-x86.exe`), при несовпадении немедленно закрывать хэндл.
  - Сразу сбросить `HANDLE_FLAG_INHERIT` на унаследованных хэндлах; вызвать `SetThreadStackGuarantee(16384)` на рабочих потоках ядра.
  - Вынести `HostPatternScanner`, `ComputeFileSha256Hex` (16.5 MB) и загрузку плагинов в Phase 2; обернуть чтение PE-заголовков > 4096 B в POD-only SEH функцию.

- [ ] **Step 4: Build & run Catch2 tests**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All tests PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/include/molo/phase1_shared.hpp core/include/molo/module.hpp core/src/bootstrap/main.cpp core/src/core_runtime.cpp core/src/session_handshake.cpp core/tests/test_phase1_crash_mailbox.cpp core/CMakeLists.txt
git commit -m "feat(core): add STARTUPINFOEXW handle whitelist, attach-pid mode, Phase1State barrier, and Phase 1/2 split"
```

---

### Task 0.3: Out-of-Process 32-bit `dump-watcher` & Removal of `dbghelp` from `molo_core_lib`

**Files:**
- Modify: `core/CMakeLists.txt:49-85` (remove `dbghelp` from `molo_core_lib`, add `src/bootstrap/dump_watcher.cpp` to `molo-bootstrap-x86`)
- Modify: `core/include/molo/phase1_shared.hpp` (add `CrashMailbox` after `Phase1State`, total `<= 2048 B`)
- Create: `core/src/bootstrap/dump_watcher.cpp`
- Modify: `core/src/module_host.cpp` (replace in-proc `MiniDumpWriteDump` with `CrashMailbox` SEH filter + body)
- Test: `core/tests/test_phase1_crash_mailbox.cpp`

**Interfaces:**
- Consumes: `molo::Phase1State` (`phase1_shared.hpp`)
- Produces:
  - `struct alignas(8) molo::CrashMailbox { std::atomic<uint32_t> state; alignas(8) std::atomic<uint64_t> seq; alignas(8) std::atomic<uint64_t> done_seq; std::atomic<uint32_t> dropped_crash_dumps; uint32_t faulting_tid; uint32_t exception_code; EXCEPTION_RECORD32 er; CONTEXT32 ctx; char module_id[33]; char dump_path_utf8[260]; };`
  - `int molo::RunDumpWatcherMode(const DumpWatcherArgs& args)`
  - `bool molo::SanitizeDumpModuleId(std::string_view raw)` (regex `^[a-zA-Z0-9_-]{1,32}$`)
  - `void molo::RotateModuleDumps(const std::filesystem::path& dump_dir, std::string_view module_id, size_t max_per_module = 2, size_t max_total = 8)`

- [ ] **Step 1: Write the failing Catch2 tests**

В `core/tests/test_phase1_crash_mailbox.cpp` добавить:
- `STATIC_REQUIRE(sizeof(molo::Phase1State) + sizeof(molo::CrashMailbox) <= 2048);`
- `STATIC_REQUIRE(std::atomic<uint64_t>::is_always_lock_free);` (и проверка `alignof(decltype(CrashMailbox::seq)) == 8`)
- `SanitizeDumpModuleId("../../evil") == false`, `SanitizeDumpModuleId("hello_mod-1") == true`, `SanitizeDumpModuleId(std::string(33, 'a')) == false`.
- Тест ротации: 5 дампов от `mod_a` + 2 от `mod_b` -> после `RotateModuleDumps(dir, "mod_a", 2, 8)` остаётся `<= 2` дампа `mod_a` и оба дампа `mod_b` целы; 10 разных модулей -> суммарно `<= 8` дампов.
- Тест `RunDumpWatcherMode` против отдельного тестового 32-bit процесса, вызывающего контролируемый AV (`0xC0000005`), проверяющий создание непустого `.dmp` и отсутствие `dbghelp.dll` в списке модулей целевого процесса!

- [ ] **Step 2: Run test to verify it fails**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_core_tests
```
Expected: FAIL (`CrashMailbox`, `SanitizeDumpModuleId`, `RotateModuleDumps` не определены).

- [ ] **Step 3: Implement `dump_watcher.cpp`, remove `dbghelp` from `molo_core_lib`, and wire `CrashMailbox` in `module_host.cpp`**

- Удалить `dbghelp` из `target_link_libraries(molo_core_lib ...)` в `core/CMakeLists.txt:53`.
- В `core/src/bootstrap/dump_watcher.cpp`:
  - Лениво грузить `LoadLibraryExW(L"dbghelp.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)`.
  - При именованном режиме (`relaunch_attach`/`steam_attach`): создавать `CreateFileMappingW` / `CreateEventW` с explicit user-SID DACL + UUIDv4 и отказывать при `GetLastError() == ERROR_ALREADY_EXISTS`; сигнализировать readiness (event + JSON строка с `std::flush`).
  - В цикле ожидания `WaitForMultipleObjects([hCrashReq, hGameProcess], INFINITE)`: `CAS(PENDING -> DUMPING)`, проверить `SanitizeDumpModuleId`, собрать локальный `EXCEPTION_POINTERS` с **`local_er.ExceptionRecord = nullptr`**, `local_er.NumberParameters = std::min<DWORD>(er.NumberParameters, 15)`, вызвать `MiniDumpWriteDump` с **`ClientPointers = FALSE`** (без `MiniDumpWithHandleData`), вызвать `RotateModuleDumps(dump_dir, module_id, 2, 8)`, и **безусловно** (даже при ошибке `MiniDumpWriteDump`) выполнить `done_seq.store(cur_seq, release)` → `state.store(IDLE, release)` → `SetEvent(hCrashDone)`.
- В `core/src/module_host.cpp`:
  - В POD `__except`-фильтре: проверить `ep && ep->ExceptionRecord && ep->ContextRecord`; `CAS(IDLE -> WRITING)` (проигравший при `0xC00000FD` проверяет `if (_resetstkoflw() == 0) TerminateProcess(GetCurrentProcess(), 0xC00000FD)` и инкрементирует `dropped_crash_dumps`), скопировать `EXCEPTION_RECORD32` (`ExceptionRecord = 0`) и `CONTEXT32 (716 B)` напрямую в `CrashMailbox` без стековых копий, записать `faulting_tid`, `module_id`, `my_seq = seq.fetch_add(1, acq_rel) + 1`, `state.store(PENDING, release)`.
  - В теле `__except`: `if (code == 0xC00000FD && _resetstkoflw() == 0) TerminateProcess(...)`; `SetEvent(hCrashReq)`; цикл `while (done_seq.load(acquire) < my_seq && remaining_ms > 0)` вокруг `rc = WaitForMultipleObjects(handles, ..., remaining_ms)` (включая `hWatcherProcess` только если `!= nullptr`, saturating `remaining_ms <= 3000`); при **`rc != WAIT_OBJECT_0`** немедленный `break`.

- [ ] **Step 4: Build & run Catch2 tests + verify `MoLo.Core.dll` has NO static import of `dbghelp.dll`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All tests PASS и `MoLo.Core.dll` не линкует `dbghelp.dll`.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/CMakeLists.txt core/include/molo/phase1_shared.hpp core/src/bootstrap/dump_watcher.cpp core/src/module_host.cpp core/tests/test_phase1_crash_mailbox.cpp
git commit -m "feat(core): move crash dumping to out-of-process 32-bit dump-watcher and drop dbghelp from MoLo.Core"
```

---

### Task 0.4: Non-Blocking `DllMain`, Unified Async `WriteLoop`, Non-Throwing JSON & Cleanup of Deprecated `NVSEPlugin_*`

**Files:**
- Modify: `core/src/dllmain.cpp`
- Modify: `core/src/ipc/pipe_client.cpp` + `core/include/molo/pipe_client.hpp`
- Modify: `core/src/core_runtime.cpp`
- Modify: `core/src/modules/heartbeat_module.cpp`
- Test: `core/tests/test_ipc_framing.cpp`

**Interfaces:**
- Consumes: `molo::ipc::EncodeFrame`
- Produces:
  - `std::string molo::ipc::SafeDumpJson(const nlohmann::json& j)` (`j.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace)`)
  - `std::optional<nlohmann::json> molo::ipc::SafeParseJson(std::string_view raw)` (`nlohmann::json::parse(raw.begin(), raw.end(), nullptr, false)` + `!j.is_discarded()`)
  - `enum class molo::ipc::OutPriority : uint8_t { Ctrl = 0, Plugin = 1, Log = 2 };`
  - `void molo::PipeClient::BeginGracefulShutdown(uint32_t max_drain_ms = 200)` (вызывается СТРОГО вне `DllMain`!)

- [ ] **Step 1: Write the failing Catch2 tests**

В `core/tests/test_ipc_framing.cpp`:
- `SafeParseJson("{broken")` -> `std::nullopt` (0 exceptions).
- `SafeDumpJson(nlohmann::json{{"msg", std::string("\xFF\xFE\x80")}})` -> валидная UTF-8 строка с U+FFFD заменой (0 `nlohmann::json::type_error`).
- `WriteLoop` с разорванным pipe продолжает сбрасывать `log` сообщения в временный `molo-core.log` на диске; при `BeginGracefulShutdown(200)` с заблокированным pipe `WriteExact` завершается за `<= 250 ms`, а не `5000 ms`.

- [ ] **Step 2: Run test to verify it fails**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_core_tests
```
Expected: FAIL (`SafeDumpJson` / `SafeParseJson` / `BeginGracefulShutdown` не определены).

- [ ] **Step 3: Implement async `WriteLoop`, non-throwing JSON, and non-blocking `DllMain`**

- В `core/src/dllmain.cpp`:
  - Удалить неиспользуемые экспорты `NVSEPlugin_Query` / `NVSEPlugin_Load`.
  - В `DLL_PROCESS_DETACH` при **ЛЮБОМ** `lpReserved`: **ТОЛЬКО** `g_vfs_armed.store(false, std::memory_order_release)` + `SetEvent(g_detach_event)`. Запрещены `WaitForSingleObject`, `join()`, `DetachAll()`, `LdrUnregisterDllNotification` и I/O.
- В `core/src/ipc/pipe_client.cpp` и `core/src/core_runtime.cpp`:
  - Вынести И Named Pipe запись, И `molo-core.log` flush в единый async `WriteLoop` с 3 bounded-очередями (`ctrl(128)`, `plugin(128)`, `log(256)`). При `pending_shutdown == true` игнорировать `plugin`/`log`, резать таймаут `WriteExact` остатком `200 ms` бюджета и последним однократно отправить `core.shutdown`.
  - Заменить ВСЕ вызовы `.dump()` и `nlohmann::json::parse(...)` в `core/src/` на `SafeDumpJson` и `SafeParseJson`.

- [ ] **Step 4: Build & run Catch2 tests**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All tests PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/src/dllmain.cpp core/include/molo/pipe_client.hpp core/src/ipc/pipe_client.cpp core/src/core_runtime.cpp core/src/modules/heartbeat_module.cpp core/tests/test_ipc_framing.cpp
git commit -m "fix(core): make DllMain non-blocking, unify async WriteLoop with 200ms drain cap, and harden JSON"
```

---

### Task 0.5: Rust Hardening — `Win32_Security*`, `atomic_write_bytes(replace_existing)`, 3-Queue `pipe_server.rs`, `state_rev` & Unconditional `UiGate`

**Files:**
- Modify: `apps/launcher/src-tauri/Cargo.toml`
- Modify: `apps/launcher/src-tauri/src/config.rs`
- Modify: `apps/launcher/src-tauri/src/ipc/pipe_server.rs`
- Modify: `apps/launcher/src-tauri/src/launcher/bootstrap.rs`
- Modify: `apps/launcher/src-tauri/src/lib.rs`

**Interfaces:**
- Consumes: `windows::Win32::Security::*`, `tokio::sync::mpsc`
- Produces:
  - `pub fn atomic_write_bytes(path: &Path, bytes: &[u8], replace_existing: bool) -> Result<(), MoLoError>` (вызывает `file.sync_all()`, при `replace_existing == false` использует `MoveFileExW` без `MOVEFILE_REPLACE_EXISTING` / `create_new` и возвращает ошибку при коллизии)
  - `pub struct PipeServerQueues { ctrl_tx, plugin_tx, log_tx }` (bounded: `128 / 128 / 256`, cap per-flush `<= 16`, `biased;` `select!`)
  - `pub struct BridgeSnapshot { pub state_rev: u64, pub state: BridgeConnectionState, ..., pub capabilities: BridgeCapabilities, pub vfs_status: Option<VfsStatusPayload>, pub plugin_statuses: Vec<ModuleStatusRecord>, pub save_events: VecDeque<SaveEventPayload> }`
  - `pub struct UiGate` (инициализируется безусловно в `lib.rs` даже при `net_enabled = false`)

- [ ] **Step 1: Write the failing Rust unit tests**

В `config.rs` и `pipe_server.rs`:
- `atomic_write_bytes_with_replace_existing_false_refuses_overwrite`: создать файл `a.fos` с `"live"`, вызвать `atomic_write_bytes(&p, b"new", false)` -> `Err(_)`, содержимое `a.fos` остаётся `"live"`.
- `pipe_server_rejects_wrong_pid_before_split_and_accepts_expected_pid`: поднять сервер с `expected_pid = Some(999999)`, подключиться из текущего процесса -> сервер отбрасывает подключение и продолжает слушать, НЕ завершая accept loop.
- `pipe_server_ctrl_priority_prevents_ping_starvation_under_log_flood`: залить `256` `log` фреймов + `1` `ctrl` ping -> `ctrl` отправляется первым (`biased;` `select!`), пер-флаш батч `<= 16`.
- `uigate_initializes_with_net_disabled_and_tracks_monotonic_state_rev`: `BridgeSnapshot.state_rev` строго растёт на каждом обновлении.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml`
Expected: FAIL (`atomic_write_bytes` не имеет `replace_existing`, `state_rev` и `UiGate` отсутствуют).

- [ ] **Step 3: Implement Cargo deps, `atomic_write_bytes`, 3-queue user-SID DACL `pipe_server.rs`, `state_rev` and unconditional `UiGate`**

- В `Cargo.toml`: добавить `Win32_Security`, `Win32_Security_Authorization`, `Win32_System_IO` в `windows = "0.58"`, добавить `toml = "0.8"`.
- В `config.rs`: `atomic_write_bytes(path, bytes, replace_existing)` пишет во временный файл в том же каталоге, вызывает `file.sync_all()`, затем `MoveFileExW` с `MOVEFILE_WRITE_THROUGH | (if replace_existing { MOVEFILE_REPLACE_EXISTING } else { 0 })`; обновить существующий `atomic_write_string` на вызов с `replace_existing = true`.
- В `pipe_server.rs`:
  - Создать explicit user-SID DACL (`GetTokenInformation(TokenUser)` -> `ConvertStringSecurityDescriptorToSecurityDescriptorW` `D:(A;;GA;;;<USER_SID>)`) + `.first_pipe_instance(true)` + `.max_instances(1)` + `.reject_remote_clients(true)`.
  - В accept loop **СТРОГО ДО `tokio::io::split(server)`**: проверить `GetNamedPipeClientProcessId` == `expected_pid` (или `QueryFullProcessImageNameW` == `expected_exe_path`); при несовпадении вызвать `server.disconnect()` и `continue`.
  - Заменить оба `mpsc::unbounded_channel` на 3 bounded-канала (`ctrl(128)`, `plugin(128)`, `log(256)`), входящие `plugin`/`log` отправлять только через `try_send`, разрешать `pending_pings` в reader-задаче **ДО `ctrl_tx.send().await`**, в writer-задаче убрать per-frame `flush()` и делать `tokio::select! { biased; ... }` с per-flush drain cap `<= 16`.
- В `bootstrap.rs` и `lib.rs`: добавить `state_rev: u64` + новые поля `BridgeSnapshot` и безусловно инициализировать `UiGate` (независимо от `net_enabled`).

- [ ] **Step 4: Run cargo test, clippy and fmt**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check
```
Expected: All PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add apps/launcher/src-tauri/Cargo.toml apps/launcher/src-tauri/Cargo.lock apps/launcher/src-tauri/src/config.rs apps/launcher/src-tauri/src/ipc/pipe_server.rs apps/launcher/src-tauri/src/launcher/bootstrap.rs apps/launcher/src-tauri/src/lib.rs
git commit -m "feat(launcher): harden pipe server DACL/queues, atomic sync_all writes, state_rev, and unconditional UiGate"
```

---

## Фаза 1 — Слой 2 (`ipc-v2` 13 типов, `IpcRouter` и стык с `v0.3`)

### Task 1.1: Каноническая схема `shared/schemas/ipc-v2.schema.json` (13 типов) и кодек `v: 1` / `v: 2`

**Files:**
- Create: `shared/schemas/ipc-v2.schema.json`
- Modify: `apps/launcher/src-tauri/src/ipc/protocol.rs`
- Modify: `core/include/molo/ipc_framing.hpp` + `core/src/ipc/ipc_framing.cpp`
- Test: `apps/launcher/src-tauri/src/ipc/protocol.rs` + `core/tests/test_ipc_framing.cpp`

**Interfaces:**
- Consumes: `molo::ipc::SafeParseJson`, `molo::ipc::SafeDumpJson`
- Produces:
  - Constants: `MAX_IPC_FRAME_BYTES = 262_144` (`v: 2`), `MAX_IPC_V1_COMPAT_FRAME_BYTES = 1_048_576` (`v: 1`), `MAX_PLUGIN_FRAME_BYTES = 65_536`
  - 13 canonical message types: `core.hello`, `launcher.welcome`, `core.capabilities_changed`, `core.ping`, `core.pong`, `core.shutdown`, `log.event`, `module.status_changed`, `core.fault`, `vfs.status`, `save.event`, `game.activity`, `plugin.msg`
  - Rust enum `IpcEnvelopeV2` + `fn negotiate_ipc_version(min_v: u32, max_v: u32) -> Result<u32, MoLoError>`
  - C++ `molo::ipc::ValidateV2Frame(std::string_view raw, uint32_t negotiated_version)`

- [ ] **Step 1: Write the failing Rust and C++ tests**

- Rust: проверить round-trip всех 13 типов `ipc-v2`; отказ на `plugin.msg` с `plugin_id: null` или пустым `plugin_id`; отказ на фрейме `262_145 B` при `v: 2`, но приём `500_000 B` при `v: 1` compat; отказ на `plugin.msg` `> 65_536 B`; корректный маппинг старого `v: 1` `"Heartbeat"` при `negotiated_ipc_version == 1`.
- C++: аналогичные проверки лимитов `262_144 B` / `65_536 B` и `plugin_id` в `core/tests/test_ipc_framing.cpp`.

- [ ] **Step 2: Run tests to verify failure**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml ipc::protocol
```
Expected: FAIL (`IpcEnvelopeV2` и новые типы отсутствуют).

- [ ] **Step 3: Create `shared/schemas/ipc-v2.schema.json` and implement Rust + C++ codecs**

Зафиксировать конверт `{ v: 2, kind: "query"|"command"|"reply"|"event", type, id, ok, error, ts_ms, payload }` и точные JSON Schema payload'ов для всех 13 типов из спеки `v10` §2.1 (включая `core.fault`, `log.event`, `vfs.status`, `save.event`, `game.activity`, обязательный non-null `plugin_id` в `plugin.msg`, и заметку о `v: 1` compat).

- [ ] **Step 4: Run Rust and C++ tests**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml ipc::
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_core_tests
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add shared/schemas/ipc-v2.schema.json apps/launcher/src-tauri/src/ipc/protocol.rs core/include/molo/ipc_framing.hpp core/src/ipc/ipc_framing.cpp core/tests/test_ipc_framing.cpp
git commit -m "feat(ipc): add canonical ipc-v2 schema (13 types) and dual v1/v2 codecs"
```

---

### Task 1.2: C++ `IpcRouter` (Замена UAF `SetMessageHandler`, `worker_queue(256)` + `game_tick_queue(64)`)

**Files:**
- Create: `core/include/molo/ipc_router.hpp`
- Create: `core/src/ipc/ipc_router.cpp`
- Modify: `core/include/molo/module.hpp` + `core/src/ipc/pipe_client.cpp` + `core/src/modules/heartbeat_module.cpp`
- Test: `core/tests/test_ipc_router.cpp`

**Interfaces:**
- Consumes: `molo::ipc::SafeParseJson`, `molo::ipc::SafeDumpJson`
- Produces:
  - `enum class molo::IpcDispatchLane : uint8_t { Worker, GameTick };`
  - `class molo::IpcRouter`:
    - `uint64_t RegisterHandler(std::string_view owner_id, std::string_view msg_type, std::string_view sub_type, IpcDispatchLane lane, HandlerFn fn)`
    - `int32_t UnregisterHandler(std::string_view owner_id, uint64_t handle)` (проверяет владение -> `MOLO_ERR_INVALID_ARG`; проверяет TLS-фрейм `MID_HOOK` или совпадение `(IPC, slot)` -> `MOLO_ERR_WOULD_DEADLOCK`; ставит `active = false` и вне мьютекса ждёт `in_flight_count == 0`)
    - `void DispatchIncoming(std::string_view raw_json)`
    - `void DrainGameTickQueue(uint32_t budget_us = 250)`

- [ ] **Step 1: Write the failing Catch2 tests**

В `core/tests/test_ipc_router.cpp`:
- Многопоточный UAF-тест: поток A 50 000 раз вызывает `DispatchIncoming`, поток B синхронно вызывает `UnregisterHandler` и сразу разрушает user-state -> `0` UAF (handler гарантированно не выполняется после возврата `UnregisterHandler`).
- Self-deadlock тест: колбэк внутри `DispatchIncoming` вызывает `UnregisterHandler` на свой собственный `handle` -> немедленный возврат `MOLO_ERR_WOULD_DEADLOCK`.
- Чужой `owner_id` вызывает `UnregisterHandler(other_handle)` -> `MOLO_ERR_INVALID_ARG`.
- `DrainGameTickQueue(250)` останавливается при превышении бюджета и переносит остаток на следующий тик; `game_tick_queue` ограничена 64, `worker_queue` — 256.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_core_tests
```
Expected: FAIL (`ipc_router.hpp` не существует).

- [ ] **Step 3: Implement `IpcRouter` and migrate `HeartbeatModule` / `PipeClient`**

Реализовать `IpcRouter` с `active` + `in_flight_count` (`seq_cst` Dekker), двумя ограниченными очередями (`worker_queue(256)` и `game_tick_queue(64)`), push/pop stack-allocated intrusive TLS-узла `{ prev, FrameKind::Ipc, slot_ptr }` в `g_hook_frame_tls_slot`. Удалить UAF-паттерн `SetMessageHandler(nullptr)` из `heartbeat_module.cpp`.

- [ ] **Step 4: Build & run Catch2 tests**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/include/molo/ipc_router.hpp core/src/ipc/ipc_router.cpp core/include/molo/module.hpp core/src/ipc/pipe_client.cpp core/src/modules/heartbeat_module.cpp core/tests/test_ipc_router.cpp core/CMakeLists.txt
git commit -m "feat(core): replace SetMessageHandler with race-free IpcRouter and bounded dispatch queues"
```

---

### Task 1.3: `IpcBridgeActivitySource` (`v0.3` Seam), `UiGate` Coalescing & TS Bridge Types

**Files:**
- Create: `apps/launcher/src-tauri/src/bridges/mod.rs`
- Create: `apps/launcher/src-tauri/src/bridges/activity_source.rs`
- Modify: `apps/launcher/src-tauri/src/commands.rs`
- Modify: `apps/launcher/src/types/ipc.ts` + `apps/launcher/src/hooks/useMoLoBridge.ts` + `apps/launcher/src/i18n/ru.ts`
- Test: `apps/launcher/src-tauri/src/bridges/activity_source.rs` + `apps/launcher/src/hooks/__tests__/useMoLoBridge.test.ts`

**Interfaces:**
- Consumes: `v0.3` `trait ActivitySource`, `FosActivitySource`, `UiGate`, `IpcEnvelopeV2`
- Produces:
  - `pub struct IpcBridgeActivitySource<F: ActivitySource>` (`STALE_AFTER_MS = 30_000`)
  - Tauri command `get_bridge_state() -> BridgeSnapshot` (возвращает `state_rev`, `capabilities`, `vfs_status`, `plugin_statuses`, `save_events`)
  - Frontend `useMoLoBridge()` — ресинк через `get_bridge_state()` при `visibilitychange`/`focus` и отбрасывание устаревших событий с `event.state_rev <= current.state_rev`.

- [ ] **Step 1: Write the failing Rust and Vitest tests**

- Rust: `IpcBridgeActivitySource` отдаёт свежий `game.activity` из IPC (`t = 5 s`), при `t = 31 s` без обновлений или `PipeClosed` автоматически откатывается на `FosActivitySource`; `UiGate::VisibleUnfocused` коалесцирует `vfs.status`, но сохраняет `save.event` и `core.fault` в `BridgeSnapshot`.
- Vitest (`useMoLoBridge.test.ts`): при `state_rev = 10` старое событие с `state_rev = 9` игнорируется; при `focus` вызывается `get_bridge_state()`.

- [ ] **Step 2: Run tests to verify failure**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml bridges::activity_source
npm --prefix apps/launcher test
```
Expected: FAIL (`IpcBridgeActivitySource` и `state_rev` обработка не реализованы).

- [ ] **Step 3: Implement `IpcBridgeActivitySource`, `UiGate` coalescing and `useMoLoBridge.ts` updates**

Сохранить приватность (`share_game_activity`, `share_save_location`, `SanitizeKind::Location` `0` URL) в `actor.rs`; в `UiGate` сохранять последние `capabilities`, `vfs_status`, `plugin_statuses` и bounded-кольцо `save_events(32)` в `BridgeSnapshot` до emit.

- [ ] **Step 4: Run Rust tests + Frontend typecheck/Vitest/build**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings
npm --prefix apps/launcher run typecheck
npm --prefix apps/launcher test
npm --prefix apps/launcher run build
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add apps/launcher/src-tauri/src/bridges/ apps/launcher/src-tauri/src/commands.rs apps/launcher/src/types/ipc.ts apps/launcher/src/hooks/ apps/launcher/src/i18n/ru.ts
git commit -m "feat(bridges): wire IpcBridgeActivitySource (30s fallback), UiGate coalescing, and state_rev resync"
```

---

## Фаза 2 — Слой 1 (`ntdll`-VFS 8 хуков + `molo_ini_vfs_preset`)

### Task 2.1: Pin `SafetyHook` + Decoder-Only `Zydis` & Core VFS Path/State Infrastructure

**Files:**
- Modify: `core/CMakeLists.txt` (pin `SafetyHook` + decoder-only `Zydis` with `URL_HASH SHA256=...`)
- Create: `core/include/molo/vfs_manifest.hpp` + `core/src/vfs/vfs_manifest.cpp`
- Create: `core/include/molo/vfs_path.hpp` + `core/src/vfs/vfs_path.cpp`
- Test: `core/tests/test_vfs_path.cpp`

**Interfaces:**
- Consumes: `molo::ipc::SafeParseJson`
- Produces:
  - `struct molo::vfs::OverwritePathState { wchar_t folded_path[1024]; uint32_t open_count; bool delete_pending; bool in_use; };` (преаллоцированный immortal-пул — `0` аллокаций под `g_vfs_srwlock`!)
  - `enum class molo::vfs::Zone : uint8_t { Passthrough, GameData, DocsIni, PluginsTxt, SavesPassive, Overwrite };`
  - `class molo::vfs::ReentrancyGuard` (`TlsAlloc()` `g_vfs_tls_slot`, сохраняет и восстанавливает `GetLastError()`)
  - `bool molo::vfs::NormalizeAndFoldNtPath(HANDLE root_dir, const UNICODE_STRING* obj_name, wchar_t (&out_buf)[1024], size_t& out_len)` (резолв `RootDirectory` из таблицы хэндлов или `GetFileType == FILE_TYPE_DISK` + `GetFinalPathNameByHandleW` вне `SRWLOCK`; 8.3 `GetLongPathNameW` в Win32-виде только для существующего родительского префикса + склейка нового листа; `RtlDowncaseUnicodeString`; passthrough для `> 1024 wchar_t` / `nullptr`)
  - `struct molo::vfs::TelemetryRing` (32-слотовое POD-кольцо + атомарные `vfs_hits`, `vfs_cow_count`, `vfs_whiteouts`, `vfs_passthrough_count`)

- [ ] **Step 1: Write the failing Catch2 tests (`molo_vfs_tests`)**

В `core/tests/test_vfs_path.cpp`:
- `ReentrancyGuard` при `SetLastError(0x1337)` внутри блока и на выходе сохраняет `0x1337`.
- `NormalizeAndFoldNtPath`: кириллический путь `\??\D:\Документы\My Games\FalloutNV\Fallout.ini` корректно фолдится через `RtlDowncaseUnicodeString` и классифицируется как `Zone::DocsIni`.
- 8.3 короткое имя родительской папки + несуществующий лист (`FALLOU~1\NewMod.esp`) корректно разворачивает родителя и приклеивает `NewMod.esp`.
- Путь длиной `1025 wchar_t` или `ObjectName == nullptr` возвращает `false` (passthrough, 0 crash, 0 heap alloc).
- `Data\NVSE\` классифицируется в `Zone::GameData`, а `<Docs>\My Games\FalloutNV\Saves\Save1.fos` -> `Zone::SavesPassive` (НЕ `DocsIni`!).
- Пул `OverwritePathState` выделяет и возвращает слоты без единого вызова `new`/`malloc` под `SRWLOCK`.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release --target molo_vfs_tests
```
Expected: FAIL (`vfs_path.hpp` не существует).

- [ ] **Step 3: Pin `SafetyHook` + decoder-only `Zydis` and implement `vfs_manifest` + `vfs_path`**

В `core/CMakeLists.txt` вычислить и зашить реальные SHA-256 `URL_HASH` тарболов `Zydis` (`ZYDIS_BUILD_TOOLS=OFF`, `ZYDIS_BUILD_EXAMPLES=OFF`, `ZYDIS_NO_ENCODER=ON`, `ZYDIS_NO_FORMATTER=ON`) и `SafetyHook` (`SAFETYHOOK_FETCH_ZYDIS=OFF`). Реализовать immortal state (`new (std::nothrow)` без деструкторов на выходе процесса) и резолв `pRtlDllShutdownInProgress` из `ntdll.dll`.

- [ ] **Step 4: Build & run `molo_vfs_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/CMakeLists.txt core/include/molo/vfs_manifest.hpp core/src/vfs/vfs_manifest.cpp core/include/molo/vfs_path.hpp core/src/vfs/vfs_path.cpp core/tests/test_vfs_path.cpp
git commit -m "feat(vfs): pin SafetyHook+Zydis decoder and add immortal VFS path/zone/pool infrastructure"
```

---

### Task 2.2: VFS Hooks #1–#4 — `NtCreateFile`, `NtOpenFile`, `NtQueryAttributesFile`, `NtQueryFullAttributesFile`

**Files:**
- Create: `core/include/molo/vfs_hooks.hpp`
- Create: `core/src/vfs/vfs_hooks.cpp`
- Test: `core/tests/test_vfs_hooks.cpp`

**Interfaces:**
- Consumes: `molo::vfs::NormalizeAndFoldNtPath`, `OverwritePathState`, `ReentrancyGuard`, `TelemetryRing`
- Produces:
  - `bool molo::vfs::InstallAndArmNtHooks(const VfsManifest& manifest)` (порядок: `SafetyHook::create(disabled) -> store g_orig_Nt* -> enable() -> g_vfs_armed.store(true, release)`)
  - `void molo::vfs::DisarmNtHooksFast() noexcept` (`g_vfs_armed.store(false, release)` — безопасно в `DllMain`)

- [ ] **Step 1: Write the failing Catch2 VFS tests**

В `core/tests/test_vfs_hooks.cpp` (на изолированных temp-папках, имитирующих `<GameDir>\Data\`, `<Docs>\My Games\FalloutNV\` с реальным `FILE_ATTRIBUTE_READONLY` на `Fallout.ini`, `plugins.txt`, `Saves\` и `overwrite\`):
- Создание несуществующего файла в `<GameDir>\Data\new.txt` с `FILE_CREATE` / `FILE_OPEN_IF` / `FILE_OVERWRITE_IF` / `FILE_SUPERSEDE` даже при `DesiredAccess = FILE_READ_ATTRIBUTES | SYNCHRONIZE` редиректится в `overwrite\Data\new.txt`; в `<GameDir>\Data\` `0` новых файлов!
- Создание `Data\NVSE\Plugins\my.log` идёт в `profiles\<id>\overwrite\Data\NVSE\Plugins\my.log` (никогда в `runtime\vfs-dirs\`).
- `FILE_CREATE` на существующем файле нижнего слоя возвращает `STATUS_OBJECT_NAME_COLLISION`.
- `FILE_OPEN` с `DELETE` на `whiteout` возвращает `STATUS_OBJECT_NAME_NOT_FOUND` (проверка whiteout ДО снятия `DELETE`).
- `FILE_OVERWRITE` на файле нижнего слоя открывает `FILE_OVERWRITE_IF` в `overwrite\` БЕЗ CoW-копирования.
- `MAXIMUM_ALLOWED` на файле/каталоге любой из 3 защищённых зон (кроме `Saves\`) НЕ запускает eager CoW (`vfs_cow_count == 0`), заменяет `MAXIMUM_ALLOWED` на `FILE_GENERIC_READ | FILE_EXECUTE | READ_CONTROL | SYNCHRONIZE`, снимает `DELETE | FILE_WRITE_ATTRIBUTES | FILE_WRITE_EA | WRITE_DAC | WRITE_OWNER` (+ dir write flags на каталогах).
- Eager CoW срабатывает на `FILE_OPEN` с `FILE_WRITE_DATA` по `Fallout.ini` (`ReadOnly` оригинал остаётся `ReadOnly` и бит-в-бит целым!), а `NtQueryAttributesFile` / `NtQueryFullAttributesFile` по виртуальному `Fallout.ini` возвращают атрибуты БЕЗ `FILE_ATTRIBUTE_READONLY`.
- `FILE_OPEN_BY_FILE_ID` и `!g_vfs_armed` уходят в немедленный passthrough.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
```
Expected: FAIL (`vfs_hooks.hpp` не существует).

- [ ] **Step 3: Implement Hooks #1–#4 in `core/src/vfs/vfs_hooks.cpp`**

Строго соблюдать:
- На входе каждого хука: `if (!g_vfs_armed.load(acquire) || pRtlDllShutdownInProgress()) return g_orig_*(...);`
- Никогда не мутировать входной `OBJECT_ATTRIBUTES` вызывающего кода (собирать локальную копию на стеке).
- Если после снятия write/delete-флагов `(new_access & ~SYNCHRONIZE) == 0`, добавлять `FILE_READ_ATTRIBUTES`.
- Пассивно регистрировать write-open хэндлы в `Saves\` в таблице хэндлов (без редиректа в `overwrite\`).

- [ ] **Step 4: Build & run `molo_vfs_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/include/molo/vfs_hooks.hpp core/src/vfs/vfs_hooks.cpp core/tests/test_vfs_hooks.cpp core/CMakeLists.txt
git commit -m "feat(vfs): implement NtCreateFile, NtOpenFile, and NtQuery*AttributesFile non-destructive hooks"
```

---

### Task 2.3: VFS Hooks #5–#6 — `NtQueryDirectoryFile` & `NtQueryDirectoryFileEx` (8 классов + Refcounted `DirSnapshot`)

**Files:**
- Modify: `core/src/vfs/vfs_hooks.cpp`
- Test: `core/tests/test_vfs_hooks.cpp`

**Interfaces:**
- Consumes: `molo::vfs::DirHandleState` (`atomic<uint32_t> refcount`, per-handle `SRWLOCK`, `DirSnapshot*`), `TelemetryRing`
- Produces:
  - Merged directory enumeration для всех 8 классов: `FileDirectoryInformation (1)`, `FileFullDirectoryInformation (2)`, `FileBothDirectoryInformation (3)`, `FileNamesInformation (12)`, `FileIdBothDirectoryInformation (37)`, `FileIdFullDirectoryInformation (38)`, `FileIdExtdDirectoryInformation (60)`, `FileIdExtdBothDirectoryInformation (63, FILE_ID_128)`.

- [ ] **Step 1: Write the failing Catch2 tests**

В `core/tests/test_vfs_hooks.cpp`:
- Объединение 3 слоёв (`overwrite\` > mod layer > lower `<GameDir>\Data\`): дубликаты дедуплицируются в пользу верхнего слоя, `whiteout` скрывает нижний файл, `molo_xnvse_shim.dll` виден в `Data\NVSE\Plugins\` и имеет приоритет над одноимённым файлом на диске.
- Все 8 info classes заполняются с `NextEntryOffset % 8 == 0`, корректным `FileId` / `FILE_ID_128` (`60`/`63`), и без `FILE_ATTRIBUTE_READONLY` на виртуальном `Fallout.ini`.
- Edge-статусы: слишком маленький буфер -> `STATUS_INFO_LENGTH_MISMATCH`; частичная запись 1-й записи с обрезкой имени -> `STATUS_BUFFER_OVERFLOW`; пустая выборка по DOS-маске `*.esp` -> `STATUS_NO_SUCH_FILE`; повторный вызов без `RestartScan` сохраняет sticky pattern и после конца возвращает `STATUS_NO_MORE_FILES`.
- `QueryFlags` (`SL_RESTART_SCAN`, `SL_RETURN_SINGLE_ENTRY`, `SL_INDEX_SPECIFIED`) и сигнализация `Event` при переданном `HANDLE Event`.
- Невалидный `FileInformation` user buffer (неотображённый адрес) перехватывается POD SEH и возвращает `STATUS_ACCESS_VIOLATION` без падения процесса.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: FAIL (`NtQueryDirectoryFile/Ex` ещё не свёрнуты в merged snapshot).

- [ ] **Step 3: Implement `NtQueryDirectoryFile` & `NtQueryDirectoryFileEx`**

Построение `DirSnapshot` выполняется строго вне глобального `g_vfs_srwlock` (с атомарным refcount на `DirHandleState` и per-handle `SRWLOCK`); копирование в user buffer обёрнуто в POD-only SEH функцию.

- [ ] **Step 4: Build & run `molo_vfs_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/src/vfs/vfs_hooks.cpp core/tests/test_vfs_hooks.cpp
git commit -m "feat(vfs): implement NtQueryDirectoryFile/Ex across all 8 info classes with refcounted snapshots"
```

---

### Task 2.4: VFS Hooks #7a & #8 — `NtSetInformationFile(FileDispositionInformation/Ex)` & `NtClose` (Anti-Zombie `OverwritePathState`)

**Files:**
- Modify: `core/src/vfs/vfs_hooks.cpp`
- Test: `core/tests/test_vfs_hooks.cpp`

**Interfaces:**
- Consumes: `OverwritePathState` pool, `g_vfs_srwlock`, `g_orig_NtQueryAttributesFile`, `g_orig_NtClose`
- Produces:
  - Полная эмуляция `FileDispositionInformation (13)` / `FileDispositionInformationEx (64)` + `NtClose` (fast-path `active_vfs_handles == 0`, erase ДО `orig_NtClose`, защёлка `opened_delete_on_close`, пассивный `Saves\` -> `save.event` ring).

- [ ] **Step 1: Write the failing Catch2 tests (включая Review Focus #1 / `B4`)**

В `core/tests/test_vfs_hooks.cpp`:
- **2-handle anti-zombie test (`Review Focus #1`):** файл `x.ini` существует в нижнем слое и скопирован в `overwrite\`. Хэндл A открывает `x.ini` с `FILE_DELETE_ON_CLOSE`, хэндл B открывает `x.ini` параллельно. Закрываем A (файл ещё открыт B) -> `delete_pending` защёлкивается в `OverwritePathState`, `whiteout` ещё НЕ ставится. Закрываем B (`open_count 1 -> 0`) -> `orig_NtQueryAttributesFile` вне `SRWLOCK` подтверждает `STATUS_OBJECT_NAME_NOT_FOUND` -> ставится `whiteout` -> последующий `NtQueryAttributesFile` возвращает `STATUS_OBJECT_NAME_NOT_FOUND` (нижний `x.ini` НЕ воскресает, физический нижний файл цел!).
- Protected-zone handle с `requested_delete == false` на `FileDispositionInformation(TRUE)` -> `STATUS_ACCESS_DENIED`; с `requested_delete == true` и `POSIX_SEMANTICS` -> немедленный `whiteout`, а последующий `DO_NOT_DELETE` (`0x0`) при `!opened_delete_on_close` откатывает `whiteout`.
- Пересоздание файла поверх `whiteout` очищает tombstone.
- Пассивное наблюдение `Saves\`: write-open + `NtClose` кладёт `save.event(source="vfs_ntclose")` в lock-free ring; read-only open + `NtClose` (Load Menu) не генерирует событий.
- 16-поточный стресс `NtCreateFile` + `NtClose` (100 000 операций) -> `active_vfs_handles == 0`, `0` deadlocks, `0` refcount leaks.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: FAIL.

- [ ] **Step 3: Implement Disposition & `NtClose` hooks**

Строго соблюдать порядок: в `NtClose` fast-path `if (active_vfs_handles.load(acquire) == 0) return g_orig_NtClose(h);`, shared-first проверка -> exclusive erase из handle-таблицы **строго ДО** `g_orig_NtClose(h)` (защита от handle-value reuse race!), а после `g_orig_NtClose(h)` — обновление `OverwritePathState` и проверка `g_orig_NtQueryAttributesFile` **строго ВНЕ `g_vfs_srwlock`**.

- [ ] **Step 4: Build & run `molo_vfs_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/src/vfs/vfs_hooks.cpp core/tests/test_vfs_hooks.cpp
git commit -m "feat(vfs): implement FileDispositionInformation/Ex and race-free NtClose with anti-zombie OverwritePathState"
```

---

### Task 2.5: VFS Hook #7b — `NtSetInformationFile(FileRenameInformation | Ex 65)` (Полная матрица 2×2 + Cross-Volume)

**Files:**
- Modify: `core/src/vfs/vfs_hooks.cpp`
- Test: `core/tests/test_vfs_hooks.cpp`

**Interfaces:**
- Consumes: `OverwritePathState`, `NormalizeAndFoldNtPath`, `g_orig_NtSetInformationFile`
- Produces:
  - Полная 2×2 матрица rename для `FileRenameInformation (10)` и `FileRenameInformationEx (65)` + симулируемый хук-инжектор `STATUS_NOT_SAME_DEVICE` в тестах для проверки cross-volume (`D:\ ↔ C:\`) и safe rollback.

- [ ] **Step 1: Write the failing Catch2 tests (включая Review Focus #2 / `B5`, `B6`)**

В `core/tests/test_vfs_hooks.cpp`:
- Case 1 (`%TEMP% -> Data\`): файл переезжает в `overwrite\Data\`, `%TEMP%` удаляется через `FileDispositionInformation(TRUE)`, в `<GameDir>\Data\` `0` записей; проверка `RootDirectory != nullptr` (свежий буфер с `RootDirectory = nullptr`!).
- Case 2 (`Data\a -> Data\b` и self-rename `Data\a -> Data\A`): в первом случае `b` в `overwrite\`, на `a` ставится `whiteout`, нижний `a` на диске цел; в self-rename `folded(src)==folded(dst)` -> `whiteout` НЕ ставится!
- Case 3 (`Data\a -> %TEMP%\backup.ini`): реальный `%TEMP%\backup.ini` получает содержимое, на `a` ставится `whiteout`, нижний `a` на диске цел.
- Case 4 (все 3 ветки `OverwritePathState`):
  - ветка 1 (same-volume `overwrite\a -> overwrite\b` при 2 открытых хэндлах): ключ переключён на `b`, `open_count` сохранён без утечки;
  - ветка 2 (same-volume `overwrite\a -> %TEMP%\out`): ключ `a` УДАЛЁН из path-таблицы `overwrite\`, слот отцеплен (`is_overwrite = false`), пересоздание `overwrite\a` получает свежий `OverwritePathState` и не алиасит `%TEMP%\out`!;
  - ветка 3 (`Review Focus #2`, cross-volume `STATUS_NOT_SAME_DEVICE` с `ReplaceIfExists = TRUE` и ошибкой удаления `src`): чтение идёт с `ByteOffset = 0`, при ошибке удаления `src` уже существовавший `dst` НЕ стирается при откате, а при успехе `slot.whiteout_committed = true` без переноса трекинга на `dst`.
- `ReplaceIfExists = FALSE` против существующего файла в нижнем слое (merged VFS view) -> `STATUS_OBJECT_NAME_COLLISION`.
- Переименование каталога нижнего слоя -> `STATUS_ACCESS_DENIED`; cross-volume rename каталога -> `STATUS_NOT_SAME_DEVICE`.
- `Saves\Save1.fos.tmp -> Saves\Save1.fos` проходит напрямую в реальный `Saves\` и пушит `save.event(event_kind="renamed", source="vfs_ntclose")`.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: FAIL.

- [ ] **Step 3: Implement complete 2×2 Rename Matrix in `core/src/vfs/vfs_hooks.cpp`**

Строго следовать спеке `v10` §1.2 (выделение свежего `FILE_RENAME_INFORMATION` буфера с `RootDirectory = nullptr`, проверка merged VFS `ReplaceIfExists`, `ByteOffset = 0` чтение из `FileHandle` / reopen `FILE_READ_DATA | SYNCHRONIZE`, удаление `src` через `FileDispositionInformation(TRUE)`, безопасный откат ТОЛЬКО нового `dst`, мутация `whiteout` ТОЛЬКО после успеха, 3 ветки `Case 4`).

- [ ] **Step 4: Build & run `molo_vfs_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_vfs_tests
& $ctest --test-dir core/build -C Release -R molo_vfs_tests --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/src/vfs/vfs_hooks.cpp core/tests/test_vfs_hooks.cpp
git commit -m "feat(vfs): implement complete 2x2 non-destructive FileRenameInformation/Ex matrix and cross-volume fallback"
```

---

### Task 2.6: `molo_ini_vfs_preset` Compiler (`vfs-manifest-<session_id>.json`) & Live SteamPCR `ReadOnly Fallout.ini` Verification

**Files:**
- Create: `apps/launcher/src-tauri/src/bridges/vfs_manifest.rs`
- Modify: `apps/launcher/src-tauri/src/bridges/mod.rs` + `src/commands.rs`
- Test: `apps/launcher/src-tauri/src/bridges/vfs_manifest.rs` + `apps/launcher/src-tauri/tests/live_v04_smoke.rs`

**Interfaces:**
- Consumes: `crate::config::atomic_write_bytes`, `crate::profiles::Profile`, `crate::discovery::GameInstallation`
- Produces:
  - `pub struct CompiledVfsManifest { pub session_id: String, pub game_data_dir: String, pub docs_ini_dir: String, pub plugins_txt_path: String, pub saves_dir: String, pub overwrite_dir: String, pub vfs_dirs_root: String, pub xnvse_shim_path: String, pub layers: Vec<CompiledVfsLayer>, pub native_plugins: Vec<CompiledNativePlugin> }`
  - `pub fn compile_vfs_manifest(...) -> Result<PathBuf, MoLoError>` (атомарно пишет `runtime\vfs-manifest-<session_id>.json`; выставляет виртуальный `bInvalidateOlderFiles=1` в профильном `Fallout.ini`; блокирует любые `[[vfs_layers]]` перекрывающие `Data\NVSE\Plugins\molo_xnvse_shim.dll`, reparse points и NTFS ADS `:`, но разрешает соседние `Data\NVSE\Plugins\*.ini`).

- [ ] **Step 1: Write the failing Rust unit tests**

В `vfs_manifest.rs`:
- `blocks_xnvse_shim_override_even_with_trailing_dots_spaces_or_case`: `Data/NVSE/Plugins/MOLO_XNVSE_SHIM.DLL. ` -> `Err(MoLoError::InvalidManifest(_))`.
- `allows_neighbor_ini_inside_nvse_plugins`: `Data\NVSE\Plugins\my_mod.ini` -> `Ok`.
- `blocks_ntfs_ads_and_reparse_escape`: `assets\foo:bar` и symlink за пределы `plugins\<id>\` -> `Err`.
- `enables_archive_invalidation_in_virtual_ini_without_touching_readonly_original`: генерирует виртуальный `Fallout.ini` с `bInvalidateOlderFiles=1` и `fDefaultFOV=90.0000`, не снимая `ReadOnly` с реального файла.

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml bridges::vfs_manifest`
Expected: FAIL.

- [ ] **Step 3: Implement `vfs_manifest.rs` and wire into launch flow**

Собрать 3-файловый сплит (`molo-plugin.toml` -> `molo.config.json` -> `runtime/vfs-manifest-<session_id>.json`) и подключить `vfs_manifest_path` в `SessionHandshakeFile`.

- [ ] **Step 4: Run unit tests + live SteamPCR Phase 2 verification**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml bridges::vfs_manifest
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml --test live_v04_smoke live_phase2_readonly_ini_and_601_files -- --ignored --nocapture
```
Expected: unit tests PASS; живой SteamPCR видит виртуальный `Fallout.ini` при нетронутом `ReadOnly` оригинале и `601/601` файлах игры без изменений.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add apps/launcher/src-tauri/src/bridges/vfs_manifest.rs apps/launcher/src-tauri/src/bridges/mod.rs apps/launcher/src-tauri/src/commands.rs apps/launcher/src-tauri/tests/live_v04_smoke.rs
git commit -m "feat(vfs): add molo_ini_vfs_preset manifest compiler and live SteamPCR ReadOnly INI verification"
```

---

## Фаза 3 — Слой 3 (Modder SDK C-ABI `molo_plugin_v1.h`, `molo_sdk.hpp`, W^X `SafetyHook`, `/MT` `molo_xnvse_shim.dll`)

### Task 3.1: Заморозка C POD ABI (`core/include/molo/molo_plugin_v1.h`) + Header-Only C++20 `molo_sdk.hpp`

**Files:**
- Create: `core/include/molo/molo_plugin_v1.h`
- Create: `core/include/molo/molo_sdk.hpp`
- Create: `core/tests/test_c11_abi.c`
- Create: `core/tests/test_cabi_sdk.cpp`
- Modify: `core/CMakeLists.txt` (add `molo_sdk_tests` compiling both C11 `/TC` and C++20)

**Interfaces:**
- Consumes: none (frozen root ABI contract!)
- Produces:
  - `molo_plugin_v1.h` (`#pragma pack(push, 8)`, `extern "C"`, `__cdecl`, `typedef uint8_t MoLoBool`, `MOLO_PLUGIN_API_VERSION_1 = 1`):
    - Error codes: `MOLO_ERR_OK = 0`, `MOLO_ERR_INVALID_ARG = -1`, `MOLO_ERR_UNSUPPORTED = -2`, `MOLO_ERR_PERMISSION_DENIED = -3`, `MOLO_ERR_BUFFER_TOO_SMALL = -4`, `MOLO_ERR_WOULD_DEADLOCK = -5`, `MOLO_ERR_OUT_OF_SLOTS = -6`, `MOLO_ERR_EXCEPTION = -7`
    - `MoLoStrView { const char* data; uint32_t len; }`
    - `MoLoHostInfoV1 { uint32_t struct_size; uint32_t api_version; MoLoStrView core_version; MoLoStrView profile_id_utf8; MoLoStrView plugin_install_dir_utf8; MoLoStrView plugin_data_dir_utf8; MoLoStrView game_dir_utf8; MoLoStrView docs_dir_utf8; uint32_t edition; MoLoStrView exe_sha256; uint32_t pid; MoLoBool is_laa_4gb; MoLoBool xnvse_active; MoLoBool main_loop_tick; uint8_t reserved0; }` (**БЕЗ `pipe_name_utf8`!**)
    - `MoLoCpuContextX86 { uint32_t struct_size; uint32_t eax, ebx, ecx, edx, esi, edi, ebp, esp, eflags, eip; }`
    - `MoLoHostApiV1` (`void* host_ctx`, `log`, `pattern_find_in_text`, `ipc_send_msg`, `ipc_register_handler`, `ipc_unregister_handler`, `register_tick`, `unregister_tick`, `register_capability_listener`, `schedule_main_thread`, `hook_create_mid`, `hook_create_inline_unsafe`, `hook_enable`, `hook_destroy`, `query_bridge` [4-байтный слот под M2–M5 `molo.*`, всегда возвращает `NULL` в `v0.4`!], `xnvse_query_interface`)
    - 3 `__cdecl` экспорта: `MoLoPlugin_Query`, `MoLoPlugin_Init`, `MoLoPlugin_Shutdown`
  - `molo_sdk.hpp`: RAII `MidHookGuard`, `IpcSubGuard`, `TickGuard`, `std::string_view` адаптеры, и макрос `MOLO_DEFINE_PLUGIN(PluginClass)` с `try { ... } catch (const std::exception& e)` (`Query -> 0`, `Init -> MOLO_ERR_EXCEPTION`, `Shutdown -> log & return`).

- [ ] **Step 1: Write the failing C11 + C++20 ABI tests**

- В `core/tests/test_c11_abi.c` (компилируется MSVC `cl /TC /W4 /WX` — чистый C11!): подключить `molo/molo_plugin_v1.h`, проверить `_Static_assert` на `sizeof(MoLoBool) == 1`, `sizeof(uint32_t) == 4` для `edition`, наличие `plugin_data_dir_utf8`, `pattern_find_in_text`, `query_bridge`, `hook_create_mid`, `hook_create_inline_unsafe`, и отсутствие `pipe_name_utf8`.
- В `core/tests/test_cabi_sdk.cpp`: плагин на `MOLO_DEFINE_PLUGIN`, бросающий `std::runtime_error("boom")` из `Query` / `Init` / `Shutdown` -> `Query` возвращает `0`, `Init` возвращает `MOLO_ERR_EXCEPTION` (без утечки SEH `0xE06D7363`), `Shutdown` логирует ошибку и штатно возвращается; RAII-гарды автоматически вызывают `hook_destroy` / `ipc_unregister_handler` / `unregister_tick`.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_sdk_tests
```
Expected: FAIL (`molo_plugin_v1.h` и `molo_sdk.hpp` не существуют).

- [ ] **Step 3: Implement `molo_plugin_v1.h` and `molo_sdk.hpp`**

В `core/CMakeLists.txt` добавить `LANGUAGES C CXX` (чтобы `test_c11_abi.c` гарантированно компилировался чистым C11-компилятором!) и таргет `molo_sdk_tests`.

- [ ] **Step 4: Build & run `molo_sdk_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
& $cmake --build core/build --config Release --target molo_sdk_tests
& $ctest --test-dir core/build -C Release -R molo_sdk_tests --output-on-failure
```
Expected: All PASS (чистый C11 + C++20).

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/include/molo/molo_plugin_v1.h core/include/molo/molo_sdk.hpp core/tests/test_c11_abi.c core/tests/test_cabi_sdk.cpp core/CMakeLists.txt
git commit -m "feat(sdk): freeze C11 POD ABI molo_plugin_v1.h (with M2-M5 query_bridge slot) and C++20 molo_sdk.hpp"
```

---

### Task 3.2: Pre-Emitted W^X `64 KiB` `SafetyHook` Slab, `hook_create_mid`/`inline_unsafe`, Unified TLS Anti-Deadlock & Tick Watchdog

**Files:**
- Create: `core/include/molo/hook_slab.hpp`
- Create: `core/src/sdk/hook_slab.cpp`
- Test: `core/tests/test_hook_slab.cpp`

**Interfaces:**
- Consumes: `molo_plugin_v1.h`, `SafetyHook`, `CrashMailbox` (`phase1_shared.hpp`)
- Produces:
  - `enum class molo::sdk::FrameKind : uint8_t { MidHook = 1, Ipc = 2, Tick = 3 };`
  - `struct molo::sdk::TlsFrameNode { TlsFrameNode* prev; FrameKind kind; const void* slot_ptr; };` (intrusive stack node в `g_hook_frame_tls_slot`)
  - `bool molo::sdk::WouldDeadlock(FrameKind op_kind, const void* slot_ptr) noexcept` (возвращает `true` при наличии **ЛЮБОГО** фрейма `FrameKind::MidHook` в TLS-списке текущего потока ИЛИ при совпадении `(op_kind, slot_ptr)`)
  - `class molo::sdk::HookSlab` (`kTotalSlots = 2048`, `kStubBytes = 32`, `kMaxSlotsPerPlugin = 64`, `kWritableEflagsMask = 0x000008D5u`):
    - `bool InitializeOnce()` (`VirtualAlloc(64 KiB)` -> генерация 2048 стабов `80 3D [active] 00; 75 06; FF 25 [orig]; FF 25 [detour]` -> `FlushInstructionCache` -> постоянный `VirtualProtect(..., PAGE_EXECUTE_READ)`)
    - `int32_t CreateMidHook(PluginHostCtx* owner, uint32_t target_va32, MoLoMidHookFn cb, void* ud, uint64_t* out_handle)`
    - `int32_t CreateInlineHookUnsafe(PluginHostCtx* owner, uint32_t target_va32, void* detour, void** out_orig, uint64_t* out_handle)`
    - `int32_t EnableHook(PluginHostCtx* owner, uint64_t handle, bool enable)`
    - `int32_t DestroyHook(PluginHostCtx* owner, uint64_t handle)` (`inline_unsafe` — мгновенный disable-only; `mid` — `active.store(false, seq_cst)` + ожидание `in_flight_count.load(seq_cst) == 0` вне глобального мьютекса)
  - `class molo::sdk::TickBudgetWatchdog` (`QPC`: `> tick_budget_us` -> warn; `> 2000 µs` за `60` кадров -> throttle `10 Hz` + `module.status_changed(budget_exceeded)`; `> 500 ms` -> hang telemetry)

- [ ] **Step 1: Write the failing Catch2 tests (включая Review Focus #4 / `D2`, `D3`, `D4`, `D6`)**

В `core/tests/test_hook_slab.cpp`:
- `STATIC_REQUIRE(sizeof(std::atomic<uint8_t>) == 1 && std::atomic<uint8_t>::is_always_lock_free);`
- W^X: `VirtualQuery` по адресу сгенерированного стаба возвращает `Protect == PAGE_EXECUTE_READ` (никогда `PAGE_EXECUTE_READWRITE`).
- Квота: `64` хука от одного плагина -> `MOLO_ERR_OK`, `65`-й -> `MOLO_ERR_OUT_OF_SLOTS`.
- **`Review Focus #4` — `hook_create_mid` regs + `eflags` + `LastError`:** перед вызовом целевой функции `SetLastError(0xCAFE)`. Внутри `callback` проверяем `GetLastError() == 0xCAFE` (восстановлен ДО `callback`!), пытаемся выставить `DF`/`TF`/`IF` (`0x00000700`) в `ctx->eflags`, меняем `ZF`, вызываем `SetLastError(0xDEAD)` -> после возврата в вызывающем коде `GetLastError() == 0xCAFE`, системные биты `eflags` НЕ изменены (маска `0x000008D5`), изменённый `ZF` применён. При AV внутри `callback` регистры откатываются к snapshot, на 3-м фолте плагин переходит в `quarantined` (неблокирующе!).
- **`Review Focus #4` — Unified TLS anti-deadlock & AB-BA:** вызов `DestroyHook(self)` ИЛИ `DestroyHook(other_hook)` ИЛИ `CreateMidHook` ИЛИ `UnregisterHandler` ИЛИ `UnregisterTick` изнутри `MID_HOOK` возвращает `MOLO_ERR_WOULD_DEADLOCK` немедленно.
- Chaining: два плагина (priority 10 и 20) на одной функции выполняются в порядке `(10, 20)`; карантин первого переводит его слот в passthrough `< 2 ns`, второй продолжает вызываться.
- Dekker `seq_cst` стресс: 4 потока × 250 000 вызовов + конкурентный `DestroyHook` -> `0` UAF.
- `TickBudgetWatchdog`: 60 тиков по `3 ms` -> throttle `10 Hz` + флаг `budget_exceeded`.

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_sdk_tests
```
Expected: FAIL (`hook_slab.hpp` не существует).

- [ ] **Step 3: Implement `HookSlab` and `TickBudgetWatchdog`**

Точный порядок `LastError` в mid-hook wrapper:
1. `DWORD saved_err = GetLastError();`
2. Dekker: `in_flight.fetch_add(1, seq_cst); if (!active.load(seq_cst)) { in_flight.fetch_sub(1, release); SetLastError(saved_err); return; }`
3. Push `TlsFrameNode{ prev, FrameKind::MidHook, slot }` в `g_hook_frame_tls_slot`
4. **`SetLastError(saved_err);`** (ДО вызова `callback`!)
5. POD SEH вызов `callback(&cpu_ctx, user_data)` со snapshot/rollback регистров и маскированием `eflags` (`(orig_eflags & ~0x000008D5u) | (new_eflags & 0x000008D5u)`)
6. На ОБОИХ путях (normal и `__except`): pop `TlsFrameNode`, `in_flight.fetch_sub(1, release)`, **`SetLastError(saved_err);`**.

- [ ] **Step 4: Build & run `molo_sdk_tests`**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release --target molo_sdk_tests
& $ctest --test-dir core/build -C Release -R molo_sdk_tests --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/include/molo/hook_slab.hpp core/src/sdk/hook_slab.cpp core/tests/test_hook_slab.cpp core/CMakeLists.txt
git commit -m "feat(sdk): add permanent W^X 64KiB SafetyHook slab, Dekker mid-hooks, unified TLS deadlock guard, and tick watchdog"
```

---

### Task 3.3: `CAbiPluginAdapter`, `molo-plugin.toml` Validator, Anti-TOCTOU SHA-256 Pinning, `dev_mode` & `molo-sdk` CLI

**Files:**
- Create: `core/include/molo/cabi_plugin_adapter.hpp` + `core/src/sdk/cabi_plugin_adapter.cpp`
- Create: `apps/launcher/src-tauri/src/bridges/plugins_manifest.rs`
- Create: `apps/launcher/src-tauri/src/bin/molo_sdk.rs`
- Modify: `apps/launcher/src-tauri/Cargo.toml` + `src/commands.rs` + `apps/launcher/src/views/PluginsView.tsx`
- Test: `apps/launcher/src-tauri/src/bridges/plugins_manifest.rs` + `core/tests/test_cabi_sdk.cpp`

**Interfaces:**
- Consumes: `molo_plugin_v1.h`, `HookSlab`, `IpcRouter`, `ModuleHost`, `toml = "0.8"`
- Produces:
  - Rust `pub struct PluginManifestV1` (валидация `id` regex `^[a-z][a-z0-9_-]{2,31}$`, `api_version == 1`, `tier ∈ {"data-only", "native-x86"}`, цикл/отсутствие `dependencies`, `conflicts`, хостовой clamp `tick_budget_us <= 1000`, `ipc_rate_limit_per_sec <= 60`, детерминированная сортировка `(priority, id)`)
  - Rust `pub struct PluginTrustStore` (одобренные `(plugin_id, dll_sha256)` + профильный `dev_mode` + 1-клик re-trust)
  - CLI `molo-sdk validate-manifest <path> | hash <dll> | new <plugin_id> <out_dir>`
  - C++ `class molo::sdk::CAbiPluginAdapter : public molo::IMoLoModule` (anti-TOCTOU `CreateFileW(FILE_SHARE_READ)` -> `GetFinalPathNameByHandleW` -> `SHA-256` проверка против `vfs-manifest-<session_id>.json` -> `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)` -> per-plugin `MoLoHostApiV1` с `NULL` на невыданные capabilities; `0` `FreeLibrary` при падении!)

- [ ] **Step 1: Write the failing Rust + C++ tests**

- Rust (`plugins_manifest.rs`):
  - Цикл зависимостей `a -> b -> a` и отсутствующая зависимость отклоняются ДО старта.
  - `id = "Bad_ID"` / `api_version = 2` / `native-x86` без `entry` отклоняются.
  - `tick_budget_us = 9999` клэмпится до `1000`, `ipc_rate_limit_per_sec = 999` клэмпится до `60`.
  - Сортировка `(priority, id)` детерминирована.
  - Изменение байтов DLL без `re-trust` блокируется при `dev_mode = false` и помечается `needs_retrust` при `dev_mode = true`.
- C++ (`test_cabi_sdk.cpp`):
  - Anti-TOCTOU: подмена SHA-256 в манифесте относительно файла на диске -> `CAbiPluginAdapter::OnAttach` отказывает до `LoadLibraryExW`.
  - Плагин без capability `hooks_mid` получает `api->hook_create_mid == nullptr` и `api->query_bridge(...) == nullptr`.

- [ ] **Step 2: Run tests to verify failure**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml bridges::plugins_manifest
```
Expected: FAIL.

- [ ] **Step 3: Implement `plugins_manifest.rs`, `molo_sdk.rs`, `CAbiPluginAdapter` and `dev_mode` UI badge**

В `PluginsView.tsx` добавить жёлтый бейдж «Режим разработчика (`dev_mode`)» и кнопку 1-клик re-trust при несовпадении SHA-256 пересобранного плагина (тексты в `src/i18n/ru.ts`).

- [ ] **Step 4: Run Rust, C++ and Frontend tests**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo build --manifest-path apps/launcher/src-tauri/Cargo.toml --bin molo-sdk
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
npm --prefix apps/launcher run typecheck
npm --prefix apps/launcher test
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/include/molo/cabi_plugin_adapter.hpp core/src/sdk/cabi_plugin_adapter.cpp core/tests/test_cabi_sdk.cpp core/CMakeLists.txt apps/launcher/src-tauri/Cargo.toml apps/launcher/src-tauri/src/bridges/plugins_manifest.rs apps/launcher/src-tauri/src/bin/molo_sdk.rs apps/launcher/src-tauri/src/commands.rs apps/launcher/src/views/PluginsView.tsx apps/launcher/src/i18n/ru.ts
git commit -m "feat(sdk): add CAbiPluginAdapter anti-TOCTOU loader, molo-plugin.toml validator, dev_mode UI, and molo-sdk CLI"
```

---

### Task 3.4: Виртуальный `/MT` `molo_xnvse_shim.dll`, `LdrRegisterDllNotification` & Phase 2 Barrier

**Files:**
- Create: `core/src/xnvse_shim/shim_main.cpp`
- Modify: `core/CMakeLists.txt` (add `SHARED` target `molo_xnvse_shim` with `/MT` static CRT!)
- Modify: `core/src/core_runtime.cpp` (export `extern "C" __cdecl MoLo_RegisterXnvseInterface`, `LdrRegisterDllNotification`, Phase 2 barrier with VFS trigger + `VirtualQuery` + POD SEH `30 s` fallback)
- Create: `core/tests/test_xnvse_shim.cpp`

**Interfaces:**
- Consumes: `IpcRouter`, `PipeClient::BeginGracefulShutdown`, `ModuleHost`, `HookSlab`
- Produces:
  - Artifact `core/build/Release/molo_xnvse_shim.dll` (статически слинкованный `/MT`, `0` зависимостей на `VCRUNTIME140.dll`)
  - Exports: `NVSEPlugin_Query`, `NVSEPlugin_Load` (в `molo_xnvse_shim.dll`) и `MoLo_RegisterXnvseInterface` (в `MoLo.Core.dll`)
  - `std::atomic<bool> g_phase2_ready`, `std::atomic<bool> g_main_loop_tick` (выставляется `true` ТОЛЬКО при первом реальном `kMessage_MainGameLoop`!)

- [ ] **Step 1: Write the failing Mock-`xNVSE` Catch2 test (`F3`)**

В `core/tests/test_xnvse_shim.cpp`:
- Поднять mock-структуру `NVSEInterface` + `NVSEMessagingInterface`, загрузить `molo_xnvse_shim.dll`:
  - при `nvse->isEditor == 1` -> `NVSEPlugin_Query` возвращает `false`;
  - при `QueryInterface(...) == nullptr` -> `NVSEPlugin_Load` возвращает `false`;
  - при валидном `NVSEInterface`: вызывается `nvse->GetPluginHandle()` и синхронный `RegisterListener(handle, "NVSE", MsgCallback)` внутри `NVSEPlugin_Load`;
  - сразу после `NVSEPlugin_Load` флаг `main_loop_tick` всё ещё **`false`**;
  - после доставки `kMessage_MainGameLoop` (при `g_phase2_ready == true`) флаг `main_loop_tick` становится **`true`** и эмитится `core.capabilities_changed(reason="main_loop_observed")`;
  - `kMessage_SaveGame` эмитит `save.event(source="xnvse")`;
  - `kMessage_ExitGame` вызывает `LdrUnregisterDllNotification` и `BeginGracefulShutdown(200)` вне `DllMain`.
- Проверить PE-таблицу импортов `molo_xnvse_shim.dll`: отсутствует `VCRUNTIME140.dll` / `MSVCP140.dll` (`/MT` подтверждён).

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_xnvse_shim molo_sdk_tests
```
Expected: FAIL (`molo_xnvse_shim` не существует).

- [ ] **Step 3: Implement `shim_main.cpp`, `LdrRegisterDllNotification`, and Phase 2 barrier**

- В `core/CMakeLists.txt`: `set_property(TARGET molo_xnvse_shim PROPERTY MSVC_RUNTIME_LIBRARY "MultiThreaded")` (`/MT`).
- В `core/src/core_runtime.cpp`:
  - Phase 1 регистрирует `LdrRegisterDllNotification` (колбэк ТОЛЬКО сигналит Win32 event!) + первичный скан `GetModuleHandleW`.
  - Phase 2 барьер: при `vfs_mode == Active` ждёт первое VFS-обращение к `Fallout.ini`/`plugins.txt`/`FalloutNV.esm` + валидность `.text`-паттерна; при `Unavailable | LateAttachedNoEarlyVfs` делает пошаговый `VirtualQuery(MEM_COMMIT | readable)` без `PAGE_GUARD | PAGE_NOACCESS` + POD SEH каждые `50–100 ms` с общим таймаутом `30 s` (по таймауту — degraded mode). Затем `PatternScanner`, `ComputeFileSha256Hex`, загрузка `native-x86` плагинов в порядке `(priority, id)`, `g_phase2_ready.store(true, release)`, `core.capabilities_changed`.

- [ ] **Step 4: Build & run all C++ tests**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'
& $cmake --build core/build --config Release
& $ctest --test-dir core/build -C Release --output-on-failure
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add core/src/xnvse_shim/shim_main.cpp core/src/core_runtime.cpp core/tests/test_xnvse_shim.cpp core/CMakeLists.txt
git commit -m "feat(core): add /MT virtual molo_xnvse_shim.dll, LdrRegisterDllNotification, and Phase 2 barrier"
```

---

## Фаза 4 — Полигон обкатки (`molo_save_atlas` + `examples/hello_molo_plugin/` + Гайд Modder SDK)

### Task 4.1: Built-In Rust `molo_save_atlas` (Расширение `v0.3 fos.rs` + Дерево «корни дерева» UI)

**Files:**
- Modify: `apps/launcher/src-tauri/src/fos.rs`
- Create: `apps/launcher/src-tauri/src/bridges/save_atlas.rs`
- Modify: `apps/launcher/src-tauri/src/bridges/mod.rs` + `src/commands.rs`
- Create: `apps/launcher/src/views/SaveAtlasView.tsx`
- Modify: `apps/launcher/src/i18n/ru.ts`
- Test: `apps/launcher/src-tauri/src/bridges/save_atlas.rs`

**Interfaces:**
- Consumes: `crate::fos::parse_fos_header` (из `v0.3`), `crate::config::atomic_write_bytes`, `Win32_System_IO` (`ReadDirectoryChangesW`), `save.event` из `ipc-v2`
- Produces:
  - `pub fn extract_fos_preview_png(fos_path: &Path, thumb_cache_dir: &Path) -> Result<PathBuf, MoLoError>` (fuzz bounds: `w ∈ 1..=4096`, `h ∈ 1..=4096`, `w.checked_mul(h).and_then(|p| p.checked_mul(3)) <= Some(48 * 1024 * 1024)`, `declared_bytes <= remaining_file_size`; `CP1251`/`CP1250`/`CP1252`; `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`)
  - `pub enum SaveEdgeKind { Xnvse, HeaderMonotonic, Unlinked }`
  - `pub struct SaveAtlasService` (debounced `ReadDirectoryChangesW` с игнором `*.tmp`, single-writer `save-atlas.json`, SHA-256 кольцевой кэш `max 50 / 512 MiB` без хардлинков, rollback пишет `<new_name>.nvse` ПЕРЕД `<new_name>.fos` через `atomic_write_bytes(..., replace_existing = false)` и добавляет оба имени в suppression-сет!)
  - Tauri commands: `get_save_atlas`, `tag_save_branch`, `restore_save_branch`

- [ ] **Step 1: Write the failing Rust fuzz & rollback tests (`F2`)**

В `save_atlas.rs`:
- Fuzz malformed `.fos`: `w = 50000, h = 50000` -> `Err` (0 panic, 0 OOM); `declared_bytes > remaining_file_size` -> `Err`; обрезанная строка `CP1251` -> `Err`.
- Rollback safety:
  - Попытка восстановить ветку в имя существующего живого `Save1.fos` -> `Err` (`replace_existing = false`, живой `.fos` не тронут!).
  - Восстановление ветки с парным `.nvse` в новое имя `Save_Branch_01`: подтвердить порядок записи (`.nvse` существует ДО появления `.fos`) и наличие обоих имён в suppression-сете (watcher не запускает цикл обратной связи).
- Eviction ring: добавление `55` бэкапов -> остаётся `<= 50` записей и `<= 512 MiB` на диске.
- Игнор `*.tmp`: событие `Save1.fos.tmp` от `ReadDirectoryChangesW` отбрасывается.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml bridges::save_atlas`
Expected: FAIL.

- [ ] **Step 3: Implement `fos.rs` preview extension, `save_atlas.rs` and `SaveAtlasView.tsx`**

Переиспользовать существующий `v0.3 fos.rs` (0 дублирования парсера!). Открывать `.fos`/`.nvse` с `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`. Отобразить дерево веток «корни дерева» (теги «Цезарь / НКР / Хаус», превью, дата, локация, честный бейдж ребра `xnvse | header_monotonic | unlinked`) в `SaveAtlasView.tsx`.

- [ ] **Step 4: Run Rust + Frontend tests and checks**

Run:
```powershell
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check
npm --prefix apps/launcher run typecheck
npm --prefix apps/launcher test
npm --prefix apps/launcher run build
```
Expected: All PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add apps/launcher/src-tauri/src/fos.rs apps/launcher/src-tauri/src/bridges/save_atlas.rs apps/launcher/src-tauri/src/bridges/mod.rs apps/launcher/src-tauri/src/commands.rs apps/launcher/src/views/SaveAtlasView.tsx apps/launcher/src/i18n/ru.ts
git commit -m "feat(save-atlas): implement molo_save_atlas over fos.rs with atomic nvse-first rollback and SaveAtlasView"
```

---

### Task 4.2: Эталонный C++20 `native-x86` Плагин `examples/hello_molo_plugin/` & Гайд Modder SDK

**Files:**
- Create: `examples/hello_molo_plugin/CMakeLists.txt`
- Create: `examples/hello_molo_plugin/molo-plugin.toml`
- Create: `examples/hello_molo_plugin/plugin.cpp`
- Create: `docs/sdk/modder-sdk-guide.md`
- Modify: `core/CMakeLists.txt` (optionally build `hello_molo_plugin` for tests) + `apps/launcher/src-tauri/tests/live_v04_smoke.rs`

**Interfaces:**
- Consumes: `core/include/molo/molo_plugin_v1.h`, `core/include/molo/molo_sdk.hpp`, `molo-sdk` CLI
- Produces:
  - Собираемый 32-bit `hello_molo_plugin.dll` (`tier = "native-x86"`), проверяющий весь цикл SDK: `molo-plugin.toml`, `MoLoHostInfoV1::plugin_data_dir_utf8`, `pattern_find_in_text`, `ipc_send_msg` + `ipc_register_handler` (`plugin.msg`), `register_capability_listener`, `hook_create_mid`, и контролируемую IPC-команду `trigger_test_fault` для проверки SEH-карантина + out-of-process `dump-watcher`.

- [ ] **Step 1: Write the failing end-to-end plugin test**

В `core/tests/test_cabi_sdk.cpp`:
- Прогнать `molo-sdk validate-manifest examples/hello_molo_plugin/molo-plugin.toml` и `molo-sdk hash` на собранный `hello_molo_plugin.dll`.
- Загрузить `hello_molo_plugin.dll` через `CAbiPluginAdapter` с валидным SHA-256 -> проверить `MoLoPlugin_Query` / `MoLoPlugin_Init` -> отправить `plugin.msg(sub_type="ping")` -> получить `plugin.msg(sub_type="pong")` с `plugin_id == "hello_molo_plugin"` -> 3 раза послать `trigger_test_fault` -> проверить `status == "quarantined"` + `core.fault` + валидный `.dmp` от `dump-watcher` при выжившем хосте!

- [ ] **Step 2: Run test to verify failure**

Run:
```powershell
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
& $cmake --build core/build --config Release --target molo_sdk_tests
```
Expected: FAIL (`hello_molo_plugin` не существует).

- [ ] **Step 3: Create `examples/hello_molo_plugin/` and `docs/sdk/modder-sdk-guide.md`**

Написать чистый, комментируемый только в неочевидных местах стартовый шаблон для сторонних моддеров и гайд (`data-only` vs `native-x86`, `molo-plugin.toml`, `molo-sdk`, `dev_mode`, `molo_plugin_v1.h`, `molo_sdk.hpp`, `query_bridge` roadmap для M2–M5, запрет хардкод-адресов и записи в `<GameDir>`).

- [ ] **Step 4: Build & run full test suite + `tools/build.ps1`**

Run:
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/build.ps1
```
Expected: `verify-legal.ps1` PASS, C++20 Win32 Release + `ctest` PASS, frontend `typecheck`/`test`/`build` PASS, Rust `test`/`clippy -D warnings`/`fmt --check`/`cargo build --release --features tauri/custom-protocol` (`VERIFIED_NO_CFG_DEV`) PASS.

- [ ] **Step 5: Commit**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
git add examples/hello_molo_plugin/ docs/sdk/modder-sdk-guide.md core/CMakeLists.txt core/tests/test_cabi_sdk.cpp apps/launcher/src-tauri/tests/live_v04_smoke.rs
git commit -m "feat(sdk): add reference hello_molo_plugin template, end-to-end quarantine test, and modder SDK guide"
```

---

## §8. Adversarial Verification & Red-Team Test Suite (`A1..F4` — 33 кейса для финального адверсариального аудитора)

> **Инструкция финальному адверсариальному проверяющему:** принимать ветку `v0.4` **ТОЛЬКО** при `33/33 PASS`, `0` записей в `<GameDir>` (`601/601` SteamPCR), `0` `DbgHelp.dll` внутри `FalloutNV.exe`, `0` `PAGE_EXECUTE_READWRITE` в хук-слабе, и `tools/verify-legal.ps1 == LEGAL CHECK PASSED`.

### Категория A — Запуск, SteamStub, Phase 1/2 барьер и чистый выход (`A1..A5`)

| ID | Стык / цель | Вектор атаки / воспроизведение | Оракул PASS (жёсткий критерий) | Харнесс / команда |
|---|---|---|---|---|
| `A1` | `RunDirect` без `steam_appid.txt` | Запуск `SteamPCR 22490` через `RunDirect` с `molo_ini_vfs_preset` без `steam_appid.txt` в папке игры | `601/601` файлов игры не изменены, `Phase1Status::Ok`, `phase1_duration_ms < 500`, `vfs_mode == "active"`, `core.hello` + `core.capabilities_changed(phase2_ready)` получены | `live_v04_smoke::a1_rundirect_pcr` |
| `A2` | SteamStub self-relaunch + stale env | Тестовый лаунчер-заглушка выходит за `1.5 s` и спавнит потомка, унаследовавшего старый `MOLO_SESSION_ID` и мусорный `MOLO_INIT_HANDLES` | `LaunchGuard` остаётся `Launching`, генерируется НОВЫЙ `session_id`/`pipe_name` + `expected_pid`, `--mode attach-pid` цепляет потомка, core игнорирует stale env и стартует в `vfs_mode == "late_attached_no_early_vfs"` (`0` NT-хуков!) | `cargo test a2_relaunch_attach_stale_env` |
| `A3` | Cold `steam_attach` + spoofed `watcher_pid` | `bootstrap --mode steam-attach` спавнит `dump-watcher`, пишет `Phase1State.expected_pid` + `watcher_pid` до инжекции; 2-й прогон подсовывает `watcher_pid` от `notepad.exe` | Валидный прогон подключает `dump-watcher`; при подмене `watcher_pid` `OpenProcess` + проверка образа `molo-bootstrap-x86.exe` немедленно закрывают хэндл | `ctest -R test_phase1_crash_mailbox` |
| `A4` | `STARTUPINFOEXW` утечка хэндлов | Инспекция таблицы хэндлов и окружения внутри дочернего процесса игры и внутри `dump-watcher` (`GetHandleInformation`) | `0` утекших stdout/log/лишних хэндлов; в `dump-watcher` переменная `MOLO_INIT_HANDLES` отсутствует; оба потомка сбросили `HANDLE_FLAG_INHERIT` | `ctest -R a4_handle_whitelist_audit` |
| `A5` | `ExitProcess` / `TerminateProcess` стресс | 8 потоков непрерывно шлют VFS I/O, пока вызывается `ExitProcess` (`DllMain(DLL_PROCESS_DETACH)` при `lpReserved != NULL` и `== NULL`); отдельный тест `kMessage_ExitGame` с заблокированным pipe | `0` loader-lock deadlock, `0` AV, `pRtlDllShutdownInProgress()` мгновенно включает passthrough, `kMessage_ExitGame` завершает drain `ctrl_queue` за `<= 200 ms` | `ctest -R a5_detach_shutdown_stress` |

### Категория B — `ntdll`-VFS Torture & `Non-Destructive Game Folder` (`B1..B9`)

| ID | Стык / цель | Вектор атаки / воспроизведение | Оракул PASS (жёсткий критерий) | Харнесс / команда |
|---|---|---|---|---|
| `B1` | Creating dispositions без write-битов | `NtCreateFile` с `FILE_CREATE` / `FILE_OPEN_IF` / `FILE_OVERWRITE_IF` / `FILE_SUPERSEDE` и `DesiredAccess = FILE_READ_ATTRIBUTES \| SYNCHRONIZE` по несуществующему пути в `<GameDir>\Data\` и `Data\NVSE\Plugins\` | Все файлы созданы строго в `profiles\<id>\overwrite\...`; `0` новых файлов в `<GameDir>\Data\` и `runtime\vfs-dirs\` | `ctest -R b1_creating_dispositions` |
| `B2` | `MAXIMUM_ALLOWED` + `ReadOnly Fallout.ini` | Открытие 250 MB `.esm`, `ReadOnly Fallout.ini` и каталога `<GameDir>\Data\` с `MAXIMUM_ALLOWED \| DELETE \| WRITE_DAC \| WRITE_OWNER` | `vfs_cow_count == 0`, `MAXIMUM_ALLOWED` заменён на `FILE_GENERIC_READ \| FILE_EXECUTE \| READ_CONTROL \| SYNCHRONIZE`, опасные/dir-write биты сняты; виртуальные запросы атрибутов `Fallout.ini` без `FILE_ATTRIBUTE_READONLY`, физический `Fallout.ini` хранит `-ar---` и тот же SHA-256 | `ctest -R b2_maximum_allowed_no_cow` |
| `B3` | `whiteout` + `FILE_CREATE` / `FILE_OVERWRITE` / POSIX | `FILE_OPEN + DELETE` на `whiteout`; `FILE_CREATE` на нижнем файле; `FILE_OVERWRITE` на нижнем файле; `FileDispositionInformationEx(POSIX_SEMANTICS)` + откат `DO_NOT_DELETE` | Статусы строго `STATUS_OBJECT_NAME_NOT_FOUND`, `STATUS_OBJECT_NAME_COLLISION`, `FILE_OVERWRITE_IF` в `overwrite\` с `vfs_cow_count == 0`, и чистый откат `whiteout` при `!opened_delete_on_close` | `ctest -R b3_dispositions_and_posix_whiteout` |
| `B4` | 2-handle zombie resurrection (`Review Focus #1`) | Хэндл A открывает `overwrite\x` с `FILE_DELETE_ON_CLOSE`, хэндл B открывает `overwrite\x` параллельно; закрываем A, затем B | `delete_pending` защёлкнут при закрытии A; на `open_count 1->0` вызывается unhooked `orig_NtQueryAttributesFile` вне `SRWLOCK`, пишется `whiteout`; нижний `x` НЕ воскресает и цел на диске | `ctest -R b4_two_handle_anti_zombie` |
| `B5` | Полная матрица 2×2 Rename | Все 4 пары (`%TEMP% -> Data`, `Data -> Data`, `Data -> %TEMP%`, `overwrite -> overwrite`), `RootDirectory != nullptr`, `ReplaceIfExists = FALSE` collision в merged VFS, self-rename `a -> A`, lower-dir rename | Все 4 кейса не трогают `<GameDir>\Data\`; self-rename НЕ ставит `whiteout`; `ReplaceIfExists=FALSE` -> `STATUS_OBJECT_NAME_COLLISION`; lower-dir rename -> `STATUS_ACCESS_DENIED` | `ctest -R b5_rename_2x2_matrix` |
| `B6` | Cross-volume (`D:\ ↔ C:\`) & `Case 4` branch 2 (`Review Focus #2`) | Инжект `STATUS_NOT_SAME_DEVICE` при `ReplaceIfExists = TRUE` + симуляция ошибки удаления `src`; затем `overwrite\a -> %TEMP%\out` и пересоздание `overwrite\a` | Чтение идёт с `ByteOffset = 0`; при ошибке удаления `src` прежний `dst` НЕ уничтожен; после переноса в `%TEMP%` ключ `a` удалён из path-таблицы `overwrite\`, новый `overwrite\a` имеет независимый `OverwritePathState` | `ctest -R b6_cross_volume_and_case4_detach` |
| `B7` | `NtQueryDirectoryFile/Ex` (8 классов + POD SEH) | Перечисление объединённого каталога всеми 8 классами (`1,2,3,12,37,38,60,63`), мини-буферы, DOS-маски (`*.esp`, `Fallout?.ini`), sticky pattern, `Event`, невалидный user buffer | Все 8 классов выровнены по 8 B, `FILE_ID_128` корректен, точные статусы `INFO_LENGTH_MISMATCH`/`BUFFER_OVERFLOW`/`NO_SUCH_FILE`/`NO_MORE_FILES`, невалидный буфер -> `STATUS_ACCESS_VIOLATION` без падения | `ctest -R b7_query_directory_all_8_classes` |
| `B8` | Экстремальные пути и защита shim | Кириллица `D:\Документы\...`, 8.3 `FALLOU~1\New.esp`, длина `> 1024 wchar_t`, `FILE_OPEN_BY_FILE_ID`, NTFS ADS `:`, symlink escape, перекрытие `Data\NVSE\Plugins\molo_xnvse_shim.dll` vs соседний `my_mod.ini` | Кириллица и 8.3 работают; `> 1024` и `OPEN_BY_FILE_ID` — чистый passthrough; ADS, symlink escape и shim-override отклонены; `my_mod.ini` разрешён | `ctest -R b8_path_edges` + `cargo test bridges::vfs_manifest` |
| `B9` | 16-поточный VFS стресс | 16 потоков × 6250 циклов (`NtCreateFile` + `NtQueryDirectoryFile` + `NtClose`) параллельно | `0` `SRWLOCK` deadlocks, `0` утечек `DirHandleState`/`OverwritePathState`, `0` порчи `LastError`, в конце `active_vfs_handles == 0` | `ctest -R b9_multithread_100k_stress` |

### Категория C — Out-of-Process 32-bit `dump-watcher` & `CrashMailbox` (`C1..C4`)

| ID | Стык / цель | Вектор атаки / воспроизведение | Оракул PASS (жёсткий критерий) | Харнесс / команда |
|---|---|---|---|---|
| `C1` | Контролируемый AV в `hello_molo_plugin` | 3 вызова `trigger_test_fault` (`0xC0000005`) внутри `hook_create_mid` | `DbgHelp.dll` НЕ загружена в целевом процессе; `dump-watcher` пишет валидный 32-bit `.dmp` с `ClientPointers=FALSE`; хост выживает; на 3-м фолте плагин `quarantined` + `core.fault` с `dump_path` | `ctest -R c1_out_of_proc_av_quarantine` |
| `C2` | `0xC00000FD` Stack Overflow + 8-thread storm (`Review Focus #5`) | 8 потоков одновременно вызывают фолт + поток с рекурсивным stack overflow | `alignas(8) uint64_t seq/done_seq` когерентны; проигравшие CAS инкрементируют `dropped_crash_dumps`; `_resetstkoflw()` защищает от двойного фолта без зависания | `ctest -R c2_stack_overflow_and_storm` |
| `C3` | Убийство `dump-watcher` в процессе дампа (`Review Focus #5`) | `TerminateProcess(dump_watcher)` сразу после `SetEvent(hCrashReq)` | `WaitForMultipleObjects` возвращает `WAIT_OBJECT_0 + 1` (`rc != WAIT_OBJECT_0`), цикл ожидания немедленно делает `break` (`< 100 ms`, не ждёт 3 s!), целевой процесс продолжает работу | `ctest -R c3_dead_watcher_immediate_break` |
| `C4` | Санитизация `module_id` и квотная ротация | `module_id = "../../evil"` и шторм `10` фолтов от `mod_a` + `2` от `mod_b` | `../../evil` отклоняется regex `^[a-zA-Z0-9_-]{1,32}$`; у `mod_a` `<= 2` дампа, оба дампа `mod_b` сохранены, суммарно `<= 8` | `ctest -R c4_dump_rotation_and_sanitize` |

### Категория D — C-ABI, Pre-Emitted W^X `SafetyHook`, Self-Deadlock & Anti-TOCTOU (`D1..D6`)

| ID | Стык / цель | Вектор атаки / воспроизведение | Оракул PASS (жёсткий критерий) | Харнесс / команда |
|---|---|---|---|---|
| `D1` | Чистый C11 + C++20 `molo_sdk.hpp` | Сборка `test_c11_abi.c` с `cl /TC /W4 /WX` + бросок `std::runtime_error` из `Query`/`Init`/`Shutdown` | `0` ошибок/предупреждений C11; `#pragma pack(push, 8)`, `uint32_t edition`, `plugin_data_dir_utf8`, `query_bridge == NULL`, нет `pipe_name_utf8`; исключения пойманы (`0`, `MOLO_ERR_EXCEPTION`, log) | `ctest -R test_c11_abi` + `test_cabi_sdk` |
| `D2` | `hook_create_mid` `eflags` + `LastError` + rollback (`Review Focus #4`) | Callback проверяет `GetLastError()`, портит `SetLastError(0xDEAD)`, пытается выставить `DF`/`TF`/`IF`, и в отдельном прогоне падает с AV | `GetLastError()` сохранён ДО `callback` и ПОСЛЕ обоих выходов; `DF`/`TF`/`IF` отмаскированы (`0x000008D5`); при AV регистры откатываются к snapshot | `ctest -R d2_mid_hook_regs_eflags_lasterr` |
| `D3` | Unified TLS anti-deadlock & AB-BA + Dekker (`Review Focus #4`) | Изнутри `MID_HOOK` A вызвать `hook_destroy(A)`, `hook_destroy(B)`, `hook_create_mid`, `ipc_unregister_handler`, `unregister_tick`; 1M-вызовный Dekker teardown стресс | Все запрещённые реентрантные вызовы мгновенно возвращают `MOLO_ERR_WOULD_DEADLOCK`; `0` UAF под 4-поточным 1M стрессом | `ctest -R d3_tls_deadlock_and_dekker` |
| `D4` | W^X slab, квота 64, chaining & `inline_unsafe` | `VirtualQuery` по стабам, попытка 65-го хука, 2 плагина `(priority 10, 20)` на одной цели + карантин первого, `hook_destroy` на `inline_unsafe` | Все стабы `PAGE_EXECUTE_READ`; 65-й -> `MOLO_ERR_OUT_OF_SLOTS`; карантин первого не рвёт второй; `inline_unsafe` destroy мгновенно ставит `active = 0` | `ctest -R d4_wx_slab_quota_chaining` |
| `D5` | Anti-TOCTOU подмена DLL & `%PATH%` hijack | Подмена байтов DLL до Phase 2; подкладка одноимённой DLL в `%PATH%`; тест `dev_mode = false` vs `true` | `FILE_SHARE_READ` + `GetFinalPathNameByHandleW` + `SHA-256` блокирует подмену; `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR \| LOAD_LIBRARY_SEARCH_SYSTEM32` игнорирует `%PATH%`; `dev_mode` требует явный re-trust | `ctest -R d5_anti_toctou` + `cargo test plugins_manifest` |
| `D6` | Tick-Budget Watchdog | Плагин спит `3 ms` на протяжении `60` кадров; затем спит `600 ms` | После 60 кадров тики плагина троттлятся до `10 Hz` + `module.status_changed(budget_exceeded)`; `600 ms` фиксируется hang-детектором без заморозки `WriteLoop` | `ctest -R d6_tick_budget_watchdog` |

### Категория E — `ipc-v2`, безопасность Named Pipe, Backpressure & стыки `v0.3` (`E1..E5`)

| ID | Стык / цель | Вектор атаки / воспроизведение | Оракул PASS (жёсткий критерий) | Харнесс / команда |
|---|---|---|---|---|
| `E1` | Атака чужого клиента на Named Pipe | Сторонний локальный процесс подключается к `\\.\pipe\MoLo_IPC_*` и пытается создать 2-й инстанс | `.first_pipe_instance(true)` + `.max_instances(1)` + user-SID DACL + PID/image verify ДО `tokio::io::split` отключают чужака через `disconnect()` и сохраняют accept для реального клиента | `cargo test e1_pipe_rogue_client` |
| `E2` | Шторм `10k log` + `1k plugin` + кривой UTF-8 | Заливка `10 000` `log.event`, `1 000` `plugin.msg` (вкл. `> 65_536 B` и невалидный UTF-8 `\xFF\xFE`) параллельно с `core.ping` | `pending_pings` разрешается `< 5 ms`; `ctrl_tx` не голодает (cap `<= 16`/flush); фреймы `> 65_536 B` отклонены; `0` `std::terminate`, память ограничена | `cargo test e2_queue_flood_starvation` + `ctest -R test_ipc_framing` |
| `E3` | Строгая валидация `ipc-v2` и обрыв сервера | `plugin.msg` с `plugin_id: null`; `v: 2` фрейм `262_145 B` vs `v: 1` `500_000 B`; закрытие pipe server во время работы ядра | `plugin_id: null` и `262_145 B` (`v: 2`) отклонены; `v: 1` `500_000 B` принят; при обрыве pipe `WriteLoop` без пауз продолжает писать `molo-core.log` | `cargo test e3_ipc_v2_validation` + `ctest -R test_ipc_framing` |
| `E4` | `UiGate` при `net_enabled = false` + `Hidden -> Focused` | Выключить `net_enabled`, перевести окно в `VisibleUnfocused` и `Hidden`, послать `50` `vfs.status`, `2` `save.event` и `1` `core.fault`, вернуть `Focused` | `UiGate` активен при `net_enabled = false`; `vfs.status` скоалесцирован, все `save.event` и `core.fault` сохранены в `BridgeSnapshot`, `state_rev` строго монотонен, `get_bridge_state()` восстанавливает всё | `cargo test e4_uigate_offline_resync` + `npm --prefix apps/launcher test` |
| `E5` | `IpcBridgeActivitySource` 30 s fallback + приватность | Подать `game.activity` с URL в локации, заморозить обновления на `31 s`, затем выключить `share_game_activity` | URL очищен `SanitizeKind::Location`; на `31 s` источник автоматически откатывается на `FosActivitySource`; при `share_game_activity = false` локация не публикуется | `cargo test e5_activity_source_fallback` |

### Категория F — Живой `SteamPCR 22490` `601/601`, `molo_save_atlas` & Mock-`xNVSE` (`F1..F4`)

| ID | Стык / цель | Вектор атаки / воспроизведение | Оракул PASS (жёсткий критерий) | Харнесс / команда |
|---|---|---|---|---|
| `F1` | Полный живой прогон `SteamPCR 22490` | `RunDirect` + `molo_ini_vfs_preset` + `hello_molo_plugin` + `dump-watcher` на реальном `D:\SteamLibrary\...\Fallout New Vegas enplczru\` | `601/601` файлов игры бит-в-бит без изменений; `D:\Документы\My Games\FalloutNV\Fallout.ini` остаётся `ReadOnly (-ar---)` с тем же SHA-256 при виртуальном `fDefaultFOV`; дельта 2 ГБ VAS `< 16 MiB`; `DbgHelp.dll` отсутствует в `FalloutNV.exe` | `cargo test --test live_v04_smoke f1_full_pcr_stack -- --ignored --nocapture` |
| `F2` | `molo_save_atlas` fuzz & atomic rollback | Битые `.fos` (`w=50000`, `declared > file_len`, битый `CP1251`); откат в живое имя vs новое имя с `.nvse`; `55` бэкапов | `0` panic; живой `.fos` защищён (`replace_existing = false`); при откате `.nvse` появляется ДО `.fos` и оба в suppression-сете; кольцо обрезает до `<= 50 / 512 MiB` | `cargo test bridges::save_atlas` |
| `F3` | Mock-`xNVSE` + `/MT` `molo_xnvse_shim.dll` | Загрузка `molo_xnvse_shim.dll` mock-хостом `xNVSE`, проверка `isEditor=1`, `GetPluginHandle`, порядок `main_loop_tick`, `SaveGame`, `ExitGame`, таблица импортов PE | `isEditor=1` -> отказ; `main_loop_tick` = `true` строго на первом `kMessage_MainGameLoop`; `kMessage_ExitGame` -> чистый `core.shutdown` вне `DllMain`; `/MT` (`0` `VCRUNTIME140.dll`) | `ctest -R test_xnvse_shim` |
| `F4` | Финальный Legal + Build + Lint Gate | Полный прогон всех проверяющих скриптов репозитория | `tools/verify-legal.ps1` = `LEGAL CHECK PASSED`; `tools/build.ps1` = `VERIFIED_NO_CFG_DEV`; `clippy -D warnings` + `fmt --check` + `typecheck`/`vitest`/`vite build` + `ctest -C Release` = `0` ошибок | `powershell -NoProfile -ExecutionPolicy Bypass -File tools/build.ps1` |

---

### Мастер-скрипт финальной адверсариальной проверки (Windows PowerShell 5.1)

Финальный адверсариальный проверяющий запускает этот скрипт целиком (без `&&` / `||`, строго VS18 CMake/CTest):

```powershell
$ErrorActionPreference = 'Stop'
$cmake = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$ctest = 'C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'

Write-Host '=== [1/6] Legal Guardrail ==='
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify-legal.ps1
if ($LASTEXITCODE -ne 0) { throw "verify-legal.ps1 failed ($LASTEXITCODE)" }

Write-Host '=== [2/6] C++20/C11 Win32 x86 Core + VFS + SDK + Shim Tests ==='
& $cmake -S core -B core/build -G "Visual Studio 18 2026" -A Win32
if ($LASTEXITCODE -ne 0) { throw "CMake configure failed" }
& $cmake --build core/build --config Release
if ($LASTEXITCODE -ne 0) { throw "CMake build failed" }
& $ctest --test-dir core/build -C Release --output-on-failure
if ($LASTEXITCODE -ne 0) { throw "CTest suite failed" }

Write-Host '=== [3/6] Binary Import Audits (No dbghelp in MoLo.Core, /MT on molo_xnvse_shim) ==='
$coreBytes = [System.IO.File]::ReadAllBytes('core/build/Release/MoLo.Core.dll')
$coreAscii = [System.Text.Encoding]::ASCII.GetString($coreBytes)
if ($coreAscii -imatch 'dbghelp\.dll') { throw 'FAIL: dbghelp.dll reference found in MoLo.Core.dll!' }
$shimBytes = [System.IO.File]::ReadAllBytes('core/build/Release/molo_xnvse_shim.dll')
$shimAscii = [System.Text.Encoding]::ASCII.GetString($shimBytes)
if ($shimAscii -imatch 'VCRUNTIME140\.dll') { throw 'FAIL: molo_xnvse_shim.dll is NOT linked with /MT!' }

Write-Host '=== [4/6] Rust Unit Tests, Clippy (-D warnings) & Fmt ==='
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml
if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
cargo clippy --manifest-path apps/launcher/src-tauri/Cargo.toml --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }
cargo fmt --manifest-path apps/launcher/src-tauri/Cargo.toml -- --check
if ($LASTEXITCODE -ne 0) { throw "cargo fmt failed" }

Write-Host '=== [5/6] Frontend Typecheck, Vitest, Production Build & VERIFIED_NO_CFG_DEV ==='
powershell -NoProfile -ExecutionPolicy Bypass -File tools/build.ps1
if ($LASTEXITCODE -ne 0) { throw "tools/build.ps1 failed" }

Write-Host '=== [6/6] Live SteamPCR 22490 Smoke Suite (601/601 + ReadOnly Fallout.ini + hello_molo_plugin) ==='
cargo test --manifest-path apps/launcher/src-tauri/Cargo.toml --test live_v04_smoke -- --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw "live_v04_smoke failed" }

Write-Host 'ALL 33 ADVERSARIAL GATES PASSED (A1..F4)!'
```
