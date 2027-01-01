# `#MojaveWithLove` (`MoLo`) `v0.3` — Консолидированный Гигаплан `v9` (FNV-Grounded + Ужатый Apple-Монолит + Живая Мохаве + Рефакторинг `v0.2 → v0.3`)

> **Дата:** 2027-01-01
> **Статус:** **v9 — КОНСОЛИДИРОВАННЫЙ ГИГАПЛАН (база `v8` с `Round 6: 0C/0I` + принятые архитектурные упрощения Apple-блока, усиление «Живой Мохаве» и полная карта рефакторинга `v0.2 → v0.3`)**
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
   - Открывает файл со стандартным `std::fs::File::open` (**`FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`** — критично включать `DELETE`, чтобы никогда не блокировать атомарную замену `autosave.fos` / `quicksave.fos` движком Gamebryo!).
   - Читает только первые `<= 4096 B` новейшего `*.fos` из `resolve_documents_dir()\My Games\FalloutNV\Saves\`, проверяет `FO3SAVEGAME`, `saveHeaderSize <= 4096`, `u16`-длины и разделители `|` (`0x7C`), дебаунсит `500 мс` после изменения `LastWriteTime` (ленивый опрос раз в 20 с только при `in_game`), игнорирует `*.bak`/`*.tmp`.
   - **Кодировка (детерминированная, без ложного байтового `auto`-детекта):** по умолчанию `GetUserDefaultUILanguage()` (`RU/UK/BE/BG/SR -> CP1251`, `PL/CS/SK/HU -> CP1250`, остальные → `CP1252`) + явный ручной выбор в настройках.
   - **Вывод в сеть (строго opt-in):** если пользователь включил `share_save_location` (и `share_game_activity`), строка локации (`<= 48` Unicode scalar chars / `<= 192 B`, прогнанная через `molo_net_proto::sanitize`) улетает в `SetActivity.location` и отображается в «Сообщниках» (`В игре · РЕПКОНН - офисы 1-го этажа`); при выключенном тумблере в Rust жёстко отправляется пустая строка `""`.
2. **3 встроенных живых канала + счётчик в шапке лаунчера:**
   - Встроенный allowlist каналов: `0: #мохаве-общий`, `1: #моды-и-сборки`, `2: #поиск-компании` (`MAX_CHANNELS <= 8`).
   - Живой бейдж **`● X в сети · Y в Мохаве`** в `TitleBar.tsx` / `Sidebar.tsx` (данные `online_total` / `in_game_total` бесплатно летят в каждом `Welcome` и `Pong`).
3. **Разделение двух ортогональных инвариантов — запрет кражи фокуса vs единый `UiGate`:**
   - **`allow_focus_change = !in_game || is_focused`:** абсолютный запрет `window.show()`, `set_focus()`, `unminimize()` и нативных попапов, пока запущен `FalloutNV.exe` (даже если лаунчер открыт на 2-м мониторе! Иначе `D3DERR_DEVICELOST` → чёрный экран/вылет FNV).
   - **Единый `UiGate::{Focused, VisibleUnfocused, Hidden}` (единственная точка `app.emit` для `net:*` И `bridge:*`!):** режим `Hidden` (`0` `app.emit`/с) включается при `is_minimized || !is_visible || (in_game && !is_focused && is_occluded_by_game_window)` (`MonitorFromWindow` + `GetWindowRect` окна FNV). На **2-м мониторе** или рядом с оконным FNV (`bFull Screen=0`) работает `VisibleUnfocused` (коалесцированный `500 мс` батч, строго `0` кражи фокуса!).
4. **Pre-`v0.3` hardening реальных стыков `v0.2` (Фаза 0B):**
   - `ini.rs`: раздельно отслеживать `was_ini_readonly` и `was_prefs_readonly`, возвращать `is_readonly: bool`; НЕ снимать `ReadOnly` молча — только по явному действию пользователя снимать `FILE_ATTRIBUTE_READONLY` перед `MoveFileExW` **как в `save_game_ini_in_dir`, так и в `restore_ini_backup_in_dir`**; при ошибке записи `FalloutPrefs.ini` выполнять **полный откат** в обеих операциях (восстановить `Fallout.ini` и вернуть исходные `ReadOnly`-атрибуты); fallback `fDefaultWorldFOV -> fDefaultFOV`, синхронизация `fDefaultFOV` + `fDefaultWorldFOV` и `bFull Screen` в обоих INI, **запрет создания обрубка с нуля для ОБОИХ файлов (`Fallout.ini` и `FalloutPrefs.ini`)**, сохранение BOM и регистра ключа, валидация ID бэкапа, живая проверка `bPlayAudioInBackground` на `1.4.0.525`.
   - `plugins.rs`: вычислять `load_order_index` только для файлов, реально существующих в `Data\`.
   - `config.rs`: `#[serde(default)]` на все поля `LauncherConfig` и `SocialProfileConfig`, переиспользовать `molo_net_proto::sanitize::validate_callsign`.
   - `lib.rs` / `state.rs`: `tauri-plugin-single-instance` регистрируется **ПЕРВЫМ** в `tauri::Builder::default()` (sync callback читает lock-free `in_game: Arc<AtomicBool>`, НЕ `blocking_lock()` и НЕ зовёт `show()`/`set_focus()` при `in_game`), `config_mu: std::sync::Mutex<()>`, `RunEvent::ExitRequested` с 3-состоянием **`AtomicU8` (`Running = 0 / CleaningUp = 1 / ReadyToExit = 2`)** и hard timeout `2 с` (`Close(1000)` + flush `net-cache.json` + drop `OsWatcher`).
   - `CompanionsView.tsx`: убрать UTF-16 `maxLength={24}` → валидировать `[...val].length <= 24`; `useSocial.ts`: при `!share_game_activity` локальный статус честно отражает скрытие активности.

### 0.2 От чего ЖЁСТКО отказываемся (и что вырезали из `v8` в `v9`)
- **Из реального FNV (неизменно):**
  1. Никакого сетевого кода / TLS / сокетов внутри 32-битного `MoLo.Core.dll` (`0x0102` 2 ГБ VAS + `.bind` SteamStub).
  2. Никакого D3D9-оверлея / ImGui поверх Exclusive Fullscreen до `M2`.
  3. Никакого P2P / UDP / WebRTC / синхронизации мира в `v0.3`.
  4. Никакой пересылки `3.6–4.6 МБ` `.fos` сейвов через `molo-chat-server` на 1 GB VPS.
  5. Никакого парсинга RAM Gamebryo ради локации/имени и никакого автопатчинга `FalloutNV.exe` (4GB LAA), записи `steam_appid.txt` или правок папки игры (`GEMINI.md`).
  6. Никакого молчаливого `bUseThreadedAI=1`, никакой E2E Double Ratchet, WebSocket внутри WebView2, Redis/Postgres/кластеров.
- **Вырезанные переусложнения Apple-блока (`v8 → v9`, минус ~35% кода без потери надёжности):**
  1. **Удалён REST `POST /v1/token/refresh` (остаётся 4 REST-роута):** рефреш токена (TTL 30 дней) влит прямо в бинарный WS `Welcome` (`refreshed_token: Option<[u8; 34]>` при `exp - now < 7 дней`) — минус целый эндпоинт, CGNAT-танец и лишний RTT!
  2. **Удалены `POST /reload-tls` и `X-MoLo-Admin-Token`:** 3 триггера смены сертификата схлопнуты в 1 универсальный фоновый поллер `mtime` раз в `10 мин` (+ `#[cfg(unix)] SIGHUP` для ACME).
  3. **Удалён сложный живой `ENOSPC` auto-recovery внутри процесса (`cooldown >= 60 s` / `session_epoch < current_epoch` kick):** при `SQLITE_FULL` сервер честно уходит в **read-only `degraded_enospc`** (`SendMsg -> Ack(3)`, `/healthz -> 503`, метрика `molo_storage_dropped_total++`), а после очистки диска восстанавливается штатным `systemctl restart` по уже готовому пути `clean_shutdown == 0` (`server_epoch++`, `head_seq = db_max_seq + 10_000`). Минус ~200 строк самых хрупких гонок!
  4. **Удалён мёртвый до коопа `CoopSignal (kind = 4)`:** в `v0.3` работают `PartyInvite (kind = 1)` и `Wave (kind = 2)` («маякнуть курьеру»), `kind: u8` остаётся открытым для `v0.4+`.
  5. **Удалён отдельный `tools/build-net.ps1` и старый `tools/build-v01.ps1`:** вся сборка живёт в одном `tools/build.ps1` (`-WithNet` / `-All`).

