# Адверсариальный разбор сетевой архитектуры `#MojaveWithLove` (`v0.3`: Глобальный чат + «Сообщники»)

> **Дата:** 2027-01-01
> **Автор:** Adversarial Network Systems Architect (read-only аудит репозитория `MoLo`)
> **Статус:** Исторический первичный аудит `v0.1` → `v0.3`.
> **Актуальное состояние (`v0.2` / `v0.3`):** упомянутые во вступлении замечания к `v0.1` (`logs.remove(0)` → `VecDeque::pop_front()`, `"csp": null`) уже исправлены в `v0.2`, а рекомендация `connect-src 'none'` в §3.1 заменена на проверенный по исходникам `tauri-2.13.1` `connect-src ipc: http://ipc.localhost`. **Канонический актуальный чертёж `v0.3` находится в `docs/superpowers/plans/2027-01-01-molo-v03-social-netcode-master-plan.md`.**

Сразу плохая новость: **привычки из `v0.1` IPC (`pipe_server.rs`) в интернет тащить смертельно опасно.** Я уже вижу четыре бомбы прямо в текущем коде, которые при копипасте в сетевой модуль положат и VPS за 400 ₽/мес, и фреймпейсинг 32-битного `FalloutNV.exe`:
- `apps/launcher/src-tauri/src/ipc/pipe_server.rs:90` — `mpsc::unbounded_channel::<Vec<u8>>()` + `writer.flush().await` после каждого фрейма + `tokio::io::split` (две задачи). На локальном pipe с одним процессом это кое-как терпимо; в сети один медленный клиент на 3G/модеме раздует очередь в RAM до OOM.
- `apps/launcher/src-tauri/src/ipc/protocol.rs:7` — `MAX_FRAME_BYTES = 1024 * 1024` (1 MiB). Снаружи 100 таких фреймов = минус 100 МБ на 1 GB VPS с одной вкладки curl/python.
- `apps/launcher/src-tauri/src/commands.rs:303` и `src/hooks/useMoLoBridge.ts:107` — безусловный `app_clone.emit(...)` при любом состоянии окна + `snap.logs.remove(0)` (`O(N)` shift в `Vec`) + `[...prev.logs.slice(-499), log]` (`O(N)` копирование на каждый эвент) + гонка `receivedLiveEvent` vs `getBridgeState()`.
- `apps/launcher/src-tauri/tauri.conf.json:27` — `"csp": null`. В спеке `v0.2` запланирован нормальный CSP, но если в `v0.3` туда пропишут `connect-src wss://...` — вы собственными руками откроете дорогу утечке сокета в JS при рескине через `poehali.dev`.

Дальше — жёсткий разбор по всем 5 пунктам.

---

## 1. Что развалится первым у наивных реализаций

### 1.1 WebSocket прямо в React / WebView2 (`new WebSocket(...)`)
Четыре причины, почему это гарантированный провал:
1. **Хрупкий жизненный цикл и слепота к сети.** Релоад страницы, краш renderer-процесса `msedgewebview2.exe`, обновление скина `poehali.dev` или HMR — сокет рвётся. Из JS нет доступа к Win32 `NotifyIpInterfaceChange` / `NotifyRouteChange2`: `navigator.onLine` врёт в половине сценариев (Wi-Fi без интернета, смена VPN, VirtualBox/WSL2 адаптеры).
2. **Chromium Background Timer Throttling убивает keepalive.** Когда лаунчер свёрнут, а игрок 40 минут в Нью-Вегасе, Chromium дросселит `setTimeout`/`setInterval` (до 1 раза в минуту и реже). Твой JS-heartbeat опаздывает, прокси/NAT/сервер рвут соединение как мёртвое.
3. **Нагрузка на ПК игрока.** Каждый пришедший кадр будит V8, парсит JSON, аллоцирует строки, триггерит React reconciliation и GC прямо поверх 32-битного `FalloutNV.exe` (у которого один главный поток и чувствительный frame pacing).
4. **Дыра в безопасности.** Затащив токен чата и `connect-src wss://...` в WebView2, вы даёте любому XSS / косяку внешнего скина (`poehali.dev`) полный доступ к сетевому клиенту и токену.

### 1.2 Ловушки Managed Realtime (Pusher / Supabase / Firebase)
Не надо платить $50–$1000/мес за то, что один Rust-бинарник крутит на VPS за $4–6/мес с 1–20 ТБ трафика. Цены меняются, но **структура их биллинга убивает именно игровой чат с онлайном**:
- **Pusher Channels:** крошечный бесплатный потолок (~100–200 concurrent), дальше резкие ступени тарифов за `concurrent` + **счётчик сообщений** (broadcast на 5 000 человек = 5 000 billable messages за *одно* сообщение в чате!). Параллельные «сообщники» сжигают суточную квоту за часы.
- **Supabase Realtime:** бесплатный лимит ~200 peak concurrent, дальше оплата за каждую дополнительную тысячу подключений *плюс* миллионы сообщений; встроенный Presence (CRDT state sync) начинает гонять диффы всем участникам канала.
- **Firebase RTDB:** тарификация за **исходящий ГБ** (порядка `$1/GB` сверх free tier) — наивная рассылка ростера 5–10k онлайн превращается в десятки ГБ в час и четырёхзначный счёт за ночь.
- Вывод: при 5 000–10 000 онлайн свой stateful-сервер на Rust дешевле в **20–100 раз** и даёт контроль над каждым байтом и таймером.

