# `#MojaveWithLove` (`MoLo`) `v0.3` — Мастер-план сетевой архитектуры и неткода (Глобальный чат + «Сообщники»)

> **Дата:** 2027-01-01
> **Статус:** Готов к жёсткому адверсариальному аудиту перед стартом реализации `v0.3`
> **Опорный аудит:** `docs/superpowers/specs/2027-01-01-adversarial-social-network-review.md`
> **База кодовой ветки:** `MoLo v0.2` (`feat/v0.2-launcher-suite` → `main`), оффлайн-UI уже развязан через `src/hooks/useSocialPreview.ts`, `src/views/CompanionsView.tsx`, `src/components/GlobalChatDock.tsx` и `src/styles/theme.css`.

---

## 0. Цель, легальные инварианты и жёсткие SLO

### 0.1 Ненарушимые правила проекта (`GEMINI.md`)
- **ZERO Bethesda Assets:** ни одного ванильного ассета игры в репозитории или на сервере (`tools/verify-legal.ps1` обязателен перед каждым коммитом).
- **Non-Destructive Game Folder:** сетевой клиент и лаунчер **никогда** не пишут в папку Steam/GOG/Epic FNV. Все кэши, токены и настройки сети живут строго в `%LOCALAPPDATA%\MojaveWithLove\`.
- **Universal Editions & ZERO Steam Auth:** равная поддержка `SteamPCR (22490)`, `SteamWW (22380)`, `GOG`, `Epic` и любых 0-DLC установок. Никаких Steam Web API тикетов и никакого `steam_appid.txt`.
- **Zero-Network in WebView2:** весь сетевой стек живёт исключительно в Rust (`apps/launcher/src-tauri/src/net/`). React/WebView2 (`poehali.dev` скин в будущем) физически не может открывать внешние сокеты.

### 0.2 Количественные целевые SLO

| Метрика | Целевой порог (Hard Gate) | Примечание |
|---|---|---|
| Реконнект одного клиента (обрыв / смена Wi-Fi) | **`< 200–400 мс` (p95)** | OS debounce + TCP + TLS 1.3 PSK + Upgrade/Resume |
| Потери / дубли сообщений при реконнекте | **`0` дыр, `0` дублей** | В пределах `RING_CAP = 1024`; глубже — явный `GapReset` |
| Клиентская RAM под сеть в фоне | **`<= 2 МБ`** | Rust `tokio` + `rustls` + `VecDeque(500)` |
| Клиентский CPU во время игры в FNV (`Hidden`) | **`< 0.1%` CPU, `0` `app.emit`/с** | `0` пробуждений GPU compositor, `0` V8 GC спайков |
| Ёмкость 1 VPS (`1 vCPU / 1 GB RAM`, ~\$4–6/мес) | **`5 000–10 000+` онлайн** | Суммарно `<= 500 МБ` user RSS + kernel `sk_buff` (`>50%` запаса) |
| Шторм реконнекта 10 000 клиентов (`SIGTERM`/`SIGKILL`) | **Без OOM и без CPU lockup** | `ServerDrain` + Full Jitter + `Ed25519`/`ECDSA P-256` |
| Изоляция медленных клиентов (3G/потери) | **`0` задержек для остальных** | `mpsc(32)` + `try_send()` + мгновенный `SlowConsumer` kick |

---

## 1. Топология монорепозитория и границы модулей

```text
MojaveWithLove/
├── shared/
│   ├── schemas/
│   │   ├── ipc-v1.schema.json          # Локальный Named Pipe IPC (без изменений)
│   │   └── net-v1.md                   # Каноническая спецификация бинарного протокола MoLo Net v1
│   └── molo-net-proto/                 # Общий Rust-крейт (#![forbid(unsafe_code)])
│       ├── Cargo.toml                  # serde, rmp-serde, bytes, thiserror
│       └── src/
│           ├── lib.rs                  # Константы лимитов, Header (1B), encode/decode
│           ├── frames.rs               # Все ClientFrame / ServerFrame структуры (tuple encoding)
│           └── sanitize.rs             # Фильтр управляющих, Bidi-override и zero-width символов
├── services/
│   ├── molo-chat-server/               # Самодостаточный stateful-сервер (1 бинарник, 0 Postgres/Redis)
│   │   ├── Cargo.toml                  # tokio, tokio-rustls, fastwebsockets, ed25519-dalek, rusqlite, sha2, bytes
│   │   ├── deploy/
│   │   │   ├── 99-molo-net.conf        # sysctl тюнинг ядра Linux
│   │   │   └── molo-chat-server.service# systemd unit (LimitNOFILE=65536, hardening)
│   │   └── src/
│   │       ├── main.rs                 # CLI/config, TLS acceptor, graceful SIGTERM drain
│   │       ├── auth.rs                 # Stateless PoW (POST /v1/token) + Ed25519 token + revocation_set
│   │       ├── limits.rs               # Handshake semaphore(256), CGNAT-safe IP limiter, per-session buckets
│   │       ├── channel.rs              # Линеаризация head_seq, VecDeque ring(1024), subscribe-before-replay, dedup LRU
│   │       ├── presence.rs             # Двухконтурный ленивый ростер (OnlineCount + PresenceBatchDelta)
│   │       ├── conn.rs                 # Единая tokio::select! задача на сокет (без split, bounded mpsc(32))
│   │       ├── storage.rs              # Выделенный OS-поток SQLite WAL + батч-транзакции + HTTP history read
│   │       └── metrics.rs              # Localhost-only /metrics (Prometheus text format)
│   └── molo-net-loadgen/               # Стресс- и хаос-стенд на 10 000 реальных TLS+WS соединений
│       └── src/main.rs                 # Сценарии: 10k idle, mass kill/drain, 50 slow consumers, ACK drop, GapReset
└── apps/launcher/
    ├── src-tauri/
    │   ├── Cargo.toml                  # + molo-net-proto, tokio-rustls, fastwebsockets, rand, Win32 IpHelper/WinSock
    │   ├── tauri.conf.json             # CSP: default-src 'self'; ...; connect-src 'none' (проверить ipc.localhost!)
    │   └── src/
    │       ├── net/
    │       │   ├── mod.rs              # Публичный фасад NetHandle в AppState
    │       │   ├── actor.rs            # Главный цикл NetClient (connect, resume, full jitter, heartbeat, drain)
    │       │   ├── ws.rs               # TLS 1.3 (PSK tickets) + TCP_NODELAY + WS Upgrade + single select!
    │       │   ├── os_watch.rs         # Windows NotifyIpInterfaceChange + NotifyRouteChange2 + debounce + probe
    │       │   ├── auth.rs             # PoW solver + хранение net-session.json в %LOCALAPPDATA%
    │       │   ├── state.rs            # VecDeque(500)/канал, pending_outbox(32), last_applied_seq, presence page
    │       │   └── ui_gate.rs          # UiGate (Hidden / VisibleUnfocused / Focused), batch coalescer, dirty_mask
    │       └── commands.rs             # net_* команды + проброс BridgeConnectionState -> NetClient activity
    └── src/
        ├── api/tauri.ts                # Типизированные обёртки net_* команд и событий chat:batch / presence:batch
        ├── hooks/useSocial.ts          # Замена/апгрейд useSocialPreview.ts (0 сетевых API, только invoke + batch)
        ├── components/GlobalChatDock.tsx # Виртуализация списка + статус соединения + GapReset плашка + retry
        └── views/CompanionsView.tsx    # Пагинация/фильтр сообщников + OnlineCount + честный офлайн fallback
