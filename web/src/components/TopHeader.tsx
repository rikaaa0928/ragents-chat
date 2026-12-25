import React, { useEffect, useState } from 'react';
import {
  PanelLeftOpen,
  PanelRightClose,
  SquarePen,
  SlidersHorizontal,
  ChevronDown,
  ChevronUp,
  Play,
  Trash2,
  FolderGit2,
  Users,
  Compass,
  Globe,
  FolderOpen,
  Inbox,
  Microscope,
  Server,
} from 'lucide-react';
import {
  Room,
  RoomAgent,
  ClusterNode,
  UiContribution,
  RoomPromptMutationPayload,
  RoomPendingPoolResponse,
} from '../types';
import { getAgentDisplayName } from '../utils/agentDisplay';
import { GovernanceDrawer, GovernanceTab } from './header/GovernanceDrawer';

interface TopHeaderProps {
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
  onOpenCreateRoom: () => void;
  room: Room | null;
  agents: RoomAgent[];
  clusterNodes: ClusterNode[];
  inspectedAgent: RoomAgent | null;
  flowLogCount: number;
  peekStatusBanner: string;
  rightColumnContributions?: UiContribution[];
  workbenchOpen: boolean;
  workbenchTab: string;
  onToggleWorkbenchTab: (tabId: string) => void;
  onUpdateRoomControls: (patch: Partial<Room>) => void;
  onMutateRoomPrompts: (payload: RoomPromptMutationPayload) => Promise<Room | null>;
  pendingPool?: RoomPendingPoolResponse | null;
  onRefreshPendingPool?: () => Promise<void> | void;
  onWithdrawPendingPoolMessage?: (msgSeq: number) => Promise<void> | void;
  onInspectAgent?: (agentId: string) => void;
  onResumeRelay: () => void;
  onDeleteRoom: () => void;
}

