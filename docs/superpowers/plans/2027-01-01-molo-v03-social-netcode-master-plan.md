# `#MojaveWithLove` (`MoLo`) `v0.3` — Мастер-план сетевой архитектуры и неткода (Глобальный чат + «Сообщники»)

> **Дата:** 2027-01-01
> **Статус:** **Аудит пройден — все 11 критических/важных дыр закрыты, готов к Фазам 0–7**
> **Опорный аудит:** `docs/superpowers/specs/2027-01-01-adversarial-social-network-review.md`
> **База кодовой ветки:** `MoLo v0.2` (`feat/v0.2-launcher-suite` → `main`), оффлайн-UI уже развязан через `src/hooks/useSocialPreview.ts`, `src/views/CompanionsView.tsx`, `src/components/GlobalChatDock.tsx` и `src/styles/theme.css`.

---

## 0. Цель, легальные инварианты и жёсткие SLO

### 0.1 Ненарушимые правила проекта (`GEMINI.md`)
- **ZERO Bethesda Assets:** ни одного ванильного ассета игры в репозитории или на сервере (`tools/verify-legal.ps1` обязателен перед каждым коммитом).
- **Non-Destructive Game Folder:** сетевой клиент и лаунчер **никогда** не пишут в папку Steam/GOG/Epic FNV. Все кэши, токены и настройки сети живут строго в `%LOCALAPPDATA%\MojaveWithLove\`.
- **Universal Editions & ZERO Steam Auth:** равная поддержка `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic` и любых 0-DLC установок. Никаких Steam Web API тикетов и никакого `steam_appid.txt`.
- **Zero-Network in WebView2:** весь сетевой стек живёт исключительно в Rust (`apps/launcher/src-tauri/src/net/`). React/WebView2 (`poehali.dev` скин в будущем) физически заблокирован CSP от внешних `fetch`/`WebSocket`/`EventSource` и ходит только в локальный Tauri IPC.
- **Zero-ms Offline Fallback:** при `net_enabled = false`, отсутствии `server_url` или полном падении сервера/DNS лаунчер **не открывает сокетов, не делает DNS-запросов** и запускает *Fallout: New Vegas* с `0 мс` сетевой задержки.

### 0.2 Количественные целевые SLO

| Метрика | Целевой порог (Hard Gate) | Примечание |
|---|---|---|
| Реконнект одного клиента (обрыв / смена Wi-Fi) | **`< 200–400 мс` (p95)** | OS debounce + TCP + TLS 1.3 PSK + Upgrade/Resume |
| Потери / дубли сообщений при реконнекте | **`0` дыр, `0` дублей** | В пределах `MAX_WS_REPLAY = 200` (ring `1024`); глубже — `GapReset` |
| Клиентская RAM под сеть в фоне | **`<= 2 МБ`** | Rust `tokio` + `rustls` + `VecDeque(500)` |
| Клиентский CPU во время игры в FNV (`Hidden`) | **`< 0.1%` CPU, `0` `app.emit`/с** | `0` пробуждений GPU compositor, `0` V8 GC спайков |
| Размер future одной задачи соединения (`conn.rs`) | **`<= 4096 Б`** | Проверяется unit-тестом `std::mem::size_of_val` |
| Ёмкость 1 VPS (`1 vCPU / 1 GB RAM`, ~\$4–6/мес) | **`5 000–10 000+` онлайн** | Суммарно `<= 500 МБ` user RSS + kernel `sk_buff` (`>50%` запаса) |
| Шторм реконнекта 10 000 клиентов (`SIGTERM`/`SIGKILL`) | **Без OOM и без CPU lockup** | `ServerDrain` + Full Jitter + `Ed25519`/`ECDSA P-256` |
| Изоляция медленных клиентов (3G/потери) | **`0` задержек для остальных** | `mpsc(32)` + `try_send()` + мгновенный `4408 SlowConsumer` kick |

---

## 1. Топология монорепозитория и изоляция Cargo Workspace

> **Критическое правило сборки:** `apps/launcher/src-tauri/Cargo.toml` остаётся **самостоятельным** (подключает `molo-net-proto = { path = "../../../shared/molo-net-proto" }`), а серверные крейты объединяются в отдельный workspace `services/Cargo.toml` (`members = ["../shared/molo-net-proto", "molo-chat-server", "molo-net-loadgen"]`). Это гарантирует, что пути `apps/launcher/src-tauri/target/release/molo-launcher.exe`, `tauri-build` и проверка `VERIFIED_NO_CFG_DEV` в `tools/build.ps1` **никогда не сломаются**.

```text
MojaveWithLove/
├── shared/
│   ├── schemas/
│   │   ├── ipc-v1.schema.json            # Локальный Named Pipe IPC (без изменений)
│   │   └── net-v1.md                     # Каноническая спецификация бинарного протокола MoLo Net v1
│   └── molo-net-proto/                   # Общий Rust-крейт (#![forbid(unsafe_code)])
│       ├── Cargo.toml                    # serde, rmp-serde, bytes, thiserror
│       └── src/
│           ├── lib.rs                    # Лимиты, 1B Header [ver:2b|opcode:6b], encode/decode, Close Codes
│           ├── frames.rs                 # ClientFrame / ServerFrame (tuple encoding)
│           └── sanitize.rs               # Фильтр control, Bidi-override и zero-width символов
├── services/
│   ├── Cargo.toml                        # Изолированный workspace для proto + server + loadgen
│   ├── molo-chat-server/                 # Самодостаточный stateful-сервер (1 бинарник, 0 Postgres/Redis)
│   │   ├── Cargo.toml                    # tokio, tokio-rustls (aws_lc_rs), hyper 1.x, fastwebsockets, parking_lot, ed25519-dalek, rusqlite, sha2, hmac, bytes
│   │   ├── deploy/
│   │   │   ├── 99-molo-net.conf          # sysctl тюнинг ядра Linux
│   │   │   └── molo-chat-server.service  # systemd unit (LimitNOFILE=65536, MemoryMax=850M)
│   │   └── src/
│   │       ├── main.rs                   # CLI/config, TLS acceptor (:443), metrics bind (127.0.0.1:9100), SIGTERM drain
│   │       ├── http.rs                   # hyper 1.x http1 REST (/v1/challenge, /v1/token, /v1/channels/{id}/history) + WS upgrade
│   │       ├── auth.rs                   # Stateless HMAC challenge + two-gen anti-replay set + PoW + Ed25519 (2 kid) + revocation_set
│   │       ├── limits.rs                 # Handshake semaphore(256), CGNAT-safe IP limiter, per-session buckets & text-hash dedup
│   │       ├── channel.rs                # 16-shard parking_lot::Mutex подписчиков (по SessionId) + ChannelCore (head_seq, ring 1024, dedup 50k)
│   │       ├── presence.rs               # Двухконтурный ленивый ростер (OnlineCount + <=3400 B PresenceBatchDelta + PresencePageResp)
│   │       ├── conn.rs                   # Единая tokio::select! задача (<=4096 B future, heap BytesMut, lazy 32-frame replay, mpsc(32))
│   │       ├── storage.rs                # OS writer thread (строго try_send, SQLite WAL, ENOSPC degraded mode, hourly 50k pruning)
│   │       └── metrics.rs                # Localhost-only 127.0.0.1:9100 /metrics (Prometheus text format)
│   └── molo-net-loadgen/                 # Стресс- и хаос-стенд на 10 000 реальных TLS+WS соединений (multi-loopback 127.0.0.1..4)
│       └── src/main.rs                   # Сценарии: 10k idle, SIGTERM/SIGKILL storm, 50 slow consumers, ACK drop, GapReset
└── apps/launcher/
    ├── src-tauri/
    │   ├── Cargo.toml                    # + molo-net-proto, tokio-rustls, fastwebsockets, hyper 1.x, rand, Win32 IpHelper/WinSock
    │   ├── tauri.conf.json               # CSP: default-src 'self'; connect-src ipc: http://ipc.localhost; ...
    │   └── src/
    │       ├── net/
    │       │   ├── mod.rs                # Публичный фасад NetHandle в AppState
    │       │   ├── actor.rs              # Главный цикл NetClient (connect, resume, full jitter, heartbeat, drain, Close Code FSM)
    │       │   ├── ws.rs                 # TLS 1.3 (PSK tickets) + TCP_NODELAY + WS Upgrade + single select!
    │       │   ├── os_watch.rs           # Windows NotifyIpInterfaceChange + NotifyRouteChange2 + UAF-safe Drop + 800ms Ping probe
    │       │   ├── auth.rs               # PoW solver + атомарное хранение net-session.json в %LOCALAPPDATA%
    │       │   ├── state.rs              # VecDeque(500)/канал, pending_outbox(32, max 120s), last_applied_seq, page_rev reconciliation
    │       │   └── ui_gate.rs            # UiGate (Hidden / VisibleUnfocused / Focused), batch coalescer, dirty_mask
    │       └── commands.rs               # net_* команды + проброс BridgeConnectionState -> NetClient activity
    └── src/
        ├── api/tauri.ts                  # Типизированные обёртки net_* команд и событий net:chat_batch / net:presence_batch
        ├── hooks/useSocial.ts            # Апгрейд useSocialPreview.ts (0 сетевых API, только invoke + batch)
        ├── components/GlobalChatDock.tsx # Виртуализация списка + статус соединения + GapReset плашка + ручной retry
        └── views/CompanionsView.tsx      # Пагинация/фильтр сообщников + OnlineCount + тумблер «Автономный режим»
