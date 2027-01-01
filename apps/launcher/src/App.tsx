import { useState } from "react";

import { GlobalChatDock } from "./components/GlobalChatDock";
import { Sidebar } from "./components/Sidebar";
import { TitleBar } from "./components/TitleBar";
import { useIniSettings } from "./hooks/useIniSettings";
import { useMoLoBridge } from "./hooks/useMoLoBridge";
import { usePlugins } from "./hooks/usePlugins";
import { useProfiles } from "./hooks/useProfiles";
import { useSocial } from "./hooks/useSocial";
import type { NavTabId } from "./i18n/ru";
import { CompanionsView } from "./views/CompanionsView";
import { DiagnosticsView } from "./views/DiagnosticsView";
import { HomeView } from "./views/HomeView";
import { IniSettingsView } from "./views/IniSettingsView";
import { PluginsView } from "./views/PluginsView";
import { ProfilesView } from "./views/ProfilesView";
import { SaveAtlasView } from "./views/SaveAtlasView";

export function App() {
  const [activeTab, setActiveTab] = useState<NavTabId>("home");
  const [chatOpen, setChatOpen] = useState<boolean>(false);

  const bridgeHook = useMoLoBridge();
  const profilesHook = useProfiles();
  const iniHook = useIniSettings();
  const pluginsHook = usePlugins(bridgeHook.selectedInstallation?.id ?? null);
  const socialHook = useSocial(
    bridgeHook.bridge,
    bridgeHook.selectedInstallation,
  );

  const handleLaunch = () => {
    const profileId = profilesHook.activeProfile?.id ?? null;
    void bridgeHook.launchSelected(profileId).then(() => {
      void profilesHook.reload();
    });
  };

  return (
    <div className="app-frame">
      <TitleBar
        bridge={bridgeHook.bridge}
        net={socialHook.net}
        unreadTotal={socialHook.unreadTotal}
        chatOpen={chatOpen}
        onToggleChat={() => setChatOpen((prev) => !prev)}
      />

      <div className="app-body">
        <Sidebar
          activeTab={activeTab}
          bridge={bridgeHook.bridge}
          profilesCount={profilesHook.state.profiles.length}
          logsCount={bridgeHook.bridge.logs.length}
          onSelectTab={setActiveTab}
        />

        <main className="main-content">
          {activeTab === "home" ? (
            <HomeView
              installations={bridgeHook.installations}
              selectedId={bridgeHook.selectedId}
              selectedInstallation={bridgeHook.selectedInstallation}
              loadingInstallations={bridgeHook.loadingInstallations}
              profiles={profilesHook.state.profiles}
              activeProfile={profilesHook.activeProfile}
              bridge={bridgeHook.bridge}
              pingStats={bridgeHook.pingStats}
              pinging={bridgeHook.pinging}
              actionError={bridgeHook.actionError}
              onSelectInstallation={bridgeHook.setSelectedId}
              onSelectProfile={(id) => void profilesHook.selectActive(id)}
              onRescan={() => void bridgeHook.rescan()}
              onAddManual={() => void bridgeHook.addManualFolder()}
              onLaunch={handleLaunch}
              onPing={() => void bridgeHook.sendPing()}
              onOpenLogs={() => void bridgeHook.openLogs()}
              onNavigate={setActiveTab}
            />
          ) : null}

          {activeTab === "profiles" ? (
            <ProfilesView
              profilesState={profilesHook.state}
              loading={profilesHook.loading}
              saving={profilesHook.saving}
              error={profilesHook.error}
              onCreate={profilesHook.create}
              onUpdate={profilesHook.update}
              onDelete={profilesHook.remove}
              onSetActive={profilesHook.selectActive}
            />
          ) : null}

          {activeTab === "ini" ? (
            <IniSettingsView
              response={iniHook.response}
              draft={iniHook.draft}
              dirty={iniHook.dirty}
              loading={iniHook.loading}
              saving={iniHook.saving}
              restoringId={iniHook.restoringId}
              error={iniHook.error}
              notice={iniHook.notice}
              onUpdateDraft={iniHook.updateDraft}
              onSave={iniHook.save}
              onReload={iniHook.reload}
              onRestore={iniHook.restore}
            />
          ) : null}

          {activeTab === "plugins" ? (
            <PluginsView
              selectedInstallation={bridgeHook.selectedInstallation}
              activeProfile={profilesHook.activeProfile}
              plugins={pluginsHook.plugins}
              loading={pluginsHook.loading}
              error={pluginsHook.error}
              onReload={pluginsHook.reload}
              onRemoveInstallation={bridgeHook.removeInstallation}
              onProfileReload={profilesHook.reload}
            />
          ) : null}

          {activeTab === "saves" ? <SaveAtlasView /> : null}

          {activeTab === "companions" ? (
            <CompanionsView
              profile={socialHook.profile}
              net={socialHook.net}
              loading={socialHook.loading}
              saving={socialHook.saving}
              loadingPresence={socialHook.loadingPresence}
              error={socialHook.error}
              notice={socialHook.notice}
              liveStatusLabel={socialHook.liveStatusLabel}
              inGame={socialHook.inGame}
              onSaveProfile={socialHook.saveProfile}
              onRefreshPresence={socialHook.refreshPresence}
              onSendSignal={socialHook.sendSignal}
              onToggleIgnore={socialHook.toggleIgnorePeer}
            />
          ) : null}

          {activeTab === "diagnostics" ? (
            <DiagnosticsView
              installation={bridgeHook.selectedInstallation}
              bridge={bridgeHook.bridge}
              pingStats={bridgeHook.pingStats}
              pinging={bridgeHook.pinging}
              onPing={() => void bridgeHook.sendPing()}
              onClearLogs={bridgeHook.clearLogs}
              onOpenLogs={() => void bridgeHook.openLogs()}
            />
          ) : null}
        </main>

        {chatOpen ? (
          <GlobalChatDock
            callsign={socialHook.profile.callsign}
            liveStatusLabel={socialHook.liveStatusLabel}
            net={socialHook.net}
            chatError={socialHook.chatError}
            loadingOlder={socialHook.loadingOlder}
            onSwitchChannel={socialHook.switchChannel}
            onSend={socialHook.sendMessage}
            onRetryOutbox={socialHook.retryOutbox}
            onLoadOlder={socialHook.loadOlder}
            onSendSignal={socialHook.sendSignal}
            onDismissInvite={socialHook.dismissInvite}
            onManualReconnect={socialHook.manualReconnect}
            onClearLocal={socialHook.clearLocalChannel}
          />
        ) : null}
      </div>
    </div>
  );
}

export default App;
