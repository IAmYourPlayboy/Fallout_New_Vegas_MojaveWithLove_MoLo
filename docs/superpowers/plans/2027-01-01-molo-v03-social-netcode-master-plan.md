# `#MojaveWithLove` (`MoLo`) `v0.3` — Мастер-план неткода v2 (Ортогональные примитивы / Correct-by-Construction)

> **Дата:** 2027-01-01
> **Статус:** **v2 — Пересобран из ортогональных примитивов (Correct-by-Construction), готов к реализации**
> **База кодовой ветки:** `MoLo v0.2` (`feat/v0.2-launcher-suite` → `main`), оффлайн-UI уже развязан через `src/hooks/useSocialPreview.ts`, `src/views/CompanionsView.tsx`, `src/components/GlobalChatDock.tsx` и `src/styles/theme.css`.

---

## 0. Принцип пересборки: убиваем классы багов конструкцией, а не заплатками

Первая версия плана тащила слишком много взаимно связанных stateful-автоматов (15 опкодов, push-дельты ростера с `page_rev` и `overflow`, три разных пути догона истории, асимметричный Ed25519 для self-issued токенов, сложные Win32-эвристики). Такая сложность порождает бесконечный поток краевых багов.

В **v2** система декомпилирована до **маленьких, ортогональных, независимо тестируемых кубиков**, где целые классы ошибок физически не могут возникнуть:

| Что вырезали из v1 | На что заменили в v2 | Какие классы багов исчезли НАВСЕГДА |
|---|---|---|
| Stateful push-presence (`PresenceBatchDelta`, `PresencePageReq/Resp`, `SetViewState`, `OnlineCount`, `page_rev`, `overflow`, per-socket фильтры) | **Cached Pull `GET /v1/presence`** (1 фоновый тикер раз в 5 с собирает неизменяемый `Arc<PresenceSnapshot>`) + **`(online_total, in_game_total)` прямо внутри `Welcome` и `Pong`** | Умерли гонки `page_rev`, «призраки» на странице 2+, `overflow`-шторм, рассинхрон фильтров сокета и **5 лишних опкодов**! |
| 3 пересекающихся пути догона (`200–1024` inline WS replay + `GapReset` со встроенным `Vec<ChatMsg>` + `SyncFrom`) | **1 канонический read-only эндпоинт `GET /v1/channels/{id}/messages?after=&before=&limit=50`** (RAM ring → SQLite WAL) + **микро-догон `<= 16` фреймов в WS** (всегда влезает в `mpsc(32)`, `0` лишних RTT на коротких обрывах) | Умерли `ServerWelcome > 4096 B`, само-кик `SlowConsumer` во время медленного replay, amplification-атака и путаница между `Resume`/`SyncFrom`/`GapReset`! |
| Асимметричный `Ed25519` (`ed25519-dalek`) для токенов, которые выпускает и проверяет один сервер + эвристики адаптивного PoW | **Симметричный HMAC-SHA256** (40-байтный токен, крейт `sha2` уже в проекте, проверка в 50–100× быстрее, 2 ключа `kid` для ротации) + конфигурируемый `MOLO_POW_BITS=18` + 60с anti-replay set | Минус тяжёлая крипто-зависимость, минус эвристики колебания сложности, быстрее проверка, короче токен! |
| Win32 `GetBestInterfaceEx` эвристики + размазанный `unsafe` в сетевом акторе | **Один изолированный RAII-кубик `os_watch.rs` (`< 90` строк `unsafe`)**, который отдаёт только `next_network_change()` с debounce `200 мс` и UAF-безопасным `Drop` (`CancelMibChangeNotify2` → `Arc::from_raw`); `800 ms Ping` probe и backoff — 100% safe Rust | Умерли UAF/deadlock на `Drop`, ложные срабатывания WSL2/Hyper-V и слепота к тихому обрыву внутри split-tunnel VPN; 100% логики тестируется без Win32! |
| 15 опкодов, 9 модулей сервера, 7 фаз | **9 опкодов WS + 4 REST роута, 5 модулей сервера, 6 фаз** | В 2× меньше кода и связей при тех же или лучших SLO! |