### 0.3 Ненарушимые правила и честные SLO
- **ZERO Bethesda Assets** (`tools/verify-legal.ps1`), **ZERO записей в папку игры**, **ZERO Steam Auth**, равная поддержка `SteamPCR`, `SteamWW`, `GOG`, `Epic` и 0-DLC.
- **Zero-ms Offline Fallback:** при `net_enabled = false`, `server_url: None` или мёртвом сервере/DNS — `0` сокетов, `0` DNS, запуск FNV за `0 мс` сетевых ожиданий.

| Метрика | Жёсткий порог (Hard Gate) |
|---|---|
| Открытие UI / отправка сообщения (Optimistic Local-First) | **`0 мс`** (кэш 100 сообщений/канал + «часики» → «галочка») |
| Реконнект после обрыва / смены Wi-Fi / сна Windows | **`< 200–400 мс` (p95)** (`0` лишних RTT при `<= 16` пропущенных) |
| Доставка приглашений / `Signal` онлайн-игроку | **`1 RTT` (~30–60 мс)** |
| Целостность ленты чата | **`0` дыр, `0` дублей** (в штатном режиме и read-only `degraded_enospc`; асинхронное окно SQLite WAL `<= 1024` сообщений при физическом `SIGKILL`/`ENOSPC` разрешается рестартом с `clean_shutdown=0` → ротация `server_epoch` без повторного `seq`) |
| Клиентская RAM / CPU в фоне во время игры в FNV (`Hidden`) | **`<= 2 МБ` RAM, `< 0.1%` CPU, `0` `app.emit`/с (`net:*` И `bridge:*`!)** |
| Размер future одной WS-задачи (`conn`, ровно 1 задача на сокет) | **`<= 4096 Б`** (unit-тест `std::mem::size_of_val`) |
| Ёмкость 1 VPS (`1 vCPU / 1 GB RAM`, ~\$4–6/мес) | **`MOLO_MAX_CONNS = 8 000` (цель до `10 000`), честный RSS + kernel `sk_buff` `<= 550–700 МБ` / `1024 МБ`** |
| Шторм реконнекта (`SIGTERM`/`SIGKILL`) и ротация TLS | `0` OOM, `0` дублей, **`0` разрывов при смене TLS-сертификата** |

---

## 1. Архитектурная карта `MoLo Net` (4 Ужатых Apple-Блока) + Карта файлов рефакторинга

```text
╔══════════════════════════════════════════════════════════════════════════════════╗
║                 #MojaveWithLove — MoLo Net Architecture Map (v9)                 ║
╠══════════════════════════════════════════════════════════════════════════════════╣
║                                                                                  ║
║   [ БЛОК 1: WIRE CONTRACT ]  shared/molo-net-proto  (#![forbid(unsafe_code)])    ║
║   Self-contained крейт (0 workspace=true): 10 WS опкодов + 4 REST DTO +          ║
║   34 B Token codec (TTL 30d, auto-refresh в Welcome!) + Close Codes + Sanitizer. ║
║          ▲                                                       ▲               ║
║          │ (WSS TLS 1.3 / TCP 443 / Happy Eyeballs v2 + Platform CA)             ║
║          ▼                                                       ▼               ║
║  ┌──────────────────────────────────────┐   ┌──────────────────────────────────┐ ║
║  │  [ БЛОК 2: MoLo Core Server ]        │   │  [ БЛОК 3: MoLo Client NetCore ] │ ║
║  │  1 Rust-бинарник, СТРОГО 4 ФАЙЛА!    │   │  Встроен в apps/launcher/src-tauri│ ║
║  │  (main.rs, edge.rs, hub.rs, vault.rs)│   │  (0 внешних сокетов в WebView2!) │ ║
║  │                                      │   │                                  │ ║
║  │  ┌────────────────────────────────┐  │   │  ┌────────────────────────────┐  │ ║
║  │  │ 2A. Edge & Shield (edge.rs)    │  │   │  │ 3A. Transport Engine       │  │ ║
║  │  │  • TlsAcceptor::accept_with    │  │   │  │  • connect_tls_happy_eye-  │  │ ║
║  │  │  • ArcSwap (mtime 10m + SIGHUP)│  │   │  │    balls (WS + HTTP + flush)│  │ ║
║  │  │  • hyper 1.x (4 REST, hdr 5s,  │  │   │  │  • rustls-platform-verifier│  │ ║
║  │  │    TokioTimer, keep_alive=false│  │   │  │    + extra_roots (test/dev)│  │ ║
║  │  │  • 1-task fastwebsockets 0.10  │  │   │  │  • <90-line RAII os_watch  │  │ ║
║  │  │    (Path A + write_frame+flush)│  │   │  │    (catch_unwind + 2 Arcs) │  │ ║
║  │  │  • MOLO_MAX_CONNS=8000 (all)   │  │   │  │  • Sleep-jump + dyn probe  │  │ ║
║  │  │  • to_canonical() + 34 B HMAC  │  │   │  │  • Full Jitter + Drain     │  │ ║
║  │  └──────────────┬─────────────────┘  │   │  └─────────────┬──────────────┘  │ ║
║  │                 ▼                    │   │                ▼                 │ ║
║  │  ┌────────────────────────────────┐  │   │  ┌────────────────────────────┐  │ ║
║  │  │ 2B. Realtime Hub (hub.rs)      │  │   │  │ 3B. Local-First Engine     │  │ ║
║  │  │  • Strict lock order:          │  │   │  │  • net-cache.json (0ms UI) │  │ ║
║  │  │    bcast -> Core -> shard[i]   │  │   │  │  • CSPRNG Outbox (120s)    │  │ ║
║  │  │  • 3 канала (#мохаве/#моды/#пк)│  │   │  │  • pending_live(64) + epoch│  │ ║
║  │  │  • Priority-CAS (+1001 Drain!) │  │   │  │  • Signal(Invite/Wave)+ign │  │ ║
║  │  │  • Dedup(in bcast) + post-revk │  │   │  │  • .fos opt-in -> location!│  │ ║
║  │  │  • Signal RL (never 4408 vict!)│  │   │  │  • Единый UiGate (no focus)│  │ ║
║  │  │  • Pre-serialized 5s Presence  │  │   │  └─────────────┬──────────────┘  │ ║
║  │  └──────────────┬─────────────────┘  │   │                │ Tauri IPC       │ ║
║  │                 ▼                    │   │                ▼ (ipc.localhost) │ ║
║  │  ┌────────────────────────────────┐  │   │  ┌────────────────────────────┐  │ ║
║  │  │ 2C. Storage Vault (vault.rs)   │  │   │  │ 3C. Thin UI Surface        │  │ ║
║  │  │  • OS Writer SQLite WAL        │  │   │  │  • useSocial + useBridge   │  │ ║
║  │  │  • 4 Read-Only Conns (Sem 4)   │  │   │  │    (state_rev resync!)     │  │ ║
║  │  │  • Persistent bans & revokes   │  │   │  │  • 3 канала + Live Location│  │ ║
║  │  │  • ReadOnly ENOSPC -> 503 hz   │  │   │  │  • Шапка: онлайн/в Мохаве  │  │ ║
║  │  │  • 127.0.0.1:9100 /metrics+/hz │  │   │  │  • Invite Toast + RO INI   │  │ ║
║  │  └────────────────────────────────┘  │   │  └────────────────────────────┘  │ ║
║  └──────────────────────────────────────┘   └──────────────────────────────────┘ ║
║                                                                                  ║
║   [ БЛОК 4: PROVING GROUND ]  services/molo-net-loadgen + tools/build.ps1 -All   ║
║   VS18 CMAKE + AWS_LC_SYS_PREBUILT_NASM=1; 8k–10k TLS+WS (127.0.0.1..4),         ║
║   SIGTERM/SIGKILL, 50 slow, Signal DoS test, Windows net switch, 601/601 FNV!    ║
╚══════════════════════════════════════════════════════════════════════════════════╝
```

