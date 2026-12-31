import { DiagnosticsGrid } from "./components/DiagnosticsGrid";
import { InstallationsPanel } from "./components/InstallationsPanel";
import { LaunchBridgePanel } from "./components/LaunchBridgePanel";
import { LogConsole } from "./components/LogConsole";
import { ModulesDrawer } from "./components/ModulesDrawer";
import { TopBar } from "./components/TopBar";
import { useMoLoBridge } from "./hooks/useMoLoBridge";

export function App() {
  const {
    installations,
    selectedId,
    selectedInstallation,
    loadingInstallations,
    bridge,
    lastPingRttMs,
    pinging,
    actionError,
    setSelectedId,
    rescan,
    addManualFolder,
    launchSelected,
    sendPing,
    openLogs,
  } = useMoLoBridge();

  return (
    <div className="molo-shell">
      <TopBar />

      <main className="molo-grid">
        <div className="molo-col">
          <InstallationsPanel
            installations={installations}
            selectedId={selectedId}
            loading={loadingInstallations}
            onSelect={setSelectedId}
            onRescan={() => void rescan()}
            onAddManual={() => void addManualFolder()}
          />

          <DiagnosticsGrid installation={selectedInstallation} hello={bridge.hello} />

          <ModulesDrawer hello={bridge.hello} />
        </div>

        <div className="molo-col">
          <LaunchBridgePanel
            canLaunch={selectedInstallation !== null}
            bridge={bridge}
            lastPingRttMs={lastPingRttMs}
            pinging={pinging}
            actionError={actionError}
            onLaunch={() => void launchSelected()}
            onPing={() => void sendPing()}
            onOpenLogs={() => void openLogs()}
          />

          <LogConsole logs={bridge.logs} />
        </div>
      </main>
    </div>
  );
}

export default App;
