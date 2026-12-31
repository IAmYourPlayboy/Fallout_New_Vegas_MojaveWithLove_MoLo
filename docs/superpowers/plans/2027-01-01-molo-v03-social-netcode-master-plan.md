# `#MojaveWithLove` (`MoLo`) `v0.3` — Мастер-план неткода v3.1 (Telegram-Grade Надёжность + Apple-Style 4 Блока)

> **Дата:** 2027-01-01
> **Статус:** **v3.1 — Финальный прогон-лабиринт (360° аудит стыков) пройден, готов к Фазам 0–6**
> **База кодовой ветки:** `MoLo v0.2` (`feat/v0.2-launcher-suite` → `main`), оффлайн-UI развязан через `src/hooks/useSocialPreview.ts`, `src/views/CompanionsView.tsx`, `src/components/GlobalChatDock.tsx` и `src/styles/theme.css`.

---

## 0. Философия v3: стальная безотказность без раздувания багов

1. **Убиваем классы багов конструкцией (из v2):** вырезаны stateful push-дельты ростера (`page_rev`, `overflow`, per-socket фильтры), лишние пути догона истории (`SyncFrom`, тяжёлый `GapReset`), асимметричный Ed25519 для self-issued токенов и размазанный Win32 `unsafe`.
2. **Объединяем систему в 4 монолитных Apple-style блока (Silos):** как подсистемы на одном кристалле Apple Silicon — никакого зоопарка микросервисов и 20 мелких менеджеров; на сервере 1 статический бинарник из 3 вертикальных блоков (`edge.rs` → `hub.rs` → `vault.rs`), на клиенте 3 чистых слоя (`Transport` → `Local-First` → `Thin UI`).
3. **Добавляем только хирургические «телеграмовские» примитивы надёжности** (по 15–35 изолированных строк каждый, 0 раздувания стейта):
   - **`SessionGuard` (RAII на `Drop`)** — 0 утечек сессий, призраков в «Сообщниках» и счётчиков IP даже при панике.
   - **RFC 8305 Happy Eyeballs v2** (гонка IPv6 + IPv4 с форой `250 мс`) + общий `TLS 1.3` PSK cache между WS и HTTP — убивает 21-секундные зависания на кривом IPv6.
   - **Windows Sleep/Hibernate wall-clock jump detector** (`|SystemTime_delta - Instant_delta| > 15s` → немедленный `800 ms Ping` probe) — мгновенное оживание после сна ПК.
   - **Zero-downtime `SIGHUP` hot-reload TLS-сертификатов (`ArcSwap<CertifiedKey>`)** + **`MOLO_MAX_CONNS` circuit breaker (`503`)** + **`/healthz` watchdog** — 100% uptime без разрыва 10 000 игроков и защита от Linux OOM-killer.
   - **Local-First `0 мс` старт (`net-cache.json`) + `0 мс` Optimistic Send** — как TDLib: открыл лаунчер — чат уже на экране; нажал Enter — сообщение уже в ленте.
   - **Эфемерный 1-RTT `Signal` (`0x0A`, 0 БД, 0 стейта на сервере)** — рельсы для мгновенных приглашений в группу и будущего коопа («игра вместе») без ломки протокола.

### 0.1 Что осознанно НЕ добавили (защита от расплода багов)
- **Никакой E2E-криптографии (Double Ratchet / Signal Protocol):** для публичного чата и игровых инвайтов это источник постоянных багов рассинхрона ключей.
- **Никакого UDP / WebRTC / STUN / P2P-транспорта внутри `v0.3`:** в `v0.3` закладывается только чистый 1-RTT `Signal` (`kind = 4 CoopSignal`), поверх которого позже подключится транспорт коопа отдельным майлстоуном.
- **Никаких Redis / Postgres / мульти-нодовых кластеров:** один монолитный Rust-бинарник на `1 vCPU / 1 GB RAM` держит `10 000+` онлайн без единой проблемы distributed consensus.

### 0.2 Ненарушимые правила (`GEMINI.md`) и жёсткие SLO
- **ZERO Bethesda Assets** (`tools/verify-legal.ps1`), **ZERO записей в папку игры**, **ZERO Steam Auth / `steam_appid.txt`**, равная поддержка `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic` и 0-DLC сборок.
- **Zero-ms Offline Fallback:** при `net_enabled = false`, пустом URL или мёртвом сервере/DNS — `0` сокетов, `0` DNS, запуск FNV за `0 мс` сетевых ожиданий.