### 0.1 Ненарушимые правила и количественные SLO (сохранены на 100%)
- **Legal & Non-Destructive (`GEMINI.md`):** ZERO Bethesda assets (`tools/verify-legal.ps1`), ZERO записей в папку Steam/GOG/Epic FNV, ZERO Steam Auth / `steam_appid.txt`, равная поддержка `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic` и 0-DLC сборок.
- **Zero-ms Offline Fallback:** при `net_enabled = false`, пустом URL или мёртвом сервере/DNS лаунчер **не открывает сокетов** и запускает FNV за `0 мс` сетевых ожиданий.

| Метрика | Жёсткий порог (Hard Gate) |
|---|---|
| Реконнект одного клиента (смена Wi-Fi / обрыв) | **`< 200–400 мс` (p95)** (`0` лишних RTT при `<= 16` пропущенных) |
| Целостность ленты чата | **`0` дыр, `0` дублей** |
| Клиентская RAM / CPU в фоне во время игры в FNV (`Hidden`) | **`<= 2 МБ` RAM, `< 0.1%` CPU, `0` `app.emit`/с** |
| Размер future одной WS-задачи (`conn`) | **`<= 4096 Б`** (unit-тест `std::mem::size_of_val`) |
| Ёмкость 1 VPS (`1 vCPU / 1 GB RAM`, ~\$4–6/мес) | **`5 000–10 000+` онлайн, `<= 450 МБ` user RSS + kernel `sk_buff`** |
| Шторм реконнекта 10 000 клиентов (`SIGTERM`/`SIGKILL`) | Без OOM, без CPU lockup, `0` дублей (5-мин `dedup` переживает рестарт) |

---

## 1. Декомпозиция монорепозитория (маленькие независимые кубики)

> **Изоляция Cargo Workspace:** `apps/launcher/src-tauri/Cargo.toml` остаётся **самостоятельным** (подключает `molo-net-proto = { path = "../../../shared/molo-net-proto" }`), а серверные крейты живут в отдельном workspace `services/Cargo.toml` (`members = ["../shared/molo-net-proto", "molo-chat-server", "molo-net-loadgen"]`). Это гарантирует 100% сохранность `tools/build.ps1`, `target/release/molo-launcher.exe` и `VERIFIED_NO_CFG_DEV`.