```

---

## 2. Слой 1 — Транспорт и бинарный Wire-протокол `MoLo Net v1`

### 2.1 Транспорт и криптография (DPI/CGNAT-устойчивая база)
- **Протокол:** `WSS` поверх `TCP 443`, `TLS 1.3`, `ALPN: ["http/1.1"]`, классический `RFC 6455` HTTP Upgrade. Никаких нестандартных портов и никакого обязательного UDP/QUIC (высокий риск троттлинга/блокировки на ТСПУ/DPI в РФ/СНГ).
- **Сокетные флаги:** `TCP_NODELAY = true` на клиенте и сервере (убирает 40–200 мс задержку Nagle+DelayedACK на коротких фреймах), kernel `TCP_KEEPALIVE` как последняя страховка.
- **Сертификат сервера:** **строго `Ed25519` или `ECDSA P-256`** (`~50–150 µs` на подпись; `RSA-2048/4096` запрещён, так как в 10× медленнее и убивает 1 vCPU при реконнект-шторме).
- **TLS 1.3 Session Resumption:** включить серверные session tickets (с плановой ротацией ключей билета без сброса активных сессий) и клиентский `Resumption::in_memory_sessions` — сокращает TLS handshake с 2 RTT до **1 RTT**.

### 2.2 Формат фрейма и жёсткие лимиты
Каждый WebSocket Binary Frame имеет вид:
```text
Byte 0:   [ version: 2 bits (0b01) | flags: 2 bits (0b00) | opcode: 4 bits ]
Byte 1..: MessagePack tuple payload (rmp_serde::to_vec — без имён полей)
          или фиксированный little-endian layout для горячих фреймов (Ping/Pong/OnlineCount)
```

Жёсткие лимиты (проверяются на уровне WS-ридера **до** аллокации бизнес-структур):
- `MAX_WS_FRAME_BYTES = 4096`
- `MAX_WS_MESSAGE_BYTES = 4096` (отключить фрагментацию сообщений длиннее 4 КБ)
- `MAX_CHAT_BODY_BYTES = 1024` UTF-8 байт и `MAX_CHAT_BODY_CHARS = 280` Unicode scalar values
- `MAX_CALLSIGN_CHARS = 24` (минимум 2), `MAX_CALLSIGN_BYTES = 96`
- `MAX_CHANNELS_SUB = 8` на одно соединение
- `MAX_PRESENCE_DELTA_ENTRIES = 64` за тик

### 2.3 Санитайзинг пользовательского ввода (`shared/molo-net-proto/src/sanitize.rs`)
Выполняется на клиенте (для быстрого UX) и **обязательно повторно на сервере** (недоверенный ввод):
- Запретить управляющие символы (`c.is_control()` кроме допустимого пробела; переносы строк `\r`/`\n` в однострочном чате заменять пробелом или отклонять).
- Жёстко вырезать/отклонять Unicode Bidi-override и directional isolates (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`) — защита от визуальной подмены текста и позывных.
- Ограничить подряд идущие zero-width / combining marks (`<= 2` подряд, запрет `U+200B..=U+200D`, `U+FEFF`).

### 2.4 Полная таблица опкодов `MoLo Net v1`