```

---

## 2. Слой 1 — Транспорт и бинарный Wire-протокол `MoLo Net v1`

### 2.1 Транспорт, HTTP/WS сосуществование и криптография
- **Протокол:** `WSS` поверх `TCP 443`, `TLS 1.3`, `ALPN: ["http/1.1"]`, классический `RFC 6455` HTTP Upgrade. Никаких нестандартных портов и никакого обязательного UDP/QUIC (риск троттлинга на ТСПУ/DPI в РФ/СНГ).
- **HTTP REST + WS на одном `:443` без overhead на 10 000 сокетов:**
  - Входящий `TlsStream<TcpStream>` принимает **`hyper` 1.x (`http1`)** с жёстким `max_buf_size(8192)` и коротким idle keep-alive `5 с`.
  - Короткие REST-запросы (`GET /v1/challenge`, `POST /v1/token`, `GET /v1/channels/{id}/history`) обслуживаются и быстро закрываются.
  - На `GET /v1/ws` выполняется `fastwebsockets::upgrade::upgrade` + `hyper::upgrade::on(req)` — после апгрейда `hyper` полностью освобождает свой HTTP-стейт и передаёт чистый `TokioIo<TlsStream<TcpStream>>` в `fastwebsockets::WebSocket` (1 задача `tokio::select!`, без `split`, `set_max_message_size(4096)`, `set_auto_pong(true)`).
- **Сокетные флаги:** `TCP_NODELAY = true` на клиенте и сервере, kernel `TCP_KEEPALIVE` как последняя страховка.
- **Сертификат сервера:** **строго `Ed25519` или `ECDSA P-256`** (`~50–150 µs` на подпись; `RSA-2048/4096` запрещён).
- **TLS 1.3 Session Resumption (STEK rotation):**
  - Сервер: `rustls::crypto::aws_lc_rs` + встроенный `rustls::crypto::aws_lc_rs::Ticketer::new()` (автоматически ротирует ключи session tickets каждые ~6 ч с хранением предыдущего ключа для плавного перехода).
  - Клиент: `Resumption::in_memory_sessions(32)` — сокращает повторный TLS handshake с 2 RTT до **1 RTT** (обязательный интеграционный тест: `conn.handshake_kind() == Some(HandshakeKind::Resumed)`).

### 2.2 Формат фрейма и жёсткие лимиты (`<= 4096 B`)
Каждый WebSocket Binary Frame имеет вид:
```text
Byte 0:   [ version: 2 bits (0b01) | opcode: 6 bits (0x01..0x3F) ]   // 64 опкода в 1 байте
Byte 1..: MessagePack tuple payload (rmp_serde::to_vec — без имён полей)
          или фиксированный little-endian layout для горячих фреймов (Ping/Pong/OnlineCount)