```text
MojaveWithLove/
├── shared/
│   ├── schemas/
│   │   ├── ipc-v1.schema.json            # Локальный Named Pipe IPC (без изменений)
│   │   └── net-v1.md                     # Спецификация MoLo Net v1 (9 WS опкодов + 4 REST роута)
│   └── molo-net-proto/                   # Общий Rust-крейт (#![forbid(unsafe_code)])
│       └── src/
│           ├── lib.rs                    # Лимиты, 1B Header [ver:2b|opcode:6b], Close Codes 4400..4429
│           ├── frames.rs                 # 9 WS фреймов (MessagePack tuple / fixed) + REST DTO
│           └── sanitize.rs               # Фильтр control, Bidi-override и zero-width символов
├── services/
│   ├── Cargo.toml                        # Изолированный workspace (proto + server + loadgen)
│   ├── molo-chat-server/                 # 1 бинарник, 5 ортогональных модулей, 0 Postgres/Redis
│   │   ├── deploy/
│   │   │   ├── 99-molo-net.conf          # Linux sysctl
│   │   │   └── molo-chat-server.service  # systemd unit (LimitNOFILE=65536, MemoryMax=850M)
│   │   └── src/
│   │       ├── main.rs                   # Конфиг, TLS :443, metrics 127.0.0.1:9100, SIGTERM Drain
│   │       ├── hub.rs                    # 16 шардов SessionId + ChannelCore (ring 1024, dedup 50k) + PeerRegistry + 5s PresenceCache
│   │       ├── http_ws.rs                # hyper 1.x (4 REST роута) + upgrade -> fastwebsockets conn loop (<=4096 B future)
│   │       ├── auth_limits.rs            # HMAC-SHA256 (2 kid), PoW 18b + 60s anti-replay, Semaphore(256), CGNAT IP & session buckets
│   │       ├── storage.rs                # Выделенный OS-поток SQLite WAL (try_send, ENOSPC degraded mode, hourly pruning, dedup warm-load)
│   │       └── metrics.rs                # Localhost-only 127.0.0.1:9100 /metrics
│   └── molo-net-loadgen/                 # Стресс- и хаос-стенд на 10 000 TLS+WS (multi-loopback 127.0.0.1..4)
└── apps/launcher/
    ├── src-tauri/
    │   ├── tauri.conf.json               # CSP: default-src 'self'; connect-src ipc: http://ipc.localhost; ...
    │   └── src/net/                      # 5 ортогональных клиентских модулей
    │       ├── mod.rs                    # NetHandle в AppState
    │       ├── ws.rs                     # TLS 1.3 PSK + TCP_NODELAY + WS Upgrade + single select!
    │       ├── os_watch.rs               # <90 строк Win32 RAII (NotifyRouteChange2/IpInterfaceChange, UAF-safe Drop, 200ms debounce)
    │       ├── state.rs                  # VecDeque(500), pending_live(64), pending_outbox(32, max 120s), last_applied_seq
    │       ├── actor.rs                  # Safe NetClient: PoW auth, Hello/Welcome, HTTP catchup, 800ms probe, Full Jitter, keepalive
    │       └── ui_gate.rs                # 3-режимный UiGate (Hidden / VisibleUnfocused / Focused), batch coalescer
    └── src/
        ├── api/tauri.ts                  # Типизированные обёртки net_* команд
        ├── hooks/useSocial.ts            # 0 сетевых API, только invoke + batch + 10s pull presence при открытой вкладке
        ├── components/GlobalChatDock.tsx # Виртуализация списка + статус + Gap плашка + ручной retry
        └── views/CompanionsView.tsx      # Пагинация/фильтры + OnlineCount + тумблер «Автономный режим»
```

---

## 2. Минимальный Wire-протокол `MoLo Net v1` (9 WS опкодов + 4 REST роута)

### 2.1 Транспорт и HTTP/WS сосуществование на `:443`
- **Протокол:** `TCP 443`, `WSS` поверх `TLS 1.3`, `ALPN: ["http/1.1"]`, `TCP_NODELAY = true` (DPI/CGNAT-устойчивая база без нестандартных портов и UDP/QUIC).
- **Сертификат и тикеты:** строго `ECDSA P-256` или `Ed25519` (запрет `RSA`); `rustls::crypto::aws_lc_rs` + `Ticketer::new()` на сервере (авто-ротация STEK ~6 ч) и `Resumption::in_memory_sessions(32)` на клиенте (1 RTT TLS reconnect, проверяется `HandshakeKind::Resumed`).
- **4 REST-роута через `hyper` 1.x (`http1`, `max_buf_size(8192)`, idle `5 с`):**
  1. `GET /v1/challenge` — выдаёт stateless challenge `(challenge_id, ts_sec, difficulty, mac)`.
  2. `POST /v1/token` — проверяет PoW + anti-replay, возвращает 40-байтный HMAC-SHA256 токен + `peer_id`.
  3. `GET /v1/channels/{id}/messages?after={seq}&before={seq}&limit=50` — **единая точка чтения истории и догона** (`limit <= 50`). Сначала читает из RAM `ring_buffer` (`0` дисковых I/O!), при уходе глубже `1024` бесшовно читает из read-only SQLite WAL. Возвращает `{ earliest_seq, head_seq, gap_dropped, items }`.
  4. `GET /v1/presence?edition={e}&in_game={b}&page={p}&limit=30` — читает готовый закешированный `Arc<PresenceSnapshot>` (пересобирается 1 раз в `5 с`), возвращает `{ total_online, in_game, page, next_page, items }` (`limit <= 30`).
