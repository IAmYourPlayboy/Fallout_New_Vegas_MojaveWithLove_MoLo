import type { BridgeConnectionState, Edition, NetStatus } from "../api";

export type NavTabId =
  | "home"
  | "profiles"
  | "ini"
  | "plugins"
  | "saves"
  | "companions"
  | "diagnostics";

export const BUILTIN_CHANNELS = [
  { id: 0, label: "#мохаве-общий" },
  { id: 1, label: "#моды-и-сборки" },
  { id: 2, label: "#поиск-компании" },
] as const;

export const RU = {
  brandTitle: "#MojaveWithLove",
  brandShort: "MoLo",
  brandSub: "Платформа запуска и расширения Fallout: New Vegas",
  versionBadge: "v0.4",
  legalTag: "Non-Destructive · Zero Bethesda Assets",

  window: {
    minimize: "Свернуть",
    maximize: "Развернуть",
    close: "Закрыть",
    toggleChat: "Глобальный чат",
    chatOpenTitle: "Скрыть панель глобального чата",
    chatClosedTitle: "Открыть панель глобального чата",
    onlineBadge: (online: number, inGame: number): string =>
      `● ${online} в сети · ${inGame} в Мохаве`,
  },

  nav: {
    home: "Главная",
    profiles: "Профили",
    ini: "Настройки игры",
    plugins: "Плагины и данные",
    saves: "Атлас сохранений",
    companions: "Сообщники",
    diagnostics: "Диагностика и логи",
  } satisfies Record<NavTabId, string>,

  installations: {
    heading: "Установки игры",
    selectLabel: "Активная копия игры",
    rescan: "Пересканировать",
    addFolder: "Добавить папку",
    removeFolder: "Убрать из списка",
    autoDiscoveredBadge: "Найдена автоматически",
    pickFolderTitle: "Выберите папку с Fallout: New Vegas",
    empty:
      "Копии Fallout: New Vegas не найдены. Укажите папку с FalloutNV.exe вручную.",
    loading: "Поиск установок...",
    pathLabel: "Путь установки",
  },

  home: {
    heading: "Запуск и состояние сессии",
    activeProfileLabel: "Профиль запуска",
    manageProfilesLink: "Настроить профили",
    quickPassport: "Краткий паспорт копии",
    modulesHeading: "Состояние модулей ядра",
    noProfileSelected: "Профиль не выбран",
    launchesCount: (count: number): string => `Запусков: ${count}`,
  },

  profiles: {
    heading: "Профили запуска",
    subtitle:
      "Изолированные пресеты параметров MoLo.Core.dll без изменения файлов в папке игры.",
    listHeading: "Список профилей",
    createHeading: "Новый профиль",
    nameLabel: "Название профиля",
    namePlaceholder: "Например: Выживание (Хардкор)",
    cloneFromLabel: "Базовый профиль (опционально)",
    cloneNone: "С нуля (стандартные параметры)",
    createBtn: "Создать профиль",
    activeBadge: "Активный",
    makeActiveBtn: "Сделать активным",
    saveBtn: "Сохранить изменения",
    savedNotice: "Профиль сохранён.",
    deleteBtn: "Удалить профиль",
    deleteDisabledHint: "Нельзя удалить последний оставшийся профиль.",
    logLevelLabel: "Уровень логов ядра (molo.config.json)",
    logLevels: {
      debug: "Debug (подробный)",
      info: "Info (обычный)",
      warn: "Warn (предупреждения)",
      error: "Error (только ошибки)",
    },
    modulesHeading: "Модули ядра MoLo.Core.dll",
    extraArgsLabel: "Дополнительные аргументы запуска",
    extraArgsPlaceholder: "Например: -skipintro",
    launchStats: (count: number, lastUnixMs: number | null): string => {
      if (lastUnixMs === null) {
        return `Запусков: ${count} · ещё не запускался`;
      }
      const dateStr = new Date(lastUnixMs).toLocaleString("ru-RU");
      return `Запусков: ${count} · последний: ${dateStr}`;
    },
    loading: "Загрузка профилей...",
  },

  ini: {
    heading: "Настройки игры (Fallout INI)",
    subtitle:
      "Безопасное редактирование Fallout.ini и FalloutPrefs.ini в папке Документы. Папка игры не затрагивается.",
    dirLabel: "Каталог INI",
    dirMissingBanner:
      "Файлы Fallout.ini / FalloutPrefs.ini ещё не созданы. Запустите игру один раз через лаунчер Steam/GOG, чтобы игра создала базовые INI.",
    filesStatus: (hasIni: boolean, hasPrefs: boolean): string =>
      `Fallout.ini: ${hasIni ? "найден" : "отсутствует"} · FalloutPrefs.ini: ${hasPrefs ? "найден" : "отсутствует"}`,
    readonlyBadge: "Только чтение (Read-Only)",
    readonlyConfirmTitle: "Подтвердите перезапись Read-Only INI",
    readonlyConfirmBody:
      "Один или оба файла (Fallout.ini / FalloutPrefs.ini) защищены атрибутом «Только чтение». MoLo сделает бэкап, временно снимет Read-Only, запишет настройки и вернёт атрибут обратно. Продолжить?",
    readonlyConfirmProceed: "Да, сохранить и вернуть Read-Only",
    readonlyConfirmCancel: "Отмена",
    displaySection: "Экран и обзор",
    resolutionLabel: "Разрешение экрана",
    widthLabel: "Ширина (px)",
    heightLabel: "Высота (px)",
    fullscreenLabel: "Полноэкранный режим",
    vsyncLabel: "Вертикальная синхронизация (VSync)",
    worldFovLabel: "Поле зрения мира (World FOV)",
    firstPersonFovLabel: "Поле зрения от 1-го лица (1st-Person FOV)",
    controlsSection: "Управление и запуск",
    disableMouseAccelLabel: "Отключить ускорение мыши",
    skipIntroVideoLabel: "Пропускать вступительные ролики",
    backgroundAudioLabel: "Не отключать звук при сворачивании (Alt+Tab)",
    saveBtn: "Сохранить (с автобэкапом)",
    savingBtn: "Сохранение...",
    reloadBtn: "Перечитать с диска",
    savedNotice: "Настройки INI сохранены. Предыдущая версия скопирована в резерв.",
    restoredNotice: "Резервная копия INI успешно восстановлена.",
    backupsHeading: "Резервные копии INI",
    backupsEmpty:
      "Резервные копии появятся здесь автоматически перед первым сохранением настроек.",
    restoreBtn: "Восстановить",
    restoringBtn: "Восстановление...",
    loading: "Чтение INI-файлов...",
  },

  plugins: {
    heading: "Плагины и данные (Read-Only)",
    subtitle:
      "Только чтение каталога Data и списка plugins.txt. Файлы в папке установки игры никогда не изменяются.",
    readOnlyBadge: "Только чтение",
    searchPlaceholder: "Фильтр по имени .esm / .esp...",
    refreshBtn: "Обновить список",
    summaryCount: (total: number, active: number): string =>
      `Всего файлов: ${total} · активных: ${active}`,
    colOrder: "#",
    colFile: "Файл плагина",
    colType: "Тип",
    colStatus: "Статус",
    colTag: "Компонент",
    colSize: "Размер",
    typeMaster: "Master (.esm)",
    typePlugin: "Plugin (.esp)",
    statusActive: "Активен",
    statusInactive: "Не активен",
    tagPcrLang: "PCR Локализация",
    tagBaseGame: "Базовая игра",
    tagCustom: "Мод / сторонний",
    empty: "Плагины .esm / .esp в папке Data не обнаружены.",
    loading: "Чтение списка плагинов...",
    noInstallation: "Выберите установку игры для просмотра плагинов.",
    sdkHeading: "Плагины MoLo SDK (molo-plugin.toml)",
    sdkSubtitle:
      "Декларативные VFS-слои (data-only) и нативные x86-плагины с SHA-256 проверкой перед запуском.",
    devModeBadge: "Режим разработчика (dev_mode)",
    devModeToggle: "Включить dev_mode для профиля",
    devModeHint:
      "В dev_mode пересобранные DLL помечаются жёлтым и подтверждаются в один клик.",
    sdkEmpty:
      "SDK-плагины в %LOCALAPPDATA%\\MojaveWithLove\\plugins\\ пока не установлены.",
    retrustBtn: "Переподтвердить SHA-256",
    trustBtn: "Одобрить SHA-256",
    trustTrusted: "Проверен (SHA-256)",
    trustDataOnly: "Только данные (0 VAS)",
    trustNeedsRetrust: "Пересобран — нужен re-trust",
    trustBlocked: "Заблокирован: SHA-256 не совпадает",
    trustUntrusted: "Не одобрен",
    trustMissing: "DLL не найдена",
  },

  saves: {
    heading: "Атлас сохранений (корни дерева)",
    subtitle:
      "Ветки прохождения (Цезарь / НКР / Хаус), парные .nvse ко-сейвы и безопасный откат в новый слот без перезаписи живых .fos.",
    refreshBtn: "Обновить сохранения",
    empty: "Сохранения .fos в каталоге My Games\\FalloutNV\\Saves не найдены.",
    loading: "Сканирование сохранений...",
    tagPlaceholder: "Тег ветки (напр. НКР / Цезарь / Хаус)",
    saveTagBtn: "Сохранить тег",
    restorePlaceholder: "Имя нового слота (без перезаписи)",
    restoreBtn: "Откатить в новый слот",
    restoredNotice: (fosPath: string): string =>
      `Ветка безопасно восстановлена в новый файл: ${fosPath}`,
    edgeLabel: (kind: "xnvse" | "header_monotonic" | "unlinked"): string => {
      if (kind === "xnvse") return "xnvse (точная связь)";
      if (kind === "header_monotonic") return "header_monotonic";
      return "unlinked (корень)";
    },
  },

  companions: {
    heading: "Сообщники",
    subtitle:
      "Живой профиль присутствия, локация из сохранений Мохаве и глобальный чат сообщества MoLo v0.3.",
    offlineBadge: "Автономный режим (0 сокетов)",
    offlineNotice:
      "Сетевой сервер не задан или включён автономный режим — MoLo не открывает сокеты и не делает DNS-запросов. Укажите адрес wss:// сервера ниже, чтобы подключиться к сообществу.",
    profileHeading: "Мой профиль и сеть",
    callsignLabel: "Позывной (2–24 символа)",
    callsignPlaceholder: "Курьер",
    serverUrlLabel: "Адрес сервера MoLo Net (wss://...)",
    serverUrlPlaceholder: "wss://chat.mojavewithlove.org",
    offlineModeLabel: "Автономный режим (не подключаться к сети)",
    shareActivityLabel: "Показывать статус текущей сессии Fallout: New Vegas",
    shareLocationLabel: "Делиться текущей локацией из сохранения (.fos, opt-in)",
    allowInvitesLabel: "Принимать приглашения и приветствия (Wave)",
    fosEncodingLabel: "Кодировка сохранений (.fos)",
    fosEncodingAuto: "Авто (язык Windows)",
    saveProfileBtn: "Сохранить профиль",
    savedNotice: "Профиль сообщника сохранён.",
    currentStatusLabel: "Текущий статус",
    currentLocationLabel: "Локация в Мохаве",
    statusInLauncher: "В лаунчере",
    statusHidden: "В лаунчере (активность скрыта)",
    statusInMojave: (editionLabel: string, pid: number | null): string =>
      pid !== null
        ? `В Мохаве · ${editionLabel} · PID ${pid}`
        : `В Мохаве · ${editionLabel}`,
    rosterHeading: "Участники онлайн",
    refreshRosterBtn: "Обновить",
    onlyInGameLabel: "Только в Мохаве",
    youTag: "Вы",
    waveBtn: "Махнуть",
    inviteBtn: "Позвать",
    ignoreBtn: "Скрыть",
    unignoreBtn: "Вернуть",
    ignoreListHeading: "Чёрный список (ignore_list)",
    rosterEmptyHint:
      "Подключитесь к серверу MoLo Net, чтобы видеть других курьеров онлайн.",
    signalSentNotice: "Сигнал отправлен.",
  },

  chat: {
    heading: "Глобальный чат",
    channelLabel: "#мохаве-общий",
    offlineBadge: "Автономно",
    empty:
      "Лента канала пуста. Напишите сообщение ниже — оно сохранится локально и отправится сразу при подключении.",
    inputPlaceholder: (channelName: string): string =>
      `Сообщение в ${channelName}...`,
    sendBtn: "Отправить",
    clearBtn: "Очистить",
    loadOlderBtn: "Загрузить ранние",
    retryBtn: "Повторить",
    reconnectBtn: "Переподключить",
    readOnlyBanner: "Сервер в режиме только чтения (техническая пауза).",
    clockErrorBanner:
      "Ошибка TLS-сертификата: проверьте дату и время на ПК.",
    replacedBanner:
      "Сессия заменена новым подключением с другого окна/устройства.",
    revokedBanner: "Токен сессии отозван администратором сервера.",
    updateRequiredBanner:
      "Требуется обновление MoLo для подключения к этому серверу.",
    updateRecommendedBanner:
      "Доступна более новая версия MoLo — рекомендуем обновиться.",
    gapDivider: "Часть старых сообщений пропущена",
    outboxHeading: "Очередь отправки",
    outboxPending: "В очереди",
    outboxSending: "Отправка...",
    waveReplyBtn: "Махнуть в ответ",
    dismissBtn: "Скрыть",
    inviteIncomingTitle: (who: string): string => `Приглашение от ${who}`,
    waveIncomingTitle: (who: string): string => `${who} машет вам!`,
    tooLongError:
      "Сообщение не может превышать 280 символов и 1024 байта UTF-8.",
    seqPrefix: "seq",
    charsCounter: (chars: number, maxChars: number, bytes: number, maxBytes: number): string =>
      `${chars}/${maxChars} · ${bytes}/${maxBytes} Б`,
    statusLabel: (status: NetStatus): string => {
      switch (status.kind) {
        case "offline":
          return "Автономно";
        case "connecting":
          return "Подключение...";
        case "solving_pow":
          return "Проверка PoW...";
        case "connected":
          return "В сети";
        case "reconnecting":
          return `Переподключение (#${status.attempt})`;
        case "clock_error":
          return "Проверьте время на ПК";
        case "revoked":
          return "Доступ отозван";
        case "replaced":
          return "Заменено сессией";
        case "update_required":
          return "Нужно обновление";
        case "rate_limited":
          return "Пауза (лимит)";
      }
    },
  },

  diagnostics: {
    heading: "Паспорт установки",
    pageHeading: "Диагностика и поток логов",
    edition: "Издание",
    version: "Версия EXE",
    size: "Размер EXE",
    sha256: "SHA-256",
    copy: "Копировать",
    copied: "Скопировано",
    laa4gb: "4GB LAA",
    laaYes: "Да (4 ГБ)",
    laaNo: "Нет (2 ГБ)",
    xnvse: "xNVSE",
    xnvseInstalled: "Установлен",
    xnvseAbsent: "Не найден",
    xnvseActive: "Активен в памяти",
    plugins: "Плагины и DLC",
    zeroDlcs: "0 DLC (чистая база)",
    healthHeading: "Проверки целостности",
    unknownVersion: "Неизвестно",
    pingHistoryHeading: "Телеметрия Ping (последние 10)",
    pingAvg: "Средний",
    pingMin: "Мин",
    pingMax: "Макс",
    pingCount: "Замеров",
  },

  bridge: {
    heading: "Мост Приложение ↔ Движок",
    launchCta: "Запустить Fallout: New Vegas",
    launchingCta: "Запуск...",
    launchingMessage: "Запуск FalloutNV.exe и внедрение MoLo.Core.dll...",
    runningCta: "Сессия активна",
    pingBtn: "Ping движок",
    openLogs: "Открыть папку логов",
    heartbeatLabel: "Heartbeat",
    uptimeLabel: "Аптайм ядра",
    rttLabel: "Задержка Ping",
    modeHint: "Запуск без изменения файлов в папке Steam/GOG/Epic",
    noLatency: "—",
    statusLabel: (state: BridgeConnectionState, pid: number | null): string => {
      switch (state) {
        case "offline":
          return "Не запущена";
        case "launching":
          return "Запуск...";
        case "connected":
          return pid !== null ? `Подключено · PID ${pid}` : "Подключено";
        case "disconnected":
          return "Отключено";
        case "error":
          return "Ошибка моста";
      }
    },
  },

  logs: {
    heading: "Поток логов MoLo.Core.dll",
    empty:
      "Логи ядра появятся здесь сразу после подключения к процессу FalloutNV.exe.",
    filterAll: "Все",
    searchPlaceholder: "Поиск по модулю или тексту...",
    autoScroll: "Автопрокрутка",
    clearBtn: "Очистить",
  },

  modules: {
    heading: "Модульная архитектура ядра",
    active: "Активен",
    disabled: "Отключён профилем",
    standby: "Ожидание игры",
    roadmap: "Зарезервировано",
    planned: [
      {
        id: "CoreHeartbeat",
        version: "0.3.0",
        title: "CoreHeartbeat & IPC",
        desc: "Живой мост Named Pipe, SEH-изоляция, конфиг molo.config.json и сканер памяти.",
        milestone: "M0.3",
        implemented: true,
      },
      {
        id: "AtmosphericRenderer",
        version: "M2",
        title: "Mad Max Atmospheric Renderer",
        desc: "Rayleigh/Mie рассеяние, золотой horizon fade, DXVK/D3D9 мост.",
        milestone: "M2",
        implemented: false,
      },
      {
        id: "VoiceAnimFace",
        version: "M3",
        title: "Голос Курьера, 1st-Person и FaceGen",
        desc: "Озвучка реплик, процедурные переходы, живая мимика NiGeomMorpher.",
        milestone: "M3",
        implemented: false,
      },
      {
        id: "VehicleSubsystem",
        version: "M4",
        title: "Модульный транспорт",
        desc: "Подвеска raycast, физика, камеры 1/3 лица, подключаемые JSON/.nif авто.",
        milestone: "M4",
        implemented: false,
      },
      {
        id: "ScenarioTreeCreative",
        version: "M5",
        title: "Дерево сценариев & Creative ImGui",
        desc: "Сюжетные снапшоты, форки веток, творческий режим и C-ABI Plugin SDK.",
        milestone: "M5",
        implemented: false,
      },
    ],
  },

  editionBadge: (edition: Edition, appId: number | null): string => {
    switch (edition) {
      case "SteamPCR":
        return `Steam PCR · ${appId ?? 22490}`;
      case "SteamWW":
        return `Steam WW · ${appId ?? 22380}`;
      case "GOG":
        return "GOG Ultimate";
      case "Epic":
        return "Epic Games";
      case "Unknown":
        return "Универсальный профиль";
    }
  },

  editionShort: (edition: Edition): string => {
    switch (edition) {
      case "SteamPCR":
        return "Steam PCR";
      case "SteamWW":
        return "Steam WW";
      case "GOG":
        return "GOG";
      case "Epic":
        return "Epic";
      case "Unknown":
        return "FNV";
    }
  },

  editionWireShort: (code: number): string => {
    switch (code) {
      case 1:
        return "PCR";
      case 2:
        return "WW";
      case 3:
        return "GOG";
      case 4:
        return "Epic";
      default:
        return "FNV";
    }
  },
} as const;