```

Жёсткие лимиты (проверяются на уровне WS-ридера **до** аллокации бизнес-структур):
- `MAX_WS_FRAME_BYTES = 4096`, `MAX_WS_MESSAGE_BYTES = 4096` (фрагментация `> 4096 B` отклоняется немедленно с Close `4400`)
- `MAX_CHAT_BODY_BYTES = 1024` UTF-8 байт и `MAX_CHAT_BODY_CHARS = 280` Unicode scalar values
- `MAX_CALLSIGN_CHARS = 24` (минимум 2), `MAX_CALLSIGN_BYTES = 96`
- `MAX_CHANNELS_SUB = 8` на одно соединение
- `MAX_WS_REPLAY = 200` сообщений в inline-replay при `ClientResume` (глубже — `GapReset` + хвост `<= 50` фреймов + ленивый HTTPS `/history`)
- `PresenceBatchDelta` и `PresencePageResp`: **двойной лимит упаковки** — `<= 40` записей **И** сериализованный payload `<= 3400 B` (с запасом под 24-символьную кириллицу `72 B` UTF-8, чтобы **ни один** фрейм никогда не превысил `4096 B`!).

### 2.3 Санитайзинг пользовательского ввода (`shared/molo-net-proto/src/sanitize.rs`)
Выполняется на клиенте (UX) и **обязательно повторно на сервере**:
- Запретить управляющие символы (`c.is_control()`; переносы `\r`/`\n` в однострочном чате заменять на пробел или отклонять).
- Жёстко отклонять/вырезать Unicode Bidi-override и directional isolates (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`).
- Запретить `U+200B..=U+200D`, `U+FEFF` и ограничить combining marks (`<= 2` подряд).

### 2.4 Полная таблица опкодов `MoLo Net v1` (`0x01..0x0F`)

| Opcode | Направление | Сообщение | Поля (MessagePack tuple / fixed) | Назначение |
|---|---|---|---|---|
| `0x01` | C → S | `ClientResume` | `(proto_v: u8, token: Bytes, callsign: String, edition: u8, view_flags: u8, channels: Vec<(u16, u64)>)` | Первый обязательный фрейм после Upgrade (дедлайн `5 с`) |
| `0x02` | S → C | `ServerWelcome` | `(session_id: u64, peer_id: u64, server_ts_ms: u64, heartbeat_s: u16, token_refresh_recommended: bool, results: Vec<ChannelSync>)` | Компактный ответ (`< 512 B`!), `0` запросов к БД |
| `0x03` | C → S | `ChatSend` | `(channel_id: u16, client_msg_id: u64, body: String)` | Идемпотентная отправка сообщения |
| `0x04` | S → C | `ChatAck` | `(channel_id: u16, client_msg_id: u64, seq: u64, ts_ms: u64, status: u8)` | Приватный ACK автору: `0=Ok, 1=Dedup, 2=RateLimited, 3=Rejected` |
| `0x05` | S → C | `ChatMsg` | `(channel_id: u16, seq: u64, author_id: u64, author_tag: String, edition: u8, ts_ms: u64, body: String)` | Broadcast в канал (zero-copy `Arc<Bytes>`, `<= 1500 B`, без `client_msg_id`) |
| `0x06` | C → S | `SyncFrom` | `(channel_id: u16, last_applied_seq: u64)` | Страховочный дозапрос при обнаружении дыры `seq > last + 1` |
| `0x07` | C → S | `SetViewState` | `(view_flags: u8, filter_edition: u8, filter_in_game: u8, cursor: u64)` | `bit0=VISIBLE, bit1=PRESENCE_TAB_OPEN, bit2=IN_GAME` |
| `0x08` | S → C | `OnlineCount` | `(total: u32, in_game: u32)` (8B fixed) | Контур А: счётчик онлайна раз в `10–15 с` только видимым |
| `0x09` | C → S | `PresencePageReq` | `(filter_edition: u8, filter_in_game: u8, cursor: u64, limit: u8)` | Запрос страницы сообщников (`limit <= 40` по байтовому лимиту) |
| `0x0A` | S → C | `PresenceBatchDelta` | `(rev: u64, total_online: u32, in_game: u32, upserts: Vec<PeerEntry>, removes: Vec<u64>, overflow: bool)` | Контур Б: 1 общий `Arc<Bytes>` кадр раз в `3–5 с` (`<= 40` и `<= 3400 B`) |
| `0x0B` | S → C | `ServerDrain` | `(reconnect_min_ms: u32, reconnect_max_ms: u32)` | Управляемый джиттер при плановом рестарте сервера |
| `0x0C` | C ↔ S | `Ping` | `(nonce: u32)` (4B fixed) | Piggybacked keepalive и active `800 ms` OS-change probe |
| `0x0D` | C ↔ S | `Pong` | `(nonce: u32)` (4B fixed) | Ответ на `Ping` |
| `0x0E` | C → S | `UpdateActivity` | `(callsign: String, edition: u8, in_game: bool)` | Смена позывного / статуса «В лаунчере» ↔ «В Мохаве · Edition» |
| `0x0F` | S → C | `PresencePageResp` | `(rev: u64, total_online: u32, in_game: u32, items: Vec<PeerEntry>, next_cursor: Option<u64>)` | Ответ на `PresencePageReq` (`<= 40` записей и `<= 3400 B`) |

**Компактный `ChannelSync` внутри `ServerWelcome` (строго `< 4096 B`!):**
- `Ok { channel_id: u16, head_seq: u64, replay_count: u16 }` (`replay_count <= MAX_WS_REPLAY = 200`) — следом за `ServerWelcome` летят `replay_count` отдельных фреймов `ChatMsg`.
- `GapReset { channel_id: u16, earliest_seq: u64, head_seq: u64, dropped: u64, tail_start_seq: u64, tail_count: u16 }` — **`tail: Vec<ChatMsg>` НИКОГДА не встраивается внутрь `ServerWelcome`!** Вместо этого сервер следом шлёт `tail_count` (`<= 50`) стандартных фреймов `ChatMsg` начиная с `tail_start_seq`. Клиент при получении `GapReset` сразу ставит `last_applied_seq = tail_start_seq.saturating_sub(1)` (исключая ложный `SyncFrom`) и рисует плашку «Пропущено `dropped` сообщений · Загрузить архив» (ленивый `GET /v1/channels/{id}/history?before_seq=...&limit=50`).

### 2.5 Таблица WS Close Codes (`4400..4429`) — разделение retryable и terminal ошибок

| Close Code | Причина | Реакция клиента `NetClient` |
|---|---|---|
| `4400` | `BadProtocol` / `FrameTooLarge` | Залогировать ошибку, backoff от `attempt >= 3` (макс. 3 попытки, затем стоп) |
| `4401` | `TokenExpired` / `InvalidToken` | Удалить протухший токен, решить PoW и запросить новый `POST /v1/token` (лимит `<= 3`/час) |
| `4403` | `TokenRevoked` / `Banned` | **СТОП** авто-реконнектов, показать честное уведомление в UI |
| `4408` | `SlowConsumer` | Немедленный реконнект через Full Jitter + `ClientResume` |
| `4409` | `ReplacedByNewSession` | **СТОП** авто-реконнектов + кнопка «Переподключиться вручную» (исключает вечный пинг-понг двух открытых окон лаунчера!) |
| `4426` | `UnsupportedProtoVersion` | **СТОП** авто-реконнектов, показать просьбу обновить MoLo |
| `4429` | `RateLimited` / `TooManyConnections` | Full Jitter backoff начиная с `attempt >= 3` (`>= 2 с`) |