### 1.3 Рассылка полного списка онлайн-пользователей `O(N²)`
Посчитаем физику на `N = 10 000` онлайн (средняя сессия со всеми реконнектами/морганиями мобильной сети — 20 минут = 1200 с):
- Событий входа/выхода: `2 × 10 000 / 1200 ≈ 16.7 / с` (а в пик или при смене статуса «в меню / локация / краш» каждые 30 с — **333 события/с**).
- **Полный ростер каждому на join/leave:** `16.7 × 10 000 = 167 000 фреймов/с`. Если 10 000 записей × 80 Б = 800 КБ → `133 ГБ/с` (**1+ Тбит/с**). Умирает не то что VPS — магистраль дата-центра.
- **Даже «умная» дельта (80–100 Б), но всем подряд:** `167 000 msg/s ≈ 16.7 МБ/с (133 Мбит/с)` на одни join/leave, а со статусами игры `333 × 10 000 = 3.33 млн фреймов/с` → мгновенная смерть 1 vCPU на TLS-шифровании и `send()` syscalls.

### 1.4 Наивный `setInterval` реконнект без джиттера (`thundering herd`)
10 000 игроков сидят на сервере. Вы делаете `systemctl restart molo-chat` (или моргает L3-маршрут у хостера). Все 10 000 сокетов ловят `FIN`/`RST` в окно 50 мс.
- При `setInterval(3000)`: каждые 3 секунды на сервер прилетает **синхронный залп 10 000 TLS-рукопожатий**.
- При `exponential backoff` *без джиттера* (`250, 500, 1000...`): все бьют хором в `t=250мс`, потом все вместе в `t=750мс`, потом `t=1750мс`.
- На 1 vCPU при `RSA-2048` (0.5–1.5 мс на подпись!) 10 000 рукопожатий = 5–15 секунд 100% CPU → таймауты клиентов → повторный залп → вечный **самоналоженный DDoS**, пока не выдернешь питание.

### 1.5 Отсутствие application/WS keepalive при NAT, CGNAT и DPI
Домашние роутеры, `nf_conntrack`, мобильные CGNAT (МегаФон/МТС/Билайн/Tele2) и обратные прокси (nginx дефолт `proxy_read_timeout 60s`, Cloudflare ~100s) молча выкидывают старые TCP-записи **без `RST`/`FIN`**.
- Для клиента сокет `ESTABLISHED`, индикатор «В сети» зелёный, а сообщения не приходят 15 минут (**half-open TCP**).
- Отдельно для РФ/СНГ: нестандартные порты и экзотический UDP/QUIC часто режутся или троттлятся ТСПУ/DPI. Надёжная база — **стандартный `TCP 443`, `WSS` over `TLS 1.3`, ALPN `http/1.1`** (классический RFC 6455 Upgrade без сюрпризов middlebox-ов).

---

## 2. Архитектура быстрого реконнекта (`<200–400 мс`) без провалов и дублей

### 2.1 Wire-протокол и структуры данных
Никаких 1 МБ конвертов как в `ipc-v1.schema.json`.
- **Точка линеаризации:** у каждого канала (`channel_id: u16`) есть единственный монотонный счётчик `head_seq: u64` и кольцевой буфер `VecDeque<Arc<EncodedMsg>>` в памяти сервера (например, `RING_CAP = 1024` сообщений на канал: `1024 × ~400 Б ≈ 400 КБ` на канал; 10 каналов = ~4 МБ RAM).
- **Формат:** 1-байтный заголовок `[version:2b | flags:2b | opcode:4b]` + **MessagePack (`rmp-serde` tuple encoding)** для структурных сообщений, либо прямой фиксированный бинарный layout для горячих фреймов (`Ping`, `Pong`, `OnlineCount`, `ChatAck`). Экономия 50–70% байт и в 5–10× меньше CPU на сер/десер против JSON.
- **Жёсткие лимиты:** `max_frame_size = 4096`, `max_message_size = 4096`, текст сообщения `<= 1024` UTF-8 байт (отдельно запретить управляющие символы, Bidi override `\u{202E}` и zero-width спам).