| Opcode | Направление | Сообщение | Поля (MessagePack tuple / fixed) | Назначение |
|---|---|---|---|---|
| `0x01` | C → S | `ClientResume` | `(proto_v: u8, token: Bytes, callsign: String, edition: u8, view_flags: u8, channels: Vec<(u16, u64)>)` | Первый обязательный фрейм после Upgrade (дедлайн 5 с) |
| `0x02` | S → C | `ServerWelcome` | `(session_id: u64, peer_id: u64, server_ts_ms: u64, heartbeat_s: u16, results: Vec<ChannelSync>)` | Ответ за 1 фрейм, `0` запросов к БД |
| `0x03` | C → S | `ChatSend` | `(channel_id: u16, client_msg_id: u64, body: String)` | Идемпотентная отправка сообщения |
| `0x04` | S → C | `ChatAck` | `(channel_id: u16, client_msg_id: u64, seq: u64, ts_ms: u64, status: u8)` | `0=Ok, 1=Dedup, 2=RateLimited, 3=Rejected` |
| `0x05` | S → C | `ChatMsg` | `(channel_id: u16, seq: u64, author_id: u64, author_tag: String, edition: u8, ts_ms: u64, body: String)` | Broadcast в канал (zero-copy `Arc<Bytes>`, **без** утечки `client_msg_id` другим юзерам!) |
| `0x06` | C → S | `SyncFrom` | `(channel_id: u16, last_applied_seq: u64)` | Страховочный дозапрос при обнаружении дыры `seq > last + 1` |
| `0x07` | C → S | `SetViewState` | `(view_flags: u8, filter_edition: u8, filter_in_game: u8, cursor: u64)` | `bit0=VISIBLE, bit1=PRESENCE_TAB_OPEN, bit2=IN_GAME` |
| `0x08` | S → C | `OnlineCount` | `(total: u32, in_game: u32)` (8B fixed) | Контур А: счётчик онлайна раз в 10–15 с только видимым |
| `0x09` | C → S | `PresencePageReq` | `(filter_edition: u8, filter_in_game: u8, cursor: u64, limit: u8)` | Запрос страницы 50–100 сообщников (лимит `<= 100`) |
| `0x0A` | S → C | `PresenceBatchDelta` | `(rev: u64, total_online: u32, in_game: u32, upserts: Vec<PeerEntry>, removes: Vec<u64>, overflow: bool)` | Контур Б: 1 общий `Arc<Bytes>` кадр раз в 3–5 с (max 64 записи) |
| `0x0B` | S → C | `ServerDrain` | `(reconnect_min_ms: u32, reconnect_max_ms: u32)` | Управляемый джиттер при плановом рестарте сервера |
| `0x0C` | C ↔ S | `Ping` | `(nonce: u32)` (4B fixed) | Piggybacked keepalive и active OS-change probe |
| `0x0D` | C ↔ S | `Pong` | `(nonce: u32)` (4B fixed) | Ответ на `Ping` |
| `0x0E` | C → S | `UpdateActivity` | `(callsign: String, edition: u8, in_game: bool)` | Смена статуса «В лаунчере» ↔ «В Мохаве · Edition» (rate-limited) |

`ChannelSync` внутри `ServerWelcome`:
- `Ok { channel_id: u16, head_seq: u64, replay_count: u16 }` — следом сразу летят пропущенные `ChatMsg` из RAM ring-buffer.
- `GapReset { channel_id: u16, earliest_seq: u64, head_seq: u64, dropped: u64, tail: Vec<ChatMsg> }` — клиент отстал глубже `RING_CAP = 1024`; получает хвост (50–100 свежих сообщений) и явную плашку «Пропущено N сообщений» (старый архив грузится лениво по `GET /v1/channels/{id}/history?before_seq=...&limit=50` при скролле вверх).

---

## 3. Слой 2 — Математические гарантии (`0` дыр, `0` дублей, идемпотентность)

### 3.1 Критический порядок `Subscribe-Before-Replay` на сервере
Чтобы между чтением ring-buffer и включением live-рассылки физически не могло «провалиться» ни одно сообщение:
1. Внутри атомарного шага `ChannelState::subscribe_and_snapshot(peer_id, tx, last_applied_seq)`:
   - **Шаг A:** зарегистрировать клиентский `mpsc::Sender<Arc<Bytes>>` (ёмкость `32`) в таблице подписчиков канала. С этой микросекунды все новые `ChatMsg` гарантированно попадают в очередь клиента.
   - **Шаг B:** прочитать текущий `head_seq` и снять `Vec<Arc<Bytes>>` для диапазона `(last_applied_seq + 1 ..= head_seq)` (или сформировать `GapReset`, если `last_applied_seq < earliest_seq - 1`).
2. **Шаг C:** задача соединения `conn.rs` отправляет `ServerWelcome`, затем полностью прогоняет `replay_frames` в WS-писатель, и **только затем** начинает дренировать live `mpsc::Receiver<Arc<Bytes>>` в `tokio::select!`.
   - Если `replay_frames` и live-очередь перекрылись на пару сообщений (`seq = k, k+1`), они просто придут клиенту повторно — клиент молча отбросит дубли по правилу `seq <= last_applied_seq`. Дыра математически невозможна.

### 3.2 Клиентский автомат `last_applied_seq`
На каждый входящий `ChatMsg { channel_id, seq, .. }`:
- `seq <= last_applied_seq` → **игнорировать** (дедуп перекрытия replay/live).
- `seq == last_applied_seq + 1` → добавить в `VecDeque(500)`, обновить `last_applied_seq = seq`.
- `seq > last_applied_seq + 1` → зафиксировать аномалию и отправить `SyncFrom { channel_id, last_applied_seq }` (rate-limit 1 раз в 2 с, чтобы не зациклиться).