---

## 3. Слой 2 — Математические гарантии (`0` дыр, `0` дублей, идемпотентность)

### 3.1 Шардированный `Subscribe-Before-Replay` и защита `SessionId`
Вместо одного `RwLock<HashMap<PeerId, Sender>>` (lock contention + баг удаления новой сессии при закрытии старой):
- Подписчики канала разбиты на **`16` шардов** (`shards: [parking_lot::Mutex<HashMap<SessionId, mpsc::Sender<Arc<Bytes>>>>; 16]`, индекс `session_id as usize & 15`, **ноль `.await` под мьютексом**).
- `ChannelCore` под отдельным коротким `parking_lot::Mutex` хранит `head_seq`, `ring_buffer: VecDeque<(u64, Arc<Bytes>)>` (`cap = 1024`) и `dedup`.
- **Порядок `Subscribe`:** (1) вставить `(session_id, tx)` в `shards[sid & 15]` (unlock) → (2) захватить `ChannelCore`, вычислить `ChannelSync` и диапазон `(replay_start..=replay_end)` (unlock).
- **Порядок `Broadcast`:** (1) захватить `ChannelCore`, инкрементировать `head_seq`, записать в `ring_buffer` (unlock) → (2) последовательно пройти по 16 шардам с `try_send`.
- **Доказательство отсутствия дыры и deadlock:** замки никогда не берутся вложенно (deadlock невозможен). Любое сообщение `M` с `seq > replay_end` было записано в `ChannelCore` *после* снапшота клиента → значит `session_id` уже был вставлен в `shards[sid & 15]` *до* обхода шардов этим broadcast → клиент гарантированно получит `M`.
- **Ленивая потоковая отдача replay (`conn.rs`):** `conn.rs` **не** аллоцирует `Vec` на 1024 элемента и не переполняет `mpsc(32)`. Он держит курсор `replay_cursor..=replay_end` (макс. `MAX_WS_REPLAY = 200` или `50` для хвоста `GapReset`), подтягивает из `ChannelCore` по `32` фрейма и пишет их в WS-поток перед дренированием live `mpsc::Receiver(32)` (при перекрытии клиент молча отбрасывает дубли по `seq <= last_applied_seq`).
- **Уникальный `SessionId` против half-open дублей:** все подписки и записи в `PresenceTable` привязаны к монотонному `session_id: u64`. Если тот же `peer_id` открывает новую сессию `sid_new`, сервер принудительно закрывает `sid_old` с кодом `4409 ReplacedByNewSession`. При очистке `sid_old` удаляется только `sid_old` (никогда `sid_new`!).

### 3.2 Клиентский автомат `last_applied_seq`
На каждый входящий `ChatMsg { channel_id, seq, .. }`:
- `seq <= last_applied_seq` → **игнорировать** (дедуп перекрытия replay/live).
- `seq == last_applied_seq + 1` → добавить в `VecDeque(500)`, обновить `last_applied_seq = seq`.
- `seq > last_applied_seq + 1` → отправить `SyncFrom { channel_id, last_applied_seq }` (rate-limit 1 раз в 2 с).

### 3.3 Идемпотентность отправки (`OUTBOX_MAX_AGE_MS < DEDUP_TTL_MS` + переживание рестарта)
- **На клиенте:** `pending_outbox: VecDeque<PendingMsg>` (`cap = 32`). Каждое сообщение получает уникальный `client_msg_id: u64` (`(boot_csprng_u32 << 32) | seq_u32`) и **жёсткий срок авто-ретрая `OUTBOX_MAX_AGE_MS = 120_000` (2 минуты)** — строго меньше серверного `DEDUP_TTL_MS = 300_000` (5 минут)!
  - Если за 2 минуты связь не восстановилась, сообщение переходит в статус `Failed (Повторить вручную)` и **не** ретраится автоматически (ручной повтор генерирует новый `client_msg_id`). Авто-ретрай математически **всегда** попадает внутрь 5-минутного окна `dedup`.
- **На сервере:** bounded LRU/ring `dedup: HashMap<(u64 /* peer_id */, u64 /* client_msg_id */), (u64 /* seq */, u64 /* ts_ms */)>` (`cap = 50 000`, `TTL = 5 мин`, `~2.4 МБ`).
  - **Переживание `SIGTERM` рестарта:** `(peer_id, client_msg_id)` сохраняются в SQLite таблице `messages` (составной индекс `(peer_id, client_msg_id)`). При старте сервера все записи за последние **5 минут** прогреваются в RAM `dedup` — плановый деплой никогда не плодит дубли от in-flight ретраев!
- При получении `ChatAck { client_msg_id, seq, status: Ok | Dedup }` клиент удаляет элемент из `pending_outbox`; если `seq` уже есть в `VecDeque`, локальная карточка просто исчезает без дубля.

---

## 4. Слой 3 — Быстрый реконнект (`<200–400 мс`), OS Network Events и Anti-Thundering-Herd

### 4.1 Бюджет задержки одиночного реконнекта (`140–390 мс`)
1. Детект смены маршрута/интерфейса ОС (debounce): `50–150 мс`
2. TCP SYN/SYN-ACK (`1 RTT`, РФ/Европа): `30–60 мс`
3. `TLS 1.3` Session Resumption PSK ticket (`1 RTT`): `30–60 мс`
4. `HTTP/1.1 WS Upgrade` + `ClientResume` + `ServerWelcome` + replay (`1–2 RTT`): `30–120 мс`
- **Итого:** `~140–390 мс`.

