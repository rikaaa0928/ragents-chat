import React, { useMemo, useState } from 'react';
import {
  Compass,
  Globe,
  FolderOpen,
  Maximize2,
  Microscope,
  Minimize2,
  Users,
  Waypoints,
  X,
} from 'lucide-react';
import {
  ChatPrincipal,
  ClusterNode,
  FlowLogEntry,
  InspectorSnapshot,
  ManagerSettings,
  PermissionRuleEntry,
  Room,
  RoomAgent,
  ScheduleDeliveryMode,
  UiContribution,
} from '../types';
import { LiveStreamBufferStore } from '../utils/liveStreamStore';
import { ExtensionSlotHost } from './ExtensionSlotHost';
import { getAgentDisplayName, isManagerAgent } from '../utils/agentDisplay';
import { InspectorTimelineSection } from './inspector/InspectorTimelineSection';
import { InspectorAgentHeader } from './inspector/InspectorAgentHeader';
import { InspectorAgentConfigDrawer, InspectorConfigTab } from './inspector/InspectorAgentConfigDrawer';
import { InspectorPermissionBox } from './inspector/InspectorPermissionBox';
import { InspectorTelemetryStrip } from './inspector/InspectorTelemetryStrip';
import { InspectorRosterTab } from './inspector/InspectorRosterTab';
import { InspectorFlowTab } from './inspector/InspectorFlowTab';
import { useInspectorTimeline } from './inspector/useInspectorTimeline';

export interface RightInspectorPaneProps {
  workbenchOpen: boolean;
  workbenchTab: string;
  onSelectWorkbenchTab: (tabId: string) => void;
  onCloseWorkbench: () => void;
  rightColumnContributions?: UiContribution[];
  theme: 'light' | 'dark';
  principal: ChatPrincipal | null;
  clusterNodes: ClusterNode[];
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  onInsertComposerText: (text: string) => void;
  onShowError: (msg: string) => void;
  flowLogs: FlowLogEntry[];
  room: Room | null;
  managerAgent: RoomAgent | null;
  agents: RoomAgent[];
  managerSettings?: ManagerSettings;
  agentActivities: Record<string, string>;
  inspector: InspectorSnapshot | null;
  availableModels: string[];
  onRefreshModels?: () => Promise<void> | void;
  refreshingModels?: boolean;
  liveStreamStore: LiveStreamBufferStore;
  onSelectAgent: (agentId: string, sessionId?: string) => void;
  onSelectRoom?: (roomId: string) => void;
  onReleaseAgentLock?: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  creatingPrivateRoomAgentId?: string | null;
  onOpenRecruitModal: () => void;
  onOpenAddAgentModal: () => void;
  onOpenManagerSettings: () => void;
  onRemoveAgent: (agentId: string) => void;
  onUpdateAgentConfig: (
    agentId: string,
    patch: {
      model?: string | null;
      reasoning_effort?: string | null;
      reasoning_summary?: string | null;
      web_search?: boolean;
      prompt_hint?: boolean;
      role_title?: string | null;
      persona_prompt?: string | null;
      room_lock_secs?: number | null;
    }
  ) => void;
  onResolvePermission: (
    activationId: string,
    requestId: string,
    decision: string,
    overridePath: string | null,
    message?: string | null
  ) => Promise<void> | void;
  onCancelAgent: (agentId: string) => void;
  onRetryAgent?: (agentId: string) => void;
  onRevokePermissionRule?: (
    agentId: string,
    rule: PermissionRuleEntry,
    sessionId?: string
  ) => void;
  onToggleSchedule?: (
    agentId: string,
    scheduleId: string,
    enabled: boolean
  ) => void;
  onUpdateScheduleDeliveryMode?: (
    agentId: string,
    scheduleId: string,
    deliveryMode: ScheduleDeliveryMode
  ) => void;
  onRunScheduleNow?: (agentId: string, scheduleId: string) => void;
  onDeleteSchedule?: (agentId: string, scheduleId: string) => void;
  onWithdrawQueuedMessage: (agentId: string, queueId: number) => void;
  onRefreshProcesses?: (agentId: string, sessionId?: string | null) => Promise<void> | void;
  onStopBackgroundProcess?: (
    agentId: string,
    processId: string,
    sessionId?: string | null
  ) => Promise<void> | void;
}