### 3.3 Идемпотентность отправки (`pending_outbox` + серверный `dedup`)
Проблема: сервер принял `ChatSend`, закоммитил `seq = 500`, разослал всем, но `ChatAck` потерялся при обрыве TCP.
- **На клиенте:** `ChatSend` генерирует монотонный `client_msg_id` (инициализируется из CSPRNG `u64` при старте или `(boot_nonce << 32) | counter`) и кладёт сообщение в `pending_outbox: VecDeque<PendingMsg>` (`cap = 32`, статус `Sending`).
- **На сервере:** bounded LRU/ring `dedup: HashMap<(u64 /* peer_id */, u64 /* client_msg_id */), (u64 /* seq */, u64 /* ts_ms */)>` с жёстким лимитом `50 000` записей и TTL **5 минут** (`~2.4 МБ` RAM). Ключ **обязательно** составной `(peer_id, client_msg_id)`, чтобы чужой пользователь не мог подделать коллизию.
- При реконнекте после `ServerWelcome` клиент ретраит все элементы `pending_outbox` с тем же `client_msg_id`. Сервер находит запись в `dedup`, **не** создаёт дубль в ring-buffer, и возвращает `ChatAck { seq: 500, status: Dedup }`. Клиент закрывает `pending_outbox` (а сам `ChatMsg { seq: 500 }` уже пришёл в replay — локальная копия сливается по `seq` без дубля).

---

## 4. Слой 3 — Быстрый реконнект (`<200–400 мс`), OS Network Events и Anti-Thundering-Herd

### 4.1 Бюджет задержки одиночного реконнекта (`140–390 мс`)
1. Детект смены маршрута/интерфейса ОС (с debounce): `50–150 мс`
2. TCP SYN/SYN-ACK (`1 RTT`, РФ/Европа): `30–60 мс`
3. `TLS 1.3` Session Resumption PSK ticket (`1 RTT`): `30–60 мс`
4. `HTTP/1.1 WS Upgrade` + `ClientResume` + `ServerWelcome` + replay (`1–2 RTT`): `30–120 мс`
- **Итого:** `~140–390 мс`.

### 4.2 Windows OS Network Watcher (`apps/launcher/src-tauri/src/net/os_watch.rs`)
Используем уже подключённый крейт `windows = "0.58"`, добавив фичи `Win32_NetworkManagement_IpHelper` и `Win32_Networking_WinSock`.
- Подписываемся на **оба** уведомления: `NotifyIpInterfaceChange` (включение/выключение адаптера) **и** `NotifyRouteChange2` (смена default gateway / VPN / USB-модема при уже поднятом адаптере).
- **4 железных правила безопасности:**
  1. Callback исполняется на Win32 threadpool потоке, НЕ в Tokio. Внутри **ноль** `.await`, **ноль** блокирующих `Mutex` — только `tx.try_send(())` или `AtomicBool` + `tokio::sync::Notify::notify_one()`.
  2. **Debounce `150–200 мс`:** Windows высыпает 5–15 событий подряд при переключении Wi-Fi.
  3. **Фильтр шума (WSL2 / Hyper-V / Bluetooth / Docker vEthernet):** НЕ рвать живой сокет вслепую! При получении debounced OS-события проверить `GetBestInterfaceEx` к IP сервера: если best-interface не менялся, отправить немедленный active `Ping` probe на текущий сокет с дедлайном **`800 мс`** — рвать и переподключаться только если probe не ответил или сменился маршрут.
  4. **Rate-limit и `Drop`:** не чаще **1 принудительного реконнекта в 2 секунды** (защита от багованного драйвера Wi-Fi). В `Drop` вызывать `CancelMibChangeNotify2(handle)` **строго вне callback-потока** (иначе гарантированный deadlock).

### 4.3 Truncated Exponential Backoff с Full Jitter + `ServerDrain`
```rust
// BASE = 250 ms, CAP_MAX = 30_000 ms
// Одиночный OS-event (смена Wi-Fi после здоровой сессии): micro-jitter 50..250 ms
// Все ретраи после FIN/RST/timeout/5xx:
let exp = attempt.min(7);
let cap_ms = 30_000u64.min(250u64 << exp);
let sleep_ms = rng.gen_range(0..=cap_ms); // FULL JITTER
```
- **Правило сброса `attempt`:** сбрасывать `attempt = 0` **ТОЛЬКО** если соединение прожило стабильно **`>= 10 секунд`** после `ServerWelcome`. Это исключает бесконечный шторм при краш-лупе сервера (принял → сразу порвал).
- **Плановый деплой (`ServerDrain`):** перед перезапуском сервер рассылает всем `ServerDrain { reconnect_min_ms: 0, reconnect_max_ms: 12_000 }` и мягко закрывает сокеты. Клиенты уходят в равномерную паузу из указанного диапазона — пик `handshakes/s` на 10 000 клиентах составляет всего `~830/с` (по плечу 1 vCPU с `Ed25519` + TLS 1.3 tickets).

### 4.4 Piggybacked Keepalive (убийца half-open TCP за NAT/CGNAT)
- Таймер idle на клиенте: **`35 с + rand(-5..=+5 с)`** от **`last_rx`** (НЕ `last_tx`!). Любой входящий фрейм сбрасывает таймер — при живом чате лишние `Ping` вообще не шлются.
- Если `now - last_rx > interval` → шлём 5-байтный `Ping { nonce }`, ставим `pong_deadline = now + 10s`.
- Нет `Pong` за 10 с → немедленный drop сокета + переход в reconnect loop.
- На сервере: жёсткий idle read timeout **`90 с`** (молчаливых зомби-сокетов не копится).

---

## 5. Слой 4 — Клиент в Rust (`src-tauri`) и `UiGate` (0 вреда для FPS в FNV)