### 1.1 Полная карта изменений файлов репозитория (`v0.2 → v0.3`)

| Действие | Файлы | Зачем |
|---|---|---|
| **УДАЛИТЬ** | `tools/build-v01.ps1`, `apps/launcher/src/hooks/useSocialPreview.ts` | Убрать рудимент `v0.1` (4 строки) и временную оффлайн-заглушку (оффлайн-режим живёт честно внутри `useSocial.ts`). Старая спека `2027-01-01-adversarial-social-network-review.md` остаётся с архивным баннером. |
| **ОБЪЕДИНИТЬ** | Сборка сети вливается в `tools/build.ps1` (`-WithNet` / `-All`); сервер строго в 4 файлах (`main.rs`, `edge.rs`, `hub.rs`, `vault.rs`) | В `tools/` ровно 2 скрипта (`verify-legal.ps1`, `build.ps1` с VS18 `CMAKE` и `AWS_LC_SYS_PREBUILT_NASM=1`), никаких лишних скриптов и микрофайлов. |
| **РАЗДЕЛИТЬ (`v0.2` анти-свалка)** | `apps/launcher/src-tauri/src/commands.rs` (638 стр.) → `src/state.rs` + `src/commands/{mod,game,config,social}.rs`<br>`apps/launcher/src/api/tauri.ts` (349 стр.) → `src/api/{types,game,social,index}.ts`<br>`apps/launcher/src/styles/theme.css` (703 стр.) → `src/styles/{tokens,layout,social}.css` | Не дать файлам раздуться за 1000+ строк и сделать дизайн-токены + стили чата легко заменяемыми при будущем редизайне. |
| **ПЕРЕДЕЛАТЬ ЛОГИКУ** | `ini.rs`, `discovery/plugins.rs`, `config.rs`, `lib.rs`, `hooks/useMoLoBridge.ts`, `views/CompanionsView.tsx`, `components/TitleBar.tsx`, `components/GlobalChatDock.tsx` | Починка реальных стыков FNV (`ReadOnly Fallout.ini`, `fDefaultFOV`, 18 фантомных DLC, lock-free `single-instance`, 3-state `ExitRequested`), единый `UiGate` (0 прямых `app.emit`), 3 канала, живой счётчик и локация в «Сообщниках». |
| **СОЗДАТЬ** | `shared/schemas/net-v1.md`, `shared/molo-net-proto/{Cargo.toml,src/{lib,frame,token,rest,sanitize}.rs}`, `services/Cargo.toml`, `services/molo-chat-server/{Cargo.toml,src/{main,edge,hub,vault}.rs}`, `services/molo-net-loadgen/{Cargo.toml,src/main.rs}`, `apps/launcher/src-tauri/src/net/{mod,ws,os_watch,actor,state,ui_gate}.rs`, `apps/launcher/src-tauri/src/fos.rs`, `apps/launcher/src/hooks/useSocial.ts` | 4 чистых Apple-блока; `shared/molo-net-proto` 100% self-contained (`0` `workspace = true`), подключается из `apps/launcher/src-tauri/Cargo.toml` по пути `../../../shared/molo-net-proto`. |

---

## 2. Блок 1 — Канонический Wire-протокол `MoLo Net v1` (10 WS опкодов + 4 REST роута)

### 2.1 Точный формат 34-байтного токена и 4 REST-роута на `:443`
- **Бинарный токен (`34 байта`, little-endian, `MAX_TTL_SEC = 30 * 86400`):**
  - `ver: u8 = 1` (1 B) + `peer_id: u64 LE` (8 B, CSPRNG non-zero) + `issued_at: u32 LE` (4 B, Unix sec; проверяется `issued_at <= server_now + 60`) + `exp: u32 LE` (4 B, Unix sec; проверяется `exp > server_now && exp <= issued_at + MAX_TTL_SEC`) + `kid: u8` (1 B; таблица до 4 ключей из `MOLO_TOKEN_KEYS_FILE` / env, grace-период смены ключа `>= 2 × TTL`) + `mac: [u8; 16]` (16 B; усечённый `HMAC-SHA256(key[kid], bytes[0..18])`, проверка строго constant-time `hmac::Mac::verify_slice`).
  - **На проводе:** сырые 34 B в WS `Hello.token` и `Welcome.refreshed_token`; **Base64URL без padding (46 ASCII-символов)** в `Authorization: Bearer <token>`.
  - **Бесшовный авто-рефреш внутри WS `Welcome` (0 лишних REST-роутов и RTT!):** при успешном WS `Hello` (токен валиден, не в `revocation_set`, `exp - server_now < 7 * 86400` или старый `kid`) сервер выписывает новый `34 B` токен с **тем же `peer_id`** и кладёт его в `Welcome.refreshed_token = Some(new_token)` (rate-limit per-peer `1 / 12ч` на автоперевыпуск). Если пользователь не заходил `> 30` дней и токен протух (`4401`), клиент штатно идёт в `POST /v1/token` (PoW) и честно уведомляет UI о смене сетевого идентификатора.
- **TLS 1.3 + Zero-Downtime Cert Swap:** `ECDSA P-256` или `Ed25519`; `rustls::crypto::aws_lc_rs` + `Ticketer::new()`; `TlsAcceptor::accept_with(|c| c.set_buffer_limit(Some(8192)))`. Горячая смена через `ArcSwap<CertifiedKey>` (`cert_store.reload_from_disk()`): **1 универсальный фоновый поллер `mtime` каждые `10 мин`** (работает и на Debian, и на Windows) + `#[cfg(unix)] SIGHUP` для мгновенного ACME-хука. **0 админ-токенов, 0 extra HTTP-роутов.**
- **4 REST-роута (`hyper` 1.x `http1`: обязательно `.timer(hyper_util::rt::TokioTimer::new())` рядом с `.header_read_timeout(5s)`; `.keep_alive(false)` на REST против squatting на `MOLO_MAX_CONNS`; `.serve_connection(io, svc).with_upgrades()` для WS; `max_buf_size(8192)`, `MAX_HTTP_BODY_BYTES = 1024`, `MAX_HTTP_HEADERS = 24`, `tokio::time::timeout(5s, Limited::new(body, 1024).collect())`):**
  1. `GET /v1/challenge` — публичный (IP rate-limited, проверяет `ip_bans`), stateless HMAC challenge `(challenge_id: u64, ts_sec: u32, difficulty: u8, mac: [u8; 16])` с **domain-separated HMAC ключом/префиксом `"molo-pow-v1:"`** (отдельным от ключа `34 B` токена!), жёстким `CHALLENGE_TTL_SEC = 60` (`ts_sec <= server_now + 5`) и допустимым диапазоном `difficulty` строго `18..=24`.
  2. `POST /v1/token` — проверяет `ip_bans`, `CHALLENGE_TTL_SEC`, `18..=24`, PoW по подписанному `challenge.difficulty` под `Semaphore(4)` + anti-replay (`used_challenges`) → новый `34 B` токен + `peer_id`.
  3. `GET /v1/channels/{id}/messages` — **требует `Bearer`**, проверяет `revocation_set` и `ip_bans`, per-peer bucket (`burst 5, 1/2s`), `limit` строго `1..=50` (иначе `400`), `Semaphore(4)` на пул 4 read-only SQLite соединений. Возвращает `{ server_epoch, head_seq, earliest_seq, gap_dropped, items }`. В read-only `degraded_enospc` запросы ниже `ram_earliest_seq` возвращают **`503 Retry-After`**. **3 взаимоисключающих режима** (`after` + `before` вместе → `400`; неизвестный `channel_id` → `404`):
     - `?limit=50` — свежий хвост `<= 50`;
     - `?after={seq}&limit=50` — догон строго **`seq > after`** (`after.saturating_add(1)`; **НИКОГДА не возвращать строки `<= after`!**): при `after >= head_seq` → `gap_dropped: false, items: []`; при `after + 1 < earliest_seq` или `head_seq - after > 50` → `gap_dropped: true` + свежие `<= limit` строк строго с `seq > after` (если `max_available_seq <= after` — возвращать **`gap_dropped: true, items: [], head_seq, earliest_seq`**);
     - `?before={seq}&limit=50` — ленивая подгрузка архива вверх (`seq < before`).
  4. `GET /v1/presence?page={u32}&limit={1..=30}&in_game={0|1}` — **требует `Bearer`**, проверяет `revocation_set` и `ip_bans`, per-peer bucket (`burst 3, 1/5s`), читает **предсобранный раз в `5 с` `Arc<PresenceSnapshot>`** (первая страница `page=0&limit=30` без фильтра отдаётся из готового `Arc<Bytes>` с 0 JSON-аллокаций!). Возвращает `{ total_online, in_game, page, next_page, items: Vec<PeerEntry> }`, где `PeerEntry = { peer_id, callsign, edition: u8, in_game: bool, allow_invites: bool, location: String /* "" или <=48 chars opt-in */ }`.