| Метрика | Жёсткий порог (Hard Gate) |
|---|---|
| Открытие UI / отправка сообщения (Optimistic Local-First) | **`0 мс`** (кэш 100 сообщений + мгновенный «часики» → «галочка») |
| Реконнект после обрыва / смены Wi-Fi / сна Windows | **`< 200–400 мс` (p95)** (`0` лишних RTT при `<= 16` пропущенных) |
| Доставка приглашений / `Signal` онлайн-игроку | **`1 RTT` (~30–60 мс)** |
| Целостность ленты чата | **`0` дыр, `0` дублей** |
| Клиентская RAM / CPU в фоне во время игры в FNV (`Hidden`) | **`<= 2 МБ` RAM, `< 0.1%` CPU, `0` `app.emit`/с** |
| Размер future одной WS-задачи (`conn`) | **`<= 4096 Б`** (unit-тест `std::mem::size_of_val`) |
| Ёмкость 1 VPS (`1 vCPU / 1 GB RAM`, ~\$4–6/мес) | **`5 000–10 000+` онлайн, `<= 450 МБ` user RSS + kernel `sk_buff`** |
| Шторм 10 000 клиентов (`SIGTERM`/`SIGKILL`) и ротация TLS | `0` OOM, `0` дублей, **`0` разрывов при `SIGHUP` смене TLS-сертификата** |

---

## 1. Архитектурная карта `MoLo Net` (4 Apple-Style Блока)

```text
╔══════════════════════════════════════════════════════════════════════════════════╗
║                   #MojaveWithLove — MoLo Net Architecture Map                    ║
╠══════════════════════════════════════════════════════════════════════════════════╣
║                                                                                  ║
║   [ БЛОК 1: WIRE CONTRACT ]  shared/molo-net-proto  (#![forbid(unsafe_code)])    ║
║   Единственный источник правды: 10 WS опкодов + 4 REST DTO + Close Codes +       ║
║   Bidi/Control Sanitizer. Общий для Сервера, Клиента и Стресс-стенда.            ║
║          ▲                                                       ▲               ║
║          │ (WSS TLS 1.3 / TCP 443 / Happy Eyeballs v2)           │               ║
║          ▼                                                       ▼               ║
║  ┌──────────────────────────────────────┐   ┌──────────────────────────────────┐ ║
║  │  [ БЛОК 2: MoLo Core Server ]        │   │  [ БЛОК 3: MoLo Client NetCore ] │ ║
║  │  1 статический Rust-бинарник         │   │  Встроен в apps/launcher/src-tauri│ ║
║  │  (services/molo-chat-server)         │   │  (0 внешних сокетов в WebView2!) │ ║
║  │                                      │   │                                  │ ║
║  │  ┌────────────────────────────────┐  │   │  ┌────────────────────────────┐  │ ║
║  │  │ 2A. Edge & Shield (edge.rs)    │  │   │  │ 3A. Transport Engine       │  │ ║
║  │  │  • TLS 1.3 + SIGHUP CertSwap   │  │   │  │  • Happy Eyeballs v2 (v6/4)│  │ ║
║  │  │  • hyper 1.x REST + WS Upgrade │  │   │  │  • Shared TLS 1.3 PSK Cache│  │ ║
║  │  │  • MOLO_MAX_CONNS (503 guard)  │  │   │  │  • <90-line RAII os_watch  │  │ ║
║  │  │  • PoW 18b + HMAC-SHA256 (2kid)│  │   │  │  • Sleep-jump + 800ms Probe│  │ ║
║  │  │  • Semaphore(256) + CGNAT IP   │  │   │  │  • Full Jitter + Drain     │  │ ║
║  │  └──────────────┬─────────────────┘  │   │  └─────────────┬──────────────┘  │ ║
║  │                 ▼                    │   │                ▼                 │ ║
║  │  ┌────────────────────────────────┐  │   │  ┌────────────────────────────┐  │ ║
║  │  │ 2B. Realtime Hub (hub.rs)      │  │   │  │ 3B. Local-First Engine     │  │ ║
║  │  │  • RAII SessionGuard (0 утечек)│  │   │  │  • net-cache.json (0ms UI) │  │ ║
║  │  │  • 16-Shard Broadcast (mpsc 32)│  │   │  │  • Optimistic Outbox(120s) │  │ ║
║  │  │  • Ring 1024 + <=16 Inline     │  │   │  │  • pending_live(64) merge  │  │ ║
║  │  │  • 1-RTT Signal (Invites/Coop) │  │   │  │  • Signal + ignore_list    │  │ ║
║  │  │  • PeerRegistry + 5s Snapshot  │  │   │  │  • UiGate (Hidden=0 emit)  │  │ ║
║  │  └──────────────┬─────────────────┘  │   │  └─────────────┬──────────────┘  │ ║
║  │                 ▼                    │   │                │ Tauri IPC       │ ║
║  │  ┌────────────────────────────────┐  │   │                ▼ (ipc.localhost) │ ║
║  │  │ 2C. Storage Vault (vault.rs)   │  │   │  ┌────────────────────────────┐  │ ║
║  │  │  • OS Thread SQLite WAL        │  │   │  │ 3C. Thin UI Surface        │  │ ║
║  │  │  • try_send + ENOSPC Degraded  │  │   │  │  • useSocial.ts + theme.css│  │ ║
║  │  │  • 5-min Dedup Warm-Load       │  │   │  │  • Virtualized Chat/Peers  │  │ ║
║  │  │  • Hourly 50k Pruning          │  │   │  │  • Invite Toast + Offline  │  │ ║
║  │  │  • 127.0.0.1:9100 /metrics+/hz │  │   │  └────────────────────────────┘  │ ║
║  │  └────────────────────────────────┘  │   │                                  │ ║
║  └──────────────────────────────────────┘   └──────────────────────────────────┘ ║
║                                                                                  ║
║   [ БЛОК 4: PROVING GROUND ]  services/molo-net-loadgen + live_pcr_smoke         ║
║   10k TLS+WS (127.0.0.1..4), SIGTERM/SIGKILL, 50 slow consumers, ACK-drop +      ║
║   restart dedup, Signal 1-RTT, Windows net switch, 601/601 Steam PCR intact!     ║
╚══════════════════════════════════════════════════════════════════════════════════╝
```