### 5.1 CSP и изоляция WebView2
- Обновить `apps/launcher/src-tauri/tauri.conf.json`:
  ```json
  "csp": "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'"
  ```
  > **Обязательная проверка в Фазе 5 на Windows WebView2:** убедиться, что `connect-src 'none'` не блокирует внутренний Tauri v2 IPC (`http://ipc.localhost` / custom protocol) в release-сборке (`--features tauri/custom-protocol`), при необходимости указать минимально достаточный `connect-src ipc: http://ipc.localhost`. Никаких `wss://` или `https://` в WebView2!

### 5.2 Трёхрежимный `UiGate` (`apps/launcher/src-tauri/src/net/ui_gate.rs`)
Подписываемся на `tauri::WindowEvent` (`Focused`, `Resized`) + проверку `is_minimized()` / `is_visible()`:
1. **`Hidden / Minimized`** (игрок в полноэкранном FNV, лаунчер свёрнут):
   - `app.emit` → **0 событий/сек**.
   - Входящие сообщения складываются в Rust `VecDeque` (`cap = 500`/канал), ставится `dirty_mask: AtomicU8`.
   - На сервер уходит `SetViewState { VISIBLE=0, PRESENCE_TAB_OPEN=0 }` → сервер перестаёт слать и `OnlineCount`, и `PresenceBatchDelta`.
2. **`VisibleUnfocused`** (лаунчер открыт на **втором мониторе**, пока FNV в фокусе на первом):
   - Входящие `ChatMsg` батчатся в Rust и отдаются **раз в `500 мс`** одним событием `net:chat_batch`.
   - `OnlineCount` / `Presence` — не чаще раза в `5 с`.
3. **`Focused`**:
   - При переходе `Hidden -> Visible/Focused` UI **один раз** вызывает `invoke("net_sync_chat_since", { channelId, afterSeq })` и получает всю пропущенную пачку за **1 render pass** вместо 500.
   - При активном флуде в чате `net:chat_batch` коалесцируется окном `100–250 мс`.

### 5.3 Связка с `MoLo.Core.dll` и фронтендом (`apps/launcher/src/`)
- В `commands.rs` при переходе `BridgeConnectionState` (`Connected` ↔ `Disconnected`/`Offline`) уведомлять `NetHandle` (с debounce `2 с` и уважением `cfg.social.share_game_activity`).
- Новые Tauri-команды:
  - `net_get_status() -> NetStatusSnapshot` (state, rtt_ms, online_total, in_game_total, last_error)
  - `net_connect(server_url: Option<String>)` / `net_disconnect()`
  - `net_send_chat(channel_id: u16, body: String) -> PendingMsgDto`
  - `net_sync_chat_since(channel_id: u16, after_seq: u64) -> ChatSyncSlice`
  - `net_set_view_state(presence_tab_open: bool, filter_edition: Option<String>, filter_in_game: bool)`
  - `net_fetch_presence_page(cursor: u64, limit: u8) -> PresencePageDto`
  - `net_fetch_history(channel_id: u16, before_seq: u64, limit: u8) -> Vec<ChatMsgDto>`
- В React (`src/hooks/useSocial.ts`, `GlobalChatDock.tsx`, `CompanionsView.tsx`):
  - **Виртуализация списков** (рендер только ~25–30 видимых DOM-строк независимо от 500 сообщений в буфере) — без тяжёлых зависимостей или через лёгкий windowing-хук.
  - Никакого `[...prev.slice(-499), item]` на каждое одиночное сообщение: обновлять state строго батчами.
  - Честный UI-индикатор состояния: `В сети (24 мс)` / `Переподключение...` / `Офлайн (автономный режим)` + плашка `GapReset` «Пропущено N сообщений · Загрузить архив».

---

## 6. Слой 5 — Сервер (`services/molo-chat-server/`): 10 000 онлайн на `1 vCPU / 1 GB RAM`

### 6.1 Архитектура соединения и точный бюджет RAM
- **Одна `tokio::select!` задача на соединение** (запрещены `tokio::io::split` и парные read/write таски!).
- **`rustls::ServerConnection::set_buffer_limit(Some(4096))`** и WS read/write буферы `<= 4096 B`.
- **Никаких `unbounded_channel`:** на каждого клиента строго `mpsc::channel::<Arc<Bytes>>(32)`.
- **Backpressure:** при рассылке строго `tx.try_send(frame.clone())` (никогда `.send().await`!). При `TrySendError::Full` → пометить клиента на немедленный закрытие сокета как `SlowConsumer` (живой клиент переподключится за <400 мс и доберёт пропущенное через `Resume`).

| Слой памяти | На 1 сокет | На 5 000 онлайн | На 10 000 онлайн |
|---|---|---|---|
| Kernel `struct sock` + тюнинг `tcp_rmem/wmem` | ~4–8 КБ | 20–40 МБ | 40–80 МБ |
| `rustls::ServerConnection` (`buffer_limit=4096`) | ~8–10 КБ | 40–50 МБ | 80–100 МБ |
| WS buffers (4 КБ) + `tokio` task + `mpsc(32)` | ~4–6 КБ | 20–30 МБ | 40–60 МБ |
| ОС Debian 12 minimal + kernel slab + бинарник | фикс. | ~180 МБ | ~180 МБ |
| Ring (10×1024) + SessionMap + Dedup(50k) + SQLite cache (4 МБ) | фикс. | ~35 МБ | ~35 МБ |
| **ИТОГО** | **~16–24 КБ** | **~295–335 МБ** | **~375–455 МБ / 1024 МБ** |

