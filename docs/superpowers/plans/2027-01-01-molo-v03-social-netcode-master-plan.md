# `#MojaveWithLove` (`MoLo`) `v0.3` — Консолидированный Гигаплан `v16` (FNV-Grounded + Ужатый Apple-Монолит + Насыщенные Netcode Upgrades + Рефакторинг `v0.2 → v0.3`)

> **Дата:** 2027-01-01
> **Статус:** **v16 — АБСОЛЮТНАЯ КОНВЕРГЕНЦИЯ (`Round 8: HIGH=0, MEDIUM=0, CRITICAL=0, IMPORTANT=0, MINOR=0`) — ГОТОВ К РЕАЛИЗАЦИИ**
> **Ветвление (зафиксированное решение):** сначала смержить стабильную `feat/v0.2-launcher-suite` → `main` и запушить, затем отпочковать чистую `feat/v0.3-social-netcode` от `main`.

---

## 0. FNV Reality Check — Реальный рентген игры и границы `v0.3`

План опирается на **подтверждённый read-only рентген живой установки Fallout: New Vegas SteamPCR** (`D:\SteamLibrary\steamapps\common\Fallout New Vegas enplczru\` и `D:\Документы\My Games\FalloutNV\`):
- **`FalloutNV.exe` (`16 549 392 B`, `1.4.0.525`):** 32-битный x86 **без 4GB LAA** (`characteristics = 0x0102`, потолок 2 ГБ VAS), активный **SteamStub DRM** (секция `.bind`, `0x72000`), Direct3D 9 (`d3d9.dll`, `d3dx9_38.dll`), `DINPUT8.dll`, `bFull Screen=1`, тестовый GPU `Intel(R) UHD Graphics 730` (`igdumdim32.dll`, 8 HW threads).
- **`D:\Документы\My Games\FalloutNV\` (кириллический путь на `D:`):**
  - `Fallout.ini` (`20 020 B`) имеет атрибут **`READ-ONLY` (`-ar---`)**, содержит `bFull Screen=1`, **`fDefaultFOV=75.0000`** (ключа `fDefaultWorldFOV` нет!), `fDefault1stPersonFOV=55.0000`, `sIntroMovie=Fallout INTRO Vsk.bik`.
  - `FalloutPrefs.ini` (`20 538 B`) также содержит `bFull Screen=1`, `iSize W=1280`, `iSize H=720`, `iPresentInterval=1`.
  - `Saves\*.fos` (`3.6–4.6 МБ`): бинарный заголовок `FO3SAVEGAME` (`0x00..0xA7`, 153 байта **ДО** RGB24-скриншота!) содержит `playerName`, `playerTitle`, `playerLevel`, **живую локацию в Мохаве** (например, `"РЕПКОНН - офисы 1-го этажа"`) и `playtime` (`"005.07.51"`). Поле на `0x14` в `SteamPCR` содержит `"ENGLISH"`, хотя строки — в **`CP1251`** (а у польских/чешских игроков `enplczru` — **`CP1250`**!).
- **`%LOCALAPPDATA%\FalloutNV\plugins.txt` (`516 B`):** содержит 20 строк (включая 18 фантомных записей / 9 отсутствующих DLC + `*_lang.esp`) при всего 2 реальных файлах в `Data\` (`FalloutNV.esm`, `FalloutNV_lang.esp`).

### 0.1 Принятые решения «Живой Мохаве» и границы `v0.3`
1. **Opt-in живая локация из `.fos` прямо в «Сообщниках» (`fos.rs`, `share_save_location: false` по умолчанию):**
   - `std::fs::File::open` (**`FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`** — никогда не блокирует автосейв Gamebryo!).
   - Читает `<= 4096 B` новейшего `*.fos` из `resolve_documents_dir()\My Games\FalloutNV\Saves\` строго через **`tokio::task::spawn_blocking`** (чтобы HDD/OneDrive никогда не тормозил WS-heartbeat!), проверяет `FO3SAVEGAME`, `saveHeaderSize <= 4096`, `u16`-длины и `|` (`0x7C`), дебаунсит `500 мс` (ленивый опрос раз в 20 с только при `in_game`), игнорирует `*.bak`/`*.tmp`.
   - **Кодировка:** `GetUserDefaultUILanguage()` (`RU/UK/BE/BG/SR -> CP1251`, `PL/CS/SK/HU -> CP1250`, остальные → `CP1252`) + явный ручной выбор; декодирование через `MultiByteToWideChar` (`Win32_Globalization`, подключается в Фазе 3 вместе с остальными Win32-фичами из §4.1, без лишнего крейта).
   - **Шов `ActivitySource`:** `FosActivitySource` реализует `trait ActivitySource`, а единый фильтр приватности (`share_game_activity`, `share_save_location`, `SanitizeKind::Location` с **`0` URL**, `<= 48` chars / `192 B`) применяется строго внутри `actor.rs`!
2. **3 встроенных живых канала + `#XXXX` дискриминатор + `@mention` + счётчик в шапке:**
   - Каналы: `0: #мохаве-общий`, `1: #моды-и-сборки`, `2: #поиск-компании` (`MAX_CHANNELS <= 8`), каждый со **строго per-channel непрерывным `seq: u64` (`+1`)**. Живой счётчик непрочитанного `min(head_seq - last_read_seq, 99)` обновляется на **всех 3 каналах** через `Welcome.channel_meta` и каждые `35 с` через `Pong.ch_heads`!
   - **Дискриминатор `#XXXX` из `peer_id`** (`((peer_id ^ (peer_id>>16) ^ (peer_id>>32) ^ (peer_id>>48)) & 0xFFFF)`) — решает коллизию `"15× Курьер"` и защиту от подражания при `0` байт на проводе!
   - Подсветка `@Позывной#XXXX` на активном и загруженных каналах + фильтрация `LiveMsg` по локальному `ignore_list (max 256)` + бейдж **`● X в сети · Y в Мохаве`** в `TitleBar.tsx` + баннер `MOTD` / мягкое уведомление об обновлении `min_client_ver` + бейдж издания (`PCR`/`WW`/`GOG`/`Epic`).
3. **Запрет кражи фокуса vs единый `UiGate`:**
   - **`allow_focus_change = !in_game || is_focused`:** абсолютный запрет `window.show()`, `set_focus()`, `unminimize()` при запущенном `FalloutNV.exe` (даже на 2-м мониторе! Иначе `D3DERR_DEVICELOST`).
   - **Единый `UiGate::{Focused, VisibleUnfocused, Hidden}` (единственная точка `app.emit` для `net:*` И `bridge:*`!):** `Hidden` (`0` `app.emit`/с) при `is_minimized || !is_visible || (in_game && !is_focused && is_occluded_by_game_window)` (`MonitorFromWindow` + `GetWindowRect`). На **2-м мониторе** или рядом с оконным FNV — `VisibleUnfocused` (`500 мс` батч, `0` кражи фокуса!).
4. **Pre-`v0.3` hardening реальных стыков `v0.2` (Фаза 0B):**
   - `ini.rs`: раздельно отслеживать `was_ini_readonly` и `was_prefs_readonly`, возвращать `is_readonly: bool`; явное снятие `FILE_ATTRIBUTE_READONLY` перед `MoveFileExW` **в `save_game_ini_in_dir` и в `restore_ini_backup_in_dir`**; при ошибке записи `FalloutPrefs.ini` — **полный откат** `Fallout.ini` и возврат исходных `ReadOnly`; fallback `fDefaultWorldFOV -> fDefaultFOV`, синхронизация `fDefaultFOV` + `fDefaultWorldFOV` и `bFull Screen` в обоих INI, **запрет создания обрубка для ОБОИХ INI**, сохранение BOM/регистра, валидация ID бэкапа, живая проверка `bPlayAudioInBackground` на `1.4.0.525`.
   - `plugins.rs`: `load_order_index` только для реально существующих файлов в `Data\`.
   - `config.rs`: `#[serde(default)]` на все поля `LauncherConfig` и `SocialProfileConfig`, `molo_net_proto::sanitize::validate_callsign`.
   - `lib.rs` / `state.rs`: `tauri-plugin-single-instance` первым (lock-free `in_game: Arc<AtomicBool>`, без кражи фокуса), `config_mu: std::sync::Mutex<()>`, `RunEvent::ExitRequested` с 3-состоянием **`AtomicU8` (`Running/CleaningUp/ReadyToExit`)** и `2 с` hard timeout (с отменой PoW-потока через `AtomicBool`!).
   - `CompanionsView.tsx`: Unicode scalar counter `[...val].length <= 24`.

### 0.2 От чего ЖЁСТКО отказываемся (FNV-границы + вырезанный блоат `v8 → v11`)
- **FNV-границы:** `0` сети/TLS в 32-bit `MoLo.Core.dll`, `0` D3D9-оверлеев до `M2`, `0` P2P/UDP/WebRTC/синхры мира в `v0.3`, `0` пересылки 4 МБ `.fos` через VPS, `0` чтения RAM Gamebryo, `0` автопатчинга `FalloutNV.exe`/`steam_appid.txt`/`bUseThreadedAI=1`, `0` записей в папку игры (`GEMINI.md`).
- **Вырезанные переусложнения и сознательный `REJECT_BLOAT` (25+ позиций — не возвращаться!):**
  - Удалены `POST /v1/token/refresh` (влит в WS `Welcome`), `POST /reload-tls` + админ-токен (`mtime 10m + SIGHUP`), живой `ENOSPC` auto-recovery (`ReadOnly + 503 /healthz + systemctl restart`), `CoopSignal` до `v0.4`, `tools/build-v01.ps1` и отдельный `tools/build-net.ps1`.
  - **НЕ добавляем в `v0.3`:** QUIC/HTTP3, `permessage-deflate`/zstd WS-компрессию (OOM на 1 GB VPS!), E2E Double Ratchet, `postcard`/`protobuf`, `io_uring`, Redis/Postgres/Raft/шардинг, Web-админку, typing/read-receipts/реакции/edit&delete на сервере, FCM/APNs, WebRTC/голос/картинки, локальную SQLite в лаунчере, произвольные комнаты, подписку на все 3 канала ради `@mention` (достаточно `Pong.ch_heads`), TLS `0-RTT`, HTTP/2 `h2`, `SQLite FTS5`, `ctl backup` (`VACUUM INTO`), WinHTTP PAC/WPAD/NTLM / встроенный DoH / HTTP 302 пробы / `HTTPS_PROXY`, персистентную таблицу `client_msg_id` в SQLite, Windows Named Pipe `ctl`, DLL/WASM-загрузчик плагинов (отдельная спека `MoLo System Bridges`).

### 0.3 Ненарушимые правила и честные SLO
- **ZERO Bethesda Assets** (`tools/verify-legal.ps1`), **ZERO записей в папку игры**, **ZERO Steam Auth**, равная поддержка `SteamPCR`, `SteamWW`, `GOG`, `Epic` и 0-DLC.
- **Zero-ms Offline Fallback:** при `net_enabled = false`, `server_url: None` или мёртвом сервере/DNS — `0` сокетов, `0` DNS, запуск FNV за `0 мс`.

| Метрика | Жёсткий порог (Hard Gate) |
|---|---|
| Открытие UI / отправка сообщения (Optimistic Local-First) | **`0 мс`** (кэш 100 сообщений/канал + персистентный `OUTBOX` `<= 20` шт. / `<= 120 с`) |
| Реконнект после обрыва / смены Wi-Fi / сна Windows (вкл. S3 Ethernet и Modern Standby S0ix) | **`< 200–400 мс` (p95)** (`5 s` sleep-jump + `5.5 s` Ack-probe + Stale-DNS после verified TLS) |
| Доставка приглашений / `Wave` онлайн-игроку | **`1 RTT` (~30–60 мс)** (`TCP_NODELAY` на клиенте и сервере!) |
| Целостность ленты чата (per-channel `+1` `seq` по всем 3 каналам) | **`0` дыр, `0` дублей** (включая плановый `SIGTERM` с полным drain `mpsc(1024)`; окно WAL при физическом `SIGKILL`/`SQLITE_FULL` разрешается рестартом `clean_shutdown=0` → `server_epoch++` + `needs_fresh_tail = [true; 3]`) |
| Клиентская RAM / CPU в фоне во время игры в FNV (`Hidden`) | **`<= 2 МБ` RAM, `< 0.1%` CPU, `0` `app.emit`/с (`net:*` И `bridge:*`!)** |
| Размер future одной WS-задачи (`conn`, ровно 1 задача на сокет) | **`<= 4096 Б`** (unit-тест `std::mem::size_of_val`; `SignalDeliver` в `Box` → `mpsc(32)` `< 8 МБ` на 8k!) |
| Ёмкость 1 VPS (`1 vCPU / 1 GB RAM`, ~\$4–6/мес) | **`MOLO_MAX_CONNS = 8 000` (цель до `10 000`), честный RSS (`mimalloc` `default-features=false`) + kernel `sk_buff` (`TCP_USER_TIMEOUT=20s`) `<= 550–700 МБ`** |
| Шторм реконнекта (`SIGTERM`/`SIGKILL`) и ротация TLS | `0` OOM, `0` дублей, **`0` разрывов при смене TLS-сертификата** |

---

## 1. Архитектурная карта `MoLo Net` (4 Ужатых Apple-Блока) + Карта файлов рефакторинга

```text
╔══════════════════════════════════════════════════════════════════════════════════╗
║                #MojaveWithLove — MoLo Net Architecture Map (v16)                 ║
╠══════════════════════════════════════════════════════════════════════════════════╣
║                                                                                  ║
║   [ БЛОК 1: WIRE CONTRACT ]  shared/molo-net-proto  (#![forbid(unsafe_code)])    ║
║   Строго sync, 0 tokio, 0 workspace=true: Fixed-LE + 10 WS опкодов + 4 REST DTO  ║
║   + 34 B Token (TTL 30d, auto-refresh в Welcome!) + 8 Ack statuses + Sanitizer.  ║
║          ▲                                                       ▲               ║
║          │ (WSS TLS 1.3 / TCP 443 / TCP_NODELAY / Happy Eyeballs + Stale-DNS)    ║
║          ▼                                                       ▼               ║
║  ┌──────────────────────────────────────┐   ┌──────────────────────────────────┐ ║
║  │  [ БЛОК 2: MoLo Core Server ]        │   │  [ БЛОК 3: MoLo Client NetCore ] │ ║
║  │  1 Rust-бинарник, СТРОГО 4 ФАЙЛА!    │   │  Встроен в apps/launcher/src-tauri│ ║
║  │  (main.rs[mimalloc+ctl], edge,hub,v) │   │  (0 внешних сокетов в WebView2!) │ ║
║  │                                      │   │                                  │ ║
║  │  ┌────────────────────────────────┐  │   │  ┌────────────────────────────┐  │ ║
║  │  │ 2A. Edge & Shield (edge.rs)    │  │   │  │ 3A. Transport Engine       │  │ ║
║  │  │  • TCP_NODELAY+USER_TIMEOUT 20s│  │   │  │  • Happy Eyeballs + Sem(1) │  │ ║
║  │  │  • accept_with(8192) + mtime10m│  │   │  │    DnsRes + verified Stale │  │ ║
║  │  │  • hyper 1.x (4 REST, TokioTmr)│  │   │  │  • PoW spawn_blocking+cncl │  │ ║
║  │  │  • fastwebsockets 0.10 Path A  │  │   │  │  • platform-verifier+flush │  │ ║
║  │  │  • batch<=8+pending_frame+flush│  │   │  │  • <90-line RAII os_watch  │  │ ║
║  │  │  • Direct Ack/Pong (no mpsc!)  │  │   │  │  • 5s S3/S0ix + 4s Ack-prb │  │ ║
║  │  │  • IPv4/32 + IPv6/64 + caps    │  │   │  └─────────────┬──────────────┘  │ ║
║  │  └──────────────┬─────────────────┘  │   │                ▼                 │ ║
║  │                 ▼                    │   │  ┌────────────────────────────┐  │ ║
║  │  ┌────────────────────────────────┐  │   │  │ 3B. Local-First Engine     │  │ ║
║  │  │ 2B. Realtime Hub (hub.rs)      │  │   │  │  • net-cache (5-10s deb.)  │  │ ║
║  │  │  • try_reserve() ДО bcast_lock │  │   │  │  • OUTBOX<=20 + checked_sub│  │ ║
║  │  │  • 3 канала (per-ch +1 seq)    │  │   │  │  • last_applied[3]+fresh[3]│  │ ║
║  │  │  • Raid shield + auto-slowmode │  │   │  │  • ActivitySource (blk fos)│  │ ║
║  │  │  • Box<SignalDeliver> (<8MB!)  │  │   │  │  • NetHandle + NetEvent bus│  │ ║
║  │  │  • UDS 0700/0600 ctl (ban/mute)│  │   │  │  • ignore_list (chat+sig!) │  │ ║
║  │  │  • Pre-serialized 5s Presence  │  │   │  │  • Единый UiGate (no focus)│  │ ║
║  │  └──────────────┬─────────────────┘  │   │  └─────────────┬──────────────┘  │ ║
║  │                 ▼                    │   │                │ Tauri IPC       │ ║
║  │  ┌────────────────────────────────┐  │   │                ▼ (ipc.localhost) │ ║
║  │  │ 2C. Storage Vault (vault.rs)   │  │   │  ┌────────────────────────────┐  │ ║
║  │  │  • bundled SQLite + sync=NORMAL│  │   │  │ 3C. Thin UI Surface        │  │ ║
║  │  │  • WAL autocheckpoint+64M cap  │  │   │  │  • useSocial + useBridge   │  │ ║
║  │  │  • Full SIGTERM drain -> TRUNC │  │   │  │  • 3 канала + #XXXX + @mnt │  │ ║
║  │  │  • bans/revokes/mutes/meta TTL │  │   │  │  • Шапка + MOTD + clock UX │  │ ║
║  │  │  • 127.0.0.1:9100 /metrics+/hz │  │   │  │  • Invite/Wave + RO INI    │  │ ║
║  │  └────────────────────────────────┘  │   │  └────────────────────────────┘  │ ║
║  └──────────────────────────────────────┘   └──────────────────────────────────┘ ║
║                                                                                  ║
║   [ БЛОК 4: PROVING GROUND ]  NetFaultProxy (tests/common/) + loadgen + build.ps1║
║   In-process chaos (blackhole/jitter/trickle/RST/clock) + 8k–10k TLS+WS + 601/601║
╚══════════════════════════════════════════════════════════════════════════════════╝
```

### 1.1 Полная карта изменений файлов репозитория (`v0.2 → v0.3`)

| Действие | Файлы | Зачем |
|---|---|---|
| **УДАЛИТЬ** | `tools/build-v01.ps1`, `apps/launcher/src/hooks/useSocialPreview.ts` | Убрать рудимент `v0.1` и временную оффлайн-заглушку (оффлайн-режим живёт честно внутри `useSocial.ts`). |
| **ОБЪЕДИНИТЬ** | Сборка сети вливается в `tools/build.ps1` (`-WithNet` / `-All`, включая `test`/`clippy`/`fmt --check` для `shared/molo-net-proto` и `services/`); сервер строго в 4 файлах (`main.rs`, `edge.rs`, `hub.rs`, `vault.rs`) | В `tools/` ровно 2 скрипта (`verify-legal.ps1`, `build.ps1`, экспортирующий `$env:CMAKE = $cmake` и `$env:AWS_LC_SYS_PREBUILT_NASM = '1'` до `cargo build` для **обоих** таргетов `services/` и `apps/launcher`); в сервере 0 лишних микромодулей (включая `ctl` subcommand внутри `main.rs`). |
| **РАЗДЕЛИТЬ (`v0.2` анти-свалка)** | `apps/launcher/src-tauri/src/commands.rs` (638 стр.) → `src/state.rs` + `src/commands/{mod,game,config,social}.rs`<br>`apps/launcher/src/api/tauri.ts` (349 стр.) → `src/api/{types,game,social,index}.ts`<br>`apps/launcher/src/styles/theme.css` (703 стр.) → `src/styles/{tokens,layout,social}.css` | Не дать файлам раздуться за 1000+ строк и сделать дизайн-токены + стили чата легко заменяемыми при будущем редизайне. |
| **ПЕРЕДЕЛАТЬ ЛОГИКУ** | `ini.rs`, `discovery/plugins.rs`, `config.rs`, `lib.rs`, `hooks/useMoLoBridge.ts`, `views/CompanionsView.tsx`, `components/TitleBar.tsx`, `components/GlobalChatDock.tsx` | Починка реальных стыков FNV (`ReadOnly Fallout.ini`, `fDefaultFOV`, 18 фантомных DLC, lock-free `single-instance`, 3-state `ExitRequested`), единый `UiGate` (0 прямых `app.emit`), 3 канала, `#XXXX` + `@mention`, живой счётчик, `MOTD` и локация в «Сообщниках». |
| **СОЗДАТЬ** | `shared/schemas/net-v1.md`, `shared/molo-net-proto/{Cargo.toml,src/{lib,frame,token,rest,sanitize}.rs}`, `services/Cargo.toml`, `services/molo-chat-server/{Cargo.toml,src/{main,edge,hub,vault}.rs,tests/common/fault_proxy.rs}`, `services/molo-net-loadgen/{Cargo.toml,src/main.rs}`, `apps/launcher/src-tauri/src/net/{mod,ws,os_watch,actor,state,ui_gate}.rs`, `apps/launcher/src-tauri/src/fos.rs`, `apps/launcher/src/hooks/useSocial.ts` | 4 чистых Apple-блока; `shared/molo-net-proto` строго синхронный (`0` `tokio`, `0` `workspace = true`), подключается из `apps/launcher/src-tauri/Cargo.toml` по пути `../../../shared/molo-net-proto` и из `services/*/Cargo.toml` по пути `../../shared/molo-net-proto`. |

---

## 2. Блок 1 — Канонический Wire-протокол `MoLo Net v1` (Fixed-LE + 10 WS опкодов + 4 REST роута)

### 2.1 Бинарная кодировка (`Fixed-LE`), 34 B токен и 4 REST-роута на `:443`
- **Зафиксированный бинарный кодек (`shared/molo-net-proto/src/frame.rs`, строго sync, без `tokio`/`serde`/`postcard`):**
  - `Byte 0 = [ version: 2b (0b01) | opcode: 6b (0x01..0x3F) ]`; все целые — **little-endian fixed-width**; строки и `Bytes` — префикс `u16 LE` + жёсткая проверка лимита **до** `Vec::with_capacity` + валидация UTF-8.
  - Неизвестные trailing-байты допускаются и игнорируются **ТОЛЬКО в `S -> C Welcome` и `S -> C Pong`** (forward-compat для `v0.3.x` полей без кика `4426`); все остальные кадры проверяют точное совпадение длины (иначе `4400`).
  - В `LiveMsg` (`0x05`) фиксированные поля идут первыми (`[hdr:1][channel_id:2][seq:8][ts_ms:8][author_id:8][edition:1][callsign][body]`) — сервер кодирует строку **до** `broadcast_lock`, а внутри лока патчит только 16 B `seq`/`ts_ms`!
  - **Инвариант `seq`:** `seq: u64` — **строго per-channel непрерывная монотонно возрастающая последовательность (`+1`)** для каждого из 3 каналов независимо (`0..=2`). При `clean_shutdown == 0` скачок `head_seq(ch) = db_max_seq(ch) + 10_000` выполняется для **каждого** канала отдельно.
- **Бинарный токен (`34 байта`, little-endian, `MAX_TTL_SEC = 30 * 86400`):**
  - `ver: u8 = 1` + `peer_id: u64 LE` (CSPRNG non-zero) + `issued_at: u32 LE` (`<= server_now + 60`) + `exp: u32 LE` (`> server_now && <= issued_at + MAX_TTL_SEC`) + `kid: u8` (до 4 ключей из `MOLO_TOKEN_KEYS_FILE` / env, grace `>= 2 × TTL`) + `mac: [u8; 16]` (`HMAC-SHA256(key[kid], bytes[0..18])`, constant-time `verify_slice`).
  - **На проводе:** сырые 34 B в WS `Hello.token` и `Welcome.refreshed_token`; **Base64URL без padding (46 ASCII-символов)** в `Authorization: Bearer <token>`.
  - **Бесшовный авто-рефреш в WS `Welcome`:** при валидном `Hello` (не в `revocation_set`, `exp - server_now < 7 * 86400` или старый `kid`) сервер выписывает новый `34 B` токен с **тем же `peer_id`** прямо в `Welcome.refreshed_token = Some(new_token)` (per-peer лимит `1 / 12ч` с hard-cap `65_536` и TTL-sweep; **при заполнении карты — fail-open `refreshed_token = None`, никогда не отклоняя валидный WS `Hello`!**). При `4401` клиент решает PoW в `spawn_blocking` (с cooldown `1 re-mint / 60 с` + backoff!) и честно уведомляет UI о смене `peer_id`.
- **TLS 1.3 + Zero-Downtime Cert Swap:** `ECDSA P-256` / `Ed25519`, `rustls::crypto::aws_lc_rs` + `Ticketer::new()`, `TlsAcceptor::accept_with(|c| c.set_buffer_limit(Some(8192)))`, `ArcSwap<CertifiedKey>` через **1 фоновый поллер `mtime` раз в `10 мин`** (+ `#[cfg(unix)] SIGHUP`). Метрика `molo_cert_expiry_ts` в `/metrics`.
- **4 REST-роута (`hyper` 1.x `http1`: `.timer(TokioTimer::new())`, `.header_read_timeout(5s)`, `.keep_alive(false)`, `.serve_connection(io, svc).with_upgrades()`, `max_buf_size(8192)`, `MAX_HTTP_BODY_BYTES = 1024`, `MAX_HTTP_HEADERS = 24`, `timeout(5s, Limited::new(body, 1024).collect())`; клиент шлёт `User-Agent: MoLo/<ver>` и уважает `Retry-After + 0..1s jitter` с потолком `60 с`):**
  1. `GET /v1/challenge` — публичный (IP bucket `IPv4 /32` / `IPv6 /64`, `ip_bans`), stateless HMAC challenge `(challenge_id: u64, ts_sec: u32, difficulty: u8, mac: [u8; 16])` с **domain-separated HMAC `"molo-pow-v1:"`**, `CHALLENGE_TTL_SEC = 60` (`ts_sec <= server_now + 5`) и `difficulty ∈ 18..=24`.
  2. `POST /v1/token` — проверяет `ip_bans`, `ip_bucket_key` (`IPv4 /32`, `IPv6 /64`), `CHALLENGE_TTL_SEC`, `18..=24`, PoW по `challenge.difficulty` под `Semaphore(4)` + `used_challenges` (TTL `60 s`, hard-cap `50_000` → `503 Retry-After`) → новый `34 B` токен + `peer_id`.
  3. `GET /v1/channels/{id}/messages` — **`Bearer`**, `revocation_set`, `ip_bans`, per-peer (`burst 5, 1/2s`), `limit ∈ 1..=50`, `Semaphore(4)` на 4 read-only SQLite. Ответ `{ server_epoch, head_seq, earliest_seq, gap_dropped, items }`. В `degraded_enospc` запросы ниже `ram_earliest_seq` → `503 Retry-After`. **3 взаимоисключающих режима** (`after` + `before` → `400`; чужой `channel_id` → `404`):
     - `?limit=50` — свежий хвост `<= 50`;
     - `?after={seq}&limit=50` — догон строго **`seq > after`** (**НИКОГДА `<= after`!**): `after >= head_seq` → `gap_dropped: false, items: []`; `after + 1 < earliest_seq` или `head_seq - after > limit` → `gap_dropped: true` + свежие `<= limit` с `seq > after` (если `max_available_seq <= after` → `gap_dropped: true, items: [], head_seq, earliest_seq`);
     - `?before={seq}&limit=50` — ленивая подгрузка вверх (`seq < before`).
  4. `GET /v1/presence?page={u32}&limit={1..=30}&in_game={0|1}` — **`Bearer`**, `revocation_set`, `ip_bans`, per-peer (`burst 3, 1/5s`), читает предсобранный раз в `5 с` `Arc<PresenceSnapshot>` (дефолтные `page=0` и `page=0&in_game=1` — готовые `Arc<Bytes>` с 0 JSON-аллокаций!). `PeerEntry = { peer_id, callsign, edition: u8, in_game: bool, allow_invites: bool, location: String }`.

### 2.2 1-Task Cancel-Safe WS (`fastwebsockets` 0.10 Путь A), Прямой `Ack`/`Pong`, Batch-Drain + `pending_frame` и `sanitize.rs`
- **Ровно 1 задача на WS-сокет (0 гонок, 0 `E0499`, 0 зависаний на slow-reader, 0 порчи TLS-потока):**
  - **Путь A (`fastwebsockets = { version = "0.10", features = ["upgrade", "unstable-split"] }`):** `let (resp, fut) = fastwebsockets::upgrade::upgrade(&mut req)?;` → `let mut ws = timeout(5s, fut).await??;` → **до** split выставить `set_auto_pong(false)`, `set_auto_close(false)`, `set_max_message_size(4096)`, `set_writev(false)` → `let (mut ws_read, mut ws_write) = ws.split(tokio::io::split);`.
  - **Компактный `OutMsg` + прямой путь контрольных ответов:** `OutMsg::Signal(Box<SignalDeliverPayload>)` держит `32 * size_of::<OutMsg>() * 8000 < 8 МБ`! Контрольные ответы **`Ack` и `Pong` пишутся напрямую из WS-задачи через `write_batch_checked` в обход `mpsc(32)`** — они никогда не застрянут и не потеряются за всплеском broadcast `LiveMsg`!
  - **Двойной цикл (0 голодания `pending_frame`!):** внешний `loop` пинит `read_fut = ws_read.read_frame(&mut noop_send)`; внутренний `loop` в самом начале итерации проверяет **`if pending_frame.is_some()` → немедленно вызывает `write_batch_checked(None, &mut pending_frame, ...)` ДО входа в `select!`** (иначе `pending_frame` завис бы до следующего входящего кадра!); только когда `pending_frame` пуст, крутит `tokio::select!` между `&mut read_fut`, `rx.recv()`, `close_notify.notified()` и `idle_timer`, выходя во внешний цикл только когда `read_fut` завершился.
  - **Cancel-safe batch хелпер `write_batch_checked(&mut ws_write, direct: Option<OutMsg>, pending_frame: &mut Option<OutMsg>, ...)` + `Payload::Borrowed` (для КАЖДОЙ отправки!):**
    1. Сборка батча `<= 8` кадров / `<= 8192 B` строго в приоритетном порядке: сначала **`direct` (`Ack`/`Pong`)**, затем `pending_frame.take()`, далее `rx.try_recv()`. Если очередной кадр из `try_recv()` не влезает в `8192 B`, он **сохраняется в `pending_frame = Some(msg)`** и гарантированно уходит в следующей итерации (**0 потерь и 0 голодания!**). Передаём `fastwebsockets::Payload::Borrowed(&bytes)` на `Arc<Bytes>` без копирования. Для шага 3 `Welcome + inline_frames` (`0..=16` кадров, до `~24 KB > 8192 B`) вызывается **цикл по чанкам `<= 8` кадров / `<= 8192 B` БЕЗ `rx.try_recv()` между чанками** (гарантирует строгий порядок `Welcome, inline_1..k, live` с проверкой `close_code != 0` перед каждым чанком).
    2. Перед каждой пачкой проверяем `if close_code.load(Ordering::Acquire) != 0 { return CloseRequested; }`.
    3. Пиним единый async-блок **`write_fut = async { for f in batch { ws_write.write_frame(f).await?; } ws_write.flush().await }`** + `write_deadline = sleep(5 s)` в `tokio::select!`:
       - `res = &mut write_fut` → `Ok(())` ⇒ `Written`, `Err(_)` ⇒ `HardDrop`;
       - `_ = &mut write_deadline` (`5 с`) ⇒ **`HardDrop`** (немедленный drop TCP **БЕЗ** `send_close_with_timeout`, т.к. `write_frame`/`flush` не cancel-safe!);
       - `_ = close_notify.notified()` → **`500 ms` grace-окно** (`timeout(500 ms, &mut write_fut)`): при `Ok(Ok(()))` вернуть **`CloseRequested`** → немедленный `break` и `send_close_with_timeout` на **чистой границе кадра**; при таймауте/ошибке ⇒ **`HardDrop`** (drop TCP без `Frame::close`, `SessionGuard::drop` всё чистит).
  - Немедленный отказ `4400` на `OpCode::Text`, `OpCode::Continuation` и `fin == false`; ручной rate-limit RFC 6455 control `Ping (0x9)` (`<= 1 / 5s`, иначе `4429`).
- **Лимиты и профильный `sanitize.rs`:**
  - `MAX_WS_FRAME_BYTES = 4096`, `MAX_WS_MESSAGE_BYTES = 4096`, `MAX_CHAT_BODY_CHARS = 280` **И** `1024 B`, `MAX_SIGNAL_PAYLOAD_BYTES = 512`, `MAX_CALLSIGN_CHARS = 24` (`2..=24` scalar values) / `96 B`, `MAX_LOCATION_CHARS = 48` / `192 B`, `MAX_MOTD_CHARS = 160` / `480 B`.
  - Запрет control chars, Bidi overrides (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E/F`, `U+061C`), zero-width (`U+200B..=U+200D`, `U+FEFF`), `<= 2` combining marks подряд.
  - **Раздельные URL-профили:** `SanitizeKind::Callsign | Location` → строго **`0` URL** (`http://`, `https://`, `www.`, `t.me/`, `discord.gg/`); `SanitizeKind::ChatBody` → **`<= 1` URL**, `!trimmed_after_strip.is_empty()`.

### 2.3 Все 10 WS опкодов (`0x01..0x0A`) и 8 точных статусов `Ack`

| Opcode | Напр. | Фрейм | Поля (на проводе: `+1 B` заголовок, `Fixed-LE`) | Назначение |
|---|---|---|---|---|
| `0x01` | C → S | `Hello` | `(proto_v: u8, token: [u8; 34], callsign: String, edition: u8, in_game: bool, allow_invites: bool, location: String, channel_id: u16, last_applied_seq: u64)` | Первый обязательный фрейм после Upgrade (`5 с`); `location` `""` или `<= 48` chars (`0` URL) |
| `0x02` | S → C | `Welcome` | `(session_id: u64, peer_id: u64, server_epoch: u64, server_ts_ms: u64, head_seq: u64, earliest_seq: u64, inline_count: u8, online_total: u32, in_game_total: u32, heartbeat_s: u16, refreshed_token: Option<[u8; 34]>, server_flags: u8 /* bit0=read_only */, min_client_ver: u32, channel_meta: Vec<(channel_id: u16, head_seq: u64, slowmode_s: u16)>, motd: String)` | `~140 B` (до `~630 B` с полным 480 B кириллическим `MOTD`, trailing-bytes forward-compat!). Unread всех 3 каналов, `read_only`, `slowmode_s`, `motd`, `min_client_ver`, свежий токен. `inline_count > 0` только при **`last_applied_seq < head_seq && head_seq - last_applied_seq <= 16 && last_applied_seq + 1 >= ram_earliest_seq`** (иначе `0`!). При смене `server_epoch` клиент отбрасывает любые `inline_frames`. |
| `0x03` | C → S | `SendMsg` | `(channel_id: u16, client_msg_id: u64, body: String)` | Идемпотентная отправка (`client_msg_id` = CSPRNG non-zero `u64`, каналы `0..=2`) |
| `0x04` | S → C | `Ack` | `(ack_kind: u8 /* 0=Chat, 1=Signal, 2=Activity/Switch */, ref_id: u64, seq: u64, ts_ms: u64, status: u8)` | **`status`:** `0=Ok`, `1=Dedup`, `2=RateLimited`, `3=Rejected`, `4=ReadOnlyOrDraining`, `5=TargetOffline`, `6=InvitesDisabled`, `7=Muted`. Пишется **напрямую мимо `mpsc(32)`** (клиент НЕ двигает `last_applied_seq[ch]` по `Ack(0)`!). При `ack_kind=2` и `status=0` поле `seq` = **`head_seq` нового канала**. |
| `0x05` | S → C | `LiveMsg` | `(channel_id: u16, seq: u64, ts_ms: u64, author_id: u64, edition: u8, callsign: String, body: String)` | Fixed-offset `Arc<Bytes>` (`<= 1500 B`): кодируется ДО `broadcast_lock`, внутри патчится только 16 B `seq`/`ts_ms` |
| `0x06` | C → S | `SetActivity` | `(req_id: u64, callsign: String, edition: u8, in_game: bool, allow_invites: bool, location: String, active_channel_id: u16)` | Клиент всегда шлёт смену канала (`0 ms` дебаунс, обязательно передавая **`last_accepted_profile`** из `Hello`/последнего принятого `Ack(0)`!) и апдейт профиля/локации (`1 с` дебаунс) **раздельными** фреймами; на сервере смена `active_channel_id` идёт по лёгкому bucket `burst 6, 1/1s` **независимо от `mutes`** и без `PresenceCache`; смена профиля/локации — `burst 2, 1/3s` + проверка `mutes` (`Ack(7)`). |
| `0x07` | S → C | `Drain` | `(reconnect_min_ms: u32, reconnect_max_ms: u32)` | Джиттер **`500..10_000 ms`** при `SIGTERM`; шлётся нативно из пути `Close(1001)` мимо `mpsc(32)` |
| `0x08` | C → S | `Ping` | `(nonce: u32)` (`5 B`, строго `C → S`) | Серверный лимит `<= 1 / 5s` (иначе `4429`) |
| `0x09` | S → C | `Pong` | `(nonce: u32, online_total: u32, in_game_total: u32, server_flags: u8, ch_heads: Vec<(u16, u64)>)` | `~45 B` (`< 1 B/s` раз в `35 с`, trailing-bytes forward-compat!, пишется **напрямую мимо `mpsc(32)`**). Обновляет счётчики онлайна, живой `read_only` и unread всех 3 каналов без реконнекта! |
| `0x0A` | C → S / S → C | `SignalSend` / `SignalDeliver` | **C→S:** `(signal_id: u64, target_peer_id: u64, kind: u8 /* 1=PartyInvite, 2=Wave */, payload: Bytes)`<br>**S→C:** `(signal_id: u64, from_peer_id: u64, from_callsign: String, from_edition: u8, kind: u8, payload: Bytes, ts_ms: u64)` | `PartyInvite`/`Wave` (`burst 2, 1/10s`, проверка `mutes` → `Ack(7)`) + per-`(sender, target)` cooldown `10 с`, запрет `self-signal`; оффлайн → `Ack(5)`, запрет приглашений → `Ack(6)`, **полный `mpsc(32)` у жертвы — НИКОГДА не кикать жертву `4408`**, вернуть отправителю `Ack(2)`! |

### 2.4 WS Close Codes (`1001`, `4400..4429`) и приоритетный `send_close_with_timeout`
На **чистой границе кадра** (и **НИКОГДА** после `HardDrop`!) сервер вызывает `send_close_with_timeout(code, reason)` в едином бюджете `500 ms`: при `code == 1001` сначала пишет `Frame::binary(Drain(min_ms, max_ms))`, затем `Frame::close(1001, b"drain")` + `ws_write.flush()`; для остальных кодов — `Frame::close(code, reason)` + `ws_write.flush()`.
- `1001 GoingAway (Drain)`, `4400 BadProtocol`, `4401 TokenExpired` (клиентский cooldown `1 re-mint / 60 с` + backoff), `4403 TokenRevoked` (СТОП), `4408 SlowConsumer` (Full Jitter), `4409 ReplacedByNewSession` (СТОП + ручной reconnect), `4426 UnsupportedProtoVersion` (СТОП), `4429 RateLimited` (`attempt >= 3`).

---

## 3. Блок 2 — `MoLo Core Server` (1 бинарник, строго 4 файла: `main.rs`, `edge.rs`, `hub.rs`, `vault.rs`)

### 3.1 `main.rs` (`mimalloc` + безопасный `ctl` UDS) & 2A. Edge & Shield (`edge.rs`)
- **`main.rs`:** `mimalloc = { version = "0.1", default-features = false }` (`#[global_allocator]`, без `secure` guard-pages на 8k сокетах) + подкоманда **`molo-chat-server ctl`** через `#[cfg(unix)]` UDS `/run/molo/admin.sock` (общий `enum AdminCmd` тестируется на Windows):
  - **Защита от `EADDRINUSE` и TOCTOU:** в `systemd` задаётся `RuntimeDirectory=molo` + `RuntimeDirectoryMode=0700` (и сам сервер проверяет/выставляет `0700` на каталоге при запуске вне `systemd`); на старте проверяет существующий сокет через `UnixStream::connect` — удаляет старый файл **строго при `NotFound | ConnectionRefused`** (не при `WouldBlock`/`EAGAIN` живого сервера!), затем `bind` + `chmod 0600`; на `SIGTERM` удаляет сокет; таймаут `5 с` и лимит `4096 B` на UDS-команду.
  - Команды: `status | revoke <peer_id> | ban <cidr> <hours> | unban <cidr> | mute <peer_id> <min> (0 = unmute) | slowmode <ch> <sec> | motd <text>`. `slowmode_ch_*` и `motd` сохраняются в SQLite `meta` (переживают рестарт!).
- **Тюнинг TCP-сокетов (`socket2 = { version = "0.5", features = ["all"] }`, сразу после `accept()` до `TlsStream`; при транзиентных ошибках `TcpListener::accept()` (`EMFILE`/`ENFILE`/`ENOBUFS`) — бэкофф `50–100 мс` против 100% CPU busy-loop!):**
  - `set_nodelay(true)` + `TcpKeepalive(30s / 10s, retries=3 на Linux)`;
  - `#[cfg(target_os = "linux")]`: `set_tcp_user_timeout(Some(Duration::from_secs(20)))` (требует `features = ["all"]`!) — чистит мёртвые `FIN-WAIT-1` за ~20 с вместо ~15 мин!
- **Глобальный лимит + `IPv4 /32` & `IPv6 /64` + hard-cap карт (0 OOM под флудом):**
  - `MOLO_MAX_CONNS = 8 000` (HTTP + WS → `503 Retry-After`); **ВСЕГДА** `peer_ip.to_canonical()`, затем единый ключ **`ip_bucket_key(IpAddr)` = `IPv4 /32` или `IPv6 /64`** для `POST /v1/token`, `GET /v1/challenge`, `new_conn_rate_per_ip` (`burst 12, 2/s`) и `max_established_per_ip` (`24..32`, `4409`-обход только для `(peer_id, canonical_ip)`).
  - Hard-cap + периодический TTL-sweep всех карт в RAM: `used_challenges` (`TTL 60 s`, `max 50_000` → `503 Retry-After`), IP rate-limit карты и карта `1 / 12ч` авто-рефреша (`max 65_536`).
  - `Semaphore(256)` handshakes, таймауты `5 с`, idle `90 с`, `remote_ip = peer_addr()` (`X-Forwarded-For` только при `MOLO_TRUSTED_PROXY_CIDR`).
  - **Персистентные баны/муты с TTL-очисткой:** `revocations`, `ip_bans` (`/24` v4, `/48` v6, TTL `1–24 ч`), `mutes` в SQLite `vault.rs` (регулярный pruning по `expires_at`).

### 3.2 2B. Realtime Hub (`hub.rs`)
- **Строгая иерархия локов (0 deadlock, 0 `.await` под локом!):** `broadcast_lock` → `ChannelCore` → одиночный `shards[i]`. `PeerRegistry` и `ip_counts` **НИКОГДА** не захватываются внутри `broadcast_lock` (и наоборот).
- **Атомарный `Subscribe` и бесшовное переключение каналов под `broadcast_lock`:**
  1. `Subscribe`: под `broadcast_lock` вставить `(session_id, active_channel_id, tx)` в `shards[sid & 15]` + снять `(head_seq, earliest_seq, inline_frames[0..=16])` из `ChannelCore[ch]` и `channel_meta` по всем 3 каналам → отпустить `broadcast_lock`.
  2. После вставки в `PeerRegistry` повторно проверить `revocation_set` (`Priority-CAS(4403) + close_notify`), затем `close_code.load(Acquire) != 0`.
  3. Отправить `Welcome` + `inline_frames` через `write_batch_checked`.
  4. **Переключение канала (`SetActivity`):** при изменении только `active_channel_id` проверяется лёгкий bucket (`burst 6, 1/1s`, без проверки `mutes` и без `PresenceCache`), затем под `broadcast_lock` атомарно обновляется `shards[sid & 15].active_channel_id` и читается `head_seq` нового `ChannelCore` → прямой `Ack(ack_kind=2, ref_id=req_id, seq=head_seq, status=0)` мимо `mpsc(32)`. При изменении профиля/локации (либо обоих полей одновременно) — проверка `mutes` (`Ack(7)`) и лимита `burst 2, 1/3s`: при отказе ничего не меняется, при успехе атомарно обновляются `PeerRegistry` и (если сменился) `active_channel_id` с возвратом `head_seq` итогового канала в `Ack.seq`.
- **Priority-CAS `close_code` + нативный `Drain` мимо `mpsc(32)`:** `4403 > 4409 > 4408 > 4429 > 4400 > 1001` строго до `close_notify.notify_one()`; `drain_range: AtomicU64` (`500..10_000 ms`); RAII `SessionGuard`.
- **Порядок `SendMsg` (ноль ложного `degraded_enospc` + анти-рейд щит!):**
  1. Валидация (`channel_id ∈ 0..=2` + `SanitizeKind::ChatBody`) → проверка `!draining && !degraded_enospc` (`Ack(4)`) → проверка `mutes` (`Ack(7)`).
  2. Если предварительный `dedup` не сработал: per-peer rate-limit (`burst 5, 1/2s` + `effective_slowmode = admin_slowmode_s.max(auto_slowmode_s)` — истечение `60 s` авто-slowmode никогда не сбрасывает админский `ctl slowmode`!) + 8B text-hash (`15 с`) + **рейд-щит `ChannelCore`** (глобальный кап `10 msg/s` на канал; авто-slowmode `> 20 msgs / 5 s` → `5 s` на `60 s`; анти-копипаста кольцо из `64` нормализованных хэшей за `10 s` только для сообщений с **`normalized.chars().count() >= 12`** — по Unicode-символам, а не байтам, чтобы не блокировать `"+"`/`"gg"`/`"привет"` (6 chars = 12 UTF-8 B)! — одинаковый спам от `>= 3` разных `peer_id` → `Ack(2)`).
  3. **Кодирование `LiveMsg` в `BytesMut` + `let permit = vault_tx.try_reserve()` (`tokio::sync::mpsc::Sender`) СТРОГО ДО `broadcast_lock`!** При `Err(TrySendError::Full)` вернуть `Ack(4)` **БЕЗ инкремента `seq`, БЕЗ broadcast и БЕЗ latch `degraded_enospc`**; при `Err(TrySendError::Closed)` выставить `degraded_enospc = true` и вернуть `Ack(4)`! (Если внутри `broadcast_lock` сработал `dedup`, `permit` просто дропается и мгновенно возвращает слот.)
  4. **Внутри `broadcast_lock`:** повторная проверка `!draining && !degraded_enospc`, финальный атомарный `dedup[(peer_id, client_msg_id)]` (per-peer `<= 64` внутри `50k`), патчинг `16 B` `seq`/`ts_ms` → `freeze()` в `Arc<Bytes>` → `ChannelCore[ch]` append + 16 шардов `try_send` подписчикам `ch` → `permit.send(record)` (инфалабельная отправка!).
- **`PeerRegistry` + предсобранный 5-сек `PresenceCache`:** готовые `Arc<Bytes>` для `page=0` и `page=0&in_game=1`; `SignalSend` (`PartyInvite`/`Wave`) проверяет `!self`, `mutes` (`Ack(7)`), лимиты, `target.is_alive()` (`Ack(5)`), `target.allow_invites` (`Ack(6)`), при полном `mpsc(32)` у жертвы — `Ack(2)` отправителю, **0 киков жертвы `4408`**.

### 3.3 2C. Storage Vault & Health (`vault.rs`)
- `rusqlite = { features = ["bundled"] }` (чистый `cargo test` на Windows без внешнего `sqlite3.lib`!); канал **`tokio::sync::mpsc::channel(1024)`**, выделенный OS-поток SQLite WAL writer читает через **`vault_rx.blocking_recv()`** (`PRAGMA synchronous = NORMAL; cache_size=-4096; wal_autocheckpoint=1000; journal_size_limit=67108864; busy_timeout=2000;`) + **пул 4 read-only `Connection`** (`query_only=ON; cache_size=-1024; busy_timeout=2000`) под `Semaphore(4)` + периодический `PRAGMA wal_checkpoint(PASSIVE)` раз в `5 мин` + почасовой batched pruning стандартным SQLite-подзапросом (**`DELETE FROM messages WHERE id IN (SELECT id FROM messages WHERE channel_id = ?1 AND seq <= ?2 ORDER BY seq ASC LIMIT 500)`** и аналогичный `rowid IN (SELECT ... LIMIT 500)` для `revocations`/`ip_bans`/`mutes` — `bundled` SQLite собирается без `SQLITE_ENABLE_UPDATE_DELETE_LIMIT`!).
- Таблицы: `meta` (`server_epoch`, `clean_shutdown`, `slowmode_ch_*`, `motd`), `messages`, `revocations`, `ip_bans`, `mutes`.
- **Чистый старт и `degraded_enospc`:** на чистой БД `server_epoch` инициализируется из **CSPRNG non-zero `u64`** (исключает коллизию `1 == 1` при wipe БД!). На старте **ДО `accept()`** коммитится `clean_shutdown = 0` (если предыдущий был `0` → `server_epoch++` и per-channel `head_seq(ch) = db_max_seq(ch) + 10_000`). Latch **`degraded_enospc = true` выставляется СТРОГО при реальной ошибке записи / `SQLITE_FULL` внутри writer-потока** (или `TrySendError::Closed`): при `SQLITE_FULL` writer-поток выставляет `degraded_enospc = true`, будит `degraded_notify.notify_waiters()`, и: если `shutdown_flag` уже `true` — немедленно выходит (без `TRUNCATE` и `clean_shutdown = 1`), иначе **не умирает**, а паркуется в read-only цикле на **`std::sync::Condvar` + `Mutex<bool>`** (`writer_alive = true`, `SendMsg -> Ack(4)`, SQLite `INSERT` стоп, `GET /messages` ниже `ram_earliest_seq` → `503 Retry-After`, `/healthz -> 503`); восстановление после очистки диска — `systemctl restart`.
- **Zero-Loss Graceful `SIGTERM` (без TOCTOU на `SQLITE_FULL`!):**
  1. `draining = true` (стоп `accept()` + отказ новых `SendMsg`) + взять/отпустить `broadcast_lock` (строгий happens-before барьер для всех in-flight `permit.send()`) → `Priority-CAS(1001) + close_notify` всем сессиям + `2 с` → удаление `/run/molo/admin.sock` и завершение 4 read-only.
  2. **Безусловно** выставить `shutdown_flag = true` и разбудить `Condvar` writer-потока **ДО** проверки `degraded_enospc`:
     - **Если `!degraded_enospc`:** `tokio::select! { _ = vault_tx.send(VaultCmd::ShutdownAndFlush) => {}, _ = degraded_notify.notified() => {} }` + `writer.join()`. Если writer завершился без `SQLITE_FULL`, он делает полный drain `channel(1024)` → `PRAGMA wal_checkpoint(TRUNCATE)` → `clean_shutdown = 1`; если `SQLITE_FULL` случился прямо во время слива, writer (видя `shutdown_flag == true`) мгновенно выходит **без `TRUNCATE` и без `clean_shutdown = 1`**, будит `degraded_notify` и не вешает `SIGTERM` на 15 с!
     - **Если уже `degraded_enospc == true`:** parked-цикл мгновенно пробуждается по `Condvar`, выходит **без `TRUNCATE` и без `clean_shutdown = 1`** (оставляя `clean_shutdown = 0` → гарантированный `server_epoch++` + `db_max_seq + 10_000` на рестарте!).
- **Localhost `127.0.0.1:9100` & `systemd` Watchdog:** `/metrics` (вкл. `molo_cert_expiry_ts` и 6-bucket гистограмму `broadcast_lock_wait_us`), `/healthz` (`200`/`503`); на Linux `#[cfg(unix)]` при наличии `$NOTIFY_SOCKET` фоновая задача (~10 строк std `UnixDatagram`) шлёт **`READY=1` после успешного `bind()` на `:443`, `:9100` и `/run/molo/admin.sock`**, а затем **`WATCHDOG=1` каждые `10 с`** (под `Type=notify`, `WatchdogSec=30`), пока жив tokio-рантайм и **`writer_alive == true`** (включая штатный read-only `degraded_enospc`, чтобы не уводить read-only сервер в 30-секундный crash-loop — алерт `ENOSPC` идёт через `/healthz -> 503`!).

---

## 4. Блок 3 — `MoLo Client NetCore` (`apps/launcher/src-tauri/src/net/` + `fos.rs`)

### 4.1 3A. Transport Engine (`ws.rs`, `os_watch.rs`)
- **Единый `connect_tls_happy_eyeballs(host, port, dns, tls_cfg)` для WS и HTTP:**
  - **`trait DnsResolver` + защита blocking-пула + verified Stale-DNS:** `lookup_host` закрыт неблокирующим `Semaphore(1)::try_acquire` (если предыдущий системный `getaddrinfo` завис — сразу fallback на `last_good_ips` без размножения blocking-потоков!). `last_good_ips` (до `4` IP, TTL `24 ч` с `checked_sub` от отката часов) обновляются **СТРОГО ПОСЛЕ успешного TLS-хендшейка** (0 отравления captive-порталом!).
  - **`socket2`:** `set_nodelay(true)` + `TcpKeepalive(30s / 10s)` сразу после TCP connect.
  - **Строгая валидация `server_url`:** принимать только `wss://` / `https://` (plaintext `ws://` / `http://` запрещён в релизе и допускается строго для loopback в `cfg(test)`/локальной отладке).
  - **`rustls-platform-verifier`** + `Verifier::new_with_extra_roots(certs, provider)` (IP SAN `127.0.0.1..4`; сверить тип элементов `extra_roots` при пине версии), чередование v6/v4, фора `250 мс`, instant `[::1]` fallback, общий PSK cache WS+HTTP (`3 с` connect / `5 с` total), обязательный **`flush().await`** поверх `tokio_rustls::TlsStream`.
  - **Клиентский PoW без фризов:** решается строго в **`tokio::task::spawn_blocking`** с `AtomicBool` cancel-флагом (проверка каждые `4096` nonce, мгновенная отмена при `ExitRequested` / `net_enabled = false`) + cooldown `1 re-mint / 60 с` + backoff на повторные `4401`.
  - **Подсказка о системных часах:** при `rustls` `InvalidCertificate(NotValidYet | Expired)` → отдельный UI-статус «Проверьте дату и время на ПК» (не сбрасывать backoff на link-up!).
- **90-строчный RAII `os_watch.rs` (`windows = "0.58"` + `Win32_NetworkManagement_IpHelper`, `Win32_Networking_WinSock`, `Win32_Globalization`, `Win32_Graphics_Gdi`, `Win32_UI_WindowsAndMessaging`):**
  - 2 `Arc::into_raw` + `SendHandle` + rollback + `catch_unwind` + `CancelMibChangeNotify2` в `Drop`. Link-up (debounce `250 мс`) сбрасывает `attempt = 0` и прерывает sleep backoff (кроме `4403`/`4409`/`4426`/`4429`/TLS clock error).
- **Детекция S3/S0ix и «чёрной дыры» (`actor.rs`):**
  - **`5 s` тик `sleep-jump` (включая Windows 11 Modern Standby S0ix!):** `SystemTime_delta` считается в знаковом **`i128` ms** (защита от андерфлоу при откате часов); при `(SystemTime_delta - Instant_delta).abs() > 15_000 ms || Instant_delta > 20_000 ms` сначала отправляется **`Ping` probe с адаптивным дедлайном `max(1500 ms, 3 * ewma_rtt)`** (не роняет здоровый сокет при обычном CPU-столле!).
  - **`Ack`-blackhole probe:** нет `Ack` на `SendMsg`/`SignalSend` за **`max(4000 ms, 4 * ewma_rtt)`** → немедленный `Ping` с тем же **адаптивным дедлайном `max(1500 ms, 3 * ewma_rtt)`** → реконнект (~5.5 с на обычном RTT, без ложных обрывов на высоком RTT!).
  - Keepalive `35 ± 5 с` от `last_rx` + `10 с` Pong timeout, Full Jitter (`>= 10 с` стабильности), `clock_offset_ms: i64`.

### 4.2 3B. Local-First Engine (`actor.rs`, `state.rs`, `ui_gate.rs`, `fos.rs`)
- **Single-Instance + `config_mu` + `ExitRequested`:** `tauri-plugin-single-instance` первым (lock-free `in_game: Arc<AtomicBool>`), `config_mu: std::sync::Mutex<()>`, 3-состояние `AtomicU8 (Running/CleaningUp/ReadyToExit)` + `2 с` hard timeout (с отменой PoW!).
- **Шов под будущие `MoLo System Bridges` (`net/mod.rs`):** `pub trait ActivitySource: Send + Sync { fn poll(&self) -> ActivitySnapshot; }` (`FosActivitySource` через `spawn_blocking` в `v0.3`, `IpcBridgeActivitySource` в `v0.4+`); единый контроль приватности (`share_game_activity`, `share_save_location`, `SanitizeKind::Location`) в `actor.rs`; дебаунс **`1 с` только на профиль/локацию** (и **`0 ms` на смену `active_channel_id`**!); узкий `NetHandle` + read-only `broadcast::Sender<NetEvent>(64)`.
- **URL-scoped `net-cache.json` (без fsync-шторма!) & `net-session.json` (`Debug([REDACTED])`):**
  - Хранит `last_applied_seq: [u64; 3]`, `needs_fresh_tail: [bool; 3]`, `last_read_seq: [u64; 3]`, кэш по 100 сообщений на канал и `outbox` (**`MAX_OUTBOX_LEN = 20`**; 21-е сообщение при переполнении очереди отклоняется немедленно с понятным UI-статусом).
  - **Сохранение диска:** немедленный flush `net-cache.json` только на мутации `OUTBOX`/`last_read_seq`/`server_epoch`/выходе; обычный кэш входящих `LiveMsg` дебаунсится на **`5–10 с`**.
  - **Защита `OUTBOX` от отката системных часов:** проверять `now_ms.checked_sub(created_ts_ms)` (`None` или `> 120_000` → `Failed (Повторить вручную)`). Не ретраить после `Ack(status = 2|3|4|7)`. Клиент **НЕ** двигает `last_applied_seq[ch]` по `Ack(0)` (т.к. `Ack(0)` обходит `mpsc(32)` и может прийти раньше `LiveMsg`!). При ручном повторе (`Failed -> Повторить вручную`): если `server_epoch` тот же — переиспользуется прежний `client_msg_id`, если сменился — генерируется новый CSPRNG `client_msg_id`.
  - При `Welcome.refreshed_token = Some(tok)` атомарно обновляет `net-session.json`.
  - **Первый коннект и Epoch resync без вечных циклов (вкл. wipe БД / откат cold backup!):**
    - При самом первом подключении (`local_server_epoch == 0`): принять `local_server_epoch = welcome.server_epoch`, **не** помечать оффлайн-`OUTBOX` как `Failed` (привязать их к `welcome.server_epoch` и отправить штатно!), выставить `needs_fresh_tail = [true; 3]` и загрузить `?limit=50` активного канала.
    - При последующих подключениях триггером epoch resync считается **`welcome.server_epoch != local_server_epoch || welcome.channel_meta.iter().any(|(ch, h, _)| last_applied_seq.get(*ch as usize).is_some_and(|&local| *h < local))`** (безопасно по границам `u16 -> usize`, покрывает и активный, и все неактивные каналы при откате cold backup!). При срабатывании: отбросить любые `inline_frames`, **сбросить `last_applied_seq = [0; 3]`, `last_read_seq = [0; 3]` и полностью очистить `pending_live`**, пометить старый `OUTBOX` `Failed`, выставить **`needs_fresh_tail = [true; 3]`** (+ `Gap`). **Пока `needs_fresh_tail[ch] == true`, все входящие `LiveMsg` для `ch` буферизуются в `pending_live[ch]` (не применяются раньше `?limit=50`!)** — закрывает гонку `new_head_seq == 0`. Для активного канала сразу грузится `?limit=50`, затем `last_applied_seq[active] = last_applied_seq[active].max(resp.head_seq)`, `last_read_seq[active] = last_applied_seq[active]`, `needs_fresh_tail[active] = false` и накатывается `pending_live[active]`; при переключении на канал с `needs_fresh_tail[ch] == true` всегда запрашивается `?limit=50`. В рамках одного `server_epoch` на каждом ответе `?limit=50` или `gap_dropped == true` двигать `last_applied_seq[ch] = last_applied_seq[ch].max(resp.head_seq)`.
- **Бесшовное переключение канала (0 гонок!):**
  - `0 ms` дебаунс → отдельный `SetActivity(req_id = next_switch_req_id)` с **`last_accepted_profile`** (а profile-only `SetActivity` с `1 с` дебаунсом несёт **`last_accepted_active_channel_id`**); по **любому** принятому `SetActivity` `Ack(status=0)` клиент обновляет `last_accepted_profile` и `last_accepted_active_channel_id` из отправленного `req_id` и **симметрично проверяет оба поля**:
    - если `desired_profile != last_accepted_profile` → запланировать повторный `1 с` profile sync;
    - если `desired_active_channel_id != last_accepted_active_channel_id` → немедленно отправить повторный switch `SetActivity` с новым `latest_switch_req_id` (при `Ack(status=2)` — через `1 с`);
  - для синхронизации ленты канала принимать только `Ack` с **`ack.ref_id == latest_switch_req_id`**:
    - при **`ack.status == 2`** (`RateLimited`) — отложенно (через `1 с`) повторить последний желаемый `active_channel_id` (не считать канал переключённым!);
    - при **`ack.status == 0`** — если `!needs_fresh_tail[ch]` и `ack.seq <= last_applied_seq[ch]` → **`0` HTTP RTT**; иначе 1 запрос `GET /messages?after=last_applied_seq[ch]` (или `?limit=50` при `needs_fresh_tail[ch]`).
  - Продвигать `last_applied_seq[ch]` **ТОЛЬКО при `msg.seq == last_applied_seq[ch] + 1`** — любые out-of-order `LiveMsg` буферизуются в **per-channel `pending_live[ch]` (кап `64`)** до завершения HTTP catchup; **при переполнении `pending_live[ch]` (`> 64`)** очистить буфер, выставить `needs_fresh_tail[ch] = true` и запросить `?limit=50` (сдвигая `last_applied_seq[ch] = max(resp.head_seq)` + маркер `Gap`).
- **`ignore_list (max 256)` + `Signal` защита:** скрывает **и `Signal`, и `LiveMsg`** (включая unread/@mention); `MAX_PENDING_INVITES = 5`, per-sender cooldown `30 с`.
- **Единый `UiGate` (0 прямых `app.emit` для `net:*` и `bridge:*`; инициализируется безусловно при старте лаунчера даже при `net_enabled = false`!):** `Hidden` при `is_minimized || !is_visible || (in_game && !is_focused && is_occluded_by_game_window)` → `0` emit; 2-й монитор / оконный FNV → `VisibleUnfocused` (`500 мс` батч, `0` фокуса); при выходе из `Hidden` принудительный resync `get_bridge_state` + `net_sync_state` с буферизацией `ev.state_rev > snap.state_rev`.

### 4.3 3C. Thin UI Surface (`apps/launcher/src/`)
- **CSP (`tauri.conf.json`):** `"default-src 'self'; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:"`.
- Удалить `useSocialPreview.ts` → `useSocial.ts`; разбить `api/tauri.ts` → `api/{types,game,social,index}.ts` и `styles/theme.css` → `styles/{tokens,layout,social}.css`.
- `GlobalChatDock` (3 канала `#мохаве-общий` / `#моды-и-сборки` / `#поиск-компании`, живые unread-счётчики на всех 3 каналах из `Welcome`/`Pong`, `@mention` на активном/загруженных каналах, тег `#XXXX`, клик по нику → `@Позывной#XXXX `, живой read-only баннер, `MOTD` + кнопка обновления, `chars <= 280 && bytes <= 1024`), `CompanionsView` (`[...val].length <= 24`, `#XXXX`, opt-in локация `.fos`, бейдж `PCR`/`WW`/`GOG`/`Epic`), счётчик **`● X в сети · Y в Мохаве`** в `TitleBar.tsx`, безфокусный тост `PartyInvite`/`Wave` (с кнопкой «Махнуть в ответ»), подсказка о часах ПК, тумблер «Автономный режим» + диалог `ReadOnly Fallout.ini`.

---

## 5. Блок 4 — План реализации и Proving Ground (6 фаз, строгий TDD)

### Фаза 0 — Блок 1 + Рефакторинг `v0.2` + Pre-`v0.3` FNV Hardening
- **0A:** `shared/schemas/net-v1.md`, строго синхронный self-contained `shared/molo-net-proto` (`0 tokio`, `Fixed-LE` с trailing-compat в `Welcome`/`Pong`, fixed-offset `LiveMsg`, `34 B` token + Base64URL, 10 WS опкодов, 8 `Ack` статусов, 4 REST DTO, профильный `sanitize.rs`), `services/Cargo.toml`, удалить `tools/build-v01.ps1` и расширить **`tools/build.ps1`** (`-WithNet` / `-All`, VS18 `CMAKE` + `AWS_LC_SYS_PREBUILT_NASM=1`, прогон `test`/`clippy`/`fmt --check` на `molo-net-proto` и `services/`). **Тесты:** fuzz/корпус битых/усечённых/гигантских `u16`/UTF-8/Bidi/URL фреймов.
- **0B:** Разделить `commands.rs` → `state.rs` + `commands/{mod,game,config,social}.rs`, `api/tauri.ts` и `styles/theme.css`; пофиксить `ini.rs` (`ReadOnly` save & restore + откат + `fDefaultFOV` + запрет обрубка обоих INI), `plugins.rs` (реальные файлы `Data\`), `config.rs` (`#[serde(default)]`), `lib.rs` (`single-instance` первым lock-free + `config_mu` + 3-state `ExitRequested`), `CompanionsView.tsx` (Unicode counter).

### Фаза 1 — Блок 2B + 2C + `main.rs` (`hub.rs`, `vault.rs`, `ctl`)
- `mimalloc` (`default-features = false`) + UDS `ctl` (`0700` dir / `0600` sock, unlink строго при `NotFound | ConnectionRefused`, `5 s` / `4096 B`, `unmute`, персистентные `slowmode`/`motd`), `broadcast_lock -> ChannelCore -> shards[i]`, **`tokio::sync::mpsc::channel(1024)` + `vault_tx.try_reserve()`** ДО `broadcast_lock` (`Closed → degraded_enospc`) и `vault_rx.blocking_recv()` в OS-потоке, 3 канала (per-channel `+1` `seq`) + fast switch (`burst 6, 1/1s`, независим от `mutes`, прямой `Ack(2, head_seq)`), рейд-щит (`10 msg/s`, `admin.max(auto)` slowmode, анти-копипаста `normalized.chars().count() >= 12`), `Box<SignalDeliver>`, `mutes` в `SendMsg`/`SignalSend`/профиле `SetActivity`, пост-`PeerRegistry` `revocation_set`, Priority-CAS (`+1001` Drain), предсобранный `PresenceCache`, `rusqlite` `bundled` + `synchronous=NORMAL` + WAL `autocheckpoint=1000`/`64M`/5-мин `PASSIVE` + batched pruning через **`WHERE id IN (SELECT ... LIMIT 500)`** + CSPRNG `server_epoch` + `clean_shutdown=0` до `accept()` + `SIGTERM` (`broadcast_lock` барьер + `shutdown_flag`/`Condvar` + `select!(send, degraded_notify)`: полный drain и `clean_shutdown=1` в норме, мгновенный выход без `TRUNCATE`/`clean_shutdown=1` при `degraded_enospc` / `SQLITE_FULL` во время слива).
- **Тесты:** `SessionGuard`, `size_of_val <= 4096`, `try_reserve() == Full` не защёлкивает `degraded_enospc`, `try_reserve() == Closed` защёлкивает, полный `SIGTERM` drain в норме (0 потерь!) + `SIGTERM` в `degraded_enospc` / `SQLITE_FULL` во время слива (мгновенный выход, `clean_shutdown == 0`), SQLite pruning `WHERE id IN (SELECT ... LIMIT 500)`, fast switch + `Ack(ref_id, status)`, рейд-щит / `admin.max(auto)` / `"+"` и `"привет"` не банятся, `mutes`, `ctl` UDS stale-socket recovery, Priority-CAS, `Signal` DoS.

### Фаза 2 — Блок 2A (`edge.rs`)
- `socket2 = { version = "0.5", features = ["all"] }` (`TCP_NODELAY`, `SO_KEEPALIVE`, Linux `TCP_USER_TIMEOUT=20s`), `50–100 мс` бэкофф при `EMFILE`/`ENFILE`/`ENOBUFS` на `accept()`, `accept_with(8192)`, `ArcSwap` (`mtime 10m + SIGHUP`), `hyper 1.x` (`.timer(TokioTimer::new())`, `.header_read_timeout(5s)`, `.keep_alive(false)`, `.with_upgrades()`, `Limited(1024)`), `fastwebsockets 0.10` Путь A (`upgrade`, `unstable-split`), прямой `Ack`/`Pong` (в начало батча ДО `rx.try_recv()`!), `write_batch_checked` + `pending_frame` (вызов в начале цикла ДО `select!`!) + цикл чанков для `Welcome + inline_frames` + `Payload::Borrowed` + `flush().await` (`5 s` timeout, `500 ms` grace), `ip_bucket_key` (`IPv4 /32`, `IPv6 /64`) + hard-cap карт (`50k`/`65k`, fail-open для карты `1 / 12ч`), авто-рефреш в `Welcome`, `GET /messages?after=X` строго `seq > after`, PoW `CHALLENGE_TTL_SEC=60` / `18..=24` / `"molo-pow-v1:"`.
- **Тесты (`tests/common/fault_proxy.rs` `NetFaultProxy`):** trickle 1–13 B, mid-TLS `RST`, blackhole `write_batch_checked` + `pending_frame` (0 голодания и 0 потерь!), `Welcome + 16 × 1.5 KB` чанками, `Drain+1001` при полном `mpsc(32)`, мгновенный `flush()` одиночного `Ack`/`Pong`, `IPv6 /64` rate-limit, авто-рефреш через `now_unix_offset_sec`, `mtime` TLS swap на Windows 11, Slowloris `<= 5 с`.

### Фаза 3 — Блок 3A + 3B (`apps/launcher/src-tauri/src/net/` + `fos.rs`)
- Валидация `wss://`/`https://` `server_url`, `DnsResolver` + `Semaphore(1)` + verified `Stale-DNS` (`4` IP, `24 ч`, `checked_sub`), `socket2` `TCP_NODELAY`+keepalive, `rustls-platform-verifier` + `new_with_extra_roots`, клиентский `flush().await`, PoW в `spawn_blocking` + `AtomicBool` cancel + `4401` cooldown, TLS clock-error UX, `os_watch.rs` (link-up сбрасывает backoff), `5 s` S3/S0ix `i128` sleep-jump + адаптивный `Ping` probe, `Ack`-blackhole probe (`max(1500ms, 3*ewma_rtt)`), `Retry-After` + jitter, `net-cache.json` (`5–10 s` дебаунс `LiveMsg`, `MAX_OUTBOX_LEN=20`, `checked_sub`), `last_applied_seq: [u64; 3]` + `needs_fresh_tail: [bool; 3]` + сдвиг по `?limit=50`, раздельные `SetActivity` + `Ack(status=2)` retry + per-channel `pending_live[ch]` overflow → `?limit=50`, `ActivitySource` (`FosActivitySource` в `spawn_blocking`, `MultiByteToWideChar`, `FILE_SHARE_DELETE`) + `NetHandle`/`NetEvent`, `ignore_list` (чат + `Signal`).
- **Тесты (`NetFaultProxy`):** гонка `SetActivity` vs out-of-order `LiveMsg` + `pending_live` overflow (`0` дыр!), `Ack(status=2)` retry и переключение каналов у muted-игрока с `last_accepted_profile`, `server_epoch` смена (включая откат БД `new_head_seq < old_last_applied_seq`!) → сброс `last_applied_seq`/`pending_live`, отброс `inline_frames`, `?limit=50` и `needs_fresh_tail`, `OUTBOX` при откате часов назад, Stale-DNS не отравляется при провале TLS, PoW cancel `< 100 мс`, `Ack`-blackhole + dedup, `.fos` (`CP1251`/`CP1250` + удаление файла + `0` URL), `net_enabled = false` → `0` сокетов.

### Фаза 4 — Блок 3C (Единый `UiGate` + Thin UI Surface)
- Единый `UiGate` (`0` прямых `app.emit`), CSP `connect-src ipc: http://ipc.localhost`, удалить `useSocialPreview.ts` → `useSocial.ts`, `useMoLoBridge.ts` (`state_rev`), 3 канала с живыми unread из `Pong`, `#XXXX`, `@mention` (активный/загруженные каналы), `MOTD`, read-only баннер, бейдж `TitleBar`, `Wave` reply, `ReadOnly` INI диалог.
- **Тесты:** Rust `UiGate`, Vitest, полный `tools/build.ps1 -All` (`VERIFIED_NO_CFG_DEV`).

### Фаза 5 — Блок 4 (Proving Ground: `loadgen` + Windows 11 + Steam PCR)
- `8 000–10 000` TLS+WS (`127.0.0.1..4`, IP SAN): `VmRSS` (`mimalloc`) + `sk_buff` `<= 700 МБ`, p99 `broadcast_lock`.
- Штормы `SIGTERM` (0 потерь благодаря полному drain!) / `SIGKILL`, `50` slow-readers, `Signal` DoS, `mtime` TLS swap под нагрузкой, `ctl` команды.
- Живой Steam FNV PCR на Windows 11: смена сети `< 400 мс`, `bPlayAudioInBackground`, `.fos` локация в «Сообщниках», `live_pcr_smoke` (`601/601` файлов игры не тронуты!).

### Фаза 6 — Деплой Debian 12, документация и финальное ревью
- `99-molo-net.conf` (`tcp_rmem/wmem = 4096 16384 131072`, `somaxconn = 4096`, `tcp_max_syn_backlog = 4096`, `ip_local_port_range = 10240 65535`), `molo-chat-server.service` (`Type=notify`, `WatchdogSec=30` + `READY=1`/`WATCHDOG=1` в `$NOTIFY_SOCKET` каждые `10 с`, `TimeoutStopSec=15`, `LimitNOFILE=65536`, `MemoryMax=850M`, `RuntimeDirectory=molo`, `RuntimeDirectoryMode=0700`), Debian `build-essential` + `cmake`, ACME `ECDSA P-256`, обновление `docs/HANDOFF.md` и `GEMINI.md`, финальное whole-branch ревью на `pro`.

---

## 6. Журнал аудита и эволюции (Bug-Audit R1–R6 + Improvement Mining R1–R5)

- **Bug-Audit Round 1–6 (`pro`, `v3.1 → v8`):** `10C/11I/8M → 4C/8I/6M → 3C/5I/6M → 1C/2I/3M → 0C/1I/3M → 0C/0I/3M`.
- **Консолидация `v9`:** Apple-ужатие (4 REST, `Welcome` token refresh, `mtime` TLS, read-only `ENOSPC`, 3 канала, opt-in `.fos` локация, рефакторинг-карта `v0.2 → v0.3`).
- **Improvement Round 1 (`pro`, `v9 → v10`):** `HIGH=11, MEDIUM=9, REJECTED_BLOAT=16` — вшиты `11 HIGH + 6 MEDIUM`.
- **Improvement Round 2 (`pro`, `v10 → v11`):** `HIGH=10, MEDIUM=8, REJECTED_BLOAT=9` — вшиты `10 HIGH + 7 MEDIUM`.
- **Improvement + Bug-Check Round 3 (`pro`, `v11 → v12`):** `IMPROVEMENTS: HIGH=0, MEDIUM=2, REJECTED_BLOAT=0` (**насыщение улучшений!**) и `BUG AUDIT: CRITICAL=0, IMPORTANT=5, MINOR=7` — все `5I + 7M + 2 M-UP` закрыты в `v12`.
- **Final Convergence Round 4 (`pro`, `v12 → v13`):** `IMPROVEMENTS: HIGH=0, MEDIUM=0, REJECTED_BLOAT=0` и `BUG AUDIT: CRITICAL=0, IMPORTANT=1, MINOR=4` — все `1I + 4M` закрыты в `v13` (сброс `last_applied_seq`/`last_read_seq`/`pending_live` при смене `server_epoch` для отката БД, `normalized.chars().count() >= 12`, `last_accepted_profile` при переключении канала у muted-игрока, `NOTIFY_SOCKET` `READY=1`/`WATCHDOG=1`, отсутствие `rx.try_recv()` между чанками `Welcome + inline`, `head_seq - after > limit`, точные пути `Cargo.toml`).
- **Final Convergence Round 5 (`pro`, `v13 → v14`):** `IMPROVEMENTS: HIGH=0, MEDIUM=0, REJECTED_BLOAT=0` и `BUG AUDIT: CRITICAL=0, IMPORTANT=1, MINOR=4` — все `1I + 4M` закрыты в `v14` (`WATCHDOG=1` шлётся по `writer_alive` без `!degraded_enospc`, чтобы read-only `ENOSPC` не уходил в 30-секундный crash-loop; `READY=1` после `bind()`; буферизация `LiveMsg` пока `needs_fresh_tail[ch] == true`; CSPRNG `server_epoch` + триггер `welcome.head_seq < last_applied_seq[active]`; симметрия `last_accepted_profile` / `last_accepted_active_channel_id`; `normalized.chars().count() >= 12` в Фазе 1).
- **Final Convergence Round 6 (`pro`, `v14 → v15`):** `IMPROVEMENTS: HIGH=0, MEDIUM=0, REJECTED_BLOAT=0` и `BUG AUDIT: CRITICAL=0, IMPORTANT=2, MINOR=2` — все `2I + 2M` закрыты в `v15` (`SIGTERM` при `degraded_enospc` мгновенно будит parked writer через `shutdown_flag` и **не** пишет `clean_shutdown=1`/`TRUNCATE`, гарантируя `server_epoch++` на рестарте; полная двусторонняя симметрия `desired_profile` и `desired_active_channel_id` на любом `SetActivity Ack(0)`; `channel_meta.iter().any(|(ch, h, _)| *h < last_applied_seq[*ch])` на всех каналах; чистый `local_server_epoch == 0` на первом коннекте).
- **Final Convergence Round 7 (`pro`, `v15 → v16`):** `IMPROVEMENTS: HIGH=0, MEDIUM=0, REJECTED_BLOAT=0` и `BUG AUDIT: CRITICAL=0, IMPORTANT=1, MINOR=3` — все `1I + 3M` закрыты в `v16` (`SIGTERM` TOCTOU при `SQLITE_FULL` во время drain закрыт через безусловный `shutdown_flag` + `std::sync::Condvar` + `broadcast_lock` барьер + `select!(send, degraded_notify)`; безопасная индексация `last_applied_seq.get(*ch as usize)`; честный размер `Welcome` `~140..630 B`; синхронизация Фазы 1).
- **Final Convergence Round 8 (`pro`, `v16`):** **`IMPROVEMENTS: HIGH=0, MEDIUM=0, REJECTED_BLOAT=0` / `BUG AUDIT: CRITICAL=0, IMPORTANT=0, MINOR=0` — АБСОЛЮТНЫЙ НОЛЬ ПО ВСЕМ СЧЁТЧИКАМ, ГОТОВ К РЕАЛИЗАЦИИ.**

---

## 7. Следующий архитектурный слой (`v0.4` спека готова): Системные мосты `MoLo ↔ FNV`

Над `ipc-v1` (Named Pipe), SEH-изолированным `ModuleHost`, `PatternScanner`, `fos.rs` и новым швом `ActivitySource`/`NetEvent` спроектирована и доведена до `0C / 0I` отдельная дизайн-спека **Approach A (`MoLo System Bridges & Modder SDK`)**: `docs/superpowers/specs/2027-01-01-molo-system-bridges-sdk-design.md` (`v10` — собственный `ntdll`-VFS без GPLv3, `ipc-v2` с 13 типами вкл. `log.event`/`core.fault`, канонический C POD ABI `molo_plugin_v1.h` + `molo_sdk.hpp` + `query_bridge` для M2–M5, out-of-process 32-bit `dump-watcher`, виртуальный `/MT` `molo_xnvse_shim.dll`, `molo_ini_vfs_preset`, `molo_save_atlas` поверх `fos.rs` и эталонный `examples/hello_molo_plugin/`).