### 4.2 Windows OS Network Watcher (`apps/launcher/src-tauri/src/net/os_watch.rs`)
Используем крейт `windows = "0.58"` (`Win32_NetworkManagement_IpHelper`, `Win32_Networking_WinSock`) с подпиской на `NotifyIpInterfaceChange` **и** `NotifyRouteChange2`.
- **5 железных правил (без UAF, без deadlock, с поддержкой split-tunnel VPN):**
  1. Callback работает на Win32 threadpool — внутри **ноль** `.await` и **ноль** `Mutex`, только `AtomicBool` + `tokio::sync::Notify::notify_one()`.
  2. **UAF-безопасный `Drop`:** контекст хранится в `Arc<OsWatchContext>` (`Arc::into_raw` при регистрации). В `Drop` **СНАЧАЛА** вызывается `CancelMibChangeNotify2(handle)` (он синхронно ждёт окончания всех активных Win32 коллбеков, вызывается строго вне callback-потока!), и **ТОЛЬКО ПОСЛЕ** его возврата освобождается указатель через `unsafe { Arc::from_raw(ptr) }`.
  3. **Debounce `150–200 мс`** (гасит пачки по 5–15 событий при смене Wi-Fi).
  4. **Умная реакция (работает и для Wi-Fi, и для split-tunnel WireGuard/Amnezia/v2ray, игнорирует WSL2/Hyper-V шум):**
     - Если `NetClient` сейчас **`Disconnected` / спит в backoff** → немедленно разбудить `Notify` и начать переподключение с micro-jitter `50–250 мс` (rate-limit `<= 1 раза в 2 с`).
     - Если `NetClient` сейчас **`Connected`** → отправить 5-байтный **active `Ping` probe** на текущий сокет с дедлайном **`800 мс`**. Если `Pong` пришёл → сокет жив (WSL2/Hyper-V шум проигнорирован); если `Pong` не пришёл за `800 мс` → мгновенный drop сокета + свежий DNS lookup + реконнект (ловит даже тихий обрыв внутри split-tunnel VPN!).
  5. **Rate-limit:** не более **1 принудительного реконнекта за 2 секунды**.

### 4.3 Truncated Exponential Backoff с Full Jitter + `ServerDrain`
```rust
// BASE = 250 ms, CAP_MAX = 30_000 ms
let exp = attempt.min(7);
let cap_ms = 30_000u64.min(250u64 << exp);
let sleep_ms = rng.gen_range(0..=cap_ms); // FULL JITTER
```
- **Сброс `attempt = 0`:** **ТОЛЬКО** если сессия прожила стабильно **`>= 10 секунд`** после `ServerWelcome` (защита от шторма при краш-лупе сервера).
- **`ServerDrain { reconnect_min_ms, reconnect_max_ms }`:** при плановом рестарте клиент берёт `rand_uniform(min..=max)` (по умолчанию `0..12_000 мс`) и уходит в управляемую паузу (~830 handshakes/s на 10 000 клиентах).

### 4.4 Piggybacked Keepalive (убийца half-open TCP за NAT/CGNAT)
- Интервал idle на клиенте: **`35 с + rand(-5..=+5 с)`** строго от **`last_rx`** (любой входящий фрейм сбрасывает таймер).
- При просрочке `last_rx` → 5-байтный `Ping { nonce }`, `pong_deadline = now + 10s`. Нет `Pong` → drop + reconnect.
- Сервер: жёсткий idle read timeout **`90 с`**.

---

## 5. Слой 4 — Клиент в Rust (`src-tauri`) и `UiGate` (0 вреда для FPS в FNV)

### 5.1 Проверенный CSP для Tauri v2.13.1 на Windows WebView2
По исходникам `tauri-2.13.1/src/manager/mod.rs:54-106` и `tauri-utils-2.11.1/src/config.rs:3296`, Tauri v2.13 **не** добавляет `ipc:` / `http://ipc.localhost` автоматически в `connect-src`. Использование `connect-src 'none'` ломает быстрый нативный WebView2 IPC (`custom_protocol_ipc_blocked = true` → медленный `postMessage` fallback + CSP warning на каждый `invoke()`).

Каноническая политика в `apps/launcher/src-tauri/tauri.conf.json`:
```json
"csp": "default-src 'self'; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:"
```
- Быстрый нативный Tauri IPC (`invoke`) работает без деградации и предупреждений.
- Любые внешние `fetch("https://...")`, `new WebSocket("wss://...")`, `XMLHttpRequest`, `EventSource` из React или будущего скина `poehali.dev` **намертво заблокированы** WebView2.

### 5.2 Трёхрежимный `UiGate` (`apps/launcher/src-tauri/src/net/ui_gate.rs`)
Отслеживаем `tauri::WindowEvent` (`Focused`, `Resized`) + `is_minimized()` / `is_visible()`:
1. **`Hidden / Minimized`** (игрок в полноэкранном FNV, лаунчер свёрнут):
   - `app.emit` → **0 событий/сек**; входящие `ChatMsg` копятся в `VecDeque(500)` + `dirty_mask: AtomicU8`.
   - На сервер уходит `SetViewState { VISIBLE=0, PRESENCE_TAB_OPEN=0 }`.
2. **`VisibleUnfocused`** (второй монитор при игре в фокусе на первом):
   - `ChatMsg` батчатся и уходят раз в **`500 мс`** одним событием `net:chat_batch`; `Presence`/`OnlineCount` — раз в **`5 с`**.
3. **`Focused`**:
   - При возврате `Hidden -> Visible/Focused` UI **один раз** вызывает `net_sync_chat_since(channel_id, after_seq)` → вся дельта применяется за **1 render pass**.
   - При флуде `net:chat_batch` коалесцируется окном **`100–250 мс`**.

### 5.3 Связка с `MoLo.Core.dll`, оффлайн-тумблер и фронтенд (`apps/launcher/src/`)
- В `SocialProfileConfig` (`config.rs`) добавить `net_enabled: bool` (по умолчанию `true`, когда задан серверный URL, и `false` при пустом URL / ручном «Автономном режиме») + опциональный `server_url: Option<String>` (и env override `MOLO_NET_URL` для dev/тестов).
- При переходе `BridgeConnectionState` (`Connected` ↔ `Disconnected`) уведомлять `NetHandle` (debounce `2 с`, уважая `share_game_activity`).
- Новые Tauri-команды: `net_get_status`, `net_connect`, `net_disconnect`, `net_send_chat`, `net_sync_chat_since`, `net_set_view_state`, `net_fetch_presence_page`, `net_fetch_history`.
- В React (`src/hooks/useSocial.ts`, `GlobalChatDock.tsx`, `CompanionsView.tsx`):
  - **Виртуализация списков** (~25–30 видимых DOM-строк независимо от 500 сообщений).
  - Никакого `[...prev.slice(-499), item]` на одиночный фрейм — только батч-обновления.
  - Честный статус: `В сети (24 мс)` / `Переподключение...` / `Заменено другой сессией` / `Офлайн (автономный режим)` + плашка `GapReset`.

---

## 6. Слой 5 — Сервер (`services/molo-chat-server/`): 10 000 онлайн на `1 vCPU / 1 GB RAM`