### 6.2 Обязательный `sysctl` и `systemd` (`services/molo-chat-server/deploy/`)
```ini
# /etc/sysctl.d/99-molo-net.conf
net.ipv4.tcp_rmem = 4096 16384 65536
net.ipv4.tcp_wmem = 4096 16384 65536
net.core.somaxconn = 4096
net.ipv4.tcp_max_syn_backlog = 4096
net.ipv4.ip_local_port_range = 10240 65535
fs.file-max = 200000
```
В `systemd` юните: `LimitNOFILE=65536`, `MemoryMax=850M`, `Restart=on-failure`, `KillSignal=SIGTERM`, `TimeoutStopSec=15`.

### 6.3 Двухконтурный ленивый ростер «Сообщники» (снижение трафика в ~16 650×)
Один глобальный фоновый тикер (НЕ таймер на каждого клиента!):
- **Контур А (`VISIBLE=1, PRESENCE_TAB_OPEN=0` — ~92–98% онлайна):**
  - Раз в **`10–15 с`** рассылает 9-байтный `OnlineCount { total, in_game }`, **только если значения изменились**.
  - `5 000` видимых × `0.1 msg/s` × `~30 B` (с TLS/WS overhead) ≈ **`15 КБ/с`**.
- **Контур Б (`VISIBLE=1, PRESENCE_TAB_OPEN=1` — ~2–8% онлайна):**
  - Сервер копит грязные изменения (вход/выход/смена статуса) и раз в **`3–5 с`** сериализует **ОДИН** общий `Arc<Bytes>` кадр `PresenceBatchDelta` (`upserts.len() + removes.len() <= 64`) и раздаёт подписчикам через `Arc::clone`.
  - Если за 3–5 с накопилось `> 64` изменений — выставляется `overflow: true`, и клиенты с открытой вкладкой лениво перечитывают свою текущую страницу через `PresencePageReq` (с rate-limit 1 раз в 5 с).
  - Полный список всех 10 000 пользователей **никогда** не отдаётся одним ответом — только страницы `limit <= 100` по курсору/фильтру.

### 6.4 Stateless Auth (PoW + Ed25519), Slowloris и CGNAT-safe антиспам
1. **Получение токена (`POST /v1/token`):**
   - `GET /v1/challenge` (или встроенный 2-шаговый обмен) отдаёт stateless challenge `nonce || ts || HMAC(secret, nonce || ts || ip_prefix)` (срок жизни **60 с**, **0** памяти на сервере под pending challenges!).
   - Клиент решает лёгкий Hashcash SHA-256 PoW (**16–18 нулевых ведущих бит** = ~20–100 мс на CPU игрока, ~1 µs на проверку сервером) и шлёт `POST /v1/token`.
   - Сервер выдаёт **Ed25519-подписанный stateless token** (`peer_id: u64`, `issued_at`, `exp` = 14–30 дней, `kid: u8`).
   - При бане нарушителя `peer_id` добавляется в in-memory `revocation_set: HashSet<u64>` (и пишется в SQLite таблицу `revocations` для восстановления при рестарте). На WS `ClientResume` — **0 запросов к БД**!
2. **Анти-Slowloris таймауты и семафор:**
   - `TCP accept -> TLS handshake`: **5 с**.
   - `HTTP WS Upgrade`: **5 с**.
   - `Первый ClientResume`: **5 с**.
   - Глобальный `Semaphore::new(256)` на одновременные TLS+Upgrade рукопожатия.
3. **CGNAT-friendly IP-лимиты (критично для РФ/СНГ!):**
   - **Запрещено** ставить `max_conn_per_ip = 1..2` (убьёт общаги и мобильный CGNAT МТС/МегаФон/Билайн/Tele2).
   - `max_established_per_ip = 24..32`, `new_conn_rate_per_ip`: token bucket (`burst = 12, refill = 2/s`).
   - `POST /v1/token`: строгий лимит по IP (`burst = 3, refill = 1 / 10 мин`) + лимит по `/24` подсети.
4. **Per-session Token Buckets:**
   - `ChatSend`: `burst = 5, refill = 1 / 2 s` + фильтр одинакового текста за 15 с + лимит URL в сообщении (`<= 1`).
   - `SetViewState`: `burst = 4, refill = 1 / 5 s`.
   - `UpdateActivity`: `burst = 3, refill = 1 / 10 s`.
   - `PresencePageReq`: `burst = 3, refill = 1 / 3 s`.

### 6.5 Персистентность (`rusqlite` WAL, 0 внешних СУБД)
- **Горячий путь:** `VecDeque<Arc<EncodedMsg>>` (`RING_CAP = 1024`/канал) — `Resume` и broadcast не касаются диска.
- **Холодный путь:** выделенный OS-поток (`std::thread::spawn`, НЕ Tokio worker!) + ограниченный `std::sync::mpsc::sync_channel(1024)`.
  - Прагмы: `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-4096; PRAGMA busy_timeout=5000;`.
  - Флаш одной транзакцией `BEGIN IMMEDIATE ... COMMIT` раз в **`1–2 с`** или каждые **`64` сообщения**.
  - При `SIGTERM`: `ServerDrain` → пауза `2 с` → закрытие writer-канала и дренаж очереди → `PRAGMA wal_checkpoint(TRUNCATE)` → выход.
  - Архивная история глубже `RING_CAP`: read-only `GET /v1/channels/{id}/history?before_seq=...&limit=50` (отдельное read-only соединение SQLite + IP rate-limit).

---

## 7. Поэтапный план реализации (Фазы 0–7, строгий TDD)

