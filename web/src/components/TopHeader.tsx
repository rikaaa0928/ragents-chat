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
  Eye,
  EyeOff,
  Users,
  Info,
  X,
  Compass,
  Server,
  Globe,
  FolderOpen,
  Pin,
  Pencil,
  Plus,
  Check,
  RotateCcw,
  Inbox,
  RefreshCw,
  Microscope,
} from 'lucide-react';
import {
  Room,
  RoomAgent,
  ClusterNode,
  UiContribution,
  RoomPromptMutationPayload,
  RoomPendingPoolResponse,
} from '../types';
import { MarkdownRenderer } from './MarkdownRenderer';
import { getAgentDisplayName } from '../utils/agentDisplay';

type GovernanceTab = 'info' | 'peek' | 'prompts' | 'pool';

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
  const [withdrawingPoolSeq, setWithdrawingPoolSeq] = useState<number | null>(null);
  const [poolError, setPoolError] = useState<string | null>(null);

  // Room Prompts editor states
  const [editingMembers, setEditingMembers] = useState(false);
  const [membersDraft, setMembersDraft] = useState('');
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [announcementDraft, setAnnouncementDraft] = useState('');
  const [newAnnouncementDraft, setNewAnnouncementDraft] = useState('');
  const [editBaseVersion, setEditBaseVersion] = useState<number | null>(null);
  const [promptBusy, setPromptBusy] = useState(false);
  const [promptError, setPromptError] = useState<string | null>(null);

  useEffect(() => {
    setEditingMembers(false);
    setMembersDraft('');
    setEditingIndex(null);
    setAnnouncementDraft('');
    setNewAnnouncementDraft('');
    setEditBaseVersion(null);
    setPromptError(null);
    setPoolError(null);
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
  const hasRemoteVersionDrift =
    editBaseVersion !== null &&
    (editingMembers || editingIndex !== null) &&
    promptVersion !== editBaseVersion;

  const runPromptMutation = async (
    payload: RoomPromptMutationPayload,
    onSuccess?: () => void
  ) => {
    setPromptBusy(true);
    setPromptError(null);
    try {
      await onMutateRoomPrompts(payload);
      onSuccess?.();
    } catch (err: unknown) {
      setPromptError(err instanceof Error ? err.message : String(err));
    } finally {
      setPromptBusy(false);
    }
  };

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

      {/* Unified Collapsible Room Governance Drawer */}
      {govTab !== null && (
        <div className="bg-[var(--bg-sidebar)] border-t border-[var(--border-subtle)] text-xs">
          {/* Sub-Tab Strip */}
          <div className="px-4 py-2 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2">
            <div className="flex items-center gap-1 p-0.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] overflow-x-auto no-scrollbar">
              <button
                type="button"
                onClick={() => selectGovernanceTab('info')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'info'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Info className="w-3.5 h-3.5 text-blue-500" />
                <span>基础信息</span>
              </button>

              <button
                type="button"
                onClick={() => selectGovernanceTab('peek')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'peek'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {room.peek_enabled ? (
                  <Eye className="w-3.5 h-3.5 text-emerald-500" />
                ) : (
                  <EyeOff className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                )}
                <span>窥屏与插话</span>
                <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                  {room.peek_enabled
                    ? `${room.peek_idle_mode === 'per_agent' ? '单体' : '全局'} ${room.peek_idle_secs}s`
                    : '已关'}
                </span>
              </button>

              <button
                type="button"
                onClick={() => selectGovernanceTab('prompts')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'prompts'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Pin className="w-3.5 h-3.5 text-amber-500" />
                <span>公共 Prompt</span>
                {activePromptCount > 0 && (
                  <span className="px-1.5 py-0 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-400 text-[10px] font-semibold">
                    {activePromptCount}
                  </span>
                )}
              </button>

              <button
                type="button"
                onClick={() => selectGovernanceTab('pool')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'pool'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Inbox
                  className={`w-3.5 h-3.5 ${
                    waitingPoolCount > 0 ? 'text-amber-500' : 'text-[var(--text-muted)]'
                  }`}
                />
                <span>暂存池</span>
                <span
                  className={`px-1.5 py-0 rounded-full text-[10px] font-mono-code font-semibold ${
                    waitingPoolCount > 0
                      ? 'bg-amber-500 text-black'
                      : 'bg-[var(--bg-surface-2)] text-[var(--text-secondary)]'
                  }`}
                >
                  {waitingPoolCount}
                </span>
              </button>
            </div>

            <button
              type="button"
              onClick={() => setGovTab(null)}
              className="p-1 rounded-md text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer shrink-0"
              title="收起治理面板"
            >
              <X className="w-4 h-4" />
            </button>
          </div>

          {/* Drawer Tab 1: Room Basic Info & Node / Workspace Details */}
          {govTab === 'info' && (
            <div className="px-4 py-3 space-y-2.5 max-w-6xl mx-auto">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-2.5 text-[var(--text-secondary)] min-w-0">
                  <span className="text-[11px] font-mono-code px-2 py-0.5 rounded-md bg-[var(--bg-surface)] text-[var(--text-muted)]">
                    ID: {room.room_id}
                  </span>
                  <span className="text-[11px] text-[var(--text-muted)]">
                    消息 #{room.last_msg_seq}
                  </span>
                  {room.created_at && (
                    <span className="text-[11px] text-[var(--text-muted)]">
                      创建于 {new Date(room.created_at).toLocaleString()}
                    </span>
                  )}
                </div>

                <button
                  onClick={onDeleteRoom}
                  className="px-2.5 py-1 rounded-md text-xs font-medium text-red-600 dark:text-red-400 hover:bg-red-500/10 flex items-center gap-1 cursor-pointer transition-colors"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  <span>删除房间</span>
                </button>
              </div>

              <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
                <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-1.5">
                  <div className="text-[11px] text-[var(--text-muted)] flex items-center gap-1">
                    {isFloatingRoom ? (
                      <Globe className="w-3 h-3 text-emerald-500" />
                    ) : (
                      <Server className="w-3 h-3 text-blue-500" />
                    )}
                    <span>
                      {isFloatingRoom ? 'Floating 驻留节点 (可漂移)' : '固定节点 (Pinned Node)'}
                    </span>
                  </div>
                  {isFloatingRoom ? (
                    <div className="space-y-1.5">
                      <div className="flex items-center gap-2">
                        <select
                          value={roomNodeId || ''}
                          onChange={(e) => {
                            if (e.target.value) {
                              onUpdateRoomControls({ node_id: e.target.value });
                            }
                          }}
                          className="flex-1 px-2 py-1 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-xs text-[var(--text-primary)] cursor-pointer"
                        >
                          {!roomNodeId && <option value="">待首次调度自动固化节点</option>}
                          {clusterNodes.map((n) => (
                            <option key={n.metadata.id} value={n.metadata.id}>
                              {n.metadata.id} ({n.status.os}/{n.status.arch} · {n.status.phase})
                            </option>
                          ))}
                        </select>
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)] leading-snug">
                        节点离线时自动故障漂移，也可手动切换节点（在新节点创建全新同名临时目录，旧文件不迁移）。
                      </div>
                    </div>
                  ) : roomNodeId ? (
                    <div className="flex items-center flex-wrap gap-1.5">
                      <span className="font-mono-code font-semibold text-[var(--text-primary)]">
                        {roomNodeId}
                      </span>
                      {roomNodeDetail && (
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 font-mono-code">
                          {roomNodeDetail.status.os}/{roomNodeDetail.status.arch} ·{' '}
                          {roomNodeDetail.status.phase}
                        </span>
                      )}
                    </div>
                  ) : (
                    <div className="font-mono-code text-[var(--text-secondary)]">
                      Floating (待首次调度固化)
                    </div>
                  )}
                </div>

                <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-1 md:col-span-2">
                  <div className="text-[11px] text-[var(--text-muted)] flex items-center gap-1">
                    <FolderGit2 className="w-3 h-3 text-emerald-500" />
                    <span>
                      {isFloatingRoom
                        ? '工作目录 & 房间共享临时目录 (Floating Mode)'
                        : '工作目录 & 房间共享临时目录 (Pinned Mode)'}
                    </span>
                  </div>
                  {isFloatingRoom ? (
                    <div className="space-y-0.5">
                      <div className="font-mono-code text-[var(--text-primary)] break-all">
                        {roomTmpDir}
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)]">
                        未绑定外部项目目录，直接将该房间共享临时目录作为所有 Agent 的当前工作目录 (.)
                      </div>
                    </div>
                  ) : (
                    <div className="space-y-1">
                      <div className="font-mono-code text-[var(--text-primary)] break-all">
                        <span className="text-[10.5px] text-[var(--text-muted)] mr-1.5">
                          项目工作目录 (.):
                        </span>
                        {roomWorkspacePath}
                      </div>
                      <div className="font-mono-code text-[11px] text-[var(--text-secondary)] break-all">
                        <span className="text-[10.5px] text-[var(--text-muted)] mr-1.5">
                          房间共享临时目录:
                        </span>
                        {roomTmpDir}
                      </div>
                    </div>
                  )}
                </div>
              </div>

              {room.description && (
                <div className="text-[11.5px] text-[var(--text-secondary)] px-1">
                  描述：{room.description}
                </div>
              )}
            </div>
          )}

          {/* Drawer Tab 2: Real-time Peek & Turn-Taking Interjection Config */}
          {govTab === 'peek' && (
            <div className="px-4 py-3 max-w-6xl mx-auto">
              <div className="flex flex-wrap items-center gap-x-5 gap-y-2.5">
                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={room.peek_enabled}
                    onChange={(e) =>
                      onUpdateRoomControls({ peek_enabled: e.target.checked })
                    }
                    className="w-3.5 h-3.5 accent-emerald-600 rounded cursor-pointer"
                  />
                  <span className="font-medium text-[var(--text-primary)]">
                    开启空闲窥屏
                  </span>
                </label>

                <div
                  className="flex items-center gap-1.5 text-[var(--text-secondary)]"
                  title="全局静默：等待房间所有成员均空闲且静默后触发；单体静默：单个成员空闲静默后独立触发窥屏，及时消化消息并触发上下文压缩"
                >
                  <span>触发模式</span>
                  <div className="inline-flex rounded-md border border-[var(--border-default)] bg-[var(--bg-main)] p-0.5">
                    <button
                      type="button"
                      onClick={() => onUpdateRoomControls({ peek_idle_mode: 'global' })}
                      className={`px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer transition-colors ${
                        room.peek_idle_mode !== 'per_agent'
                          ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                          : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                      }`}
                      title="房间全员均空闲且静默后触发"
                    >
                      全局静默
                    </button>
                    <button
                      type="button"
                      onClick={() => onUpdateRoomControls({ peek_idle_mode: 'per_agent' })}
                      className={`px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer transition-colors ${
                        room.peek_idle_mode === 'per_agent'
                          ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                          : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                      }`}
                      title="单 Agent 空闲静默后独立窥屏，避免堆积过多消息导致上下文溢出"
                    >
                      单体静默
                    </button>
                  </div>
                </div>

                <label className="flex items-center gap-1.5 text-[var(--text-secondary)]">
                  <span>静默触发</span>
                  <input
                    type="number"
                    min={1}
                    max={300}
                    value={room.peek_idle_secs}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        peek_idle_secs: Math.max(1, parseInt(e.target.value || '2', 10)),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>秒</span>
                </label>

                <label className="flex items-center gap-1.5 text-[var(--text-secondary)]">
                  <span>轮次间隔</span>
                  <input
                    type="number"
                    min={1}
                    max={50}
                    value={room.peek_msg_interval}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        peek_msg_interval: Math.max(1, parseInt(e.target.value || '1', 10)),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>条</span>
                </label>

                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={room.interject_enabled}
                    onChange={(e) =>
                      onUpdateRoomControls({ interject_enabled: e.target.checked })
                    }
                    className="w-3.5 h-3.5 accent-emerald-600 rounded cursor-pointer"
                  />
                  <span className="font-medium text-[var(--text-primary)]">
                    允许主动插话
                  </span>
                </label>

                <label
                  className="flex items-center gap-2 text-[var(--text-secondary)]"
                  title="每次窥屏为各空闲 Agent 生成 0~100 随机数，低于禁言概率的本轮只读禁言，高于的从高到低依次唤醒"
                >
                  <span>禁言率</span>
                  <input
                    type="range"
                    min={0}
                    max={100}
                    value={room.mute_probability}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        mute_probability: parseInt(e.target.value || '40', 10),
                      })
                    }
                    className="w-20 accent-violet-500 cursor-pointer"
                  />
                  <span className="font-mono-code font-semibold text-[var(--text-primary)] w-9">
                    {room.mute_probability}%
                  </span>
                </label>

                <label
                  className="flex items-center gap-1.5 text-[var(--text-secondary)]"
                  title="Agent 连续发言接力上限轮数，设为 0 表示不限制"
                >
                  <span>接力上限</span>
                  <input
                    type="number"
                    min={0}
                    max={9999}
                    value={room.max_agent_relay_depth}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        max_agent_relay_depth: Math.max(
                          0,
                          parseInt(e.target.value || '0', 10)
                        ),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>轮 (0=∞)</span>
                </label>
              </div>
            </div>
          )}

          {/* Drawer Tab 3: Shared Room Prompt List ([#0] Members + [#1..N] Announcements) */}
          {govTab === 'prompts' && (
            <div className="px-4 py-3 max-h-[65vh] overflow-y-auto">
              <div className="max-w-5xl mx-auto space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <span className="px-1.5 py-0.5 rounded bg-[var(--bg-surface)] text-[10.5px] font-mono-code text-[var(--text-secondary)]">
                      v{promptVersion}
                    </span>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      {room.room_prompts_updated_by
                        ? `最近由 ${room.room_prompts_updated_by} 于 ${
                            room.room_prompts_updated_at
                              ? new Date(room.room_prompts_updated_at).toLocaleString()
                              : ''
                          } 更新`
                        : '默认为空（仅在非空时拼入全体 Agent System Prompt）'}
                    </span>
                  </div>

                  {announcementPrompts.length > 0 && (
                    <button
                      type="button"
                      disabled={promptBusy}
                      onClick={() => {
                        if (
                          !window.confirm(
                            `确认清空全部 ${announcementPrompts.length} 条房间公告？（[#0] 成员信息将保留）`
                          )
                        ) {
                          return;
                        }
                        void runPromptMutation(
                          {
                            action: 'clear_announcements',
                            expected_version: promptVersion,
                          },
                          () => {
                            setEditingIndex(null);
                            setAnnouncementDraft('');
                            setEditBaseVersion(null);
                          }
                        );
                      }}
                      className="px-2 py-1 rounded-md text-[11px] font-medium text-red-600 dark:text-red-400 hover:bg-red-500/10 disabled:opacity-50 cursor-pointer transition-colors"
                    >
                      清空全部公告
                    </button>
                  )}
                </div>

                {promptError && (
                  <div className="px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-red-700 dark:text-red-300 flex items-center justify-between gap-2 text-[11.5px]">
                    <span className="break-words">{promptError}</span>
                    <button
                      type="button"
                      onClick={() => setPromptError(null)}
                      className="text-[11px] underline shrink-0 cursor-pointer"
                    >
                      关闭
                    </button>
                  </div>
                )}

                {hasRemoteVersionDrift && (
                  <div className="px-3 py-2 rounded-lg bg-amber-500/12 border border-amber-500/30 text-amber-700 dark:text-amber-300 flex items-center justify-between gap-2 text-[11.5px]">
                    <span>
                      ⚠️ 远端版本已由 {room.room_prompts_updated_by || '其他成员'} 更新至 v
                      {promptVersion}，继续保存将触发版本冲突保护。
                    </span>
                    <button
                      type="button"
                      onClick={() => {
                        if (editingMembers) {
                          setMembersDraft(roomPrompts[0] || '');
                        }
                        if (editingIndex !== null) {
                          setAnnouncementDraft(roomPrompts[editingIndex] || '');
                        }
                        setEditBaseVersion(promptVersion);
                        setPromptError(null);
                      }}
                      className="px-2 py-0.5 rounded bg-amber-500/20 hover:bg-amber-500/30 font-medium flex items-center gap-1 shrink-0 cursor-pointer"
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span>载入最新</span>
                    </button>
                  </div>
                )}

                {/* Slot [#0]: Fixed Member Roster & Division of Labor */}
                <div className="p-3 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="px-1.5 py-0.5 rounded bg-blue-500/12 text-blue-600 dark:text-blue-400 font-mono-code text-[10.5px] font-semibold">
                        #0 · 成员信息
                      </span>
                      <span className="text-[11px] text-[var(--text-muted)] truncate">
                        固定首项 · 由 @Manager 人员迭代或手动维护
                      </span>
                    </div>

                    {!editingMembers && (
                      <div className="flex items-center gap-1.5 shrink-0">
                        <button
                          type="button"
                          disabled={promptBusy}
                          onClick={() => {
                            setEditingMembers(true);
                            setMembersDraft(roomPrompts[0] || '');
                            setEditingIndex(null);
                            setEditBaseVersion(promptVersion);
                            setPromptError(null);
                          }}
                          className="px-2 py-1 rounded-md text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] flex items-center gap-1 cursor-pointer"
                        >
                          <Pencil className="w-3 h-3" />
                          <span>{membersPrompt ? '编辑' : '添加'}</span>
                        </button>
                        {membersPrompt && (
                          <button
                            type="button"
                            disabled={promptBusy}
                            onClick={() =>
                              void runPromptMutation({
                                action: 'set_members',
                                content: '',
                                expected_version: promptVersion,
                              })
                            }
                            className="px-2 py-1 rounded-md text-[11px] font-medium text-red-600 dark:text-red-400 hover:bg-red-500/10 flex items-center gap-1 cursor-pointer"
                          >
                            <Trash2 className="w-3 h-3" />
                            <span>清空</span>
                          </button>
                        )}
                      </div>
                    )}
                  </div>

                  {editingMembers ? (
                    <div className="space-y-2">
                      <textarea
                        rows={4}
                        value={membersDraft}
                        onChange={(e) => setMembersDraft(e.target.value)}
                        placeholder="填写团队成员构成、职责分工与协作边界（支持 Markdown，留空即清除）..."
                        className="w-full px-2.5 py-2 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-default)] text-xs font-mono-code text-[var(--text-primary)] focus:outline-none focus:border-blue-500 resize-y"
                      />
                      <div className="flex items-center justify-end gap-2">
                        <button
                          type="button"
                          disabled={promptBusy}
                          onClick={() => {
                            setEditingMembers(false);
                            setEditBaseVersion(null);
                            setPromptError(null);
                          }}
                          className="px-2.5 py-1 rounded-md text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          disabled={promptBusy}
                          onClick={() =>
                            void runPromptMutation(
                              {
                                action: 'set_members',
                                content: membersDraft,
                                expected_version: editBaseVersion ?? promptVersion,
                              },
                              () => {
                                setEditingMembers(false);
                                setEditBaseVersion(null);
                              }
                            )
                          }
                          className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 disabled:opacity-50 cursor-pointer"
                        >
                          <Check className="w-3 h-3" />
                          <span>保存 #0</span>
                        </button>
                      </div>
                    </div>
                  ) : membersPrompt ? (
                    <div className="text-[12px] text-[var(--text-primary)] leading-relaxed">
                      <MarkdownRenderer
                        content={membersPrompt}
                        variant="compact"
                        agents={agents}
                        onInspectAgent={onInspectAgent}
                      />
                    </div>
                  ) : (
                    <div className="text-[11px] text-[var(--text-muted)] italic">
                      暂无成员信息（默认为空，不会注入额外提示词）。
                    </div>
                  )}
                </div>

                {/* Slots [#1..#N]: Individual Announcements List */}
                <div className="space-y-2">
                  <div className="flex items-center justify-between px-0.5">
                    <span className="font-semibold text-[var(--text-primary)]">
                      房间公告列表 ({announcementPrompts.length})
                    </span>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      由主导 Agent / @Manager / 用户按条增删改 · 每次改完下轮 Activation 生效
                    </span>
                  </div>

                  {announcementPrompts.length === 0 ? (
                    <div className="px-3 py-2.5 rounded-xl bg-[var(--bg-main)] border border-dashed border-[var(--border-subtle)] text-[11px] text-[var(--text-muted)]">
                      暂无房间公告，可在下方直接追加一条新公告。
                    </div>
                  ) : (
                    <div className="space-y-2">
                      {announcementPrompts.map((item, idx) => {
                        const annIndex = idx + 1;
                        const isEditing = editingIndex === annIndex;
                        return (
                          <div
                            key={`${annIndex}-${item.slice(0, 24)}`}
                            className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2"
                          >
                            <div className="flex items-center justify-between gap-2">
                              <span className="px-1.5 py-0.5 rounded bg-amber-500/12 text-amber-600 dark:text-amber-400 font-mono-code text-[10.5px] font-semibold">
                                #{annIndex} · 公告
                              </span>

                              {!isEditing && (
                                <div className="flex items-center gap-1 shrink-0">
                                  <button
                                    type="button"
                                    disabled={promptBusy}
                                    onClick={() => {
                                      setEditingIndex(annIndex);
                                      setAnnouncementDraft(item);
                                      setEditingMembers(false);
                                      setEditBaseVersion(promptVersion);
                                      setPromptError(null);
                                    }}
                                    className="px-2 py-0.5 rounded text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] flex items-center gap-1 cursor-pointer"
                                  >
                                    <Pencil className="w-3 h-3" />
                                    <span>编辑</span>
                                  </button>
                                  <button
                                    type="button"
                                    disabled={promptBusy}
                                    onClick={() =>
                                      void runPromptMutation({
                                        action: 'remove',
                                        index: annIndex,
                                        expected_version: promptVersion,
                                      })
                                    }
                                    className="px-2 py-0.5 rounded text-[11px] text-red-600 dark:text-red-400 hover:bg-red-500/10 flex items-center gap-1 cursor-pointer"
                                  >
                                    <Trash2 className="w-3 h-3" />
                                    <span>删除</span>
                                  </button>
                                </div>
                              )}
                            </div>

                            {isEditing ? (
                              <div className="space-y-2">
                                <textarea
                                  rows={3}
                                  value={announcementDraft}
                                  onChange={(e) => setAnnouncementDraft(e.target.value)}
                                  className="w-full px-2.5 py-2 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-default)] text-xs font-mono-code text-[var(--text-primary)] focus:outline-none focus:border-amber-500 resize-y"
                                />
                                <div className="flex items-center justify-end gap-2">
                                  <button
                                    type="button"
                                    disabled={promptBusy}
                                    onClick={() => {
                                      setEditingIndex(null);
                                      setEditBaseVersion(null);
                                      setPromptError(null);
                                    }}
                                    className="px-2.5 py-1 rounded-md text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                                  >
                                    取消
                                  </button>
                                  <button
                                    type="button"
                                    disabled={promptBusy || !announcementDraft.trim()}
                                    onClick={() =>
                                      void runPromptMutation(
                                        {
                                          action: 'update',
                                          index: annIndex,
                                          content: announcementDraft,
                                          expected_version: editBaseVersion ?? promptVersion,
                                        },
                                        () => {
                                          setEditingIndex(null);
                                          setEditBaseVersion(null);
                                        }
                                      )
                                    }
                                    className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 disabled:opacity-50 cursor-pointer"
                                  >
                                    <Check className="w-3 h-3" />
                                    <span>保存 #{annIndex}</span>
                                  </button>
                                </div>
                              </div>
                            ) : (
                              <div className="text-[12px] text-[var(--text-primary)] leading-relaxed">
                                <MarkdownRenderer
                                  content={item}
                                  variant="compact"
                                  agents={agents}
                                  onInspectAgent={onInspectAgent}
                                />
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}

                  {/* Add New Announcement */}
                  <div className="flex items-start gap-2 pt-1">
                    <textarea
                      rows={2}
                      value={newAnnouncementDraft}
                      onChange={(e) => setNewAnnouncementDraft(e.target.value)}
                      placeholder="输入要追加的新房间公告（支持 Markdown），保存后同步到本房间全体 Agent..."
                      className="flex-1 px-2.5 py-2 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] text-xs font-mono-code text-[var(--text-primary)] focus:outline-none focus:border-amber-500 resize-y"
                    />
                    <button
                      type="button"
                      disabled={promptBusy || !newAnnouncementDraft.trim()}
                      onClick={() =>
                        void runPromptMutation(
                          {
                            action: 'add',
                            content: newAnnouncementDraft,
                          },
                          () => setNewAnnouncementDraft('')
                        )
                      }
                      className="h-9 px-3 rounded-xl text-xs font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 shrink-0 disabled:opacity-40 cursor-pointer"
                    >
                      <Plus className="w-3.5 h-3.5" />
                      <span>追加公告</span>
                    </button>
                  </div>
                </div>
              </div>
            </div>
          )}

          {/* Drawer Tab 4: Room Pending Pool (未投递至 ragent-base 的暂存消息池) */}
          {govTab === 'pool' && (
            <div className="px-4 py-3 max-h-[60vh] overflow-y-auto">
              <div className="max-w-5xl mx-auto space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <span className="px-1.5 py-0.5 rounded bg-[var(--bg-surface)] text-[10.5px] font-mono-code text-[var(--text-secondary)]">
                      待投递消息: {waitingPoolCount} 条 · 最新序号 #
                      {pendingPool?.room_last_seq ?? room.last_msg_seq}
                    </span>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      存在成员尚未投递的房间消息；仅「用户发出」且「尚未被任何 Agent / Manager 消费」的消息支持直接撤回
                    </span>
                  </div>

                  {onRefreshPendingPool && (
                    <button
                      type="button"
                      onClick={() => void onRefreshPendingPool()}
                      className="px-2 py-1 rounded-md text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] flex items-center gap-1 cursor-pointer"
                    >
                      <RefreshCw className="w-3 h-3" />
                      <span>刷新</span>
                    </button>
                  )}
                </div>

                {poolError && (
                  <div className="px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-red-700 dark:text-red-300 flex items-center justify-between gap-2 text-[11.5px]">
                    <span className="break-words">{poolError}</span>
                    <button
                      type="button"
                      onClick={() => setPoolError(null)}
                      className="text-[11px] underline shrink-0 cursor-pointer"
                    >
                      关闭
                    </button>
                  </div>
                )}

                {pendingPool && pendingPool.per_agent.length > 0 && (
                  <div className="flex flex-wrap gap-1.5">
                    {pendingPool.per_agent.map((ag) => (
                      <button
                        key={ag.agent_id}
                        type="button"
                        onClick={() => onInspectAgent?.(ag.agent_id)}
                        className="px-2 py-1 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] hover:border-[var(--border-default)] text-[11px] flex items-center gap-1.5 cursor-pointer"
                        title="点击打开该 Agent 透视面板"
                      >
                        <span>{ag.avatar}</span>
                        <span className="font-medium text-[var(--text-primary)]">
                          @{ag.agent_name}
                        </span>
                        <span className="font-mono-code text-[10px] text-[var(--text-muted)]">
                          #{ag.last_delivered_seq}/#{pendingPool.room_last_seq}
                        </span>
                        {ag.is_locked_elsewhere && (
                          <span
                            className="px-1.5 py-0 rounded-full bg-violet-500/15 text-violet-600 dark:text-violet-300 text-[10px] font-medium"
                            title={`当前锁定在其他房间: ${ag.active_room_name || ''}`}
                          >
                            🔒 位于「{ag.active_room_name || '他房'}」
                          </span>
                        )}
                        {ag.unread_count > 0 ? (
                          <span className="px-1.5 py-0 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-300 font-mono-code text-[10px] font-semibold">
                            未读 {ag.unread_count}
                            {ag.countable_unread_count !== ag.unread_count
                              ? ` (窥屏 ${ag.countable_unread_count})`
                              : ''}
                          </span>
                        ) : (
                          <span className="px-1.5 py-0 rounded-full bg-emerald-500/12 text-emerald-600 dark:text-emerald-400 text-[10px]">
                            已同步
                          </span>
                        )}
                      </button>
                    ))}
                  </div>
                )}

                {!pendingPool || pendingPool.waiting_messages.length === 0 ? (
                  <div className="py-5 px-3 text-center rounded-xl bg-[var(--bg-main)] border border-dashed border-[var(--border-subtle)] text-[11.5px] text-[var(--text-muted)]">
                    当前聊天室所有消息均已投递至相关 Agent 的底层会话队列，暂存池为空。
                  </div>
                ) : (
                  <div className="space-y-2">
                    {pendingPool.waiting_messages.map((m) => (
                      <div
                        key={m.msg_seq}
                        className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-1.5"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                            <span className="px-1.5 py-0.5 rounded bg-[var(--bg-surface)] font-mono-code text-[10.5px] font-semibold text-[var(--text-primary)]">
                              #{m.msg_seq}
                            </span>
                            <span className="font-semibold text-[var(--text-primary)]">
                              {m.sender_kind === 'manager' ? 'Manager' : m.sender_name}
                            </span>
                            <span
                              className={`px-1.5 py-0 rounded text-[9.5px] font-medium ${
                                m.sender_kind === 'human'
                                  ? 'bg-sky-500/12 text-sky-600 dark:text-sky-400'
                                  : 'bg-[var(--bg-surface)] text-[var(--text-muted)]'
                              }`}
                            >
                              {m.sender_kind === 'human'
                                ? '用户'
                                : m.sender_kind === 'manager'
                                ? 'Manager'
                                : 'Agent'}
                            </span>
                            {m.is_realtime && (
                              <span className="px-1.5 py-0.2 rounded bg-amber-500/15 text-amber-600 dark:text-amber-400 text-[10px] font-medium">
                                ⚡ 实时标记
                              </span>
                            )}
                            {m.mentions.length > 0 && (
                              <span className="text-[10.5px] text-blue-600 dark:text-blue-400 font-mono-code">
                                -&gt; {m.mentions.map((x) => `@${x}`).join(' ')}
                              </span>
                            )}
                            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                              {new Date(m.created_at).toLocaleTimeString()}
                            </span>
                          </div>

                          <div className="flex items-center gap-1.5 shrink-0">
                            {m.can_withdraw && onWithdrawPendingPoolMessage ? (
                              <button
                                type="button"
                                disabled={withdrawingPoolSeq === m.msg_seq}
                                onClick={async () => {
                                  setWithdrawingPoolSeq(m.msg_seq);
                                  setPoolError(null);
                                  try {
                                    await onWithdrawPendingPoolMessage(m.msg_seq);
                                  } catch (err: unknown) {
                                    setPoolError(
                                      err instanceof Error ? err.message : String(err)
                                    );
                                  } finally {
                                    setWithdrawingPoolSeq(null);
                                  }
                                }}
                                className="px-2 py-0.5 rounded-md text-[11px] font-semibold bg-red-600/90 hover:bg-red-500 text-white disabled:opacity-50 cursor-pointer transition-colors"
                              >
                                {withdrawingPoolSeq === m.msg_seq ? '撤回中...' : '撤回'}
                              </button>
                            ) : m.sender_kind !== 'human' ? (
                              <span
                                className="px-2 py-0.5 rounded-md bg-[var(--bg-surface)] text-[10px] text-[var(--text-muted)]"
                                title="仅人类用户发出的消息支持从暂存池撤回"
                              >
                                非用户消息
                              </span>
                            ) : (
                              <span
                                className="px-2 py-0.5 rounded-md bg-[var(--bg-surface)] text-[10px] text-[var(--text-muted)]"
                                title="该消息已被至少一位 Agent / Manager 消费或投递，不可从暂存池撤回"
                              >
                                已被消费
                              </span>
                            )}
                          </div>
                        </div>

                        <div className="text-[11.5px] text-[var(--text-primary)] whitespace-pre-wrap break-words line-clamp-3">
                          {m.content}
                        </div>

                        <div className="flex flex-wrap items-center gap-2 text-[10.5px] text-[var(--text-muted)]">
                          <span>
                            待投递:{' '}
                            <strong className="text-amber-600 dark:text-amber-400 font-medium">
                              {m.waiting_agent_names.map((n) => `@${n}`).join(', ')}
                            </strong>
                          </span>
                          {m.delivered_agent_names.length > 0 && (
                            <span>
                              · 已消费/投递:{' '}
                              <span className="text-emerald-600 dark:text-emerald-400">
                                {m.delivered_agent_names.map((n) => `@${n}`).join(', ')}
                              </span>
                            </span>
                          )}
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
};