Ключевые сообщения:
```text
// Клиент -> Сервер (первый фрейм после WS Upgrade, дедлайн 5 с)
ClientResume {
    proto_v: u8,                      // 1
    session_token: [u8; N],           // подписанный Ed25519/HMAC токен (0 DB read!)
    channels: Vec<(u16, u64)>,        // [(channel_id, last_applied_seq)] (max 8 шт)
    view_flags: u8,                   // bit0: VISIBLE, bit1: PRESENCE_TAB_OPEN, bit2: IN_GAME
    client_caps: u8,
}

// Сервер -> Клиент (ответ за 1 фрейм, без диска и БД)
ServerWelcome {
    session_id: u64,
    server_ts_ms: u64,
    heartbeat_s: u16,                 // 35 (с ±5с джиттером на клиенте)
    results: Vec<ChannelSync>,
}

ChannelSync =
  | Ok { channel_id: u16, head_seq: u64, replay_count: u16 }
      // Следом в том же TCP-flight сразу летят missed ChatMsg из ring-buffer!
  | GapReset { channel_id: u16, earliest_seq: u64, head_seq: u64, dropped: u64, tail: Vec<ChatMsg> }
      // Клиент отстал глубже RING_CAP (например, был офлайн сутки):
      // tail — последние 50–100 сообщений, клиент явно рисует плашку «пропущено N сообщений»
      // (глубокий архив догружается ленивым HTTPS GET только если юзер скроллит вверх)

// Отправка сообщения (идемпотентная)
ChatSend {
    channel_id: u16,
    client_msg_id: u64,               // монотонный счётчик внутри (session_id) или CSPRNG u128
    body: String,                     // <= 1024 B UTF-8
}

ChatAck {
    channel_id: u16,
    client_msg_id: u64,
    seq: u64,
    ts_ms: u64,
    status: u8,                       // 0=Ok, 1=Dedup, 2=RateLimited, 3=Rejected
}

// Broadcast всем в канале
ChatMsg {
    channel_id: u16,
    seq: u64,
    author_id: u64,
    author_tag: String,               // <= 24 символа, санитайз при приёме
    edition: u8,                      // 0=Unknown,1=SteamPCR,2=SteamWW,3=GOG,4=Epic
    ts_ms: u64,
    body: String,
    echo_client_msg_id: Option<u64>,  // заполняется ТОЛЬКО в копии отправителя (или мапа pending на клиенте)
}

// Ленивое присутствие
SetViewState { view_flags: u8, filter: PresenceFilter, cursor: u64 }
OnlineCount { total: u32, in_game: u32 }
PresenceBatchDelta {
    rev: u64,
    total_online: u32,
    upserts: Vec<PeerEntry>,          // <= 64 на батч
    removes: Vec<u64>,
    overflow: bool,                   // true => переполнен лимит батча, клиент перечитывает текущую страницу
}

// Управляющие
ServerDrain { reconnect_min_ms: u32, reconnect_max_ms: u32 } // при деплое — джиттер от сервера!
Ping { nonce: u32 }
Pong { nonce: u32 }
```

### 2.2 Математическая гарантия «0 дыр, 0 дублей» (критическая последовательность!)
Самый частый баг при `Resume` — потеря сообщения **между** чтением ring-buffer и подпиской на live-рассылку. Сервер ОБЯЗАН делать строго в таком порядке:
1. **СНАЧАЛА** зарегистрировать клиентскую bounded-очередь в списке подписчиков канала (при этом все новые `ChatMsg` уже попадают в неё!).
2. **ТОЛЬКО ПОТОМ** снять `replay` из `ring_buffer` для `(last_applied_seq + 1 ..= head_seq)` и запушить его в начало отправки *перед* live-потоком (либо пометить `replay_head = head_seq`).
3. **На клиенте** применить тривиальный инвариант на каждый `ChatMsg { seq }`:
   - `if seq <= last_applied_seq` → **выбросить** (молчаливая дедупликация перекрытия `replay` и `live`).
   - `if seq == last_applied_seq + 1` → применить, `last_applied_seq = seq`.
   - `if seq > last_applied_seq + 1` → дыра (например, потеря на уровне приложения): немедленно послать `SyncFrom { channel_id, last_applied_seq }` (в нормальной работе поверх TCP не сработает никогда, но как страховка железно).

**Идемпотентность отправки (`client_msg_id` при потере `ChatAck`):**
- Клиент кладёт сообщение в `pending_outbox: VecDeque` (`state = Sending`) и **не** присваивает ему `seq`.
- Если связь порвалась до `ChatAck`, после `ServerWelcome` клиент делает **две** вещи: получает `replay` (и если сервер прислал его же `ChatMsg` с `echo_client_msg_id` — закрывает pending как доставленный) И ретраит оставшиеся `pending_outbox` с **тем же самым `client_msg_id`**.
- Сервер хранит bounded LRU/ring `dedup: Map<(author_id, client_msg_id), (seq, ts_ms)>` с TTL **5 минут** (50 000 записей × ~48 Б ≈ **2.4 МБ RAM**!). Ключ обязательно включает `author_id` (не только `client_msg_id`), чтобы никто не смог подменить чужой `dedup`!
- При повторе сервер **не** вставляет сообщение в ring-buffer повторно, а возвращает `ChatAck { seq, status: Dedup }`.
- **Важный нюанс:** `echo_client_msg_id` нельзя светить другим юзерам (утечка внутренних счётчиков и риск коллизий/спама) — передаём его только автору (либо отдельный `ChatAck` при replay).