> **Изоляция Cargo Workspace:** `apps/launcher/src-tauri/Cargo.toml` остаётся **самостоятельным** (path-зависимость `molo-net-proto = { path = "../../../shared/molo-net-proto" }`), а сервер и стенд объединены в `services/Cargo.toml` (`members = ["../shared/molo-net-proto", "molo-chat-server", "molo-net-loadgen"]`) — пути `tools/build.ps1`, `molo-launcher.exe` и `VERIFIED_NO_CFG_DEV` остаются на 100% нетронутыми.

---

## 2. Блок 1 — Канонический Wire-протокол `MoLo Net v1` (10 WS опкодов + 4 REST роута)

### 2.1 Транспорт, REST и WS на одном `:443`
- **Протокол:** `TCP 443`, `WSS` поверх `TLS 1.3`, `ALPN: ["http/1.1"]`, `TCP_NODELAY = true`.
- **TLS 1.3 + Zero-Downtime Cert Swap:** строго `ECDSA P-256` или `Ed25519` (без `RSA`); `rustls::crypto::aws_lc_rs` + `Ticketer::new()` (авто-ротация STEK ~6 ч) + кастомный `ResolvesServerCert` на `ArcSwap<CertifiedKey>`. Единый кроссплатформенный `cert_store.reload_from_disk()` триггерится через: `#[cfg(unix)] SIGHUP`, hourly `mtime`-проверку и localhost `POST http://127.0.0.1:9100/reload-tls` — **0 разорванных соединений** и 100% компиляция/тестирование на Windows 11 и Linux!
- **4 REST-роута (`hyper` 1.x `http1`, `max_buf_size(8192)`, `MAX_HTTP_BODY_BYTES = 1024`, `MAX_HTTP_HEADERS = 24`, idle/read `5 с`):**
  1. `GET /v1/challenge` — публичный (IP rate-limited), stateless HMAC challenge `(challenge_id, ts_sec, difficulty, mac)`.
  2. `POST /v1/token` — проверка PoW + anti-replay (`body <= 1024 B`) → 40-байтный HMAC-SHA256 токен + `peer_id`.
  3. `GET /v1/channels/{id}/messages` — **требует `Authorization: Bearer <token>`** (проверка HMAC + `revocation_set` ~200 нс, `0` БД) + per-peer bucket (`burst 5, 1/2s`) + **`Semaphore(4)`** на чтение SQLite. Ровно **3 взаимоисключающих режима** (`after` + `before` вместе → `400 Bad Request`):
     - `?limit=50` (без `after`/`before`) — последние `<= 50` сообщений канала (первый вход / смена `server_epoch`);
     - `?after={seq}&limit=50` — догон `seq > after`; если `after + 1 < earliest_seq` или `head_seq - after > 50`, сразу возвращает `gap_dropped` + свежий хвост `50` сообщений;
     - `?before={seq}&limit=50` — ленивая подгрузка архива вверх (`seq < before`).
  4. `GET /v1/presence?edition={e}&in_game={b}&page={p}&limit=30` — **требует `Authorization: Bearer <token>`** + per-peer bucket (`burst 3, 1/5s`), читает закешированный `Arc<PresenceSnapshot>` (пересобирается 1 тикером раз в `5 с`), возвращает `{ total_online, in_game, page, next_page, items }`.
- **WS Upgrade (`GET /v1/ws`):** `fastwebsockets::upgrade::upgrade` + `hyper::upgrade::on(req)` → освобождает буферы `hyper` и передаёт чистый `TokioIo<TlsStream<TcpStream>>` в `fastwebsockets::WebSocket` (`set_max_message_size(4096)`, `set_auto_pong(true)`).