### 6.1 Архитектура соединения, размер future и точный бюджет RAM
- **Одна `tokio::select!` задача на соединение** (запрещены `tokio::io::split`, `unbounded_channel` и стековые массивы `[u8; 4096]` через `.await`!).
- Буфер чтения на куче: `BytesMut::with_capacity(512)` с периодическим `shrink_to(1024)` после пиков. **Unit-тест обязан проверять `std::mem::size_of_val(&handle_conn_future) <= 4096`.**
- **`rustls::ServerConnection::set_buffer_limit(Some(4096))`** сразу после создания соединения.
- **Backpressure:** строго `mpsc::channel::<Arc<Bytes>>(32)` + `try_send()`. При `TrySendError::Full` → закрыть сокет с кодом `4408 SlowConsumer`.

| Слой памяти | На 1 сокет | На 5 000 онлайн | На 10 000 онлайн |
|---|---|---|---|
| Kernel `struct sock` + `sysctl` `tcp_rmem/wmem` | ~4–8 КБ | 20–40 МБ | 40–80 МБ |
| `rustls::ServerConnection` (`buffer_limit=4096`) | ~8–10 КБ | 40–50 МБ | 80–100 МБ |
| WS buffers (heap `<=4 КБ`) + `tokio` task (`<=4 КБ`) + `mpsc(32)` | ~4–6 КБ | 20–30 МБ | 40–60 МБ |
| ОС Debian 12 minimal + kernel slab + бинарник | фикс. | ~180 МБ | ~180 МБ |
| Ring (10×1024) + SessionMap + Dedup(50k) + `used_challenges` (<=1 МБ) + SQLite cache (4 МБ) | фикс. | ~36 МБ | ~36 МБ |
| **ИТОГО** | **~16–24 КБ** | **~296–336 МБ** | **~376–456 МБ / 1024 МБ** |

### 6.2 `sysctl`, `systemd` и локальные метрики
```ini
# /etc/sysctl.d/99-molo-net.conf
net.ipv4.tcp_rmem = 4096 16384 65536
net.ipv4.tcp_wmem = 4096 16384 65536
net.core.somaxconn = 4096
net.ipv4.tcp_max_syn_backlog = 4096
net.ipv4.ip_local_port_range = 10240 65535
fs.file-max = 200000
```
- `systemd`: `LimitNOFILE=65536`, `MemoryMax=850M`, `KillSignal=SIGTERM`, `TimeoutStopSec=15`.
- `/metrics` (Prometheus text): слушает **строго на `127.0.0.1:9100`** (никогда на публичном `:443`).

### 6.3 Двухконтурный ленивый ростер «Сообщники» и детерминированная сверка `page_rev`
Один глобальный тикер:
- **Контур А (`VISIBLE=1, PRESENCE_TAB_OPEN=0` — ~92–98%):** `OnlineCount { total, in_game }` раз в **`10–15 с`** только при изменении (`~15 КБ/с` на 10k онлайн).
- **Контур Б (`VISIBLE=1, PRESENCE_TAB_OPEN=1` — ~2–8%):** раз в **`3–5 с`** собирается **один** общий `Arc<Bytes>` кадр `PresenceBatchDelta` с двойным ограничением **`<= 40` записей И `<= 3400 B`**. Если накопилось больше → `overflow: true`.
- **Точный протокол сверки `PresencePageResp` vs `PresenceBatchDelta` на клиенте:**
  - `PresencePageResp` возвращает `rev` снапшота; клиент запоминает `page_rev = resp.rev`.
  - Входящая `PresenceBatchDelta { rev, .. }`:
    - `delta.rev <= page_rev` → **игнорировать** (устаревшая дельта до снапшота).
    - `delta.rev > page_rev + 1` или `delta.overflow == true` → выставить `page_stale = true` и запланировать **один** `PresencePageReq` через jitter `1–3 с` (rate-limit `1 / 5 с`).
    - `delta.rev == page_rev + 1 && !delta.overflow`:
      - **Страница 1 (`cursor == 0`):** применить `removes` + `upserts`, прошедшие текущий клиентский фильтр `(filter_edition, filter_in_game)`, обновить/вставить наверх, обрезав список до `limit`.
      - **Страница 2+ (`cursor > 0`):** применять только `removes` и обновления уже видимых `peer_id` (не вставлять чужих с других страниц!), показывать ненавязчивый бейдж «Список обновился · Обновить».

### 6.4 Stateless Auth (PoW + Anti-Replay + Ed25519), Slowloris и CGNAT-safe антиспам
1. **Challenge + Anti-Replay (`GET /v1/challenge` → `POST /v1/token`):**
   - Сервер выдаёт `(challenge_id: u64, ts_sec: u64, difficulty: u8, mac: [u8; 16])`, где `mac = HMAC-SHA256(secret, challenge_id || ts_sec || difficulty || ip_prefix)[..16]` (`ip_prefix` = `/24` для IPv4, `/48` для IPv6 — CGNAT-safe).
   - `difficulty = 18` нулевых бит SHA-256 в норме (~30–100 мс на клиенте), адаптивно повышается до `20` бит при нагрузке `> 50 req/s` на `/v1/token`.
   - **Защита от Replay:** two-generation `used_challenges` ring-set (2 поколения по `60 с`, cap `65 536` ID ≈ `<= 1 МБ`): повторная отправка того же `challenge_id` немедленно получает `409 Conflict`.
   - **Часы только серверные:** `ts_sec` и `exp` (14–30 дней) проверяются **исключительно сервером** — сбитые часы на ПК игрока никогда не ломают авторизацию. Если до `exp` `< 3 дней`, `ServerWelcome` выставляет `token_refresh_recommended = true`.
   - **Ротация ключей и `peer_id`:** сервер хранит 2 активных ключа Ed25519 (`kid`: current + previous); `peer_id` — CSPRNG non-zero `u64`; `revocation_set: HashSet<u64>` в RAM + таблица `revocations` в SQLite (`0` DB reads при WS-коннекте!).
2. **Анти-Slowloris:** таймауты `5 с` на TLS / HTTP Upgrade / первый `ClientResume`, глобальный `Semaphore::new(256)` на одновременные handshakes.
3. **CGNAT-friendly IP-лимиты:** `max_established_per_ip = 24..32` (никогда `1..2`!), `new_conn_rate_per_ip` (`burst = 12, refill = 2/s`), `/v1/token` (`burst = 3, refill = 1 / 10 мин` + лимит на `/24`).
4. **Per-session Token Buckets:**
   - `ChatSend`: `burst = 5, refill = 1 / 2 s` + 15-секундный антидубль текста через **8-байтный хэш** нормализованной строки + timestamp (`16 Б`/сессию!) + лимит `<= 1` URL.
   - `SetViewState`: `burst = 4, refill = 1 / 5 s`.
   - `UpdateActivity`: `burst = 3, refill = 1 / 10 s`.
   - `PresencePageReq`: `burst = 3, refill = 1 / 3 s`.