### 2.2 1-Task Cancel-Safe WS (`fastwebsockets` 0.10 Путь A), `write_frame_checked` + `flush()` и лимиты (`<= 4096 B`)
- **Ровно 1 задача на WS-сокет (без гонок, без `E0499`, без зависаний на slow-reader и без порчи TLS-потока):**
  - **Путь A (`fastwebsockets = { version = "0.10", features = ["upgrade", "unstable-split"] }`):** `let (resp, fut) = fastwebsockets::upgrade::upgrade(&mut req)?;` → внутри задачи `let mut ws = tokio::time::timeout(Duration::from_secs(5), fut).await??;` → настройки на `ws` **до** split: **`ws.set_auto_pong(false)`**, **`ws.set_auto_close(false)`**, **`ws.set_max_message_size(4096)`**, **`ws.set_writev(false)`** → `let (mut ws_read, mut ws_write) = ws.split(tokio::io::split);`.
  - **Двойной цикл (чистый borrow-checker без `E0499`):** внешний `loop` создаёт `let read_fut = ws_read.read_frame(&mut noop_send); tokio::pin!(read_fut);`; внутренний `loop` крутит `tokio::select!` между `&mut read_fut`, `rx.recv()`, `close_notify.notified()` и `idle_timer`, делая `break` во внешний цикл **только** когда `read_fut` завершился.
  - **Cancel-safe хелпер `write_frame_checked(&mut ws_write, frame, &close_notify, &close_code) -> WriteOutcome { Written, CloseRequested, HardDrop }` (для КАЖДОЙ записи, включая шаг 3 `Welcome + inline_frames`!):**
    1. Перед началом записи проверять `if close_code.load(Ordering::Acquire) != 0 { return CloseRequested; }` (исключает потерю permit `Notify::notify_one()` и пропускает хвост `inline_frames`).
    2. Пинить объединённый async-блок **`write_fut = async { ws_write.write_frame(frame).await?; ws_write.flush().await }`** (`fastwebsockets 0.10` `WriteHalf::write_frame` вызывает только `write_all` без `flush()`, а `tokio_rustls::TlsStream::poll_write` при транзитном `Poll::Pending` может буферизовать шифротекст до `poll_flush()`, подвешивая одиночные `Welcome`/`Ack`/`Pong`/`LiveMsg`!) и `write_deadline = sleep(5 s)` в `tokio::select!`:
       - `res = &mut write_fut` → `Ok(())` ⇒ `Written`, `Err(_)` ⇒ `HardDrop`;
       - `_ = &mut write_deadline` (`5 с`) ⇒ **`HardDrop`** (немедленный drop TCP **БЕЗ** вызова `send_close_with_timeout`, т.к. `write_frame`/`flush` не cancel-safe!);
       - `_ = close_notify.notified()` → **НЕ** дропать `write_fut` мгновенно! Дать **`500 ms` grace-окно** (`tokio::time::timeout(500 ms, &mut write_fut)`): при `Ok(Ok(()))` (живой клиент дописывает за `< 1 мс`) вернуть **`CloseRequested`** → немедленный `break` и `send_close_with_timeout` на **чистой границе кадра** (0 порчи потока, 0 `4409` ping-pong шторма!); при истечении `500 ms` или I/O-ошибке на записи/`flush()` ⇒ **`HardDrop`** (немедленный drop TCP без `Frame::close`, `SessionGuard::drop` освобождает ресурсы).
  - Немедленный отказ `4400` на `OpCode::Text`, `OpCode::Continuation` и `fin == false`; ручной rate-limit RFC 6455 control `Ping (0x9)` (`<= 1 / 5s`, иначе `4429`).