### 2.2 Формат фрейма, лимиты и санитайзер (`shared/molo-net-proto`)
```text
Byte 0:   [ version: 2 bits (0b01) | opcode: 6 bits (0x01..0x3F) ]
Byte 1..: MessagePack tuple payload (rmp_serde) или fixed little-endian (Ping/Pong)
```
- `MAX_WS_FRAME_BYTES = 4096`, `MAX_WS_MESSAGE_BYTES = 4096`
- `MAX_CHAT_BODY_CHARS = 280` / `MAX_CHAT_BODY_BYTES = 1024`
- `MAX_SIGNAL_PAYLOAD_BYTES = 512`, `MAX_CALLSIGN_CHARS = 24` (минимум 2) / `96 B`
- `sanitize.rs`: запрет control chars, Bidi-override (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E/F`, `U+061C`), zero-width (`U+200B..=U+200D`, `U+FEFF`), `<= 2` combining marks подряд.

### 2.3 Все 10 WS опкодов (`0x01..0x0A`)

| Opcode | Напр. | Фрейм | Поля | Назначение |
|---|---|---|---|---|
| `0x01` | C → S | `Hello` | `(proto_v: u8, token: Bytes, callsign: String, edition: u8, in_game: bool, channel_id: u16, last_applied_seq: u64)` | Первый обязательный фрейм после Upgrade (дедлайн `5 с`) |
| `0x02` | S → C | `Welcome` | `(session_id: u64, peer_id: u64, server_epoch: u64, server_ts_ms: u64, head_seq: u64, earliest_seq: u64, inline_count: u8, online_total: u32, in_game_total: u32, heartbeat_s: u16, token_refresh_recommended: bool)` | Всегда `~80 B`! `server_epoch` (из SQLite `meta`) + `server_ts_ms` (`clock_offset_ms`) + `inline_count` в `0..=16` |
| `0x03` | C → S | `SendMsg` | `(channel_id: u16, client_msg_id: u64, body: String)` | Идемпотентная отправка сообщения |
| `0x04` | S → C | `Ack` | `(ack_kind: u8 /* 0=Chat, 1=Signal */, ref_id: u64 /* client_msg_id | signal_id */, seq: u64, ts_ms: u64, status: u8)` | Единый приватный ACK (`0=Ok/Delivered, 1=Dedup, 2=RateLimited, 3=Rejected/Offline`) |
| `0x05` | S → C | `LiveMsg` | `(channel_id: u16, seq: u64, author_id: u64, callsign: String, edition: u8, ts_ms: u64, body: String)` | Broadcast `Arc<Bytes>` (`<= 1500 B`, без `client_msg_id`) |
| `0x06` | C → S | `SetActivity` | `(callsign: String, edition: u8, in_game: bool)` | Смена позывного / статуса игры (rate-limited) |
| `0x07` | S → C | `Drain` | `(reconnect_min_ms: u32, reconnect_max_ms: u32)` | Управляемый джиттер при плановом рестарте |
| `0x08` | C → S | `Ping` | `(nonce: u32)` (4B fixed, строго `C → S`) | Piggybacked keepalive + active `800 ms` probe |
| `0x09` | S → C | `Pong` | `(nonce: u32, online_total: u32, in_game_total: u32)` (12B fixed, строго `S → C`) | Ответ на `Ping` + свежие счётчики онлайна бесплатно! |
| `0x0A` | C ↔ S | `Signal` | `(signal_id: u64, target_peer_id: u64, from_peer_id: u64, from_callsign: String, from_edition: u8, kind: u8, payload: Bytes /* <=512 B */, ts_ms: u64)` | **1-RTT эфемерные приглашения и кооп-сигналинг** (0 БД, 0 стейта на сервере!) |

**Коды `Signal.kind`:**
- `1 = PartyInvite` (приглашение в группу / совместную игру)
- `2 = PartyAccept` / `3 = PartyDecline`
- `4 = CoopSignal` (зарезервировано под обмен кодом комнаты / кооп-хэндшейком в будущих версиях)
Сервер **всегда** перезаписывает `from_peer_id`, `from_callsign` и `from_edition` из аутентифицированной записи в `PeerRegistry` (тост получателя сразу показывает «Рейнджер-6 (Steam PCR) зовёт в Мохаве» за 0 доп. запросов и без возможности спуфинга!), делает 1 lookup → `try_send` в `mpsc(32)` целевого `SessionId`, и отвечает отправителю `Ack(ack_kind=1, ref_id=signal_id, status=0|2|3)`. Per-session лимит: `burst = 3, refill = 1 / 5 s`. На клиенте: настройка `allow_invites: bool` + локальный `ignore_list`.

### 2.4 WS Close Codes (`4400..4429`)
- `4400 BadProtocol` — backoff от `attempt >= 3` (макс. 3 попытки → стоп).
- `4401 TokenExpired` — перевыпустить токен через PoW (`<= 3`/час).
- `4403 TokenRevoked` — **СТОП** авто-реконнектов, показать уведомление.
- `4408 SlowConsumer` — Full Jitter реконнект + catchup.
- `4409 ReplacedByNewSession` — **СТОП** авто-реконнектов + кнопка «Переподключиться вручную» (анти-пинг-понг двух открытых лаунчеров!).
- `4426 UnsupportedProtoVersion` — **СТОП**, попросить обновить MoLo.
- `4429 RateLimited` — Full Jitter backoff начиная с `attempt >= 3`.

---

## 3. Блок 2 — `MoLo Core Server` (1 бинарник, 3 вертикальных блока)

### 3.1 2A. Edge & Shield (`edge.rs`)
- **Circuit Breaker `MOLO_MAX_CONNS` (по умолчанию `12 000`):** если лимит достигнут, новые коннекты получают быстрый `503 Service Unavailable` с `Retry-After` вместо того, чтобы вызвать Linux OOM-killer и уронить 10 000 живых игроков.
- **Анти-Slowloris, CGNAT & Anti-Spoof IP:** `Semaphore(256)` на одновременные handshakes, таймауты `5 с` (TLS / Upgrade / `Hello`), idle `90 с`; `max_established_per_ip = 24..32`, `new_conn_rate_per_ip` (`burst 12, refill 2/s`), `/v1/token` (`burst 3, refill 1/10 мин`). **Политика `remote_ip`:** по умолчанию строго `peer_addr()` сокета (чужие `X-Forwarded-For` игнорируются!); `X-Forwarded-For` учитывается **только** при явном `MOLO_TRUSTED_PROXY_CIDR`.
- **HMAC-SHA256 Auth + PoW:** challenge привязан к IP-префиксу (`/24` IPv4, `/48` IPv6), `MOLO_POW_BITS=18` + `60s` `used_challenges` anti-replay (`cap 65 536` → `409 Conflict`). Токен `40 B` (`peer_id` CSPRNG non-zero + `issued_at` + `exp` 14–30d + `kid` 0|1 + 16B HMAC-SHA256), проверка `~200 нс` только по серверным часам, `revocation_set` в RAM + SQLite `bans`.
- **Per-session buckets:** `SendMsg` (`burst 5, 1/2s` + 8B нормализованный text-hash за `15 с` + `<= 1` URL), `SetActivity` (`burst 3, 1/10s`), `Signal` (`burst 3, 1/5s`).
- **Бюджет задачи `conn`:** 1 `tokio::select!`, heap `BytesMut::with_capacity(512)` (`shrink_to(1024)`), unit-тест `size_of_val(&conn_future) <= 4096`, `rustls::ServerConnection::set_buffer_limit(Some(4096))`, `mpsc(32)` + `try_send()` + `4408 SlowConsumer`.

### 3.2 2B. Realtime Hub (`hub.rs`)
- **RAII `SessionGuard` (Correct-by-Construction):** регистрация сокета в `Hub` возвращает `SessionGuard`, который хранит `session_id`, `peer_id`, `ip_key`. При любом выходе из `conn` (нормальном, обрыве, `4408`, `4409`, даже при панике!) `Drop` гарантированно и атомарно: (1) удаляет `session_id` из `shards[sid & 15]`, (2) удаляет запись из `PeerRegistry` **только** если `active.session_id == self.sid`, (3) декрементит IP-счётчик и `active_conns`.
- **Фиксированный allowlist каналов:** в `v0.3` ровно один публичный канал `CHANNEL_GENERAL = 0` (`MAX_CHANNELS <= 8` по конфигу). Любой неизвестный `channel_id` немедленно отклоняется (`4400` / `404`) — нулевой риск OOM от перебора `u16`.
- **16 шардов подписчиков (`parking_lot::Mutex`, 0 `.await` под локом) + `ChannelCore`:** Subscribe вставляет в шард → снимает `head_seq`/`earliest_seq` + `<= 16` inline фреймов; Broadcast пишет в `ChannelCore` → обходит 16 шардов с `try_send`. Дыра и deadlock математически невозможны.
- **`PeerRegistry` + 5-сек `PresenceCache`:** дубль `PeerId` вытесняет старый `SessionId` с `4409`. Один фоновый тикер раз в `5 с` строит неизменяемый `Arc<PresenceSnapshot>` — все `GET /v1/presence` читают его без локов на сокеты.
- **1-RTT `Signal` роутер:** `PeerRegistry.get(target_peer_id)` → `shards[target_sid & 15].try_send(frame)` (~25 строк, 0 БД).

### 3.3 2C. Storage Vault & Health (`vault.rs`)
- Выделенный OS-поток SQLite WAL (`PRAGMA journal_mode=WAL; synchronous=NORMAL; cache_size=-4096; busy_timeout=5000`).
- Приём из `hub.rs` строго через **неблокирующий `try_send` (`sync_channel(1024)`)**. При `Full` / `ENOSPC`: `molo_storage_dropped_total++` + degraded in-memory mode (повтор раз в `10 с`, чат не тормозит).
- Прогрев при старте: `server_epoch` (из таблицы `meta`, создаётся CSPRNG 1 раз при инициализации БД), `MAX(seq)`, последние `1024` сообщений на канал, `bans`, и **5-минутное окно `(peer_id, client_msg_id)` в RAM `dedup`** (плановый `SIGTERM` не плодит дублей!).
- Батч-флаш раз в `1 с` или `64` сообщения; ежечасный pruning `<= 50 000` сообщений/канал (`500`/батч + `wal_checkpoint(PASSIVE)`); при `SIGTERM`: `Drain` → пауза `2 с` → flush → `wal_checkpoint(TRUNCATE)`.
- Отдельный bind **`127.0.0.1:9100`**: `/metrics` (Prometheus text), **`/healthz`** (event-loop watchdog для `systemd WatchdogSec=30`) и **`POST /reload-tls`** (кроссплатформенный триггер `cert_store.reload_from_disk()`).
- **RAM на 10 000 онлайн:** `<= 450 МБ` из `1024 МБ` (`sysctl`: `tcp_rmem/wmem = 4096 16384 65536`, `somaxconn = 4096`, `LimitNOFILE=65536`, `MemoryMax=850M`).

---

## 4. Блок 3 — `MoLo Client NetCore` (`apps/launcher/src-tauri/src/net/`)

### 4.1 3A. Transport Engine (`ws.rs`, `os_watch.rs`)
- **RFC 8305 Happy Eyeballs v2 (~35 строк в `ws.rs`):** при DNS-резолве с IPv6 + IPv4 сначала стартует IPv6; если нет `SYN-ACK` за `250 мс`, параллельно стартует IPv4 и берётся первый подключившийся (отменяя проигравшего). Навсегда убивает 21-секундные зависания на битом IPv6!
- **Общий `Arc<rustls::ClientConfig>` с `Resumption::in_memory_sessions(32)`** разделяется между WS и HTTP REST (жётские HTTP-таймауты: `3 с` connect, `5 с` total, 2 авто-ретрая для `GET /messages`).
- **90-строчный RAII `os_watch.rs`:** `NotifyRouteChange2` + `NotifyIpInterfaceChange` (`windows = "0.58"`), `200 мс` debounce, UAF-безопасный `Drop` (`CancelMibChangeNotify2` строго **до** `Arc::from_raw`).
- **Windows Sleep/Hibernate Detector + `800 ms Ping` probe (`actor.rs`):**
  - Если между тиками `|SystemTime_delta - Instant_delta| > 15 с` (ПК проснулся из сна!) ИЛИ сработал `os_watch`: при `Disconnected` мгновенно будит backoff (`50–250 мс` micro-jitter, лимит `<= 1/2с`), при `Connected` шлёт 5-байтный `Ping` probe с дедлайном `800 мс` (ловит и смену Wi-Fi, и обрыв split-tunnel VPN, и сон ПК, игнорируя шум WSL2/Hyper-V).
- **Full Jitter Backoff** (`250 мс..30 с`, сброс `attempt = 0` только после `>= 10 с` стабильной сессии) + `Drain` + piggybacked keepalive `35 ± 5 с` от `last_rx` (`10 с` дедлайн на `Pong`, который заодно обновляет `online_total`/`in_game_total`).

### 4.2 3B. Local-First Engine (`actor.rs`, `state.rs`, `ui_gate.rs`)
- **0-ms Cold Start (`net-cache.json`) & URL-Scoped Token (`net-session.json`):** оба файла в `%LOCALAPPDATA%\MojaveWithLove\` привязаны к `server_url` (плюс `server_epoch` в кэше). По умолчанию `server_url: None` (override через `MOLO_NET_URL` / `config.json` / `option_env!("MOLO_DEFAULT_SERVER_URL")`) — без поднятого сервера лаунчер тихо работает в автономном режиме с `0` DNS NXDOMAIN ошибок. У `SessionToken` кастомный `Debug` → `SessionToken([REDACTED])` (исключает утечку секрета в логи).
- **0-ms Optimistic Send & `clock_offset_ms`:** клиент считает `clock_offset_ms = welcome.server_ts_ms - local_ts_ms`, поэтому оптимистичные таймстампы не прыгают при сбитых часах Windows. Нажатие Enter сразу рисует сообщение (`Sending`), при `Ack(Ok|Dedup)` → `Delivered`. `OUTBOX_MAX_AGE_MS = 120s` (`< 300s` серверного `dedup`), старше 2 мин → ручной retry с новым `client_msg_id`.
- **Catchup + Epoch Reset + Overflow Recovery:**
  - Если `welcome.server_epoch != cached_epoch` ИЛИ `last_applied_seq > welcome.head_seq` (вайп БД или переключение dev↔prod) → чистый сброс `last_applied_seq = 0`, очистка локального кэша и загрузка хвоста `GET /messages?limit=50`.
  - Если `<= 16` пропущенных → прилетают сразу с `Welcome` (0 лишних RTT).
  - Если `> 16` → `GET /messages?after=...&limit=50` + буферизация live в `pending_live: BTreeMap(64)`. Если при ураганном флуде `pending_live` переполнился (`live_overflow = true`), клиент повторяет `GET /messages?after={new_last}` (макс. 3 итерации → прыжок к свежему хвосту `limit=50` с плашкой `Gap`) — дыра невозможна!
- **3-режимный `UiGate`:** `Hidden / Minimized` = **`0` `app.emit`/с**; `VisibleUnfocused` (2-й монитор) = батч `500 мс`; `Focused` = 1 `net_sync_state()` при выходе из `Hidden` + батч `150 мс`.

### 4.3 3C. Thin UI Surface (`apps/launcher/src/`)
- **Проверенный CSP Tauri v2.13.1 (`tauri.conf.json`):**
  `"default-src 'self'; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:"`
- `useSocial.ts`: 0 сетевых API, 10-сек pull `net_fetch_presence_page` **только** когда вкладка «Сообщники» открыта И окно видимо.
- Виртуализированные списки в `GlobalChatDock.tsx` & `CompanionsView.tsx`, компактный тост приглашения (`PartyInvite`: Принять / Отклонить / Заглушить) в стиле `theme.css` под будущий `poehali.dev`, тумблер «Автономный режим» (`net_enabled`).

---

## 5. Блок 4 — План реализации и Proving Ground (6 фаз, строгий TDD)

### Фаза 0 — Блок 1: `shared/schemas/net-v1.md`, `shared/molo-net-proto` и `services/Cargo.toml`
- 10 опкодов WS (`0x01..0x0A`), 4 REST DTO, Close Codes `4400..4429`, 1B header `[ver:2b|opcode:6b]`, `sanitize.rs`.
- **Тесты:** round-trip 10 опкодов (вкл. `Signal <= 512 B`) + REST DTO, отказ `> 4096 B`, Bidi/zero-width/control-char, кириллица.

### Фаза 1 — Блок 2B + 2C: `hub.rs` & `vault.rs` (`services/molo-chat-server`)
- RAII `SessionGuard`, 16-shard `SessionId` подписки + `ChannelCore` (`ring 1024`, `<= 16` inline, `dedup 50k`/5 мин) + `PeerRegistry` (`4409`) + 1-RTT `Signal` роутер + 5-сек `PresenceCache`; OS writer SQLite WAL (`try_send`, `ENOSPC` degraded mode, hourly pruning, прогрев 5-мин `dedup`), `SIGTERM` `Drain` + `127.0.0.1:9100` (`/metrics` + `/healthz`).
- **Тесты:** `SessionGuard` RAII cleanup при панике/выходе, `size_of_val(&conn_future) <= 4096`, конкурентный subscribe-before-snapshot (`0` дыр/`0` дублей), сохранение `dedup` через рестарт, `Signal` delivered / target-offline / rate-limit, `4409`, `4408`, `ENOSPC` не блокирует Tokio.

### Фаза 2 — Блок 2A: `edge.rs` (TLS 1.3 + `SIGHUP` CertSwap + REST + WS Upgrade + HMAC Auth)
- `hyper` 1.x (4 REST роута) + `fastwebsockets` upgrade, `rustls` (`aws_lc_rs`, `ECDSA P-256`/`Ed25519`, `Ticketer::new()`, `ArcSwap<CertifiedKey>` на `SIGHUP`, `set_buffer_limit(4096)`), `MOLO_MAX_CONNS` (`503`), HMAC-SHA256 (2 `kid`, серверные часы), PoW `MOLO_POW_BITS=18` + `60s` anti-replay, `Semaphore(256)`, Slowloris `5 с`/`90 с`, CGNAT IP (`24..32`), per-session buckets + 8B text-hash.
- **Тесты:** `SIGHUP` hot-reload сертификата без обрыва активного WS, `MOLO_MAX_CONNS` возвращает `503`, PoW replay → `409`, TLS 1.3 `HandshakeKind::Resumed`, ротация `kid`, `4403` ban, Slowloris `<= 5 с`, CGNAT (20 OK, 33-й блок), `/v1/presence` и `/v1/channels/{id}/messages`.

### Фаза 3 — Блок 3A + 3B: `apps/launcher/src-tauri/src/net/` (Transport + Local-First)
- Happy Eyeballs v2 (`ws.rs`), общий TLS 1.3 PSK cache, 90-строчный RAII `os_watch.rs`, sleep-jump detector + `800 ms` probe, `net-cache.json` (`0 мс` cold start), Optimistic Send (`OUTBOX_MAX_AGE_MS = 120s`), `pending_live(64)` catchup merge, Close Code FSM (`4400..4429`), Full Jitter (`>= 10 с`), `Signal` handler + `allow_invites`/`ignore_list`.
- **Тесты:** Happy Eyeballs падение IPv6 → мгновенный IPv4 fallback, sleep-jump триггерит probe, `net-cache.json` cold start, RST без дыр/дублей, `>16` catchup + `pending_live`, `4409`/`4403` стоп, `4401` refresh, `Signal` accept/ignore, 100× create/drop `OsWatcher`, `net_enabled = false` → `0` сокетов.

### Фаза 4 — Блок 3C: `UiGate`, Tauri IPC, CSP и Thin UI Surface (`apps/launcher/`)
- `ui_gate.rs`, связка `BridgeConnectionState -> SetActivity`, команды `net_*`, CSP `connect-src ipc: http://ipc.localhost`, `useSocial.ts`, виртуализация `GlobalChatDock.tsx` & `CompanionsView.tsx`, invite toast banner, тумблер «Автономный режим».
- **Тесты:** Rust `UiGate` (`0` emit в `Hidden`), Vitest (`useSocial`, Optimistic Send, `Gap`, `Signal` invite toast, `4409`, оффлайн-тумблер), полный `tools/build.ps1` (`VERIFIED_NO_CFG_DEV`).

### Фаза 5 — Блок 4: Proving Ground (`services/molo-net-loadgen` + Windows 11 + Steam PCR)
- Multi-loopback (`127.0.0.1..4`) на Windows/Linux:
  1. `10 000` TLS+WS соединений (`VmRSS` + `/proc/net/sockstat` ≤ 450–500 МБ на Linux/WSL2/VPS).
  2. Шторм `SIGTERM` (`Drain`) и `SIGKILL` — `0` дыр, `0` дублей, `0` OOM.
  3. `50` медленных клиентов → `4408`, остальные `9 950` с p99 `< 100 мс`; `Signal` 1-RTT `< 60 мс`.
  4. Потеря `AckMsg` + рестарт внутри 5-мин `dedup` + `>16` HTTP catchup + `SIGHUP` cert swap под нагрузкой.
  5. Живая проверка Windows 11 + Steam FNV PCR: смена Wi-Fi (`< 400 мс`) + `live_pcr_smoke` (`601/601` файлов игры не тронуты!).

### Фаза 6 — Деплой Debian 12, `tools/build-net.ps1`, документация и финальное ревью
- `99-molo-net.conf`, `molo-chat-server.service` (`WatchdogSec=30`), ACME `ECDSA P-256` с `SIGHUP` / `POST /reload-tls` хуком, скрипт `tools/build-net.ps1` (`cargo test` + `clippy --all-targets -- -D warnings` + `fmt --check` для `services/Cargo.toml`), обновление `docs/HANDOFF.md` и `GEMINI.md`, финальное whole-branch ревью на `pro`.

---

## 6. Итог финального прогона-лабиринта (12 стыков закрыто)

| # | Стык / корявость, найденная в v3 | Исправление в v3.1 |
|---|---|---|
| 1 | `Signal` не имел `signal_id`, а `AckMsg` костыльно перегружал `channel_id`/`seq` | Единый `Ack(ack_kind, ref_id, seq, ts_ms, status)` + `signal_id` в `Signal` |
| 2 | Получатель `Signal` получал только `from_peer_id` и не знал имя/издание для тоста | Сервер подставляет доверенные `from_callsign` + `from_edition` из `PeerRegistry` |
| 3 | Двусторонние `Ping/Pong` + отсутствие `server_ts_ms` (прыжки часов в Optimistic UI) | Строго `C→S Ping` / `S→C Pong`; `server_ts_ms` в `Welcome` (`clock_offset_ms`) |
| 4 | `GET /messages` и `GET /presence` без Bearer Auth → SQLite DoS и скрейпинг без PoW | Обязательный `Bearer` HMAC (~200 нс) + per-peer лимит + `Semaphore(4)` на SQLite read |
| 5 | Не было лимита на HTTP body (`POST /token`) и политики `X-Forwarded-For` | `MAX_HTTP_BODY_BYTES = 1024`, `MAX_HTTP_HEADERS = 24`, `peer_addr()` по умолчанию |
| 6 | Неоднозначность `?after=&before=` одновременно и поведение на первом старте | 3 взаимоисключающих режима (`tail` / `after` / `before`, оба вместе → `400`) |
| 7 | `last_applied_seq > head_seq` после вайпа БД / смены сервера навсегда морозил чат | `server_epoch` (из SQLite `meta`) в `Welcome` → чистый сброс + загрузка хвоста |
| 8 | Переполнение `pending_live(64)` при флуде во время HTTP catchup создавало дыру | `live_overflow` добор (макс. 3 раунда → свежий хвост + `Gap`) |
| 9 | Незафиксированный allowlist `channel_id` → риск OOM на 65 535 каналах | Жёсткий allowlist (`CHANNEL_GENERAL = 0`, `MAX_CHANNELS <= 8`, остальные → `4400`/`404`) |
| 10 | `SIGHUP` не компилируется на Windows 11 (сломал бы `cargo test` на dev-машине) | Кроссплатформенный `cert_store.reload_from_disk()` (`#[cfg(unix)] SIGHUP` + `POST /reload-tls` + hourly mtime) |
| 11 | Дефолтный несуществующий URL давал бы DNS NXDOMAIN ошибки; риск утечки токена в лог | Дефолт `server_url: None` (тихий автономный режим), URL-scoped файлы, `Debug([REDACTED])` |
| 12 | `services/Cargo.toml` не проверялся единым build-скриптом | Добавлен `tools/build-net.ps1` (`test` + `clippy -D warnings` + `fmt --check`) в Фазу 6 |