### 6.5 Персистентность SQLite WAL (`ENOSPC`-устойчивость и авто-прунинг)
- Выделенный OS-поток (`std::thread::spawn`) + `std::sync::mpsc::sync_channel(1024)`.
- **Из горячего пути (`ChannelCore`) строго неблокирующий `try_send(...)`!** При `TrySendError::Full` или ошибке `SQLITE_FULL` / `ENOSPC` в writer-потоке: инкремент метрики `molo_storage_dropped_total` и переход в **degraded in-memory mode** с повторной попыткой записи раз в `10 с` — живой чат **никогда не зависает и не падает**.
- Прагмы: `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-4096; PRAGMA busy_timeout=5000;`.
- Батч-транзакция `BEGIN IMMEDIATE ... COMMIT` раз в `1–2 с` или каждые `64` сообщения.
- **Авто-прунинг раз в час:** хранить `<= 50 000` сообщений на канал (или 30 дней), удалять пачками по `500` строк + `PRAGMA wal_checkpoint(PASSIVE)`.
- **При старте сервера:** загрузить `MAX(seq)`, последние `1024` сообщений на канал, таблицу `revocations` и 5-минутное окно `(peer_id, client_msg_id)` в `dedup`.
- **При `SIGTERM`:** `ServerDrain` → пауза `2 с` → дренаж writer-очереди → `PRAGMA wal_checkpoint(TRUNCATE)` → выход.

---

## 7. Поэтапный план реализации (Фазы 0–7, строгий TDD)

### Фаза 0: Канонический протокол (`shared/schemas/net-v1.md` + `shared/molo-net-proto/` + `services/Cargo.toml`)
- **Делаем:** `net-v1.md`, workspace `services/Cargo.toml`, `#![forbid(unsafe_code)]` крейт `molo-net-proto`: 1-байтный header `[ver:2b|opcode:6b]`, все 15 опкодов `0x01..0x0F`, WS Close Codes `4400..4429`, двойной лимит упаковки `<= 40` / `<= 3400 B` для presence, `sanitize.rs`.
- **Тесты (RED → GREEN):** round-trip всех 15 опкодов, отказ на `>4096 B`, проверка что `PresenceBatchDelta` / `PresencePageResp` с 24-символьной кириллицей не вылезают за `3400 B`, Bidi `\u{202E}` / zero-width / control-char санитайз.

### Фаза 1: Ядро сервера (`services/molo-chat-server` — 16-shard Channel + Storage + Drain)
- **Делаем:** `channel.rs` (16 шардов `parking_lot::Mutex` по `SessionId` + `ChannelCore`, `MAX_WS_REPLAY = 200`, `dedup` 50k/5 мин), `conn.rs` (единая `tokio::select!`, heap `BytesMut`, ленивый replay по 32 фрейма, `mpsc(32)` + `4408 SlowConsumer`, `4409 ReplacedByNewSession`), `storage.rs` (OS writer thread, неблокирующий `try_send`, `ENOSPC` degraded mode, hourly pruning, прогрев 5-мин `dedup` при старте, `/history`), `SIGTERM` `ServerDrain`.
- **Тесты:** `size_of_val(&handle_conn_future) <= 4096`, конкурентный `subscribe-before-replay` (`0` дыр/`0` дублей), сохранение `dedup` через рестарт сервера, `GapReset` со стримингом `<= 50` отдельных `ChatMsg` фреймов (`< 4096 B`), `4409` при дубле `peer_id`, `4408` `SlowConsumer`, `ENOSPC` / full queue не блокирует чат.

### Фаза 2: Безопасность, PoW, TLS 1.3 и Anti-Abuse (`http.rs`, `auth.rs`, `limits.rs`, `metrics.rs`)
- **Делаем:** `hyper` 1.x REST + `fastwebsockets` WS upgrade на `:443`, `rustls` (`aws_lc_rs`, `Ed25519`/`ECDSA P-256`, `Ticketer::new()`, `set_buffer_limit(Some(4096))`), `GET /v1/challenge` + `POST /v1/token` (two-gen `used_challenges` anti-replay, адаптивная сложность `18->20`, 2 `kid`), таймауты `5 с` / `90 с`, `Semaphore(256)`, CGNAT-safe IP-лимиты (`24..32`), per-session buckets + 8B text-hash дедуп, `127.0.0.1:9100/metrics`.
- **Тесты:** PoW replay возвращает `409 Conflict`, TLS 1.3 `HandshakeKind::Resumed`, ротация `kid` (current + previous), `4403` revocation, Slowloris `<= 5 с`, CGNAT (20 с одного IP проходят, 33-й режется), per-session flood & duplicate text.

### Фаза 3: Двухконтурный ленивый ростер (`presence.rs`)
- **Делаем:** глобальный тикер `OnlineCount` (`10–15 с`), глобальный тикер `PresenceBatchDelta` (`3–5 с`, 1 `Arc<Bytes>`, `<= 40` и `<= 3400 B`, `overflow: true`), пагинированный `PresencePageReq` → `PresencePageResp (0x0F)`.
- **Тесты:** `HIDDEN` получает `0` фреймов; `VISIBLE && !PRESENCE_TAB_OPEN` получает только `OnlineCount`; байтовый лимит `3400 B` при 24-символьных кириллических никах выставляет `overflow = true` и остаётся `< 4096 B`.

### Фаза 4: Клиентский `NetClient` Actor + Windows OS Watcher (`apps/launcher/src-tauri/src/net/`)
- **Делаем:** `auth.rs` (PoW solver + `net-session.json` в `%LOCALAPPDATA%`), `ws.rs` (TLS 1.3 PSK + `TCP_NODELAY` + single `select!`), `actor.rs` (`ClientResume`, `OUTBOX_MAX_AGE_MS = 120s`, Close Code FSM `4400..4429`, piggybacked keepalive `35±5 с` / `10 с`, Full Jitter со сбросом `attempt` только после `>= 10 с`, `ServerDrain`), `os_watch.rs` (`NotifyIpInterfaceChange` + `NotifyRouteChange2` + UAF-safe `Drop` + `800 ms Ping` probe + `<=1/2с` limit).
- **Тесты:** mock-сервер в `cargo test`: реконнект после `RST` без дыр/дублей, `GapReset` не триггерит ложный `SyncFrom`, `OUTBOX_MAX_AGE_MS = 120s` переводит старые в manual retry, `4409` и `4403` останавливают реконнекты, `4401` перевыпускает токен, 100× create/drop `OsWatcher` без UAF/deadlock, `net_enabled = false` не создаёт сокетов.