### 2.3 `<200–400 мс` реконнект: `NotifyIpInterfaceChange` + Full Jitter
Реальный бюджет времени при обрыве одного клиента (не массовый рестарт):
- Детект смены сети ОС: `~50–150 мс` (debounce!).
- TCP handshake (`1 RTT`, ~30–60 мс по РФ/Европе).
- `TLS 1.3` с **Session Resumption (PSK ticket)** = `1 RTT` (~30–60 мс).
- `HTTP/1.1 WS Upgrade` + `ClientResume` + `ServerWelcome` + replay = `1–2 RTT` (~30–120 мс).
- **Итого:** `~140–390 мс`! Без TLS 1.3 ticket было бы на +1–2 RTT дольше, а при переиспользовании TLS session + `TCP_NODELAY` — уверенно укладываемся в `<400 мс`.

**Windows OS trigger (`windows = "0.58"` уже в `Cargo.toml`):**
Добавить фичи `Win32_NetworkManagement_IpHelper` и `Win32_Networking_WinSock`, подписаться на `NotifyIpInterfaceChange` **и** `NotifyRouteChange2` (второй нужен, когда адаптер уже UP, но сменился default gateway / VPN / USB-модем).
Четыре жёстких правила для callback:
1. Коллбек вызывается на **Win32 threadpool потоке**, НЕ на Tokio. Внутри **ноль** `.await`, **ноль** долгих `Mutex` — только `notify.notify_one()` / `try_send()`.
2. **Debounce 150–200 мс** — при переключении Wi-Fi Windows высыпает 5–15 событий подряд.
3. **Фильтрация шума и rate-limit:** не рвать живой сокет на каждый чих WSL2/Hyper-V/Bluetooth! Реагировать только если сменился *best route / interface index* к адресу сервера ИЛИ немедленный probe `Ping` на текущем сокете не ответил за 800 мс–1 с. Ограничить принудительный реконнект по OS-событию до **≤ 1 раза в 2 секунды** (защита от багованного драйвера Wi-Fi).
4. **Безопасный `Drop`:** `CancelMibChangeNotify2(handle)` ждать завершения активных коллбеков, и **никогда** не вызывать её изнутри самого коллбека (deadlock).

**Truncated Exponential Backoff с Full Jitter:**
```text
// BASE = 250 ms, CAP_MAX = 30_000 ms
// attempt = 0 при первом обрыве после стабильной сессии (>= 10 с)
// Для одиночного OS-event (смена Wi-Fi): micro-jitter 50..250 ms
// Для всех последующих ретраев и после FIN/RST/5xx:
cap   = min(30_000, 250 * 2^min(attempt, 7))
sleep = rand_uniform_u64(0, cap)   // <--- FULL JITTER!
```
- **Почему именно Full Jitter, а не Equal/Fixed/No Jitter?**
  - `Fixed (3s)` → синхронная пила каждые 3 сек.
  - `Exp without jitter` → все клиенты бьют хором в `250 мс`, `750 мс`, `1750 мс`.
  - `Equal jitter (cap/2 + rand(0, cap/2))` → первая половина окна простаивает впустую, пик в 2× выше.
  - `Full jitter (rand(0, cap))` → равномерное размазывание по всему окну `[0, cap]`, минимальный пик `handshakes/sec` и минимальное суммарное число попыток по модели AWS Architecture Blog.
- **Критическое правило сброса `attempt`:** сбрасывать `attempt = 0` **не** на TCP connect и **не** на `ServerWelcome`, а только если сессия прожила **стабильно ≥ 10 секунд**! Иначе краш-луп сервера, который принимает и сразу рвёт соединение, превратится в бесконечный шторм `attempt = 0`.
- **Плюс `ServerDrain`:** при плановом рестарте сервер сам рассылает `ServerDrain { reconnect_min_ms: 0, reconnect_max_ms: 12_000 }` и мягко закрывает сокеты — клиенты уходят в равномерную паузу, пика нет вообще.

---

## 3. Бюджет ресурсов на ПК игроков (ноль вреда для FPS в `FalloutNV.exe`)

### 3.1 Почему сокет ОБЯЗАН жить в Rust (`src-tauri`), а не в WebView2
Конкретный бюджет процесса в фоне, пока игрок в Нью-Вегасе:

| Метрика | WS в WebView2 (JS/React) | WS в Rust (`tokio` в `src-tauri`) |
|---|---|---|
| Доп. RAM под сеть | 20–60 МБ (V8 heap, строки, closures, DOM) | **~1–2 МБ** (`rustls` root certs + сокет + `VecDeque` 500 msg) |
| CPU в фоне (idle / игра) | 0.2–1.5% + V8 GC спайки каждые N с | **< 0.05–0.1% CPU**, 0 GC спайков |
| Пробуждения GPU compositor | на каждое сообщение (re-render/paint) | **0** (окно скрыто → `app.emit` заморожен) |
| Прозрачность к `poehali.dev` | хрупкая (скин может сломать сеть / CSP дыра) | железная (`connect-src 'none'`, сеть только за `src/hooks/` + `invoke`) |
| OS network-change events | нет (`navigator.onLine` врёт) | `NotifyIpInterfaceChange` + `NotifyRouteChange2` |

Отдельно **забетонировать CSP** в `tauri.conf.json`:
```json
"csp": "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'"
```
(Примечание: на Windows WebView2 внутренний `tauri://` / `http://ipc.localhost` для `invoke` настраивается политикой Tauri — в `v0.2` спеке уже стоит база без `connect-src`, в `v0.3` явно не добавлять `wss://` и `https://` в `connect-src`, чтобы JS физически не смог открыть сокет в обход Rust!)

### 3.2 Заморозка `app.emit` и честный режим «второй монитор»
То, что сейчас делает `commands.rs` (безусловный `app_clone.emit` на каждый лог и heartbeat) и `useMoLoBridge.ts` (`[...prev.logs.slice(-499), log]`), для чата неприемлемо. Нужен **`UiGate` в Rust** с тремя состояниями (слушаем `tauri::WindowEvent` + `is_minimized` + `is_visible` — НЕ только `Focused`, иначе сломаете чат на втором мониторе!):
1. **`Hidden / Minimized` (или окно свёрнуто в трей при запущенной игре):**
   - `app.emit` → **0 событий/сек**.
   - Входящий `ChatMsg` складывается в `VecDeque` (`cap = 500` на канал, `O(1)` `pop_front`/`push_back` вместо `Vec::remove(0)`!).
   - Ставятся биты в `dirty_mask: AtomicU8` (`CHAT | PRESENCE | ONLINE_COUNT | STATUS`).
   - В `SetViewState` на сервер уходит `PRESENCE_TAB_OPEN = 0` → сервер **вообще перестаёт** слать нам ростер «Сообщников»!
2. **`VisibleUnfocused` (например, открыт на 2-м мониторе, пока игра в фокусе на 1-м):**
   - `ChatMsg` батчатся в Rust и отдаются **раз в 500 мс** одним фреймом (`chat:batch`), не по одному!
   - `Presence` обновляется раз в 5 с.
3. **`Focused`:**
   - При переходе `Hidden -> Visible/Focused` UI **один раз** вызывает `sync_chat_since(ui_last_seq)` и получает всю накопленную дельту за 1 render pass вместо 500!
   - В активном состоянии `chat:batch` коалесцируется каждые 100–250 мс — защита от спайков при флуде.
   - На клиенте убрать `[...prev.logs.slice(-499), log]` — обновлять чатовый буфер через батч-апдейт раз в фрейм/пачку + виртуализированный список (только видимые ~20–30 DOM-строк).

### 3.3 Адаптивный piggybacked heartbeat (30–45 с)
- Интервал: **`35 с + rand(-5, +5 с)`** (джиттер обязателен, чтобы даже idle-пинги от 10k онлайн не сбились в пачку).
- **Piggybacked:** любой входящий фрейм обновляет `last_rx = Instant::now()`. Если трафик идёт — `Ping` вообще не шлётся (не будим Wi-Fi модем и CPU лишний раз).
- **Ловить half-open TCP строго по `last_rx`, а не `last_tx`:** если `now - last_rx > 35s + jitter` и нет in-flight пинга — шлём короткий `Ping { nonce }` и ставим `pong_deadline = now + 10s`. Нет `Pong` за 10 с → принудительный drop сокета + немедленный реконнект.
- На стороне сервера: idle kill-timeout `90 с` + kernel `TCP_KEEPALIVE` как последняя страховка.

---

## 4. Экономика и физика сервера (1 VPS: 1 vCPU / 1 GB RAM → 5 000–10 000+ онлайн)

### 4.1 Точный бюджет памяти на 1 TLS+WS сокет в Rust
**Главная ловушка новичка — не user-space RSS, а kernel `sk_buff` и дефолтные буферы библиотек!**
По умолчанию в Linux `tcp_rmem`/`tcp_wmem` вырастают до 4–6 МБ на застрявший сокет, а `tungstenite`/`tokio-tungstenite` и `rustls` (16 КБ `max_fragment_size` буферы) держат десятки–сотни килобайт на соединение.