### Фаза 0: Канонический протокол (`shared/schemas/net-v1.md` + `shared/molo-net-proto/`)
- **Делаем:** описать `net-v1.md`, создать `#![forbid(unsafe_code)]` крейт `molo-net-proto`, реализовать 1-байтный header, MessagePack tuple encode/decode для всех опкодов `0x01..0x0E`, жёсткие лимиты `4096 B` / `1024 B` / `280 chars`, и `sanitize.rs` (control/Bidi/zero-width).
- **Тесты (RED → GREEN):** round-trip всех 14 опкодов, отказ на `>4096 B`, неверная версия протокола, усечённые/мусорные байты, Bidi `\u{202E}` и zero-width инъекции, кириллические позывные и сообщения.

### Фаза 1: Ядро сервера (`services/molo-chat-server` — Channel + Storage + Drain)
- **Делаем:** `channel.rs` (линеаризация `head_seq`, `VecDeque(1024)`, атомарный `subscribe-before-replay`, bounded `dedup` LRU 50k / 5 мин), `conn.rs` (единая `tokio::select!` задача, `mpsc(32)` + `try_send()` + `SlowConsumer` kick), `storage.rs` (OS writer thread + SQLite WAL батчи + `GET /v1/channels/{id}/history`), `SIGTERM` `ServerDrain`.
- **Тесты:** интеграционные тесты на `subscribe-before-replay` под конкурентной записью, `0` дыр / `0` дублей при потере `ChatAck`, `GapReset` при `>1024` пропущенных, кик `SlowConsumer` без блокировки быстрых клиентов, восстановление `head_seq` и хвоста из SQLite WAL после рестарта.

### Фаза 2: Безопасность, PoW, TLS 1.3 и Anti-Abuse (`auth.rs`, `limits.rs`, `metrics.rs`)
- **Делаем:** `GET /v1/challenge` + `POST /v1/token` (stateless HMAC challenge + SHA-256 PoW 16–18 бит → Ed25519 token + `revocation_set`), `tokio-rustls` (`Ed25519`/`ECDSA P-256`, `set_buffer_limit(Some(4096))`, TLS 1.3 session tickets), таймауты 5 с / 90 с, `Semaphore(256)` handshakes, CGNAT-safe IP-лимиты (`24..32`), per-session token buckets, localhost `/metrics`.
- **Тесты:** проверка PoW (валидное решение / просроченный challenge / подделанный HMAC / неверная сложность), ревокация токена, Slowloris тест (зависший TCP/Upgrade/Resume закрывается за <=5 с), CGNAT тест (20 клиентов с одного IP проходят, 33-й режется), per-session flood rate-limit.

### Фаза 3: Двухконтурный ленивый ростер (`presence.rs`)
- **Делаем:** глобальный тикер `OnlineCount` (10–15 с, только при изменении, только `VISIBLE`), глобальный тикер `PresenceBatchDelta` (3–5 с, 1 `Arc<Bytes>` на всех, `<= 64` записей, `overflow: true`), пагинированный `PresencePageReq` (`<= 100`, фильтры по изданию и `in_game`).
- **Тесты:** `HIDDEN` клиент получает `0` presence-фреймов; `VISIBLE && !PRESENCE_TAB_OPEN` получает только `OnlineCount`; `overflow: true` срабатывает ровно при `>64` изменениях за тик; пагинация детерминирована.

### Фаза 4: Клиентский `NetClient` Actor + Windows OS Watcher (`apps/launcher/src-tauri/src/net/`)
- **Делаем:** `auth.rs` (решение PoW + атомарное хранение `net-session.json` в `%LOCALAPPDATA%`), `ws.rs` (`tokio-rustls` с PSK session tickets + `TCP_NODELAY` + single `select!`), `actor.rs` (`ClientResume`, `last_applied_seq`, `pending_outbox` retry, piggybacked heartbeat `35±5 с` / `10 с` Pong, Full Jitter backoff со сбросом `attempt` только после `>=10 с` стабильности, `ServerDrain`), `os_watch.rs` (`NotifyIpInterfaceChange` + `NotifyRouteChange2` + `150–200 мс` debounce + `GetBestInterfaceEx` / `800 мс` probe + `<=1/2с` limit + безопасный `CancelMibChangeNotify2`).
- **Тесты:** mock-сервер в `cargo test` проверяет: реконнект после `RST` без дыр и дублей, `ServerDrain` паузу, потерю `ChatAck` (1 сообщение в чате, 0 дублей), сброс `attempt` НЕ происходит при краш-лупе (<10 с), half-open TCP детектируется за `heartbeat + 10s`, `os_watch` не дедлочится при `Drop`.

### Фаза 5: `UiGate`, интеграция с `MoLo.Core` и виртуализированный UI (`apps/launcher/`)
- **Делаем:** `ui_gate.rs` (`Hidden` / `VisibleUnfocused` / `Focused` через `WindowEvent`, `dirty_mask`, батч-коалесцирование `100–250 мс` / `500 мс`), проброс `BridgeConnectionState` → `UpdateActivity` (с уважением `share_game_activity`), Tauri-команды `net_*`, CSP-блокировка внешних сокетов в `tauri.conf.json` (проверить `ipc.localhost` в release!), `src/hooks/useSocial.ts`, виртуализация `GlobalChatDock.tsx` и `CompanionsView.tsx`, плашка `GapReset` + честный индикатор статуса.
- **Тесты:** Rust тесты `UiGate` (0 emit в `Hidden`, батч в `VisibleUnfocused`, delta pull в `Focused`), Vitest на `useSocial` / `GlobalChatDock` / `CompanionsView` (`GapReset`, `Sending` → `Ok`/`Dedup`, переключение вкладок, сохранение позывного), `tools/build.ps1` (`VERIFIED_NO_CFG_DEV`).