export const TopHeader: React.FC<TopHeaderProps> = ({
  sidebarCollapsed,
  onToggleSidebar,
  onOpenCreateRoom,
  room,
  agents,
  clusterNodes,
  inspectedAgent,
  flowLogCount,
  peekStatusBanner,
  rightColumnContributions = [],
  workbenchOpen,
  workbenchTab,
  onToggleWorkbenchTab,
  onUpdateRoomControls,
  onMutateRoomPrompts,
  pendingPool = null,
  onRefreshPendingPool,
  onWithdrawPendingPoolMessage,
  onInspectAgent,
  onResumeRelay,
  onDeleteRoom,
}) => {
  // Unified Room Governance Drawer (collapsed by default for Codex clarity)
  const [govTab, setGovTab] = useState<GovernanceTab | null>(null);

  useEffect(() => {
    setGovTab(null);
  }, [room?.room_id]);

  if (!room) {
    return (
      <header className="h-[52px] px-4 border-b border-[var(--border-subtle)] flex items-center justify-between bg-[var(--bg-main)]">
        <div className="flex items-center gap-2">
          {sidebarCollapsed && (
            <button
              onClick={onToggleSidebar}
              className="w-8 h-8 rounded-lg flex items-center justify-center text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] cursor-pointer"
            >
              <PanelLeftOpen className="w-[18px] h-[18px]" />
            </button>
          )}
          <span className="text-sm font-medium text-[var(--text-secondary)]">
            请选择或新建聊天室
          </span>
        </div>
      </header>
    );
  }

  const isRelayPaused =
    room.max_agent_relay_depth > 0 &&
    room.consecutive_agent_msgs >= room.max_agent_relay_depth;
  const pendingPermCount = agents.filter(
    (a) => a.runtime_state === 'waiting_permission'
  ).length;
  const thinkingCount = agents.filter((a) => a.runtime_state === 'thinking').length;
  const waitingPoolCount = pendingPool?.total_undelivered_messages || 0;

  const roomNodeId =
    room.node_id ||
    agents.find((a) => a.scheduling?.mode === 'pinned' && a.scheduling?.node_id)
      ?.scheduling?.node_id ||
    null;
  const roomWorkspacePath =
    room.workspace_path ||
    agents.find(
      (a) => a.scheduling?.mode === 'pinned' && a.scheduling?.workspace_path
    )?.scheduling?.workspace_path ||
    null;
  const isFloatingRoom = !roomWorkspacePath;
  const roomTmpDir = `/tmp/ragents/rooms/${room.room_id}`;
  const roomNodeDetail = roomNodeId
    ? clusterNodes.find((n) => n.metadata.id === roomNodeId) || null
    : null;
  const isRoomNodeReady = roomNodeDetail
    ? roomNodeDetail.status.phase === 'ready'
    : true;

  const roomPrompts =
    room.room_prompts && room.room_prompts.length > 0
      ? room.room_prompts
      : [''];
  const membersPrompt = (roomPrompts[0] || '').trim();
  const announcementPrompts = roomPrompts.slice(1);
  const activePromptCount =
    (membersPrompt ? 1 : 0) +
    announcementPrompts.filter((item) => item.trim().length > 0).length;
  const promptVersion = room.room_prompts_version || 0;


  const openGovernanceTab = (tab: GovernanceTab) => {
    setGovTab((prev) => {
      const next = prev === tab ? null : tab;
      if (next === 'pool') {
        void onRefreshPendingPool?.();
      }
      return next;
    });
  };

  const selectGovernanceTab = (tab: GovernanceTab) => {
    setGovTab(tab);
    if (tab === 'pool') {
      void onRefreshPendingPool?.();
    }
  };

  const toggleMainGovernanceButton = () => {
    setGovTab((prev) => (prev ? null : 'info'));
  };

  return (
    <div className="shrink-0 bg-[var(--bg-main)] border-b border-[var(--border-subtle)] z-20">
      {/* Primary Codex Top Bar */}
      <header className="h-[52px] px-3 sm:px-4 flex items-center justify-between gap-2.5 overflow-hidden">
        {/* Left: Sidebar Trigger + Unobstructed Room Title & Environment Pill */}
        <div className="flex items-center gap-1.5 min-w-0 flex-1 overflow-hidden">
          {sidebarCollapsed && (
            <div className="flex items-center gap-1 mr-0.5 shrink-0">
              <button
                onClick={onToggleSidebar}
                className="w-8 h-8 rounded-lg flex items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                title="展开侧边栏"
              >
                <PanelLeftOpen className="w-[18px] h-[18px]" />
              </button>
              <button
                onClick={onOpenCreateRoom}
                className="hidden sm:flex w-8 h-8 rounded-lg items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                title="新建聊天室"
              >
                <SquarePen className="w-[17px] h-[17px]" />
              </button>
            </div>
          )}

          {/* Room Title & Info Trigger */}
          <button
            onClick={() => openGovernanceTab('info')}
            className={`px-2 py-1.5 rounded-lg flex items-center gap-2 text-[14px] font-semibold text-[var(--text-primary)] hover:bg-[var(--bg-hover)] transition-colors cursor-pointer min-w-0 max-w-full overflow-hidden ${
              govTab === 'info' ? 'bg-[var(--bg-active)]' : ''
            }`}
            title="点击查看或管理聊天室基础信息、节点与目录"
          >
            <span className="truncate min-w-0">{room.name}</span>
            <span
              className={`hidden sm:inline-flex text-[10.5px] px-1.5 py-0.5 rounded-full font-medium shrink-0 whitespace-nowrap ${
                agents.length <= 1
                  ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                  : 'bg-violet-500/12 text-violet-600 dark:text-violet-400'
              }`}
            >
              {agents.length <= 1 ? '单聊' : `群聊 · ${agents.length}`}
            </span>
            {roomNodeId ? (
              <span
                className={`hidden ${
                  workbenchOpen ? '2xl:inline-flex' : 'md:inline-flex'
                } items-center gap-1 text-[10.5px] px-1.5 py-0.5 rounded-md font-mono-code font-normal shrink-0 whitespace-nowrap ${
                  isRoomNodeReady
                    ? isFloatingRoom
                      ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                      : 'bg-blue-500/10 text-blue-600 dark:text-blue-400'
                    : 'bg-rose-500/15 text-rose-600 dark:text-rose-400 border border-rose-500/30 animate-pulse'
                }`}
              >
                <span
                  className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                    isRoomNodeReady ? 'bg-emerald-500' : 'bg-rose-500'
                  }`}
                />
                {isFloatingRoom ? (
                  <Globe className="w-3 h-3 shrink-0" />
                ) : (
                  <Server className="w-3 h-3 shrink-0" />
                )}
                <span>{isFloatingRoom ? `Floating · ${roomNodeId}` : roomNodeId}</span>
                {!isRoomNodeReady && <span className="font-semibold">· 断联</span>}
              </span>
            ) : (
              <span
                className={`hidden ${
                  workbenchOpen ? '2xl:inline-flex' : 'md:inline-flex'
                } items-center gap-1 text-[10.5px] px-1.5 py-0.5 rounded-md bg-[var(--bg-surface)] text-[var(--text-muted)] font-mono-code font-normal shrink-0 whitespace-nowrap`}
              >
                <Globe className="w-3 h-3 shrink-0" />
                <span>Floating</span>
              </span>
            )}
            {govTab === 'info' ? (
              <ChevronUp className="hidden sm:block w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
            ) : (
              <ChevronDown className="hidden sm:block w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
            )}
          </button>

          {/* Relay Limit Reached Resume Button */}
          {isRelayPaused && (
            <button
              onClick={onResumeRelay}
              className="px-2.5 py-1 rounded-full text-xs font-medium bg-amber-500/15 text-amber-600 dark:text-amber-400 border border-amber-500/30 hover:bg-amber-500/25 flex items-center gap-1 cursor-pointer shrink-0 whitespace-nowrap"
            >
              <Play className="w-3 h-3 fill-current" />
              <span>继续讨论</span>
            </button>
          )}

          {/* Live Transient Status Pill */}
          {peekStatusBanner && (
            <div className="hidden xl:flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-violet-500/10 text-violet-600 dark:text-violet-300 text-xs font-medium max-w-[260px] truncate shrink-0">
              <span className="w-1.5 h-1.5 rounded-full bg-violet-500 animate-ping shrink-0" />
              <span className="truncate">{peekStatusBanner}</span>
            </div>
          )}
        </div>

        {/* Right: Consolidated Governance Trigger + Unified Right Workbench Switcher */}
        <div className="flex items-center gap-1.5 sm:gap-2 shrink-0">
          {/* High-signal Pending Pool Alert Pill (only when undelivered messages exist) */}
          {waitingPoolCount > 0 && (
            <button
              onClick={() => openGovernanceTab('pool')}
              className={`h-8 px-2 rounded-lg text-xs font-medium flex items-center gap-1 border transition-colors cursor-pointer whitespace-nowrap shrink-0 ${
                govTab === 'pool'
                  ? 'bg-amber-500 text-black border-transparent'
                  : 'bg-amber-500/12 border-amber-500/35 text-amber-700 dark:text-amber-300 hover:bg-amber-500/20'
              }`}
              title="查看聊天室未投递暂存池"
            >
              <Inbox className="w-3.5 h-3.5 shrink-0" />
              <span className="hidden sm:inline">暂存</span>
              <span className="font-mono-code font-semibold">{waitingPoolCount}</span>
            </button>
          )}

          {/* Unified Room Governance Trigger (Info / Peek / Prompts / Pool) */}
          <button
            onClick={toggleMainGovernanceButton}
            className={`h-8 px-2 sm:px-2.5 rounded-lg text-xs font-medium flex items-center gap-1.5 border transition-colors cursor-pointer whitespace-nowrap shrink-0 ${
              govTab !== null
                ? 'bg-[var(--bg-active)] border-[var(--border-default)] text-[var(--text-primary)]'
                : 'bg-transparent border-[var(--border-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
            }`}
            title="展开/收起房间治理面板（基础信息、空闲窥屏、公共 Prompt、暂存池）"
          >
            <SlidersHorizontal
              className={`w-3.5 h-3.5 shrink-0 ${
                room.peek_enabled ? 'text-emerald-500' : 'text-[var(--text-muted)]'
              }`}
            />
            <span className="hidden sm:inline">治理</span>
            {activePromptCount > 0 && (
              <span
                className="hidden lg:inline-flex items-center px-1.5 py-0 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-400 text-[10px] font-semibold"
                title={`已启用 ${activePromptCount} 项房间公共 Prompt`}
              >
                {activePromptCount}
              </span>
            )}
            {govTab !== null ? (
              <ChevronUp className="hidden sm:block w-3 h-3 text-[var(--text-muted)] shrink-0" />
            ) : (
              <ChevronDown className="hidden sm:block w-3 h-3 text-[var(--text-muted)] shrink-0" />
            )}
          </button>

          {/* Unified Right Workbench Control (expands full launcher when closed; collapses to sleek toggle when workbench header itself shows the tabs) */}
          {workbenchOpen ? (
            <button
              onClick={() => onToggleWorkbenchTab(workbenchTab)}
              className="h-8 px-2.5 rounded-lg text-xs font-medium flex items-center gap-1.5 bg-[var(--bg-surface)] border border-[var(--border-default)] text-[var(--text-primary)] hover:bg-[var(--bg-hover)] transition-colors cursor-pointer whitespace-nowrap shrink-0"
              title="收起右侧工作台"
            >
              <PanelRightClose className="w-3.5 h-3.5 text-[var(--text-secondary)] shrink-0" />
              <span className="hidden sm:inline">收起工作台</span>
            </button>
          ) : (
            <div className="inline-flex items-center p-0.5 rounded-xl bg-[var(--bg-surface)]/80 border border-[var(--border-subtle)] shrink-0">
              <button
                onClick={() => onToggleWorkbenchTab('inspector')}
                className="h-7 px-2 sm:px-2.5 rounded-[9px] text-xs font-medium flex items-center gap-1 transition-all cursor-pointer whitespace-nowrap text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)]"
                title={
                  inspectedAgent
                    ? `打开 @${getAgentDisplayName(inspectedAgent)} Session 实时透视`
                    : '打开 Agent Session 实时透视'
                }
              >
                {pendingPermCount > 0 ? (
                  <span className="px-1.5 py-0 rounded-full bg-amber-500 text-black text-[10px] font-bold animate-pulse">
                    ⚠️ {pendingPermCount}
                  </span>
                ) : thinkingCount > 0 ? (
                  <span className="w-2 h-2 rounded-full bg-blue-500 animate-ping shrink-0" />
                ) : (
                  <Microscope className="w-3.5 h-3.5 shrink-0" />
                )}
                <span className="hidden md:inline">
                  {inspectedAgent ? `透视 @${getAgentDisplayName(inspectedAgent)}` : '透视'}
                </span>
              </button>

              <button
                onClick={() => onToggleWorkbenchTab('roster')}
                className="h-7 px-1.5 sm:px-2 rounded-[9px] text-xs font-medium flex items-center gap-1 transition-all cursor-pointer whitespace-nowrap text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)]"
                title="打开 房间成员列表"
              >
                <Users className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
                <span className="hidden lg:inline">成员</span>
                <span className="hidden sm:inline text-[10.5px] font-mono-code opacity-80">
                  {agents.length}
                </span>
              </button>

              <button
                onClick={() => onToggleWorkbenchTab('flow')}
                className="h-7 px-1.5 sm:px-2 rounded-[9px] text-xs font-medium flex items-center gap-1 transition-all cursor-pointer whitespace-nowrap text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)]"
                title="打开 调度与窥屏流程轨迹"
              >
                <Compass className="w-3.5 h-3.5 text-violet-500 shrink-0" />
                <span className="hidden lg:inline">轨迹</span>
                <span className="hidden sm:inline text-[10.5px] font-mono-code opacity-80">
                  {flowLogCount}
                </span>
              </button>

              {rightColumnContributions.map((contrib) => {
                const tabId = `ext:${contrib.id}`;
                return (
                  <button
                    key={contrib.id}
                    onClick={() => onToggleWorkbenchTab(tabId)}
                    className="h-7 px-1.5 sm:px-2 rounded-[9px] text-xs font-medium flex items-center gap-1 transition-all cursor-pointer whitespace-nowrap text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)]"
                    title={`打开 ${contrib.title}`}
                  >
                    {contrib.icon === 'Globe' ? (
                      <Globe className="w-3.5 h-3.5 text-sky-500 shrink-0" />
                    ) : (
                      <FolderOpen className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                    )}
                    <span className="hidden lg:inline">{contrib.title}</span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      </header>

      {/* Node Disconnected / Reconnect Grace Period Alert Banner */}
      {roomNodeId && roomNodeDetail && !isRoomNodeReady && (
        <div className="px-4 py-1.5 bg-amber-500/15 border-t border-amber-500/30 text-amber-700 dark:text-amber-300 text-xs flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            <span className="w-2 h-2 rounded-full bg-rose-500 animate-ping shrink-0" />
            <span className="font-medium truncate">
              ⚠️ 节点 <code className="font-mono-code font-semibold">{roomNodeId}</code> 当前网络断联 ({roomNodeDetail.status.phase}) — 运行中的任务处于 5 分钟断网重连宽限期，节点重连后将自动无缝继续执行。
            </span>
          </div>
          <span className="text-[11px] font-mono-code shrink-0 opacity-80">
            上次心跳:{' '}
            {roomNodeDetail.status.last_heartbeat_at
              ? new Date(roomNodeDetail.status.last_heartbeat_at).toLocaleTimeString()
              : '未知'}
          </span>
        </div>
      )}

      <GovernanceDrawer
        room={room}
        agents={agents}
        clusterNodes={clusterNodes}
        govTab={govTab}
        setGovTab={setGovTab}
        selectGovernanceTab={selectGovernanceTab}
        isFloatingRoom={isFloatingRoom}
        roomNodeId={roomNodeId}
        roomWorkspacePath={roomWorkspacePath}
        roomTmpDir={roomTmpDir}
        roomNodeDetail={roomNodeDetail}
        isRoomNodeReady={isRoomNodeReady}
        waitingPoolCount={waitingPoolCount}
        activePromptCount={activePromptCount}
        roomPrompts={roomPrompts}
        membersPrompt={membersPrompt}
        announcementPrompts={announcementPrompts}
        promptVersion={promptVersion}
        pendingPool={pendingPool}
        onUpdateRoomControls={onUpdateRoomControls}
        onMutateRoomPrompts={onMutateRoomPrompts}
        onRefreshPendingPool={onRefreshPendingPool}
        onWithdrawPendingPoolMessage={onWithdrawPendingPoolMessage}
        onInspectAgent={onInspectAgent}
        onDeleteRoom={onDeleteRoom}
      />
    </div>
  );
};