С правильным тюнингом (`axum` + `tokio-rustls` + `fastwebsockets` либо жёстко затюненный `tokio-tungstenite`, **одна** задача на соединение с `tokio::select!`, без `split`!):

| Слой | На 1 idle-соединение (после тюнинга) | На 10 000 онлайн |
|---|---|---|
| Kernel `struct sock` + сжатые `tcp_rmem/wmem` | ~4–8 КБ | 40–80 МБ |
| `rustls::ServerConnection` (`set_buffer_limit(Some(4096))`) | ~8–10 КБ | 80–100 МБ |
| WS read/write buf (`4096` Б max) + `tokio` task + `mpsc(32)` | ~4–6 КБ | 40–60 МБ |
| **Итого на 1 сокет** | **~16–24 КБ** | **~160–240 МБ** |

Плюс фиксированный overhead:
- ОС (minimal Debian 12) + systemd + sshd + kernel slab: ~150–180 МБ.
- Бинарник сервера + `ring_buffer` (10 каналов × 1024 × 400 Б = ~4 МБ) + `session_map` (20k записей × 128 Б = ~2.6 МБ) + `dedup_map` (50k × 48 Б = ~2.4 МБ) + SQLite WAL page cache (ограничить `cache_size = -4096` = 4 МБ): **~25–35 МБ**.
- **Суммарно при 10 000 онлайн:** `180 + 35 + 240 ≈ 455 МБ` из `1024 МБ`! **Больше 50% запаса** на пики, реконнекты и page cache!
- **При 5 000 онлайн:** `~335 МБ`!

Для сравнения (почему НЕ Node.js / Python на таком VPS):
- **Node.js (`ws` / `Socket.IO`):** V8 heap + libuv + TLS BIO + EventEmitter = ~80–200 КБ/сокет (Socket.IO с комнатами спокойно 150–300 КБ) → 10k онлайн = **1.5–3 ГБ RAM + GC-фризы**.
- **Python (`asyncio` + OpenSSL `SSL*`):** ~60–150 КБ/сокет + GIL → на 1 vCPU падает от TLS handshake шторма и RAM при ~3–5k.

**Обязательный `sysctl` минимум для сервера (иначе OOM-killer придёт в kernel memory):**
```text
net.ipv4.tcp_rmem = 4096 16384 65536
net.ipv4.tcp_wmem = 4096 16384 65536
net.core.somaxconn = 4096
net.ipv4.ip_local_port_range = 10240 65535
fs.file-max = 200000
# systemd unit: LimitNOFILE=65536
```
И **TLS-ключи ТОЛЬКО `Ed25519` или `ECDSA P-256`** (`~50–150 µs` на подпись) — **НИКОГДА `RSA-2048/4096`** (`0.5–1.5 ms`, в 10× медленнее)! С `ECDSA P-256`/`Ed25519` + TLS 1.3 resumption один vCPU спокойно переваривает ~1 000–2 500 reconnects/s. Если 10 000 клиентов размазаны через `full jitter` на 10–15 с → ~700–1 000 req/s, CPU ~30–50% без падения.

### 4.2 Как победить `O(N²)` во вкладке «Сообщники» (в 16 000× меньше трафика)
Двухконтурная **ленивая подписка** + **один глобальный тикер** (а не таймер на клиента!):
1. **Контур А (все остальные, ~92–98% онлайна, особенно свернувшие игру):**
   - Получают **только** `OnlineCount { total: u32, in_game: u32 }` (десяток байт!), **только если изменилось** и не чаще раза в **10–15 секунд**.
   - Тем, у кого `VISIBLE = 0`, даже `OnlineCount` не пушим — отдадим при возврате фокуса.
   - Трафик при `N = 10 000` (5 000 visible): `5000 × 0.1 msg/s = 500 msg/s × ~30 Б ≈ 15 КБ/с (0.12 Мбит/с)`.
2. **Контур Б (открыта вкладка «Сообщники» И окно видимо):**
   - Обычно `M = 2–8%` от `N` (при `N = 10 000` это `M = 200–800`).
   - Сервер копит изменения присутствия в грязный буфер и **раз в 3–5 секунд** сериализует **ОДИН** общий `Arc<Bytes>` кадр `PresenceBatchDelta` и раздаёт `Arc::clone` подписчикам (zero-copy!).
   - Расчёт: `800 × 0.25 msg/s = 200 msg/s` вместо наивных `3 330 000 msg/s` (**снижение на 4 порядка — ~16 650×**!).