- **WebSocket (`GET /v1/ws`):** `fastwebsockets::upgrade::upgrade` + `hyper::upgrade::on(req)` → освобождает HTTP-буферы `hyper` и отдаёт чистый `TokioIo<TlsStream<TcpStream>>` в `fastwebsockets::WebSocket` (`set_max_message_size(4096)`, `set_auto_pong(true)`).

### 2.2 Формат фрейма и лимиты (`<= 4096 B`)
```text
Byte 0:   [ version: 2 bits (0b01) | opcode: 6 bits (0x01..0x3F) ]
Byte 1..: MessagePack tuple payload (rmp_serde) или fixed little-endian (Ping/Pong)
```
Лимиты (проверяются до аллокации структур):
- `MAX_WS_FRAME_BYTES = 4096`, `MAX_WS_MESSAGE_BYTES = 4096`
- `MAX_CHAT_BODY_CHARS = 280` / `MAX_CHAT_BODY_BYTES = 1024`
- `MAX_CALLSIGN_CHARS = 24` (минимум 2) / `MAX_CALLSIGN_BYTES = 96`
- `sanitize.rs`: запрет control chars, Bidi overrides (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E/F`, `U+061C`), zero-width (`U+200B..=U+200D`, `U+FEFF`), `<= 2` combining marks подряд.

### 2.3 Все 9 WS опкодов (`0x01..0x09`)

| Opcode | Напр. | Фрейм | Поля | Назначение |
|---|---|---|---|---|
| `0x01` | C → S | `Hello` | `(proto_v: u8, token: Bytes, callsign: String, edition: u8, in_game: bool, channel_id: u16, last_applied_seq: u64)` | Первый обязательный фрейм после Upgrade (дедлайн `5 с`) |
| `0x02` | S → C | `Welcome` | `(session_id: u64, peer_id: u64, head_seq: u64, earliest_seq: u64, inline_count: u8, online_total: u32, in_game_total: u32, heartbeat_s: u16, token_refresh_recommended: bool)` | Всегда `~64 B`! `inline_count` в `0..=16` |
| `0x03` | C → S | `SendMsg` | `(channel_id: u16, client_msg_id: u64, body: String)` | Идемпотентная отправка |
| `0x04` | S → C | `AckMsg` | `(channel_id: u16, client_msg_id: u64, seq: u64, ts_ms: u64, status: u8)` | Приватный ACK автору (`0=Ok, 1=Dedup, 2=RateLimited, 3=Rejected`) |
| `0x05` | S → C | `LiveMsg` | `(channel_id: u16, seq: u64, author_id: u64, callsign: String, edition: u8, ts_ms: u64, body: String)` | Broadcast `Arc<Bytes>` (`<= 1500 B`, без `client_msg_id`) |
| `0x06` | C → S | `SetActivity` | `(callsign: String, edition: u8, in_game: bool)` | Смена позывного / статуса игры (rate-limited) |
| `0x07` | S → C | `Drain` | `(reconnect_min_ms: u32, reconnect_max_ms: u32)` | Управляемый джиттер при плановом рестарте |
| `0x08` | C ↔ S | `Ping` | `(nonce: u32)` (4B fixed) | Piggybacked keepalive и active `800 ms` OS-change probe |
| `0x09` | C ↔ S | `Pong` | `(nonce: u32, online_total: u32, in_game_total: u32)` (12B fixed) | Ответ на `Ping` + свежие счётчики онлайна бесплатно! |

### 2.4 WS Close Codes (`4400..4429`)
- `4400 BadProtocol` — backoff от `attempt >= 3` (макс. 3 попытки → стоп).
- `4401 TokenExpired` — перевыпустить токен через PoW (не чаще `3`/час).
- `4403 TokenRevoked` — **СТОП** авто-реконнектов, показать уведомление.
- `4408 SlowConsumer` — реконнект через Full Jitter.
- `4409 ReplacedByNewSession` — **СТОП** авто-реконнектов + кнопка «Переподключиться вручную» (исключает пинг-понг двух окон лаунчера!).
- `4426 UnsupportedProtoVersion` — **СТОП**, попросить обновить MoLo.
- `4429 RateLimited` — Full Jitter backoff начиная с `attempt >= 3`.

---

## 3. Атомарные инварианты: Доставка, Presence и Auth

### 3.1 Доставка (`0` дыр, `0` дублей) — 16 шардов + Микро-догон + Единый HTTP Catchup
- **16 шардов подписчиков (`hub.rs`):** `[parking_lot::Mutex<HashMap<SessionId, mpsc::Sender<Arc<Bytes>>>>; 16]` (индекс `session_id & 15`, **ноль `.await` под мьютексом**) + короткий `parking_lot::Mutex<ChannelCore>` (`head_seq`, `VecDeque(1024)`, `dedup`).
- **Порядок `Subscribe` (без вложенных замков):** (1) вставить `(session_id, tx)` в `shards[sid & 15]` → unlock; (2) в `ChannelCore` прочитать `head_seq`, `earliest_seq` и, если `1 <= head_seq - last_applied_seq <= 16`, взять эти `<= 16` готовых `Arc<Bytes>` → unlock.
- **Порядок `Broadcast`:** (1) записать в `ChannelCore` → unlock; (2) пройти 16 шардов с `try_send`. Дыра математически невозможна.
- **На клиенте (`state.rs`):**
  - Если `head_seq == last_applied_seq` (95% коротких морганий сети) или пришли `<= 16` inline `LiveMsg` → **догон завершён за 0 лишних RTT!**
  - Если `head_seq > last_applied_seq + 16` (или после длинного офлайна): клиент ставит `catching_up = true`, складывает случайно прилетевшие live-фреймы в `pending_live: BTreeMap<u64, ChatMsg>` (`cap = 64`), делает **1** запрос `GET /v1/channels/{id}/messages?after={last_applied_seq}&limit=50`, применяет ответ (включая `gap_dropped` плашку, если пропустили много), а затем сливает `pending_live` в строго монотонном порядке (`seq <= last` → отбросить).

### 3.2 Идемпотентный `pending_outbox` + переживание рестарта сервера
- Клиент: `pending_outbox: VecDeque<PendingMsg>` (`cap = 32`), `OUTBOX_MAX_AGE_MS = 120_000` (2 мин, строго `<` серверного `DEDUP_TTL_MS = 300_000` 5 мин). Старше 2 мин → статус `Failed (Повторить вручную)` с новым `client_msg_id` (авто-ретрай никогда не перешагнёт TTL!).
- Сервер: `dedup: HashMap<(PeerId, u64), (u64, u64)>` (`cap = 50 000`, TTL 5 мин). `(peer_id, client_msg_id)` сохраняются в SQLite `messages` (индекс `(peer_id, client_msg_id, ts_ms)`), а при старте сервера последние **5 минут прогреваются в RAM `dedup`** — плановый `SIGTERM` рестарт никогда не создаёт дублей!

### 3.3 Cached Pull Presence («Сообщники» без гонок и `O(N²)`)
- `PeerRegistry` хранит `PeerId -> ActivePeer { session_id, callsign, edition, in_game }`. При подключении нового `session_id` для того же `PeerId` старому сокету немедленно уходит `4409 ReplacedByNewSession`; при закрытии старого сокета запись удаляется **только** если `entry.session_id == closed_sid`.
- **Один фоновый тикер раз в 5 с** собирает неизменяемый `Arc<PresenceSnapshot>` (отсортированный вектор `PeerEntry` + `(total_online, in_game)`).
- Счётчик онлайна (`total_online, in_game`) доставляется всем клиентам бесплатно внутри `Welcome` и `Pong`.
- Вкладка «Сообщники» (открыта у 2–5% юзеров) дёргает `GET /v1/presence?edition=...&in_game=...&page=...&limit=30` при открытии и раз в **`10 с`**, **только пока вкладка открыта И окно видимо**. Сервер отвечает за микросекунды из готового `Arc<PresenceSnapshot>` без локов на сокеты!

### 3.4 Симметричный HMAC-SHA256 Auth + PoW + Anti-Abuse (`auth_limits.rs`)
- **Challenge (`GET /v1/challenge`):** `(challenge_id: u64, ts_sec: u64, difficulty: u8, mac: [u8; 16])`, где `mac = HMAC-SHA256(secret, challenge_id || ts_sec || difficulty || ip_prefix)[..16]` (`ip_prefix` = `/24` IPv4, `/48` IPv6 — CGNAT-safe).
- **PoW (`POST /v1/token`):** фиксированная настраиваемая сложность `MOLO_POW_BITS=18` нулевых бит SHA-256 (~30–80 мс на ПК игрока) + `used_challenges` (60 с, `VecDeque` + `HashSet`, cap `65 536` ≈ `<= 1 МБ`; повтор → `409 Conflict`).
- **Токен (40 байт, 0 БД на коннект):** `peer_id: u64 (CSPRNG non-zero) | issued_at: u64 | exp: u64 (14–30d) | kid: u8 (0|1) | mac: [u8; 16] = HMAC-SHA256(key[kid], ...)[..16]`. Проверка `~200 нс`, 2 активных ключа `kid` для ротации, проверка `exp` **только по серверным часам** (`token_refresh_recommended` в `Welcome` при `< 3` днях до конца). `revocation_set: HashSet<u64>` в RAM + SQLite `bans`.
- **Анти-Slowloris & CGNAT-лимиты:** таймауты `5 с` (TLS / Upgrade / `Hello`), idle `90 с`, `Semaphore(256)` handshakes; `max_established_per_ip = 24..32`, `new_conn_rate_per_ip` (`burst 12, refill 2/s`), `/v1/token` (`burst 3, refill 1/10 мин`); per-session token buckets (`SendMsg`: `burst 5, 1/2s` + 8-байтный хэш текста за `15 с` + `<= 1` URL; `SetActivity`: `burst 3, 1/10s`).

---

## 4. Клиент в Rust (`src-tauri/src/net/`) и WebView2 CSP

### 4.1 Проверенный CSP для Tauri v2.13.1 (Windows WebView2)
Подтверждено по исходникам `tauri-2.13.1/src/manager/mod.rs` и `tauri-utils-2.11.1/src/config.rs:3296`:
```json
"csp": "default-src 'self'; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:"
```
Сохраняет быстрый нативный Tauri v2 IPC без `postMessage` fallback и на 100% блокирует любые внешние `fetch`/`WebSocket`/`EventSource` из JS или будущего скина `poehali.dev`.

### 4.2 Изолированный 90-строчный `os_watch.rs` + Safe `actor.rs`
- **`os_watch.rs` (`< 90` строк `unsafe`):** подписывается на `NotifyRouteChange2` + `NotifyIpInterfaceChange` (`windows = "0.58"`). Callback на Win32 threadpool только дёргает `AtomicBool` + `Notify::notify_one()`. В `Drop` строго: `CancelMibChangeNotify2(handle)` **ДО** `unsafe { Arc::from_raw(ctx_ptr) }` (нулевой риск UAF/deadlock). Наружу отдаёт один safe-метод `next_network_change()` с debounce `200 мс`.
- **`actor.rs` (100% safe Rust, легко тестируется mock-каналом):**
  - OS-событие при `Disconnected` → мгновенно будит backoff (`50–250 мс` micro-jitter, rate-limit `<= 1/2с`).
  - OS-событие при `Connected` → шлёт 5-байтный active `Ping` probe с дедлайном **`800 мс`** (ловит Wi-Fi и split-tunnel VPN обрывы, игнорирует WSL2/Hyper-V шум).
  - **Full Jitter Backoff:** `cap = min(30_000, 250 << attempt.min(7))`, `sleep = rng.gen_range(0..=cap)`. Сброс `attempt = 0` — **только после `>= 10 с` стабильной сессии**. При `Drain` — равномерная пауза `[min_ms..=max_ms]`.
  - **Piggybacked Keepalive:** `35 ± 5 с` от `last_rx` + `10 с` дедлайн на `Pong` (заодно приносит свежие `online_total` / `in_game_total`!).

### 4.3 `UiGate` и оффлайн-тумблер
- `Hidden / Minimized` (игрок в FNV) → **`0` `app.emit`/с**, накопление в `VecDeque(500)`.
- `VisibleUnfocused` (2-й монитор) → батч `net:chat_batch` раз в `500 мс`.
- `Focused` → при выходе из `Hidden` 1 вызов `net_sync_state()`, в работе батч `150 мс`.
- `SocialProfileConfig`: `net_enabled: bool` + опциональный `server_url` (`MOLO_NET_URL` override). В React — виртуализация списков в `GlobalChatDock.tsx` и `CompanionsView.tsx` + авто-стоп 10-секундного pull `net_fetch_presence_page`, когда вкладка «Сообщники» закрыта или окно свёрнуто.

---

## 5. Серверный бюджет (`<= 450 МБ` / 10k онлайн), SQLite WAL `ENOSPC` и `sysctl`

- **1 `tokio::select!` задача на сокет**, heap `BytesMut::with_capacity(512)` (`shrink_to(1024)`), unit-тест `size_of_val(&conn_future) <= 4096`, `rustls::ServerConnection::set_buffer_limit(Some(4096))`, `mpsc(32)` + `try_send()` + `4408 SlowConsumer`.
- **Бюджет RAM на 10 000 онлайн:** kernel `sk_buff` (`40–80 МБ`) + `rustls` (`80–100 МБ`) + WS/task/mpsc (`40–60 МБ`) + ОС Debian 12 (`~180 МБ`) + ring/dedup/PresenceCache/SQLite (`~35 МБ`) = **`~375–455 МБ` из `1024 МБ`**.
- **SQLite WAL (`storage.rs`):** выделенный OS-поток, приём из `hub.rs` строго через **неблокирующий `try_send` (`sync_channel(1024)`)**. При `Full` / `ENOSPC`: `molo_storage_dropped_total++` + degraded in-memory mode (повтор раз в `10 с`, чат не тормозит!). Батч-транзакции раз в `1 с` или `64` сообщения; ежечасный pruning `<= 50 000` сообщений/канал (батчами по 500 + `wal_checkpoint(PASSIVE)`); `SIGTERM` → `Drain` → flush → `wal_checkpoint(TRUNCATE)`.
- **`sysctl` (`99-molo-net.conf`):** `tcp_rmem/tcp_wmem = 4096 16384 65536`, `somaxconn = 4096`, `ip_local_port_range = 10240 65535`, `fs.file-max = 200000`; `systemd`: `LimitNOFILE=65536`, `MemoryMax=850M`. `/metrics` только на `127.0.0.1:9100`.

---

## 6. Чистый TDD-план реализации (6 фаз вместо 7)

### Фаза 0 — Канонический протокол (`shared/schemas/net-v1.md`, `shared/molo-net-proto`, `services/Cargo.toml`)
- 9 опкодов WS (`0x01..0x09`), REST DTO, Close Codes `4400..4429`, 1-байтный header `[ver:2b|opcode:6b]`, `sanitize.rs`.
- **Тесты:** round-trip 9 опкодов + REST DTO, отказ `>4096 B`, Bidi/zero-width/control-char санитайз, кириллица.

### Фаза 1 — Ядро сервера (`hub.rs`, `storage.rs`, WS `conn` loop)
- 16-shard `SessionId` подписки + `ChannelCore` (ring `1024`, inline `<= 16`, `dedup` `50k`/5 мин) + `PeerRegistry` (`4409`) + 5-сек `PresenceCache`, OS writer thread SQLite WAL (`try_send`, `ENOSPC` degraded mode, hourly pruning, прогрев 5-мин `dedup` при старте), `SIGTERM` `Drain`.
- **Тесты:** `size_of_val(&conn_future) <= 4096`, конкурентный subscribe-before-snapshot (`0` дыр/`0` дублей), сохранение `dedup` через рестарт, `4409` при дубле `PeerId`, `4408 SlowConsumer`, `ENOSPC` / full queue не блокирует Tokio.

### Фаза 2 — HTTP REST, WS Upgrade, HMAC Auth & Anti-Abuse (`http_ws.rs`, `auth_limits.rs`, `metrics.rs`)
- `hyper` 1.x (4 REST роута) + `fastwebsockets` upgrade, `rustls` (`aws_lc_rs`, `ECDSA P-256`/`Ed25519`, `Ticketer::new()`, `set_buffer_limit(4096)`), HMAC-SHA256 токен (2 `kid`, серверные часы), PoW `MOLO_POW_BITS=18` + `60s` anti-replay, `Semaphore(256)`, Slowloris `5 с` / `90 с`, CGNAT IP-лимиты (`24..32`), per-session buckets + 8B text-hash, `127.0.0.1:9100/metrics`.
- **Тесты:** PoW replay → `409`, TLS 1.3 `HandshakeKind::Resumed`, ротация `kid`, `4403` ban, Slowloris `<= 5 с`, CGNAT (20 OK, 33-й блок), `/v1/presence` и `/v1/channels/{id}/messages` (RAM ring + SQLite fallback).

### Фаза 3 — Клиент `src-tauri/src/net/` (`auth`, `ws`, 90-строчный `os_watch`, `actor`, `state`)
- PoW solver + `net-session.json` в `%LOCALAPPDATA%`, TLS 1.3 PSK + `TCP_NODELAY`, `Hello`/`Welcome` + inline `<= 16` + HTTP catchup + `pending_live(64)` merge, `OUTBOX_MAX_AGE_MS = 120s`, Close Code FSM (`4400..4429`), Full Jitter (`>= 10 с` стабильности), keepalive `35±5 с` (`Pong` обновляет `online_total`/`in_game_total`), `os_watch.rs` (`800 ms` probe + UAF-safe `Drop`).
- **Тесты:** mock-сервер в `cargo test` (RST без дыр/дублей, >16 catchup + `pending_live` merge, `OUTBOX_MAX_AGE_MS = 120s`, `4409`/`4403` стоп, `4401` refresh, 100× create/drop `OsWatcher`, `net_enabled = false` → 0 сокетов).

### Фаза 4 — `UiGate`, Tauri IPC, CSP и виртуализированный UI (`apps/launcher/`)
- `ui_gate.rs`, связка `BridgeConnectionState -> SetActivity`, команды `net_*`, `tauri.conf.json` CSP (`connect-src ipc: http://ipc.localhost`), `useSocial.ts` (включая 10s pull `net_fetch_presence_page` только при открытой видимой вкладке «Сообщники»), виртуализация `GlobalChatDock.tsx` & `CompanionsView.tsx`, тумблер «Автономный режим».
- **Тесты:** Rust `UiGate` (0 emit в `Hidden`), Vitest (`useSocial`, `Gap`, `4409`, `Sending` → `Ok`/`Dedup`, оффлайн-тумблер), `tools/build.ps1` (`VERIFIED_NO_CFG_DEV`).

### Фаза 5 — Стресс-стенд `molo-net-loadgen` (10 000 коннектов) и живая проверка Steam PCR
- Multi-loopback (`127.0.0.1..4`, обход ~16k эфемерных портов Windows 11):
  1. `10 000` TLS+WS соединений (замер `VmRSS` + `/proc/net/sockstat` ≤ 450–500 МБ на Linux/WSL2/VPS).
  2. Шторм `SIGTERM` (`Drain`) и `SIGKILL` — `0` дыр, `0` дублей, `0` OOM.
  3. `50` медленных клиентов → `4408 SlowConsumer`, остальные `9 950` с p99 `< 100 мс`.
  4. Потеря `AckMsg` + рестарт сервера внутри 5-мин `dedup` + `>16` HTTP catchup.
  5. Живая проверка Windows 11 + Steam FNV PCR: переключение сети (`< 400 мс`) + `live_pcr_smoke` (`601/601` файлов игры не тронуты!).

### Фаза 6 — Деплой Debian 12, документация и финальное ревью
- `99-molo-net.conf`, `molo-chat-server.service`, инструкция по `ECDSA P-256` ACME-сертификатам и ротации с `Drain`, обновление `docs/HANDOFF.md` и `GEMINI.md`, финальное whole-branch ревью на `pro`.