### Фаза 6: Стресс-тест на 10 000 коннектов (`services/molo-net-loadgen/`) и живая проверка
- **Делаем:** написать `molo-net-loadgen` с 5 обязательными хаос-сценариями:
  1. **10 000 одновременных TLS+WS клиентов** (замер `VmRSS` и `/proc/net/sockstat` → подтвердить `<= 500 МБ` суммарно на Linux/WSL2/VPS).
  2. **Шторм реконнекта (`SIGTERM` + `ServerDrain` и жёсткий `SIGKILL`)** — 100% клиентов восстанавливаются без OOM и без потери/дублей сообщений.
  3. **50 заторможенных клиентов** (перестают читать сокет) — кикаются по `SlowConsumer`, остальные 9 950 получают сообщения с p99 `< 100 мс`.
  4. **Искусственная потеря `ChatAck` + переполнение `RING_CAP = 1024`** — подтвердить `Dedup` (0 дублей) и `GapReset` + ленивую подгрузку истории.
  5. **Живая проверка на Windows 11 + Steam FNV PCR:** переключение Wi-Fi / сетевого адаптера при открытом лаунчере (замер `< 400 мс` после появления маршрута) + прогон `live_pcr_smoke` (`601/601` файлов игры не тронуты!).

### Фаза 7: Деплой-конфиги и финальное Whole-Branch ревью
- **Делаем:** положить готовые `99-molo-net.conf`, `molo-chat-server.service`, инструкцию по выпуску/ротации `ECDSA P-256` TLS-сертификатов (ACME/Let's Encrypt без перезапуска или с `ServerDrain`), обновить `docs/HANDOFF.md` и `GEMINI.md`, пройти финальное ревью ветки свежим ревьюером.

---

## 8. Контрольный список слабых мест для адверсариального аудита (пройти катком ДО кода!)

Следующий агент обязан жестко проверить и закрыть в этом плане **до написания первой строчки кода** следующие 9 ловушек:

1. **Tauri v2 WebView2 CSP (`connect-src 'none'`) vs `ipc.localhost`:** на Windows WebView2 внутренний `invoke()` использует `http://ipc.localhost` (или `ipc://localhost`). Проверить точное поведение Tauri v2 CSP auto-injection в `VERIFIED_NO_CFG_DEV` релизе, чтобы `connect-src 'none'` не сломал `invoke()` и при этом физически заблокировал `new WebSocket("wss://...")` и `fetch("https://...")`.
2. **Конкуренция за блокировку списка подписчиков канала при 10 000 клиентах:** обычный `RwLock<HashMap<PeerId, Sender>>` при частых join/leave может страдать от writer starvation или долго держать read-lock на обходе 10k `try_send`. Рассмотреть шардированную карту (`16–32` шарда) или copy-on-write snapshot (`Arc<Vec<(PeerId, Sender)>>` / `arc-swap`), чтобы broadcast вообще не блокировал `subscribe/unsubscribe`.
3. **Ротация TLS 1.3 session ticket keys и рассинхрон часов на ПК игроков:** как `rustls` ротирует STEK на сервере (чтобы тикеты не умирали каждую перезагрузку или не жили вечно), и как валидация `exp` токена/challenge переживает сбитые на ±5 минут часы у игрока.
4. **Replay-атака на stateless PoW challenge:** если challenge проверяется только по HMAC + TTL 60 с без учёта повторов, один решённый PoW можно отправить 1 000 раз за 60 секунд и намайнить 1 000 `peer_id` токенов! Нужен маленький временный bloom/ring-set использованных `challenge_nonce` на окно 60 с (десятки КБ RAM) + per-IP лимит `/v1/token`.
5. **Гонка `PresencePageReq` vs `PresenceBatchDelta` (`rev`):** если клиент открыл вкладку «Сообщники», запросил страницу `rev = 100`, а в полёте пришла дельта `rev = 99` или `101` — как клиент применяет/отбрасывает дельты относительно своей текущей страницы и фильтров (чтобы не было «призраков» или пропавших карточек).
6. **Split-tunnel VPN и `GetBestInterfaceEx`:** при включённом VPN (WireGuard/Amnezia/v2ray) `NotifyRouteChange2` может срабатывать без смены физического Wi-Fi или наоборот; убедиться, что связка `GetBestInterfaceEx` + `800 ms Ping probe` корректно ловит обрыв туннеля и не дёргает реконнект впустую.
7. **Переполнение диска SQLite WAL и поведение при `ENOSPC`:** что происходит в OS writer-потоке, если на VPS кончилось место (очередь `sync_channel(1024)` заполнится → горячий чат НЕ должен падать или блокироваться! Нужен drop-oldest / degrade-to-memory + алерт в `/metrics`, плюс авто-pruning старой истории старше N дней / лимита МБ).
8. **Приватность `echo_client_msg_id` и смена позывного в реальном времени:** `ChatMsg` в общем broadcast не содержит `client_msg_id` (идемпотентность закрывается через приватный `ChatAck`), а при `UpdateActivity` со сменой `callsign` сервер санитайзит новое имя и обновляет presence с rate-limit, не ломая `peer_id`.
9. **Нераскрытый серверный URL и оффлайн-деградация в `v0.3`:** лаунчер обязан запускать *Fallout: New Vegas* за 0 мс сетевых ожиданий, даже если сервер чата полностью недоступен, DNS не резолвится или пользователь явно выключил сеть тумблером «Автономный режим».