- **Заголовок Binary Frame:** `Byte 0 = [ version: 2b (0b01) | opcode: 6b (0x01..0x3F) ]`.
- **Лимиты:** `MAX_WS_FRAME_BYTES = 4096`, `MAX_WS_MESSAGE_BYTES = 4096`, `MAX_CHAT_BODY_CHARS = 280` **И** `MAX_CHAT_BODY_BYTES = 1024`, `MAX_SIGNAL_PAYLOAD_BYTES = 512`, `MAX_CALLSIGN_CHARS = 24` (`2..=24` scalar values) / `96 B`, `MAX_LOCATION_CHARS = 48` / `192 B`.
- **`sanitize.rs`:** запрет control chars, Bidi overrides (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E/F`, `U+061C`), zero-width (`U+200B..=U+200D`, `U+FEFF`), `<= 2` combining marks подряд, `!trimmed_after_strip.is_empty()` (для `body`/`callsign`; `location` может быть пустой). URL-фильтр (`<= 1` URL): строгий матчер `http:// | https:// | www. | t.me/ | discord.gg/`.

### 2.3 Все 10 WS опкодов (`0x01..0x0A`)

| Opcode | Напр. | Фрейм | Поля (на проводе: `+1 B` заголовок) | Назначение |
|---|---|---|---|---|
| `0x01` | C → S | `Hello` | `(proto_v: u8, token: [u8; 34], callsign: String, edition: u8, in_game: bool, allow_invites: bool, location: String, channel_id: u16, last_applied_seq: u64)` | Первый обязательный фрейм после Upgrade (`5 с`); `location` строго `""` или `<= 48` chars (opt-in) |
| `0x02` | S → C | `Welcome` | `(session_id: u64, peer_id: u64, server_epoch: u64, server_ts_ms: u64, head_seq: u64, earliest_seq: u64, inline_count: u8, online_total: u32, in_game_total: u32, heartbeat_s: u16, refreshed_token: Option<[u8; 34]>)` | `~80–115 B`. Бесшовно обновляет токен без REST-роута! При `last_applied_seq > head_seq` или `head_seq.saturating_sub(last_applied_seq) > 16` строго **`inline_count = 0`**! |
| `0x03` | C → S | `SendMsg` | `(channel_id: u16, client_msg_id: u64, body: String)` | Идемпотентная отправка (`client_msg_id` = CSPRNG non-zero `u64`, каналы `0..=2`) |
| `0x04` | S → C | `Ack` | `(ack_kind: u8 /* 0=Chat, 1=Signal, 2=Activity */, ref_id: u64, seq: u64, ts_ms: u64, status: u8)` | Приватный ACK (`0=Ok/Delivered, 1=Dedup, 2=RateLimited, 3=Rejected/Offline`). Мягкие отказы шлют `Ack(3)`, НЕ `4400`! |
| `0x05` | S → C | `LiveMsg` | `(channel_id: u16, seq: u64, author_id: u64, callsign: String, edition: u8, ts_ms: u64, body: String)` | Broadcast `Arc<Bytes>` (`<= 1500 B`) |
| `0x06` | C → S | `SetActivity` | `(req_id: u64, callsign: String, edition: u8, in_game: bool, allow_invites: bool, location: String, active_channel_id: u16)` | Серверный лимит `burst 2, 1/3s`, отвечает `Ack(ack_kind=2)`; также переключает активный канал без переподключения! |
| `0x07` | S → C | `Drain` | `(reconnect_min_ms: u32, reconnect_max_ms: u32)` | Управляемый джиттер (по умолчанию **`500..10_000 ms`** — вмещает `24..32` клиентов за одним CGNAT в `new_conn_rate_per_ip`) при плановом `SIGTERM`; шлётся нативно из пути `Close(1001)` мимо `mpsc(32)` |
| `0x08` | C → S | `Ping` | `(nonce: u32)` (`5 B` на проводе, строго `C → S`) | Серверный лимит `<= 1 / 5s` (иначе `4429`) |
| `0x09` | S → C | `Pong` | `(nonce: u32, online_total: u32, in_game_total: u32)` (`13 B` на проводе, строго `S → C`) | Ответ на `Ping` + свежие счётчики онлайна для шапки лаунчера |
| `0x0A` | C → S / S → C | `SignalSend` / `SignalDeliver` | **C→S `SignalSend`:** `(signal_id: u64, target_peer_id: u64, kind: u8 /* 1=PartyInvite, 2=Wave */, payload: Bytes)`<br>**S→C `SignalDeliver`:** `(signal_id: u64, from_peer_id: u64, from_callsign: String, from_edition: u8, kind: u8, payload: Bytes, ts_ms: u64)` | Серверные лимиты: `PartyInvite`/`Wave` (`burst 2, 1/10s`) + per-`(sender, target)` cooldown `10 с`. Запрещён `self-signal`. **При полном `mpsc(32)` у жертвы — НИКОГДА не кикать жертву `4408`, а дропать сигнал и слать отправителю `Ack(ack_kind=1, status=RateLimited)`!** |

### 2.4 WS Close Codes (`1001`, `4400..4429`) и приоритетный `send_close_with_timeout`
На **чистой границе кадра** (и **НИКОГДА** после `HardDrop` / оборванного `write_frame`!) сервер вызывает `send_close_with_timeout(code, reason)` в едином бюджете `500 ms`: при `code == 1001` сначала пишет `Frame::binary(Drain(min_ms, max_ms))`, затем `Frame::close(1001, b"drain")` + `ws_write.flush()`; для остальных кодов — `Frame::close(code, reason)` + `ws_write.flush()`.
- `1001 GoingAway (Drain)` (клиент ждёт `rand(drain.min_ms..=drain.max_ms)` или fallback Full Jitter `500..10_000 ms` и переподключается), `4400 BadProtocol`, `4401 TokenExpired`, `4403 TokenRevoked` (СТОП), `4408 SlowConsumer` (Full Jitter), `4409 ReplacedByNewSession` (СТОП + ручной reconnect), `4426 UnsupportedProtoVersion` (СТОП), `4429 RateLimited` (`attempt >= 3`).

---

## 3. Блок 2 — `MoLo Core Server` (1 бинарник, строго 4 файла: `main.rs`, `edge.rs`, `hub.rs`, `vault.rs`)

### 3.1 2A. Edge & Shield (`edge.rs`)
- **Глобальный счётчик всех TCP-сокетов (`MOLO_MAX_CONNS = 8 000`):** учитывает HTTP + WS; при превышении `503 Retry-After`.
- **Dual-Stack `to_canonical()` & CGNAT-лимиты:**
  - **ВСЕГДА** вызывать `peer_ip.to_canonical()` перед извлечением префикса.
  - По умолчанию `remote_ip` = строго `peer_addr()` (`X-Forwarded-For` только при явном `MOLO_TRUSTED_PROXY_CIDR`).
  - `Semaphore(256)` handshakes, таймауты `5 с` (TLS / HTTP headers / HTTP body / Upgrade / `Hello`), idle `90 с`.
  - `max_established_per_ip = 24..32` (обход для `4409`-замены разрешён **ТОЛЬКО** при совпадении пары **`(peer_id, canonical_ip)`**!), `new_conn_rate_per_ip` (`burst 12, refill 2/s`).
  - `POST /v1/token`: `burst 12, refill 1 / 60s` на IPv4 `/32` + PoW `Semaphore(4)` + адаптивный `MOLO_POW_BITS` (`18 → 20 → 22`, сверка строго по `challenge.difficulty`) + ring-evicting per-second `used_challenges` с `checked_sub`.
  - **Персистентные баны:** `revocation_set` (`peer_id`) и короткие баны подсети `/24` IPv4 (`/48` IPv6, TTL `1–24 ч`) хранятся в SQLite `vault.rs`, проверяются на **всех** 4 REST-роутах + WS `Hello`, а при отзыве `peer_id` сервер немедленно кикает его живую сессию кодом `4403 TokenRevoked` через `close_notify`.

### 3.2 2B. Realtime Hub (`hub.rs`)
- **Строгая глобальная иерархия локов (0 deadlock, 0 `.await` под локом!):**
  - Вложенность разрешена **СТРОГО в одном направлении:** `broadcast_lock` → `ChannelCore` → одиночный `shards[i]`.
  - `PeerRegistry` и `ip_counts` **НИКОГДА** не захватываются внутри `broadcast_lock` (и наоборот).
- **Атомарный `Subscribe` под `broadcast_lock` (0 дыр, 0 дублей):**
  1. Под `broadcast_lock` атомарно: вставить `(session_id, active_channel_id, tx)` в `shards[sid & 15]` + снять `(head_seq, earliest_seq, inline_frames[0..=16])` из `ChannelCore[channel_id]` → сразу отпустить `broadcast_lock`.
  2. Сразу после регистрации сессии в `PeerRegistry` повторно проверить `revocation_set` (закрывает микро-окно отзыва между `Hello` и вставкой в `PeerRegistry`: при попадании выставить `Priority-CAS(4403) + close_notify`), затем проверить `close_code.load(Acquire) != 0` — если уже вытеснили/отозвали, сразу `send_close_with_timeout` и выход.
  3. Записать `Welcome` + `inline_frames` через `write_frame_checked` до входа в основной `select!` (`CloseRequested` → немедленный `break` + `send_close_with_timeout`; `HardDrop` → немедленный drop TCP).
  4. В основном цикле при чтении `LiveMsg` из `mpsc(32)` пропускать кадры текущего канала с `seq <= snapshot_head_seq`.
- **Priority-CAS `close_code: Arc<AtomicU16>` + `close_notify: Arc<Notify>` + `drain_range: AtomicU64`:**
  - Приоритет кодов: **`4403 (TokenRevoked) > 4409 (ReplacedByNewSession) > 4408 (SlowConsumer) > 4429 (RateLimited) > 4400 (BadProtocol) > 1001 (GoingAway/Drain)`**. Обновление **ТОЛЬКО** через CAS-цикл строго **до** `close_notify.notify_one()`.
  - **Нативный `Drain` мимо `mpsc(32)`:** `Hub` хранит `drain_range: AtomicU64` (по умолчанию `500..10_000 ms`). При `SIGTERM` выставляется `Priority-CAS(1001) + close_notify.notify_one()` всем сессиям (0 потерь при полном `mpsc(32)` и 0 гонок `close_notify` перед `Drain`!).
  - **RAII `SessionGuard`:** при `Drop` независимо (без вложенности) чистит `shards[sid & 15]`, `PeerRegistry` (только если `active.session_id == self.sid`), `ip_counts` и `active_conns`.
- **Фиксированный allowlist каналов:** `0: #мохаве-общий`, `1: #моды-и-сборки`, `2: #поиск-компании` (`MAX_CHANNELS <= 8`).
- **Порядок `SendMsg`:** валидация (`channel_id` в allowlist + `sanitize.rs`) + проверка **`!draining && !degraded_enospc`** (иначе сразу `Ack(ack_kind=0, ref_id=client_msg_id, seq=0, ts_ms=now, status=3 /* Rejected */)` — в read-only `degraded_enospc` 0 ложных `Ack(0=Ok)` и не расходуется rate-limit!) → rate-limit (`burst 5, 1/2s`) + 8B text-hash (`15 с`) + строгий URL-фильтр выполняются **только если** предварительный `dedup` не сработал; **внутри `broadcast_lock` повторно проверяется `!draining && !degraded_enospc`** и выполняется **финальная атомарная проверка+вставка `dedup[(peer_id, client_msg_id)]` (per-peer кап `<= 64` внутри `50k`)** → `ChannelCore[channel_id]` append + 16 шардов `try_send` (подписчикам канала) → `vault.try_send`.
- **`PeerRegistry` + предсобранный 5-сек `PresenceCache`:** `SignalSend` проверяет `!self`, `kind ∈ {1, 2}`, серверные лимиты, `target.is_alive()` и `target.allow_invites`, а при `TrySendError::Full` у жертвы **НЕ кикает жертву `4408`**.

### 3.3 2C. Storage Vault & Health (`vault.rs`)
- Выделенный OS-поток SQLite WAL writer (`cache_size=-4096`) + **пул 4 read-only `rusqlite::Connection`** (`query_only=ON; cache_size=-1024`) под `Semaphore(4)`. Хранит таблицы `meta`, `messages`, `revocations`, `ip_bans`.
- **Zero `seq` Reuse + простой и непробиваемый Read-Only `degraded_enospc`:**
  - `meta` хранит `server_epoch: u64` и `clean_shutdown: u8` (`0` во время работы, `1` после полного `SIGTERM`).
  - При `Full` / `ENOSPC` (`SQLITE_FULL`) на `try_send(sync_channel(1024))` или в writer-потоке → `molo_storage_dropped_total++`, **`degraded_enospc = true`**: `hub.rs` переходит в **read-only degraded режим** (`SendMsg -> Ack(0, status=3)`, RAM ring / presence / `Signal` продолжают работать), **SQLite `INSERT` останавливаются** (`GET /messages` ниже `ram_earliest_seq` отдаёт `503 Retry-After`), а **`/healthz` переходит в `503`** для алерта. После освобождения диска сервер штатно перезапускается (`systemctl restart`) по единому пути `clean_shutdown == 0` → ротация `server_epoch++`, `head_seq = db_max_seq + 10_000`, чистый resync всех клиентов! (0 живых гонок авто-выхода!)
- **Graceful `SIGTERM`:** `draining.store(true)` (стоп `accept()` + отказ `SendMsg`) → `drain_range` + `Priority-CAS(1001) + close_notify` всем сессиям + `2 с` → завершение writer-потока и всех 4 read-only запросов → `PRAGMA wal_checkpoint(TRUNCATE)` + `clean_shutdown = 1`.
- **Pruning (`<= 50 000`/канал):** возвращает новый `earliest_seq` в `hub`.
- **Localhost `127.0.0.1:9100`:** `/metrics` и `/healthz` (`200 OK` в норме, `503` при `degraded_enospc`; `systemd WatchdogSec=30`).

---

## 4. Блок 3 — `MoLo Client NetCore` (`apps/launcher/src-tauri/src/net/` + `fos.rs`)

### 4.1 3A. Transport Engine (`ws.rs`, `os_watch.rs`)
- **Единый `connect_tls_happy_eyeballs(host, port, tls_cfg)` для WS и HTTP:**
  - Корневые CA: **`rustls-platform-verifier`** (Windows CryptoAPI/SChannel), плюс **`Verifier::new_with_extra_roots(certs, provider)`** для `#[cfg(test)]` / `molo-net-loadgen` / dev-флага (без правок системного хранилища Windows и без `danger_accept_invalid_certs`!). Тестовые сертификаты для `127.0.0.1..4` генерируются с **IP SAN**.
  - Чередование v6/v4, фора `250 мс`, мгновенный переход при `WSAECONNREFUSED` (`[::1]` на Windows `localhost`), общий `ServerName` и `Resumption::in_memory_sessions(32)` между WS и HTTP (`3 с` connect / `5 с` total). Клиентский WS-writer поверх `tokio_rustls::TlsStream` всегда вызывает `flush().await` сразу после `write_frame` (исключает залипание одиночных исходящих `Hello`/`SendMsg`/`Ping`/`SignalSend` в TLS-буфере).
- **90-строчный RAII `os_watch.rs` (`windows = "0.58"` + фичи `Win32_NetworkManagement_IpHelper`, `Win32_Networking_WinSock`, `Win32_Globalization` для `fos.rs`, `Win32_Graphics_Gdi` (`MonitorFromWindow`) и `Win32_UI_WindowsAndMessaging` (`GetWindowRect`, `IsIconic`, `IsWindowVisible`, `GetForegroundWindow`) для `UiGate::is_occluded_by_game_window`):**
  - Отдельный `Arc::into_raw` на каждый валидный `HANDLE`, обёрнутый в `struct SendHandle(HANDLE)` (`unsafe impl Send`). При ошибке второй регистрации (`NotifyIpInterfaceChange`) немедленно откатывает первый handle (`CancelMibChangeNotify2` + `Arc::from_raw`) и освобождает второй `Arc::from_raw`.
  - Внутри `extern "system"` callback — обязательный **`std::panic::catch_unwind`** (запрет unwind через FFI!).
  - В `Drop` (строго вне callback и без удержанных локов!): сначала `CancelMibChangeNotify2(h)`, затем `Arc::from_raw(ptr)`.
- **Sleep-Jump & Adaptive Probe (`actor.rs`):** `clock_offset_ms: i64` (`RTT/2`), sleep-jump `i128` (`> 15 с`), адаптивный probe дедлайн **`max(1500 мс, 3 * ewma_rtt)`**, Full Jitter (`>= 10 с` стабильности), keepalive `35 ± 5 с` от `last_rx` + `10 с` Pong timeout.

### 4.2 3B. Local-First Engine (`actor.rs`, `state.rs`, `ui_gate.rs`, `fos.rs`)
- **Single-Instance + `config_mu` + `ExitRequested`:** `tauri-plugin-single-instance` первым в `lib.rs` (sync callback читает lock-free `in_game: Arc<AtomicBool>`, не крадёт фокус при `in_game`), `config_mu: std::sync::Mutex<()>`, `RunEvent::ExitRequested` с 3-состоянием `AtomicU8` (`Running/CleaningUp/ReadyToExit`) + `2 с` hard timeout на чистый shutdown.
- **URL-scoped `net-cache.json` & `net-session.json` + `Debug([REDACTED])`:** дефолт `server_url: None`; при `Welcome.refreshed_token = Some(tok)` атомарно сохраняет свежий `34 B` токен в `net-session.json` без единого HTTP-запроса.
- **Optimistic Send, `OUTBOX` & Epoch/Gap Resync:** `client_msg_id` = `CSPRNG non-zero u64`, `OUTBOX` привязан к `(server_url, server_epoch, channel_id)`, `OUTBOX_MAX_AGE_MS = 120s`; при `Ack(Ok|Dedup, seq=X)` слияние по `seq=X` без дубля. При **`welcome.server_epoch != local_server_epoch`**: обновить `local_server_epoch = welcome.server_epoch`, перевести висящие `OUTBOX`-сообщения в `Failed (Повторить вручную)` с явной подсказкой, **сдвинуть `last_applied_seq = welcome.head_seq`**, вставить `Gap`-разделитель если локальный кэш был не пуст, и (если кэш пуст/отстал) догрузить свежий `?limit=50` со слиянием строго по `seq` без дублей.
- **Catchup + `pending_live(64)` overflow recovery** (макс. 3 раунда → свежий хвост + `Gap`; при **любом** ответе `GET /messages?after=X` с `gap_dropped == true`, включая `items: []`, **всегда** сдвигать **`last_applied_seq = last_applied_seq.max(resp.head_seq)`**, чтобы 0 циклов `gap_dropped`!).
- **`Signal` защита:** `allow_invites: bool`, `ignore_list` (`max 256` в `config.json`), `MAX_PENDING_INVITES = 5`, per-sender cooldown `30 с`.
- **Единый `UiGate` (единственный путь `app.emit` для `net:*` И `bridge:*`!) с `state_rev: u64` + `server_epoch: u64`:**
  - `Hidden` при `is_minimized || !is_visible || (in_game && !is_focused && is_occluded_by_game_window)` → **`0` `app.emit`/с**.
  - На **2-м мониторе** или рядом с оконным FNV (`!is_occluded_by_game_window`) → **`VisibleUnfocused`** (коалесцированный батч `500 мс`, `0` кражи фокуса!).
  - При выходе `Hidden -> VisibleUnfocused/Focused` UI **принудительно** запрашивает оба снапшота (`get_bridge_state()` + `net_sync_state()` с `state_rev`), а события, пришедшие во время in-flight запроса, буферизуются и применяются при `ev.state_rev > snap.state_rev`.
  - `share_game_activity = false` маскирует `in_game = false` и `location = ""` прямо в Rust `actor.rs`.
- **Opt-in `fos.rs`:** `std::fs::File::open` (`FILE_SHARE_READ | WRITE | DELETE`), `<= 4096 B`, `500 мс` debounce, кодировка через `GetUserDefaultUILanguage()` + ручной выбор; при `share_save_location = true` передаёт очищенную локацию (`<= 48` chars) в `SetActivity.location`.

### 4.3 3C. Thin UI Surface (`apps/launcher/src/`)
- **CSP (`tauri.conf.json`, проверить в `VERIFIED_NO_CFG_DEV` релизе `tauri 2.13.1`):**
  `"default-src 'self'; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:"`
- Удалить `useSocialPreview.ts` → заменить на `useSocial.ts`; разбить `api/tauri.ts` → `api/{types,game,social,index}.ts` и `styles/theme.css` → `styles/{tokens,layout,social}.css`.
- Обновлённый `useMoLoBridge.ts` (merge по `state_rev`, убрать `receivedLiveEvent` гонку), виртуализация `GlobalChatDock` (3 канала `#мохаве-общий`, `#моды-и-сборки`, `#поиск-компании`, `chars <= 280 && bytes <= 1024`) & `CompanionsView` (`[...val].length <= 24`, отображение opt-in локации), бейдж **`● X в сети · Y в Мохаве`** в `TitleBar.tsx`, безфокусный тост приглашения/«Wave», тумблер «Автономный режим» + диалог `ReadOnly Fallout.ini`.

---

## 5. Блок 4 — План реализации и Proving Ground (6 фаз, строгий TDD)

### Фаза 0 — Блок 1 + Рефакторинг `v0.2` + Pre-`v0.3` FNV Hardening
- **0A (Протокол + Инфра):** `shared/schemas/net-v1.md`, self-contained `shared/molo-net-proto` (`34 B` token + Base64URL, 10 WS опкодов с `Welcome.refreshed_token` и `location`, 4 REST DTO, `sanitize.rs`, строгий URL-фильтр), `services/Cargo.toml`, удалить `tools/build-v01.ps1` и расширить **`tools/build.ps1`** флагом `-WithNet` / `-All` (VS18 `CMAKE` + `AWS_LC_SYS_PREBUILT_NASM=1`).
- **0B (Разделение свалко-файлов + стыки `v0.2` с живым FNV):**
  - Разделить `commands.rs` (638 стр.) → `state.rs` + `commands/{mod,game,config,social}.rs`; разбить `api/tauri.ts` и `styles/theme.css`.
  - `ini.rs` (`is_readonly` + явное снятие для save **и** restore + полный откат `Fallout.ini` и `ReadOnly` при ошибке `FalloutPrefs.ini` + `fDefaultFOV`/`bFull Screen`/запрет обрубка для обоих INI/BOM/регистр/валидация backup ID), `plugins.rs` (индекс только по файлам `Data\`), `config.rs` (`#[serde(default)]` + `validate_callsign`), `lib.rs` (`tauri-plugin-single-instance` первым с lock-free `in_game: Arc<AtomicBool>` без кражи фокуса + `std::sync::Mutex` `config_mu` + 3-состояние `AtomicU8 (Running/CleaningUp/ReadyToExit)` с `2 с` hard timeout в `ExitRequested`), `CompanionsView.tsx` (Unicode scalar counter).

### Фаза 1 — Блок 2B + 2C: `hub.rs` & `vault.rs` (`services/molo-chat-server`)
- Строгая иерархия `broadcast_lock -> ChannelCore -> shards[i]`, 3 канала (`0..=2`), атомарный `Subscribe` + повторная проверка `revocation_set` сразу после вставки в `PeerRegistry`, RAII `SessionGuard`, Priority-CAS `close_code` (`4403 > 4409 > 4408 > 4429 > 4400 > 1001`), read-only `degraded_enospc` (`SendMsg → Ack(0, status=3)`), повторная проверка `!draining && !degraded_enospc` и финальный `dedup` (per-peer `64`) внутри `broadcast_lock`, серверные лимиты на `SignalSend` (`PartyInvite`/`Wave`) / `SetActivity` / `Ping (0x08)` (**`SignalDeliver` никогда не кикает жертву `4408`**!), нативный `Drain(500..10_000ms)` через `drain_range` + `Priority-CAS(1001)` мимо `mpsc(32)`, предсобранный 5-сек `PresenceCache` (с `location`); SQLite WAL OS writer + пул 4 read-only `Connection` (`Semaphore(4)`) + персистентные `revocations`/`ip_bans` + `clean_shutdown=0` ротация `server_epoch` + `earliest_seq` sync + `127.0.0.1:9100` (`/metrics`, `/healthz` `200`/`503`).
- **Тесты:** `SessionGuard` при панике, `size_of_val(&conn_future) <= 4096`, атомарный `Subscribe` + упорядоченный `Broadcast` по 3 каналам (0 дыр/дублей, замер p99 `broadcast_lock`), пост-`PeerRegistry` `revocation_set` race → `4403`, Priority-CAS (`4403`/`4409` не затираются `4408`/`1001`), спам `SignalSend` на жертву не вызывает `4408`, read-only `degraded_enospc` (`SendMsg → Ack(0, status=3)`, `/healthz → 503`), рестарт с `clean_shutdown=0` (`server_epoch++`, `head_seq += 10_000`), персистентность банов через рестарт.

### Фаза 2 — Блок 2A: `edge.rs` (TLS 1.3 + `accept_with` + `mtime` CertSwap + 4 REST + 1-Task Cancel-Safe WS + HMAC Auth)
- `TlsAcceptor::accept_with` (`set_buffer_limit(8192)`), `ArcSwap<CertifiedKey>` (`mtime` каждые `10 мин` + `#[cfg(unix)] SIGHUP`), `hyper` 1.x (`.timer(TokioTimer::new())`, `.header_read_timeout(5s)`, `.keep_alive(false)`, `.serve_connection(io, svc).with_upgrades()`, `timeout(5s, Limited(1024))`), 1-task cancel-safe `fastwebsockets = { version = "0.10", features = ["upgrade", "unstable-split"] }` Путь A (`upgrade::upgrade` → `ws.set_*` → `ws.split(tokio::io::split)`, двойной цикл `pin!(read_fut)`, `write_frame_checked` с **`ws_write.write_frame(frame).await?; ws_write.flush().await`** поверх `tokio_rustls::TlsStream`, `5 s` write-timeout + `500 ms` grace при `close_notify` → чистый `Frame::close`/`Drain+1001` vs `HardDrop`, отказ на `Text`/`Continuation`/`fin=false`), `MOLO_MAX_CONNS = 8 000` (HTTP+WS), `to_canonical()` + `4409` IP-обход только для `(peer_id, canonical_ip)`, `34 B` HMAC (`4 kid`, `verify_slice`, авто-рефреш внутри `Welcome` при `< 7d`), `GET /messages?after=X` строго `seq > after` (`items: []` + `head_seq`), PoW с `CHALLENGE_TTL_SEC=60` / `18..=24` / domain-separated `"molo-pow-v1:"` под `Semaphore(4)`.
- **Тесты:** cancel-safe WS под flood read+write, мгновенный `flush()` одиночного `Ack`/`Pong` поверх `tokio_rustls::TlsStream`, `write_frame_checked` `5 s` timeout и `500 ms` grace на `Welcome + inline` (0 порчи потока, чистый `4409` close, `HardDrop` без `Frame::close`), `Drain+Close(1001)` при полном `mpsc(32)`, control-Ping flood → `4429`, `::ffff:1.2.3.4` `to_canonical()`, авто-рефреш токена в `Welcome` (сохранение `peer_id`, отказ забаненному), `CHALLENGE_TTL_SEC=60` / `18..=24` / `"molo-pow-v1:"`, `GET /messages?after=X` с `max_available_seq <= after` → `items: []`, горячая смена TLS-файла по `mtime` на Windows 11 без разрыва WS, `MOLO_MAX_CONNS → 503`, `HandshakeKind::Resumed`, Slowloris headers + body `<= 5 с`, `GET /messages` `503` в `degraded_enospc`.

### Фаза 3 — Блок 3A + 3B: `apps/launcher/src-tauri/src/net/` + `fos.rs`
- Общий `connect_tls_happy_eyeballs` (`rustls-platform-verifier` + `new_with_extra_roots`, IP SAN, instant `[::1]` fallback, общий PSK cache WS+HTTP, обязательный `flush().await`), 90-строчный `os_watch.rs` (2 `Arc`, rollback, `catch_unwind`), `clock_offset_ms: i64`, sleep-jump `i128` + `max(1500ms, 3*ewma_rtt)` probe, `net-cache.json` + `net-session.json` (URL-scoped, `Debug([REDACTED])`, сохранение `Welcome.refreshed_token`), CSPRNG `OUTBOX` + epoch-reset UX, `Signal` (`PartyInvite`/`Wave`, `ignore_list(256)`, `MAX_PENDING_INVITES(5)`, `30s` cooldown), opt-in `fos.rs` (`FILE_SHARE_DELETE`, `GetUserDefaultUILanguage`, проброс `location <= 48` в `SetActivity` при включённом тумблере).
- **Тесты:** Happy Eyeballs `[::1]` refuse → `127.0.0.1`, sleep-jump probe, `net-cache.json` + `server_epoch` reset + `gap_dropped` с `items: []`, `OUTBOX` `Dedup` merge, `4409`/`4403`/`4401`/`Welcome.refreshed_token`, `100× create/drop OsWatcher`, `.fos` парсер (`CP1251`/`CP1250`/битые байты + конкурентное удаление файла при чтении + sanitize локации), `net_enabled = false` → `0` сокетов.

### Фаза 4 — Блок 3C: Единый `UiGate` (`net:*` + `bridge:*`), CSP и Thin UI Surface
- Разделённые `allow_focus_change = !in_game || is_focused` и единый `UiGate` (0 прямых `app.emit` в `commands/*`, `in_game && !is_focused && is_occluded_by_game_window` → `Hidden`, `VisibleUnfocused` на 2-м мониторе / рядом с оконным FNV, `state_rev`, принудительный resync `get_bridge_state` + `net_sync_state` с буферизацией `ev.state_rev > snap.state_rev`), команды `commands/social.rs`, CSP `connect-src ipc: http://ipc.localhost`, удалить `useSocialPreview.ts` → `useSocial.ts`, обновлённый `useMoLoBridge.ts`, 3 канала в `GlobalChatDock` (`chars <= 280 && bytes <= 1024`), `CompanionsView` (Unicode `<= 24` + opt-in локация), счётчик онлайна в `TitleBar.tsx`, безфокусный тост приглашения/«Wave», тумблер «Автономный режим» + диалог `ReadOnly` INI (save & restore).
- **Тесты:** Rust `UiGate` (Exclusive Fullscreen → `Hidden` `0` emit; 2-й монитор / оконный FNV → `VisibleUnfocused` `0` focus steal; resync + `ev.state_rev > snap.state_rev`), Vitest (`useSocial`, 3 канала, Optimistic Send, `Gap`, `Signal` toast, `4409`, `ReadOnly` INI), полный `tools/build.ps1 -All` (`VERIFIED_NO_CFG_DEV`).

### Фаза 5 — Блок 4: Proving Ground (`services/molo-net-loadgen` + Windows 11 + Steam PCR)
- Multi-loopback (`127.0.0.1..4` с IP SAN + `new_with_extra_roots`):
  1. `8 000–10 000` TLS+WS соединений: замер `VmRSS`, `/proc/net/sockstat` (`<= 700 МБ`) и p99 `broadcast_lock` на `1 vCPU`.
  2. Шторм `SIGTERM` (`Drain(500..10_000ms)`) и `SIGKILL` (`clean_shutdown=0` → `server_epoch` rotation) — `0` дыр, `0` дублей, `0` OOM.
  3. `50` медленных клиентов → `4408`; `SignalSend` DoS на жертву → жертва жива, атакующий получает `Ack(RateLimited)`; горячая подмена TLS-файла под нагрузкой.
  4. Живая проверка Windows 11 + Steam FNV PCR: смена сети (`< 400 мс`), `bPlayAudioInBackground` на `1.4.0.525`, `.fos` read-only чтение на `D:\Документы\My Games\FalloutNV\Saves\` + отображение локации в «Сообщниках», `live_pcr_smoke` (`601/601` файлов игры не тронуты!).

### Фаза 6 — Деплой Debian 12, документация и финальное ревью
- `99-molo-net.conf`, `molo-chat-server.service` (`WatchdogSec=30`, `LimitNOFILE=65536`, `MemoryMax=850M`), ACME `ECDSA P-256` с `SIGHUP` / `mtime`, обновление `docs/HANDOFF.md` и `GEMINI.md`, финальное whole-branch ревью на `pro`.

---

## 6. Журнал итеративного точения топором (Axe-Audit Log) и эволюция `v9`

- **Round 1 (`pro`, FNV Reality + `v3.1`):** `CRITICAL=10, IMPORTANT=11, MINOR=8` — **все закрыты в `v4`**.
- **Round 2 (`pro`, `v4`):** `CRITICAL=4, IMPORTANT=8, MINOR=6` — **все закрыты в `v5`**.
- **Round 3 (`pro`, `v5`):** `CRITICAL=3, IMPORTANT=5, MINOR=6` — **все закрыты в `v6`**.
- **Round 4 (`pro`, `v6`):** `CRITICAL=1, IMPORTANT=2, MINOR=3` — **все закрыты в `v7`**.
- **Round 5 (`pro`, `v7`):** `CRITICAL=0, IMPORTANT=1, MINOR=3` — **все закрыты в `v8`**.
- **Round 6 (`pro`, `v8`):** **`CRITICAL=0, IMPORTANT=0, MINOR=3`** — конвергенция достигнута.
- **Консолидация `v9` (Apple-ужатие + Живая Мохаве + Рефакторинг `v0.2 → v0.3`):** вырезаны `POST /v1/token/refresh` (влит в WS `Welcome`), `POST /reload-tls` + админ-токен (один `mtime` поллер `10 мин` + `SIGHUP`), сложный live-`ENOSPC` auto-recovery (чистый `ReadOnly` + `503 /healthz` + `systemctl restart`), `CoopSignal` до `v0.4`, `tools/build-v01.ps1` и отдельный `tools/build-net.ps1`; добавлены opt-in локация `.fos` в «Сообщники», 3 встроенных канала, счётчик онлайна в шапке и план разделения `commands.rs` / `api/tauri.ts` / `theme.css`.

---

## 7. Следующий архитектурный слой (отдельная спека): Системные мосты `MoLo ↔ FNV`

Над текущим базовым Named Pipe (`ipc-v1`, `CoreHello`/`Heartbeat`/`Ping`/`LogEvent`) и SEH-изолированным `ModuleHost` планируется отдельная дизайн-спека **MoLo System Bridges & Capability API** — системные мосты между лаунчером, файлами игрока (дерево сохранений, VFS) и движком `FalloutNV.exe` (для будущих фич: автосейв при выходе, ветвление сейвов, фиксы квестов/веса/перевода, озвучка/анимации/машинки, и пользовательские плагины). В `v0.3` не смешивается с неткодом — проектируется отдельно до старта `v0.4`.
