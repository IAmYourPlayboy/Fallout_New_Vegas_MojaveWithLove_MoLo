import type { BridgeConnectionState, Edition } from "../api/tauri";

export const RU = {
  brandTitle: "#MojaveWithLove",
  brandSub: "MoLo · Платформа расширения Fallout: New Vegas",
  versionBadge: "v0.1 Foundation",
  legalTag: "Non-Destructive · Zero Bethesda Assets",

  installations: {
    heading: "Установки игры",
    rescan: "Пересканировать",
    addFolder: "Добавить папку",
    empty: "Копии Fallout: New Vegas не найдены. Укажите папку с FalloutNV.exe вручную.",
    loading: "Поиск установок...",
  },

  diagnostics: {
    heading: "Паспорт установки",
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
    healthHeading: "Диагностика",
    unknownVersion: "Неизвестно",
  },

  bridge: {
    heading: "Мост Приложение ↔ Движок",
    launchCta: "Запустить Fallout: New Vegas",
    launchingCta: "Запуск...",
    runningCta: "Сессия активна",
    pingBtn: "Ping движок",
    openLogs: "Открыть логи",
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
    empty: "Логи ядра появятся здесь сразу после подключения к процессу FalloutNV.exe.",
    filterAll: "Все",
  },

  modules: {
    heading: "Модульная архитектура ядра",
    active: "Активен",
    standby: "Ожидание игры",
    roadmap: "Зарезервировано",
    planned: [
      {
        id: "CoreHeartbeat",
        version: "0.1.0",
        title: "CoreHeartbeat & IPC",
        desc: "Живой мост Named Pipe, SEH-изоляция, сканер сигнатур памяти.",
        milestone: "M0",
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
} as const;