3. **Защита от флэшмоба «все 10 000 открыли вкладку Сообщники»:**
   - Сервер **никогда** не отдаёт весь список `N` одним фреймом. Только пагинация/срез (`limit = 50..100`, сортировка по свежей активности / фильтру издания / статусу).
   - В `PresenceBatchDelta` жёсткий лимит `max_entries = 64`. Если изменений за 3–5 с накопилось больше — ставим `overflow: true`, а клиент лениво обновляет текущую страницу курсора (с rate-limit 1 раз в 5 с).

### 4.3 Backpressure: никаких `unbounded_channel`!
В отличие от `pipe_server.rs:90`, на сервере **ТОЛЬКО** `mpsc::channel::<Arc<Bytes>>(32)` на каждого клиента.
- При рассылке: **`try_send()`**, НИКОГДА `.send().await` (иначе один тормозящий клиент заморозит весь канал!).
- Вернуло `Full` → немедленно закрыть сокет как `SlowConsumer` (адекватный клиент сам мгновенно переподключится и догрузит пропущенное через `Resume { last_seq }`). Это классический паттерн Discord / NATS / Telegram.

### 4.4 Защита от Slowloris, флуда и спам-ботов (без тяжёлого OAuth)
Никакого Steam Auth / `steam_appid.txt` (прямое нарушение `GEMINI.md` — у нас универсальные SteamPCR/SteamWW/GOG/Epic).
- **Аутентификация (0 DB-запросов на коннект):**
  - При первом запуске клиент запрашивает `POST /v1/token` с решением лёгкого stateless **PoW** (Hashcash-стиль: ~16–18 нулевых ведущих бит SHA-256 = ~20–100 мс на CPU игрока, микросекунды на проверку сервером).
  - Сервер возвращает **Ed25519-подписанный stateless token** (`peer_id`, `issued_at`, `exp`, `kid`), срок жизни 14–30 дней + server-side `revocation_set` (`HashSet<u64>` в памяти) для мгновенных банов.
  - На WS `ClientResume` проверяется только подпись (микросекунды, 0 I/O!).
- **Таймауты (убийцы Slowloris):**
  - TCP accept → TLS handshake: **5 с**.
  - HTTP Upgrade: **5 с**.
  - Первый `ClientResume`: **5 с**.
  - Семафор `max_concurrent_handshakes = 256` (не даст ботнету выесть CPU/RAM на полуоткрытых TLS).
  - Idle read timeout: **90 с**.
- **Лимиты (с обязательной поправкой на мобильный CGNAT в РФ/СНГ!):**
  - **НЕ ставьте `max_conn_per_ip = 1` или `2`!** В общагах и мобильном CGNAT за одним IPv4 сидят десятки живых игроков.
  - `max_established_per_ip = 24..32`, `new_conn_rate_per_ip = token bucket (burst 12, refill 2/s)`, жёсткий глобальный лимит на `POST /v1/token` по IP/подсети.
  - **Per-session Token Bucket:**
    - `ChatSend`: `burst = 5, refill = 1 / 2 s` + антидубль одинакового текста за 15 с + лимит ссылок.
    - `SetViewState`: `burst = 4, refill = 1 / 5 s` (чтобы нельзя было ддосить сервер переключением подписки ростера!).

### 4.5 Хранение истории (никаких Postgres / Redis на 1 GB VPS)
Один процесс, ноль внешних демонов:
- **Горячий путь:** `VecDeque<Arc<EncodedMsg>>` в памяти (`RING_CAP = 1024` на канал) — `Resume` и broadcast **вообще не трогают диск**.
- **Холодный путь (персистентность):** отдельный OS-поток (НЕ `tokio` worker!) + ограниченный канал `mpsc::sync_channel(1024)` → **батч-флаш в SQLite WAL** (`journal_mode=WAL; synchronous=NORMAL; cache_size=-4096;`) раз в **1–2 секунды** или каждые **64 сообщения** одной транзакцией (`BEGIN...COMMIT`).
  - При `kill -9` / потере питания потеря ≤ 1–2 с сообщений (полностью приемлемо для глобального чата).
  - При `SIGTERM` graceful shutdown: `ServerDrain` → дождаться flush очереди → WAL checkpoint → exit.
  - Историю глубже `RING_CAP` отдавать отдельным read-only HTTPS GET с rate-limit, **не** нагружая WS-поток.

---

## 5. Итоговый жёсткий вердикт и чеклист для `v0.3`

### 5.1 Конкретный стек
- **Сервер (`services/chat-server/` или отдельный Rust workspace crate):**
  - `tokio` (`multi_thread` с `worker_threads = 1..2` для 1 vCPU), `tokio-rustls` (`ring` или `aws-lc-rs`, **TLS 1.3 + session tickets + `Ed25519`/`ECDSA P-256`**, `set_buffer_limit(Some(4096))`), `fastwebsockets` (или `tokio-tungstenite` с жёсткими лимитами `4096 Б` и без `split`).
  - `rmp-serde` (MessagePack tuple encoding) + 1-байтный opcode header.
  - `rusqlite` (bundled, WAL, выделенный OS writer-поток, батч-транзакции раз в 1–2 с).
  - `ed25519-dalek` (проверка stateless token + PoW SHA-256).
  - `bytes::Bytes` (zero-copy broadcast `Arc<Bytes>`).
