import React, { useRef } from 'react';
import { Sidebar } from './components/Sidebar';
import { TopHeader } from './components/TopHeader';
import { ChatArea } from './components/ChatArea';
import { RightInspectorPane } from './components/RightInspectorPane';
import { AppOverlays } from './components/AppOverlays';
import { isMobileViewport } from './hooks/appHelpers';
import { useAppShellState } from './hooks/useAppShellState';
import { useInspectorStreams } from './hooks/useInspectorStreams';
import { useRoomAndGlobalStreams } from './hooks/useRoomAndGlobalStreams';
import { useAppBootstrap } from './hooks/useAppBootstrap';
import { useRoomChatActions } from './hooks/useRoomChatActions';
import { useAgentControlActions } from './hooks/useAgentControlActions';

export const App: React.FC = () => {
  const {
    theme, setTheme, sendShortcutMode, setSendShortcutMode,
    sidebarCollapsed, setSidebarCollapsed, activeExtModal, setActiveExtModal,
    workbenchOpen, setWorkbenchOpen, workbenchTab, setWorkbenchTab,
    activeModal, setActiveModal, createRoomPreset, setCreateRoomPreset,
    inspectorColumnOpen, authToken, setAuthToken, principal, setPrincipal,
    extManifest, setExtManifest, roomsList, setRoomsList, roomsLoading, setRoomsLoading,
    roomDetailLoading, setRoomDetailLoading, authSubmitting, setAuthSubmitting,
    globalAgents, setGlobalAgents, currentRoomId, setCurrentRoomId,
    currentDetail, setCurrentDetail, loadingEarlierMessages, setLoadingEarlierMessages,
    loadingEarlierRef, selectedMentions, setSelectedMentions,
    leadAutoPreselected, setLeadAutoPreselected, inspectedAgentId, setInspectedAgentId,
    inspectedSessionId, setInspectedSessionId, inspectorSnap, setInspectorSnap,
    agentActivities, setAgentActivities, peekStatusBanner, setPeekStatusBanner,
    liveStreamStore, restoredDraft, setRestoredDraft, availableModels, clusterModels,
    refreshingModels, deletingNodeId, setDeletingNodeId, creatingPrivateRoomAgentId,
    setCreatingPrivateRoomAgentId, clusterNodes, managerSettings, setManagerSettings,
    apiErrors, setApiErrors, pushApiError, authTokenRef, sharedRefs, apiFetch,
    applyManagerSettingsPayload, refreshAvailableModels, handleForceRefreshModels,
  } = useAppShellState();

  const {
    refreshInspectorSnapshot, refreshInspectorQueues, refreshInspectorProcesses,
    refreshPendingPool, schedulePendingPoolRefresh, scheduleInspectorRefresh, subscribeInspectorStream,
  } = useInspectorStreams({
    refs: sharedRefs, apiFetch, liveStreamStore, inspectorColumnOpen,
    inspectedAgentId, inspectedSessionId, setInspectedAgentId, setInspectedSessionId, setInspectorSnap, setCurrentDetail,
  });

  const onReconnectResyncRef = useRef<() => void>(() => {});
  const { subscribeRoomStream, refreshGlobalAgents, subscribeGlobalStream } = useRoomAndGlobalStreams({
    refs: sharedRefs, apiFetch, liveStreamStore, onReconnectResyncRef,
    setRoomsList, setGlobalAgents, setCurrentDetail, setSelectedMentions,
    setLeadAutoPreselected, setAgentActivities, setPeekStatusBanner, setWorkbenchTab, setWorkbenchOpen,
    setInspectedAgentId, setInspectedSessionId, setInspectorSnap,
    refreshInspectorProcesses, schedulePendingPoolRefresh, scheduleInspectorRefresh,
    refreshInspectorQueues, refreshInspectorSnapshot,
  });

  const { handleSelectRoom, handleLoadEarlierMessages, refreshRooms, handleDeleteNode } = useAppBootstrap({
    refs: sharedRefs, apiFetch, pushApiError, onReconnectResyncRef, activeModal, activeExtModal,
    applyManagerSettingsPayload, refreshAvailableModels, refreshGlobalAgents,
    subscribeRoomStream, subscribeGlobalStream, setExtManifest, setPrincipal, setActiveModal,
    setRoomsList, setRoomsLoading, setRoomDetailLoading, setGlobalAgents, setCurrentRoomId,
    setCurrentDetail, setLoadingEarlierMessages, loadingEarlierRef, setSelectedMentions,
    setLeadAutoPreselected, setInspectedAgentId, setInspectedSessionId, setInspectorSnap, setDeletingNodeId,
  });

  const {
    handleInspectAgent, handleToggleMention, handleSendMessage, handleUploadTempFile,
    handleRetryAgent, handleInspectAgentOpen, handleSelectInspectorAgent, handleOpenRecruitModal,
    handleCloseWorkbench, handleSelectWorkbenchTab, handleToggleWorkbenchTab,
    handleOpenAddAgentModal, handleSelectGlobalAgent, handleReleaseAgentLock,
    handleCreatePrivateRoom, handleOpenManagerSettings,
  } = useRoomChatActions({
    refs: sharedRefs, apiFetch, pushApiError, liveStreamStore, authToken, refreshAvailableModels,
    refreshInspectorSnapshot, subscribeInspectorStream, refreshRooms, handleSelectRoom,
    refreshGlobalAgents, subscribeRoomStream, loadingEarlierRef, setCurrentRoomId, setCurrentDetail,
    setGlobalAgents, setInspectorSnap, setLoadingEarlierMessages, setRoomsList,
    setInspectedAgentId, setInspectedSessionId, setSidebarCollapsed, setWorkbenchTab,
    setWorkbenchOpen, setLeadAutoPreselected, setSelectedMentions, setActiveModal,
    setCreatingPrivateRoomAgentId,
  });

  const {
    handleRemoveAgent, handleUpdateAgentConfig, handleResolvePermission, handleCancelAgent,
    handleRevokePermissionRule, handleToggleSchedule, handleUpdateScheduleDeliveryMode,
    handleRunScheduleNow, handleDeleteSchedule, handleWithdrawQueuedMessage,
    handleStopBackgroundProcess, handleWithdrawPendingPoolMessage, handleUpdateRoomControls,
    handleMutateRoomPrompts, handleResumeRelay,
  } = useAgentControlActions({
    refs: sharedRefs, currentRoomId, currentDetail, apiFetch, refreshAvailableModels, refreshGlobalAgents,
    refreshInspectorSnapshot, refreshInspectorQueues, refreshInspectorProcesses,
    refreshPendingPool, setInspectorSnap, setCurrentDetail, setGlobalAgents, setRoomsList, setRestoredDraft,
  });

  const anyMobileDrawerOpen = !sidebarCollapsed || workbenchOpen;

  return (
    <div
      style={{ height: 'var(--app-height, 100dvh)' }}
      className="relative flex w-full overflow-hidden bg-[var(--bg-main)] text-[var(--text-primary)]"
    >
      {/* Mobile Backdrop Overlay when Sidebar or Right Workbench Sheet is open */}
      {anyMobileDrawerOpen && (
        <div
          onClick={() => {
            setSidebarCollapsed(true);
            setWorkbenchOpen(false);
          }}
          className="fixed inset-0 z-30 bg-black/45 backdrop-blur-[1px] md:hidden"
        />
      )}

      {/* 1. Collapsible Left Sidebar */}
      <Sidebar
        collapsed={sidebarCollapsed}
        onToggleCollapse={() => setSidebarCollapsed(!sidebarCollapsed)}
        rooms={roomsList}
        roomsLoading={roomsLoading}
        onRefreshRooms={() => void refreshRooms()}
        globalAgents={globalAgents}
        clusterNodes={clusterNodes}
        currentRoomId={currentRoomId}
        inspectedAgentId={inspectedAgentId}
        onSelectRoom={(id) => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          handleSelectRoom(id);
        }}
        onSelectGlobalAgent={handleSelectGlobalAgent}
        onReleaseAgentLock={handleReleaseAgentLock}
        onCreatePrivateRoom={handleCreatePrivateRoom}
        creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
        onOpenCreateRoom={async (preset) => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          setCreateRoomPreset(preset || null);
          await refreshAvailableModels();
          setActiveModal('createRoom');
        }}
        onOpenManagerSettings={async () => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          await refreshAvailableModels();
          setActiveModal('managerSettings');
        }}
        onDeleteNode={handleDeleteNode}
        deletingNodeId={deletingNodeId}
        principal={principal}
        authRequired={extManifest?.auth_required}
        footerContributions={(extManifest?.contributions || []).filter(
          (c) => c.slot === 'sidebar.footer'
        )}
        onOpenExtensionModal={(contrib) => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          setActiveExtModal(contrib);
        }}
        onLogout={async () => {
          await fetch('/api/v1/auth/logout', { method: 'POST' }).catch(() => {});
          localStorage.removeItem('ragents_chat_token');
          setAuthToken('');
          setPrincipal(null);
          setActiveModal('auth');
        }}
        theme={theme}
        onToggleTheme={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
      />

      {/* 2. Center Main Workspace (Top Header + Collapsible Config Drawer + Chat Area) */}
      <main className="flex-1 flex flex-col min-w-0 min-h-0 h-full overflow-hidden">
        <TopHeader
          sidebarCollapsed={sidebarCollapsed}
          onToggleSidebar={() => {
            if (isMobileViewport()) {
              setWorkbenchOpen(false);
            }
            setSidebarCollapsed(false);
          }}
          onOpenCreateRoom={async () => {
            setCreateRoomPreset(null);
            await refreshAvailableModels();
            setActiveModal('createRoom');
          }}
          room={currentDetail?.room || null}
          agents={currentDetail?.agents || []}
          clusterNodes={clusterNodes}
          inspectedAgent={
            inspectorSnap?.agent ||
            currentDetail?.agents.find((a) => a.agent_id === inspectedAgentId) ||
            currentDetail?.agents[0] ||
            null
          }
          flowLogCount={currentDetail?.flow_logs?.length || 0}
          peekStatusBanner={peekStatusBanner}
          rightColumnContributions={(extManifest?.contributions || []).filter(
            (c) => c.slot === 'room.right_column'
          )}
          workbenchOpen={workbenchOpen}
          workbenchTab={workbenchTab}
          onToggleWorkbenchTab={handleToggleWorkbenchTab}
          onUpdateRoomControls={handleUpdateRoomControls}
          onMutateRoomPrompts={handleMutateRoomPrompts}
          pendingPool={currentDetail?.pending_pool || null}
          onRefreshPendingPool={() => refreshPendingPool()}
          onWithdrawPendingPoolMessage={handleWithdrawPendingPoolMessage}
          onInspectAgent={handleInspectAgentOpen}
          onResumeRelay={handleResumeRelay}
          onDeleteRoom={async () => {
            if (!currentRoomId) return;
            if (
              !confirm(
                `确定删除聊天室 "${currentDetail?.room.name || ''}" 及其关联 Session 吗？`
              )
            )
              return;
            await apiFetch(`/api/v1/rooms/${currentRoomId}`, {
              method: 'DELETE',
            });
            setCurrentRoomId(null);
            await refreshRooms();
          }}
        />

        {apiErrors.length > 0 && (
          <div className="shrink-0 border-b border-red-500/30 bg-red-500/10 px-4 py-2.5 space-y-2 max-h-48 overflow-y-auto">
            {apiErrors.map((err) => (
              <div
                key={err.id}
                className="flex items-start justify-between gap-3 text-xs text-red-700 dark:text-red-300"
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-2 font-semibold">
                    <span className="px-1.5 py-0.5 rounded bg-red-500/20 text-red-700 dark:text-red-200 font-mono text-[11px]">
                      HTTP {err.status}
                    </span>
                    <span className="font-mono text-[11px] opacity-90">
                      {err.method} {err.path}
                    </span>
                    <span className="text-[10.5px] opacity-60 font-normal">
                      {err.time}
                    </span>
                  </div>
                  <pre className="whitespace-pre-wrap break-words font-mono text-[11.5px] leading-relaxed select-text opacity-95">
                    {err.message}
                  </pre>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    onClick={async () => {
                      setApiErrors([]);
                      await refreshAvailableModels();
                      await refreshRooms();
                    }}
                    className="px-2 py-1 rounded bg-red-500/20 hover:bg-red-500/30 text-red-800 dark:text-red-200 font-medium cursor-pointer"
                  >
                    重试
                  </button>
                  <button
                    onClick={() =>
                      setApiErrors((prev) => prev.filter((x) => x.id !== err.id))
                    }
                    className="px-2 py-1 rounded hover:bg-red-500/20 text-red-700 dark:text-red-300 cursor-pointer"
                  >
                    关闭
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        <ChatArea
          room={currentDetail?.room || null}
          roomLoading={roomDetailLoading}
          managerAgent={currentDetail?.manager_agent || null}
          agents={currentDetail?.agents || []}
          messages={currentDetail?.messages || []}
          hasEarlierMessages={Boolean(currentDetail?.has_earlier_messages)}
          loadingEarlierMessages={loadingEarlierMessages}
          totalMessages={currentDetail?.total_messages || 0}
          onLoadEarlierMessages={handleLoadEarlierMessages}
          selectedMentions={selectedMentions}
          sendShortcutMode={sendShortcutMode}
          onChangeSendShortcutMode={setSendShortcutMode}
          onToggleMention={handleToggleMention}
          onSendMessage={handleSendMessage}
          onUploadTempFile={handleUploadTempFile}
          onRetryAgent={handleRetryAgent}
          onInspectAgent={handleInspectAgentOpen}
          onOpenRecruitModal={handleOpenRecruitModal}
          restoredDraft={restoredDraft}
        />
      </main>

      {/* 3. Unified Right Workbench (透视 / 成员 / 轨迹 / 扩展文件) */}
      <RightInspectorPane
        workbenchOpen={workbenchOpen}
        workbenchTab={workbenchTab}
        onSelectWorkbenchTab={handleSelectWorkbenchTab}
        onCloseWorkbench={handleCloseWorkbench}
        rightColumnContributions={(extManifest?.contributions || []).filter(
          (c) => c.slot === 'room.right_column'
        )}
        theme={theme}
        principal={principal}
        clusterNodes={clusterNodes}
        apiFetch={apiFetch}
        onInsertComposerText={(text) => {
          setRestoredDraft({ text, seq: Date.now() });
          if (isMobileViewport()) {
            setWorkbenchOpen(false);
          }
        }}
        onShowError={(msg) => pushApiError('EXT', 'right_workbench', 'EXT_ERR', msg)}
        flowLogs={currentDetail?.flow_logs || []}
        room={currentDetail?.room || null}
        managerAgent={currentDetail?.manager_agent || null}
        agents={currentDetail?.agents || []}
        managerSettings={managerSettings}
        agentActivities={agentActivities}
        inspector={inspectorSnap}
        availableModels={availableModels}
        onRefreshModels={handleForceRefreshModels}
        refreshingModels={refreshingModels}
        liveStreamStore={liveStreamStore}
        onSelectAgent={handleSelectInspectorAgent}
        onSelectRoom={(id) => {
          void handleSelectRoom(id);
        }}
        onReleaseAgentLock={handleReleaseAgentLock}
        onCreatePrivateRoom={handleCreatePrivateRoom}
        creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
        onOpenRecruitModal={handleOpenRecruitModal}
        onOpenAddAgentModal={handleOpenAddAgentModal}
        onOpenManagerSettings={handleOpenManagerSettings}
        onRemoveAgent={handleRemoveAgent}
        onUpdateAgentConfig={handleUpdateAgentConfig}
        onResolvePermission={handleResolvePermission}
        onCancelAgent={handleCancelAgent}
        onRetryAgent={handleRetryAgent}
        onRevokePermissionRule={handleRevokePermissionRule}
        onToggleSchedule={handleToggleSchedule}
        onUpdateScheduleDeliveryMode={handleUpdateScheduleDeliveryMode}
        onRunScheduleNow={handleRunScheduleNow}
        onDeleteSchedule={handleDeleteSchedule}
        onWithdrawQueuedMessage={handleWithdrawQueuedMessage}
        onRefreshProcesses={refreshInspectorProcesses}
        onStopBackgroundProcess={handleStopBackgroundProcess}
      />

      <AppOverlays
        activeModal={activeModal}
        setActiveModal={setActiveModal}
        setCreateRoomPreset={setCreateRoomPreset}
        availableModels={availableModels}
        clusterModels={clusterModels}
        refreshingModels={refreshingModels}
        onRefreshModels={handleForceRefreshModels}
        clusterNodes={clusterNodes}
        managerSettings={managerSettings}
        setManagerSettings={setManagerSettings}
        currentDetail={currentDetail}
        currentRoomId={currentRoomId}
        globalAgents={globalAgents}
        sendShortcutMode={sendShortcutMode}
        onChangeSendShortcutMode={setSendShortcutMode}
        createRoomPreset={createRoomPreset}
        authSubmitting={authSubmitting}
        setAuthSubmitting={setAuthSubmitting}
        setPrincipal={setPrincipal}
        authTokenRef={authTokenRef}
        setAuthToken={setAuthToken}
        apiFetch={apiFetch}
        refreshAvailableModels={refreshAvailableModels}
        refreshRooms={refreshRooms}
        refreshGlobalAgents={refreshGlobalAgents}
        handleSelectRoom={handleSelectRoom}
        subscribeGlobalStream={subscribeGlobalStream}
        activeExtModal={activeExtModal}
        setActiveExtModal={setActiveExtModal}
        theme={theme}
        principal={principal}
        setRestoredDraft={setRestoredDraft}
        pushApiError={pushApiError}
      />
    </div>
  );
};