export const RightInspectorPane: React.FC<RightInspectorPaneProps> = React.memo(({
  workbenchOpen,
  workbenchTab,
  onSelectWorkbenchTab,
  onCloseWorkbench,
  rightColumnContributions = [],
  theme,
  principal,
  clusterNodes,
  apiFetch,
  onInsertComposerText,
  onShowError,
  flowLogs,
  room,
  managerAgent,
  agents,
  managerSettings,
  agentActivities,
  inspector,
  availableModels,
  onRefreshModels,
  refreshingModels = false,
  liveStreamStore,
  onSelectAgent,
  onSelectRoom,
  onReleaseAgentLock,
  onCreatePrivateRoom,
  creatingPrivateRoomAgentId = null,
  onOpenRecruitModal,
  onOpenAddAgentModal,
  onOpenManagerSettings,
  onRemoveAgent,
  onUpdateAgentConfig,
  onResolvePermission,
  onCancelAgent,
  onRetryAgent,
  onRevokePermissionRule,
  onToggleSchedule,
  onUpdateScheduleDeliveryMode,
  onRunScheduleNow,
  onDeleteSchedule,
  onWithdrawQueuedMessage,
  onRefreshProcesses,
  onStopBackgroundProcess,
}) => {
  const inspectorColumnOpen = workbenchOpen && workbenchTab === 'inspector';
  const flowColumnOpen = workbenchOpen && workbenchTab === 'flow';
  const [wideMode, setWideMode] = useState(false);
  const [configDrawerOpen, setConfigDrawerOpen] = useState(false);
  const [activeConfigTab, setActiveConfigTab] = useState<InspectorConfigTab>('reasoning');
  const {
    inspectedAgent, items, collapseMode, manualCollapseOverrides, logFilter, setLogFilter,
    nowMs, copiedBlockId, rawBlockIds, logScrollRef, logContentRef, logPinnedToBottom,
    scrollLogToBottom, logScrollContainerProps, stableMentionAgents, itemTimestampMap,
    alertsByItemIndex, latestFailedOrInterruptedEvent, getAlertKey, dismissInspectorAlert, renderInlineAlertCard,
    toggleBlockCollapse, handleToggleRawBlock, handleCopyBlock, handleSelectCollapseMode,
  } = useInspectorTimeline({ inspectorColumnOpen, workbenchOpen, workbenchTab, inspector, agents, onRetryAgent });

  const renderStatusDot = (state: RoomAgent['runtime_state'], bgCount = 0) => {
    if (state === 'thinking') {
      return <span className="w-2 h-2 rounded-full bg-blue-500 animate-ping inline-block shrink-0" />;
    }
    if (state === 'waiting_permission') {
      return <span className="w-2 h-2 rounded-full bg-amber-500 animate-pulse inline-block shrink-0" />;
    }
    if (bgCount > 0) {
      return (
        <span
          className="w-2 h-2 rounded-full bg-cyan-500 animate-pulse inline-block shrink-0"
          title={`有 ${bgCount} 个后台进程运行中`}
        />
      );
    }
    return <span className="w-2 h-2 rounded-full bg-emerald-500 inline-block shrink-0" />;
  };

  const roomLastSeq = room?.last_msg_seq || 0;
  const latestFlow = flowLogs.length > 0 ? flowLogs[flowLogs.length - 1] : null;
  const pendingPermCount = agents.filter(
    (a) => a.runtime_state === 'waiting_permission'
  ).length;
  const thinkingCount = agents.filter((a) => a.runtime_state === 'thinking').length;
  const activeExtContrib = workbenchTab.startsWith('ext:')
    ? rightColumnContributions.find((c) => `ext:${c.id}` === workbenchTab) || null
    : null;

  const switcherAgents: RoomAgent[] = useMemo(() => {
    const list: RoomAgent[] = [];
    if (managerAgent) list.push(managerAgent);
    list.push(...agents);
    return list;
  }, [managerAgent, agents]);

  return (
    <aside
      className={`flex flex-col h-full shrink-0 border-l border-[var(--border-subtle)] bg-[var(--bg-main)] transition-all duration-200 ease-out overflow-hidden fixed inset-y-0 right-0 z-40 md:relative md:inset-auto md:z-auto pb-[calc(2rem+env(safe-area-inset-bottom,0px))] md:pb-0 select-text ${
        !workbenchOpen
          ? 'w-0 translate-x-full md:translate-x-0 border-l-0 opacity-0 pointer-events-none'
          : wideMode
          ? 'w-full md:w-[620px] md:max-w-[85vw] translate-x-0 opacity-100 shadow-2xl md:shadow-none'
          : 'w-full sm:w-[440px] md:max-w-[82vw] translate-x-0 opacity-100 shadow-2xl md:shadow-none'
      }`}
    >
      {/* Unified Workbench Header (52px) */}
      <div className="h-[52px] px-2.5 sm:px-3 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2 shrink-0 bg-[var(--bg-main)]">
        <div className="flex items-center gap-0.5 p-0.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] min-w-0 overflow-x-auto no-scrollbar">
          <button
            type="button"
            onClick={() => onSelectWorkbenchTab('inspector')}
            className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
              workbenchTab === 'inspector'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            {pendingPermCount > 0 ? (
              <span className="px-1 py-0 rounded-full bg-amber-500 text-black text-[9.5px] font-bold animate-pulse">
                ⚠️ {pendingPermCount}
              </span>
            ) : thinkingCount > 0 ? (
              <span className="w-1.5 h-1.5 rounded-full bg-blue-500 animate-ping shrink-0" />
            ) : (
              <Microscope className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
            )}
            <span>透视</span>
          </button>

          <button
            type="button"
            onClick={() => onSelectWorkbenchTab('roster')}
            className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
              workbenchTab === 'roster'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            <Users className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
            <span>成员</span>
            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
              {agents.length}
            </span>
          </button>

          <button
            type="button"
            onClick={() => onSelectWorkbenchTab('flow')}
            className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
              workbenchTab === 'flow'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            <Compass className="w-3.5 h-3.5 text-violet-500 shrink-0" />
            <span>轨迹</span>
            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
              {flowLogs.length}
            </span>
          </button>

          {rightColumnContributions.map((contrib) => {
            const tabId = `ext:${contrib.id}`;
            return (
              <button
                key={contrib.id}
                type="button"
                onClick={() => onSelectWorkbenchTab(tabId)}
                className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
                  workbenchTab === tabId
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {contrib.icon === 'Globe' ? (
                  <Globe className="w-3.5 h-3.5 text-sky-500 shrink-0" />
                ) : (
                  <FolderOpen className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                )}
                <span>{contrib.title}</span>
              </button>
            );
          })}
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <button
            type="button"
            onClick={() => setWideMode(!wideMode)}
            className="hidden md:flex w-7 h-7 rounded-lg items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
            title={wideMode ? '切换标准工作台宽度' : '加宽右侧工作台'}
          >
            {wideMode ? (
              <Minimize2 className="w-3.5 h-3.5" />
            ) : (
              <Maximize2 className="w-3.5 h-3.5" />
            )}
          </button>
          <button
            type="button"
            onClick={onCloseWorkbench}
            className="w-7 h-7 rounded-lg flex items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
            title="收起右侧工作台"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* =====================================================================
          TAB 1: 透视 (Agent Session Inspector)
          ===================================================================== */}
      {workbenchTab === 'inspector' && (
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden">
          {/* Inline Agent Switcher Strip */}
          {switcherAgents.length > 0 && (
            <div className="px-3 py-1.5 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] flex items-center gap-1.5 overflow-x-auto no-scrollbar shrink-0">
              {switcherAgents.map((ag) => {
                const isActive = inspectedAgent?.agent_id === ag.agent_id;
                const isMgr = isManagerAgent(ag);
                const dispName = getAgentDisplayName(ag);
                return (
                  <button
                    key={ag.agent_id}
                    type="button"
                    onClick={() => onSelectAgent(ag.agent_id)}
                    className={`px-2 py-1 rounded-lg text-[11px] font-medium flex items-center gap-1.5 shrink-0 cursor-pointer border transition-colors ${
                      isActive
                        ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                        : 'bg-transparent border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    {renderStatusDot(ag.runtime_state, ag.running_background_process_count || 0)}
                    <span>{isMgr ? '🎩' : ag.avatar}</span>
                    <span>@{dispName}</span>
                    {ag.runtime_state === 'waiting_permission' && (
                      <span className="w-1.5 h-1.5 rounded-full bg-amber-500 animate-pulse" />
                    )}
                  </button>
                );
              })}
            </div>
          )}

          {!inspectedAgent ? (
            <div className="flex-1 flex items-center justify-center p-6 text-center text-xs text-[var(--text-muted)]">
              请在上方切换成员，或在「成员」标签页 / 聊天消息中选择 Agent 查看其底层 Session
            </div>
          ) : (
            <div className="flex-1 flex flex-col min-h-0 overflow-hidden">
              <InspectorAgentHeader
                room={room}
                inspector={inspector}
                inspectedAgent={inspectedAgent}
                nowMs={nowMs}
                configDrawerOpen={configDrawerOpen}
                setConfigDrawerOpen={setConfigDrawerOpen}
                creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
                latestFailedOrInterruptedEvent={latestFailedOrInterruptedEvent}
                getAlertKey={getAlertKey}
                dismissInspectorAlert={dismissInspectorAlert}
                onSelectRoom={onSelectRoom}
                onReleaseAgentLock={onReleaseAgentLock}
                onCreatePrivateRoom={onCreatePrivateRoom}
                onCancelAgent={onCancelAgent}
                onRetryAgent={onRetryAgent}
                renderStatusDot={renderStatusDot}
              />

              {configDrawerOpen && (
                <InspectorAgentConfigDrawer
                  activeConfigTab={activeConfigTab}
                  setActiveConfigTab={setActiveConfigTab}
                  onClose={() => setConfigDrawerOpen(false)}
                  room={room}
                  inspector={inspector}
                  inspectedAgent={inspectedAgent}
                  managerSettings={managerSettings}
                  availableModels={availableModels}
                  onRefreshModels={onRefreshModels}
                  refreshingModels={refreshingModels}
                  onSelectAgent={onSelectAgent}
                  onUpdateAgentConfig={onUpdateAgentConfig}
                  onRevokePermissionRule={onRevokePermissionRule}
                  onToggleSchedule={onToggleSchedule}
                  onUpdateScheduleDeliveryMode={onUpdateScheduleDeliveryMode}
                  onRunScheduleNow={onRunScheduleNow}
                  onDeleteSchedule={onDeleteSchedule}
                />
              )}

              <InspectorPermissionBox
                inspector={inspector}
                inspectedAgent={inspectedAgent}
                onResolvePermission={onResolvePermission}
              />

              <InspectorTelemetryStrip
                inspector={inspector}
                inspectedAgent={inspectedAgent}
                inspectorColumnOpen={inspectorColumnOpen}
                onWithdrawQueuedMessage={onWithdrawQueuedMessage}
                onRefreshProcesses={onRefreshProcesses}
                onStopBackgroundProcess={onStopBackgroundProcess}
              />

              <InspectorTimelineSection
                items={items}
                inspector={inspector}
                liveStreamStore={liveStreamStore}
                logFilter={logFilter}
                setLogFilter={setLogFilter}
                collapseMode={collapseMode}
                manualCollapseOverrides={manualCollapseOverrides}
                copiedBlockId={copiedBlockId}
                rawBlockIds={rawBlockIds}
                logScrollRef={logScrollRef}
                logContentRef={logContentRef}
                logPinnedToBottom={logPinnedToBottom}
                scrollLogToBottom={scrollLogToBottom}
                logScrollContainerProps={logScrollContainerProps}
                stableMentionAgents={stableMentionAgents}
                itemTimestampMap={itemTimestampMap}
                alertsByItemIndex={alertsByItemIndex}
                renderInlineAlertCard={renderInlineAlertCard}
                toggleBlockCollapse={toggleBlockCollapse}
                handleToggleRawBlock={handleToggleRawBlock}
                handleCopyBlock={handleCopyBlock}
                handleSelectCollapseMode={handleSelectCollapseMode}
              />
            </div>
          )}
        </div>
      )}

      {workbenchTab === 'roster' && (
        <InspectorRosterTab
          room={room}
          managerAgent={managerAgent}
          agents={agents}
          agentActivities={agentActivities}
          inspectedAgent={inspectedAgent}
          roomLastSeq={roomLastSeq}
          nowMs={nowMs}
          creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
          onSelectAgent={onSelectAgent}
          onSelectWorkbenchTab={onSelectWorkbenchTab}
          onOpenRecruitModal={onOpenRecruitModal}
          onOpenAddAgentModal={onOpenAddAgentModal}
          onOpenManagerSettings={onOpenManagerSettings}
          onReleaseAgentLock={onReleaseAgentLock}
          onCreatePrivateRoom={onCreatePrivateRoom}
          onRemoveAgent={onRemoveAgent}
        />
      )}

      {workbenchTab === 'flow' && (
        <InspectorFlowTab room={room} flowLogs={flowLogs} flowColumnOpen={flowColumnOpen} />
      )}

      {/* =====================================================================
          TAB 4+: Pluggable Extension Right Column (e.g. 📁 文件穿透)
          ===================================================================== */}
      {activeExtContrib && (
        <div className="flex-1 min-h-0 flex flex-col overflow-hidden bg-[var(--bg-sidebar)]">
          <ExtensionSlotHost
            contribution={activeExtContrib}
            slot="room.right_column"
            embedded
            theme={theme}
            principal={principal}
            room={room}
            agents={agents}
            clusterNodes={clusterNodes}
            apiFetch={apiFetch}
            onInsertComposerText={onInsertComposerText}
            onAuthSuccess={async () => {}}
            onShowError={onShowError}
            onClose={onCloseWorkbench}
          />
        </div>
      )}
    </aside>
  );
});
RightInspectorPane.displayName = 'RightInspectorPane';