- **Клиент (внутри `apps/launcher/src-tauri/`):**
  - Переиспользовать существующий `tokio` runtime (`Cargo.toml`), добавить `tokio-rustls`, `fastwebsockets` (или `tokio-tungstenite`), `rmp-serde`, `rand`, и фичи `windows = "0.58"`: `Win32_NetworkManagement_IpHelper`, `Win32_Networking_WinSock`.
  - В `tauri.conf.json`: запереть `connect-src 'none'` (никаких прямых WS из React/WebView2/`poehali.dev`).
  - UI-контракт: строго через `src/api/tauri.ts` + `src/hooks/useSocialPreview.ts` (→ `useSocial.ts` в `v0.3`), рендер в `src/views/` через батчи и виртуализацию списка; в `commands.rs` заменить `logs.remove(0)` на `VecDeque`!

### 5.2 Три главные ловушки при реализации `v0.3`
1. **Гонка `subscribe` vs `ring_buffer` replay и `unbounded_channel`.** Подписка на live-канал *до* чтения `ring_buffer` + дедуп `seq <= last_applied_seq` на клиенте + **строго bounded `mpsc(32)` с киком `SlowConsumer`** — иначе либо вечные дыры в чате, либо OOM на сервере от одного тормоза на 3G.
2. **Невидимый OOM в kernel `sk_buff` + буферы `rustls`/`tungstenite` + `RSA` handshake-шторм.** Без `sysctl` тюнинга `tcp_rmem`/`tcp_wmem`, `set_buffer_limit(4096)`, `max_frame_size(4096)`, `Ed25519` и `full jitter` + `ServerDrain` цифры на бумаге разойдутся с реальностью при первом же рестарте с 5–10k онлайн. **Обязательный gate до релиза:** локальный load-test на 10 000 реальных TLS+WS коннектов с искусственным массовым kill/reconnect и замер `VmRSS` + `/proc/net/sockstat`!
3. **Шумный `NotifyIpInterfaceChange` + утечка событий в WebView2 (и CGNAT-бан).** Не рвите живой сокет от чиха WSL2/Hyper-V/VPN-адаптера (фильтр смены route + probe + rate-limit 1/2с, правильный `CancelMibChangeNotify2` без deadlock), различайте `Hidden` vs `VisibleUnfocused` (не ломайте второй монитор!), и не баньте по IP с лимитом `max_conn = 1..2` (убьёте всех мобильных игроков на CGNAT).

### 5.3 Короткий чеклист старта `v0.3`
1. Описать `shared/schemas/net-v1.md` (1-байтный opcode + MessagePack tuples, `max_frame = 4096`, `body <= 1024 B`, `seq: u64`, `client_msg_id`, `GapReset`, `ServerDrain`, `PresenceBatchDelta`).
2. Поднять `chat-server`: ring-buffer + `subscribe-before-replay` + `dedup` (TTL 5 мин, ключ `(author_id, client_msg_id)`) + `bounded mpsc(32)` + `drop slow consumer` + SQLite WAL writer thread.
3. Поднять PoW `POST /v1/token` → Ed25519 stateless token + `revocation_set` + таймауты 5 с + семафор `256` handshakes + CGNAT-friendly IP-лимиты + per-session token buckets.
4. Включить ленивый ростер: `OnlineCount` раз в 10–15 с только видимым, `PresenceBatchDelta` раз в 3–5 с (max 64, 1 `Arc<Bytes>` на всех) только при `PRESENCE_TAB_OPEN && VISIBLE`.
5. В клиенте Rust: `NetClient` actor в `src-tauri` (одна задача `select!`, TLS 1.3 session tickets, piggybacked heartbeat 35±5 с / pong 10 с, `NotifyIpInterfaceChange` + `NotifyRouteChange2` с debounce 200 мс и rate-limit 1/2 с, full jitter backoff со сбросом `attempt` только после 10 с стабильности).
6. В клиенте UI/Bridge: `UiGate` (`Hidden` / `VisibleUnfocused` / `Focused`), батч-emit + `sync_chat_since(ui_last_seq)`, `VecDeque` вместо `remove(0)`, `connect-src 'none'` в `tauri.conf.json`, виртуализация списка сообщений и «Сообщников».
7. Прогнать `sysctl` + стресс-тест на **10 000 коннектов** (проверка RAM user+kernel, реконнект-шторм при `SIGTERM` и `SIGKILL`, потеря ACK, переполнение `RING_CAP` → `GapReset`, 50 медленных клиентов с дропом без блокировки остальных) **до** первого публичного теста.