### Фаза 5: `UiGate`, интеграция с `MoLo.Core` и виртуализированный UI (`apps/launcher/`)
- **Делаем:** `ui_gate.rs` (`Hidden` / `VisibleUnfocused` / `Focused`), `state.rs` (`page_rev` reconciliation для стр. 1 vs стр. 2+), связка `BridgeConnectionState -> UpdateActivity`, команды `net_*`, канонический CSP `default-src 'self'; connect-src ipc: http://ipc.localhost; ...`, `src/hooks/useSocial.ts`, виртуализация `GlobalChatDock.tsx` и `CompanionsView.tsx` + тумблер «Автономный режим».
- **Тесты:** Rust тесты `UiGate` и `page_rev` reconciliation, Vitest (`useSocial`, `GapReset`, `4409`, `Sending` → `Ok`/`Dedup`, оффлайн-тумблер), полный `tools/build.ps1` (`VERIFIED_NO_CFG_DEV`).

### Фаза 6: Стресс-тест на 10 000 коннектов (`services/molo-net-loadgen/`) и живая проверка
- **Делаем:** `molo-net-loadgen` с биндингом на несколько loopback IP (`127.0.0.1..4`, обход лимита ~16k эфемерных портов Windows 11) и 5 обязательными хаос-сценариями:
  1. `10 000` одновременных TLS+WS соединений (замер `VmRSS` + `/proc/net/sockstat` ≤ 500 МБ на Linux/WSL2/VPS).
  2. Шторм `SIGTERM` (`ServerDrain`) и `SIGKILL` — `0` дыр, `0` дублей, `0` OOM.
  3. `50` заторможенных клиентов → `4408 SlowConsumer`, остальные `9 950` с p99 `< 100 мс`.
  4. Потеря `ChatAck` (включая рестарт сервера внутри 5-мин окна `dedup`!) + переполнение `MAX_WS_REPLAY` → `GapReset` + `/history`.
  5. Живая проверка на Windows 11 + Steam FNV PCR: смена сети (`< 400 мс`) + `live_pcr_smoke` (`601/601` файлов игры не тронуты!).

### Фаза 7: Деплой-конфиги и финальное Whole-Branch ревью
- **Делаем:** `99-molo-net.conf`, `molo-chat-server.service`, инструкция по `ECDSA P-256` ACME-сертификатам с ротацией через `ServerDrain`, обновление `docs/HANDOFF.md` и `GEMINI.md`, финальное whole-branch ревью на `pro`.

---

## 8. Журнал адверсариального аудита (11/11 дыр закрыто)

| # | Найденная дыра | Критичность | Закрытие в плане |
|---|---|---|---|
| 1 | `connect-src 'none'` ломает быстрый WebView2 IPC (`http://ipc.localhost`, подтверждено по `tauri-2.13.1/src/manager/mod.rs`) | Critical | Раздел 5.1: `connect-src ipc: http://ipc.localhost` (быстрый IPC + 100% блок внешних WS/HTTP) |
| 2 | `GapReset { tail: Vec<ChatMsg> }` в `ServerWelcome` (~102 КБ) нарушал `MAX_WS_MESSAGE_BYTES = 4096`; не было опкода `PresencePageResp`; кириллица в 64 `PeerEntry` вылезала за 4 КБ | Critical | Раздел 2.2, 2.4: `[ver:2b\|opcode:6b]`, опкод `0x0F`, `GapReset` только метаданные + отдельные `ChatMsg`, двойной лимит `<=40` и `<=3400 B` |
| 3 | `SIGTERM` стирал RAM `dedup`, а авто-ретрай клиента старше 5 мин плодил дубли | Critical | Раздел 3.3, 6.5: `OUTBOX_MAX_AGE_MS = 120s < DEDUP_TTL = 300s` + прогрев 5-мин `dedup` из SQLite WAL при старте |
| 4 | `RwLock<HashMap<PeerId>>` contention, amplification на replay 1024 фреймов и убийство новой сессии при закрытии старого сокета | Critical | Раздел 3.1, 2.5: 16 шардов `parking_lot::Mutex` по `SessionId`, `MAX_WS_REPLAY = 200` (стрим по 32), `4409 ReplacedByNewSession` |
| 5 | Отсутствовало разделение временных и терминальных ошибок auth/ban/version/duplicate session | Important | Раздел 2.5: полная таблица WS Close Codes `4400..4429` + анти-пинг-понг `4409` |
| 6 | Replay-атака на stateless PoW challenge + зависимость от часов ПК игрока + ротация ключей | Critical | Раздел 6.4: two-gen `used_challenges` (60s, cap 65k), адаптивная сложность `18->20`, серверные часы, 2 `kid`, CSPRNG `peer_id` |
| 7 | Не было определено сосуществование REST и WS на `:443`, ротация TLS 1.3 STEK и изоляция `/metrics` | Important | Раздел 2.1, 6.2: `hyper` 1.x upgrade → чистый `fastwebsockets`, `rustls::Ticketer`, `/metrics` только на `127.0.0.1:9100` |
| 8 | Гонка `PresencePageResp` vs `PresenceBatchDelta` и раздувание стр. 2+ | Important | Раздел 6.3: строгие правила `page_rev` (стр. 1 фильтрованный upsert, стр. 2+ только update/remove + бейдж) |
| 9 | Риск UAF при `Drop` в `os_watch.rs` и тихий обрыв внутри split-tunnel VPN | Important | Раздел 4.2: `CancelMibChangeNotify2` строго ДО `Arc::from_raw`, active `800 ms Ping` probe при `Connected` |
| 10 | Блокирующий `sync_channel::send` при `ENOSPC` вешал Tokio worker; нет pruning БД и компактного text-hash | Important | Раздел 6.4, 6.5: строго `try_send` + degraded in-memory mode + hourly pruning `50k`/канал + 8B text hash |
| 11 | Раздутие размера `tokio` future, лимит ~16k эфемерных портов на Windows 11 в loadgen, риск сломать `tools/build.ps1` общим workspace | Important | Раздел 1, 6.1, 7 (Ф.6): тест `size_of_val <= 4096`, `127.0.0.1..4` в loadgen, отдельный `services/Cargo.toml`, тумблер `net_enabled` |
