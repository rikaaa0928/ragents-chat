import React, { useState, useMemo, useEffect } from 'react';
import {
  PanelLeftClose,
  SquarePen,
  Hash,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Settings,
  Sun,
  Moon,
  FolderGit2,
  Globe,
  Plus,
  MoreHorizontal,
  KeyRound,
  LogOut,
  Trash2,
  Bot,
  Lock,
  Unlock,
  MessageSquare,
  MessageSquarePlus,
  RefreshCw,
} from 'lucide-react';
import {
  RoomListItem,
  RoomAgent,
  ClusterNode,
  CreateRoomPreset,
  ChatPrincipal,
  UiContribution,
} from '../types';
import {
  getAgentDisplayName,
  formatLockCountdown,
} from '../utils/agentDisplay';

interface SidebarProps {
  collapsed: boolean;
  onToggleCollapse: () => void;
  rooms: RoomListItem[];
  roomsLoading?: boolean;
  onRefreshRooms?: () => void;
  globalAgents: RoomAgent[];
  clusterNodes: ClusterNode[];
  currentRoomId: string | null;
  inspectedAgentId?: string | null;
  onSelectRoom: (roomId: string) => void;
  onSelectGlobalAgent: (agentId: string) => void;
  onReleaseAgentLock: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  creatingPrivateRoomAgentId?: string | null;
  onOpenCreateRoom: (preset?: CreateRoomPreset) => void;
  onOpenManagerSettings: () => void;
  onDeleteNode?: (nodeId: string) => void;
  deletingNodeId?: string | null;
  principal?: ChatPrincipal | null;
  authRequired?: boolean;
  footerContributions?: UiContribution[];
  onOpenExtensionModal?: (contrib: UiContribution) => void;
  onLogout?: () => void;
  theme: 'light' | 'dark';
  onToggleTheme: () => void;
}

interface RoomGroup {
  key: string;
  isFloating: boolean;
  nodeId: string | null;
  workspacePath: string | null;
  folderName: string;
  parentPath: string | null;
  displayTitle: string;
  displaySubPath: string | null;
  isOnline: boolean;
  latestTimestamp: number;
  rooms: RoomListItem[];
}

function splitWorkspaceFolder(normPath: string): {
  folderName: string;
  parentPath: string | null;
} {
  if (!normPath || normPath === '/') {
    return { folderName: '/', parentPath: null };
  }
  const idx = normPath.lastIndexOf('/');
  if (idx <= 0) {
    return {
      folderName: idx === 0 ? normPath.slice(1) || '/' : normPath,
      parentPath: idx === 0 ? '/' : null,
    };
  }
  return {
    folderName: normPath.slice(idx + 1) || normPath,
    parentPath: normPath.slice(0, idx) || '/',
  };
}

const MAX_VISIBLE_ROOMS_PER_GROUP = 5;

function normalizeGroupWorkspacePath(rawPath: string): string {
  const trimmed = rawPath.trim().replace(/\/+$/, '') || '/';
  const autoRoomMatch = /^(.+)\/chatroom-room_[0-9a-f-]+$/i.exec(trimmed);
  if (autoRoomMatch) {
    const parent = autoRoomMatch[1] || '/';
    return parent === '/private/tmp' ? '/tmp' : parent;
  }
  return trimmed === '/private/tmp' ? '/tmp' : trimmed;
}

function getRoomTimestamp(item: RoomListItem): number {
  const raw =
    item.last_message?.created_at ||
    item.room.updated_at ||
    item.room.created_at ||
    '';
  const parsed = Date.parse(raw);
  return Number.isNaN(parsed) ? 0 : parsed;
}

export const Sidebar: React.FC<SidebarProps> = ({
  collapsed,
  onToggleCollapse,
  rooms,
  roomsLoading = false,
  onRefreshRooms,
  globalAgents,
  clusterNodes,
  currentRoomId,
  inspectedAgentId = null,
  onSelectRoom,
  onSelectGlobalAgent,
  onReleaseAgentLock,
  onCreatePrivateRoom,
  creatingPrivateRoomAgentId = null,
  onOpenCreateRoom,
  onOpenManagerSettings,
  onDeleteNode,
  deletingNodeId = null,
  principal,
  authRequired,
  footerContributions = [],
  onOpenExtensionModal,
  onLogout,
  theme,
  onToggleTheme,
}) => {
  const [sidebarTab, setSidebarTab] = useState<'rooms' | 'agents'>('rooms');
  const [roomsSectionOpen, setRoomsSectionOpen] = useState(true);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [showAllInGroup, setShowAllInGroup] = useState<Record<string, boolean>>({});
  const [nowMs, setNowMs] = useState(() => Date.now());

  const hasAnyLockedAgent = useMemo(
    () => globalAgents.some((a) => Boolean(a.is_locked && a.room_locked_until)),
    [globalAgents]
  );

  useEffect(() => {
    if (sidebarTab !== 'agents' || !hasAnyLockedAgent) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [sidebarTab, hasAnyLockedAgent]);

  const groupedRooms = useMemo<RoomGroup[]>(() => {
    const map = new Map<string, RoomGroup>();

    for (const item of rooms) {
      const pinnedAgent = item.agents.find(
        (a) =>
          a.scheduling?.mode === 'pinned' &&
          (a.scheduling?.node_id || a.scheduling?.workspace_path)
      );
      const rawNodeId = item.room.node_id || pinnedAgent?.scheduling?.node_id || null;
      const rawWorkspacePath =
        item.room.workspace_path || pinnedAgent?.scheduling?.workspace_path || null;

      if (!rawWorkspacePath && !pinnedAgent) {
        const key = '__floating__';
        let grp = map.get(key);
        if (!grp) {
          grp = {
            key,
            isFloating: true,
            nodeId: null,
            workspacePath: null,
            folderName: '浮动聊天室',
            parentPath: null,
            displayTitle: '浮动聊天室',
            displaySubPath: 'Floating',
            isOnline: true,
            latestTimestamp: 0,
            rooms: [],
          };
          map.set(key, grp);
        }
        grp.rooms.push(item);
      } else {
        const normPath = normalizeGroupWorkspacePath(rawWorkspacePath || '/tmp');
        const key = `${rawNodeId}:${normPath}`;
        let grp = map.get(key);
        if (!grp) {
          const nodeObj = clusterNodes.find((n) => n.metadata.id === rawNodeId);
          const isOnline = Boolean(nodeObj && nodeObj.status.phase === 'ready');
          const { folderName, parentPath } = splitWorkspaceFolder(normPath);
          grp = {
            key,
            isFloating: false,
            nodeId: rawNodeId,
            workspacePath: normPath,
            folderName,
            parentPath,
            displayTitle: `${rawNodeId}:${normPath}`,
            displaySubPath: normPath,
            isOnline,
            latestTimestamp: 0,
            rooms: [],
          };
          map.set(key, grp);
        }
        grp.rooms.push(item);
      }
    }

    const list = Array.from(map.values());
    for (const grp of list) {
      // Sort level-2 rooms by time descending (newest first)
      grp.rooms.sort((a, b) => getRoomTimestamp(b) - getRoomTimestamp(a));
      grp.latestTimestamp = grp.rooms.reduce(
        (max, r) => Math.max(max, getRoomTimestamp(r)),
        0
      );
    }

    // Sort level-1 groups:
    // 1. Online groups (and Floating) first, offline node groups pushed to the end
    // 2. Within same online status, sort by latestTimestamp descending
    list.sort((a, b) => {
      if (a.isOnline !== b.isOnline) {
        return a.isOnline ? -1 : 1;
      }
      return b.latestTimestamp - a.latestTimestamp;
    });

    return list;
  }, [rooms, clusterNodes]);

  const toggleGroupCollapse = (key: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const toggleShowMore = (key: string) => {
    setShowAllInGroup((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  return (
    <aside
      className={`flex flex-col shrink-0 select-none border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] transition-all duration-200 ease-out overflow-hidden fixed inset-y-0 left-0 z-40 md:relative md:inset-auto md:z-auto ${
        collapsed
          ? 'w-0 -translate-x-full md:translate-x-0 border-r-0 opacity-0 pointer-events-none'
          : 'w-[278px] max-w-[84vw] translate-x-0 opacity-100 shadow-2xl md:shadow-none'
      }`}
    >
      {/* Top Bar */}
      <div className="h-[52px] px-3 flex items-center justify-between shrink-0">
        <button
          onClick={onToggleCollapse}
          className="w-8 h-8 rounded-lg flex items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] transition-colors cursor-pointer"
          title="收起侧边栏"
        >
          <PanelLeftClose className="w-[18px] h-[18px]" />
        </button>

        <div className="flex items-center gap-2 font-semibold text-[13.5px] tracking-tight text-[var(--text-primary)]">
          <span className="w-5 h-5 rounded-md bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center justify-center text-[11px] font-bold">
            R
          </span>
          <span>ragents-chat</span>
        </div>

        <button
          onClick={() => onOpenCreateRoom()}
          className="w-8 h-8 rounded-lg flex items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] transition-colors cursor-pointer"
          title="新建聊天室"
        >
          <SquarePen className="w-[17px] h-[17px]" />
        </button>
      </div>

      {/* Segmented Switcher: 房间 / 智能体 */}
      <div className="px-2.5 pb-1.5 shrink-0">
        <div className="grid grid-cols-2 gap-1 p-0.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
          <button
            type="button"
            onClick={() => setSidebarTab('rooms')}
            className={`px-2 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center justify-center gap-1.5 transition-all cursor-pointer ${
              sidebarTab === 'rooms'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            <MessageSquare className="w-3.5 h-3.5 shrink-0" />
            <span>房间</span>
            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
              {roomsLoading && rooms.length === 0 ? '…' : rooms.length}
            </span>
          </button>
          <button
            type="button"
            onClick={() => setSidebarTab('agents')}
            className={`px-2 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center justify-center gap-1.5 transition-all cursor-pointer ${
              sidebarTab === 'agents'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            <Bot className="w-3.5 h-3.5 shrink-0" />
            <span>智能体</span>
            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
              {roomsLoading && globalAgents.length === 0 ? '…' : globalAgents.length}
            </span>
          </button>
        </div>
      </div>

      {/* Scrollable Navigation Content */}
      <div className="flex-1 min-h-0 overflow-y-auto px-2 py-1 space-y-2">
        {sidebarTab === 'agents' ? (
          <div className="space-y-2 pb-2">
            <div className="px-2 py-1 flex items-center justify-between text-[10.5px] text-[var(--text-muted)]">
              <span className="font-semibold uppercase tracking-wider">
                全局智能体 ({globalAgents.length})
              </span>
              <span className="text-[10px]" title="全局列表仅作浏览与调度控制，请在具体房间内创建或邀请智能体">
                仅在房间内创建
              </span>
            </div>

            {globalAgents.length === 0 ? (
              roomsLoading ? (
                <div className="px-3 py-8 text-center text-xs text-[var(--text-muted)] space-y-2">
                  <RefreshCw className="w-4 h-4 mx-auto animate-spin opacity-70" />
                  <div>正在加载智能体列表...</div>
                </div>
              ) : (
                <div className="px-3 py-8 text-center text-xs text-[var(--text-muted)] space-y-1">
                  <div>暂无全局智能体</div>
                  <div className="text-[11px]">请在具体聊天室中创建或招募专家</div>
                </div>
              )
            ) : (
              globalAgents.map((ag) => {
                const isInspected = inspectedAgentId === ag.agent_id;
                const activeBgCount = ag.running_background_process_count || 0;
                const hasActiveActivation =
                  ag.runtime_state !== 'idle' || Boolean(ag.active_activation_id);
                const hasActiveWork = hasActiveActivation || activeBgCount > 0;
                const countdown =
                  ag.is_locked && !hasActiveWork
                    ? formatLockCountdown(ag.room_locked_until, nowMs)
                    : null;
                const joinedRooms = ag.joined_rooms || [];
                const totalUnread = joinedRooms.reduce(
                  (sum, jr) => sum + (jr.unread_count || 0),
                  0
                );

                return (
                  <div
                    key={ag.agent_id}
                    onClick={() => onSelectGlobalAgent(ag.agent_id)}
                    className={`p-2.5 rounded-xl border cursor-pointer transition-all space-y-2 ${
                      isInspected
                        ? 'bg-[var(--bg-active)] border-[var(--border-default)] shadow-2xs'
                        : 'bg-[var(--bg-main)]/75 border-[var(--border-subtle)] hover:bg-[var(--bg-hover)]'
                    }`}
                  >
                    <div className="flex items-start justify-between gap-1.5">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span
                          className={`w-2 h-2 rounded-full shrink-0 ${
                            ag.runtime_state === 'thinking'
                              ? 'bg-blue-500 animate-ping'
                              : ag.runtime_state === 'waiting_permission'
                              ? 'bg-amber-500 animate-pulse'
                              : activeBgCount > 0
                              ? 'bg-cyan-500 animate-pulse'
                              : 'bg-emerald-500'
                          }`}
                          title={
                            activeBgCount > 0 && ag.runtime_state === 'idle'
                              ? `有 ${activeBgCount} 个后台进程运行中`
                              : undefined
                          }
                        />
                        <span className="text-sm shrink-0">{ag.avatar}</span>
                        <div className="min-w-0">
                          <div className="text-[12.5px] font-semibold text-[var(--text-primary)] truncate">
                            @{getAgentDisplayName(ag)}
                          </div>
                          {ag.role_title && (
                            <div className="text-[10.5px] text-[var(--text-muted)] truncate">
                              {ag.role_title}
                            </div>
                          )}
                        </div>
                      </div>

                      {ag.is_locked && !hasActiveWork ? (
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            onReleaseAgentLock(ag.agent_id);
                          }}
                          title="手动解除房间锁定，立即进入 Free 状态按优先级接取其他房间待办"
                          className="px-1.5 py-0.5 rounded-md bg-amber-500/12 hover:bg-amber-500/25 border border-amber-500/30 text-amber-600 dark:text-amber-300 text-[10px] font-medium inline-flex items-center gap-0.5 shrink-0 cursor-pointer"
                        >
                          <Unlock className="w-2.5 h-2.5" />
                          <span>释放</span>
                        </button>
                      ) : ag.is_locked && hasActiveWork ? (
                        <span
                          className="px-1.5 py-0.5 rounded-md bg-blue-500/12 text-blue-600 dark:text-blue-300 text-[10px] font-medium shrink-0"
                          title="当前仍有活跃回合或后台进程，全部完成后才开始计算空闲锁定时间"
                        >
                          {activeBgCount > 0 && !hasActiveActivation
                            ? `后台(${activeBgCount})`
                            : '执行中'}
                        </span>
                      ) : (
                        <div className="flex items-center gap-1 shrink-0">
                          <span className="px-1.5 py-0.5 rounded-md bg-emerald-500/12 text-emerald-600 dark:text-emerald-400 text-[10px] font-medium">
                            Free
                          </span>
                          {onCreatePrivateRoom && (
                            <button
                              type="button"
                              disabled={
                                hasActiveWork ||
                                creatingPrivateRoomAgentId === ag.agent_id
                              }
                              onClick={(e) => {
                                e.stopPropagation();
                                onCreatePrivateRoom(ag.agent_id);
                              }}
                              title={
                                hasActiveWork
                                  ? '该智能体当前仍有运行中任务或后台进程，请等待空闲后再建私聊房'
                                  : '一键创建只有你和该 Free 智能体的 1v1 私聊房间'
                              }
                              className="px-1.5 py-0.5 rounded-md bg-violet-500/12 hover:bg-violet-500/22 border border-violet-500/30 text-violet-600 dark:text-violet-300 text-[10px] font-medium inline-flex items-center gap-0.5 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed transition-colors"
                            >
                              <MessageSquarePlus className="w-2.5 h-2.5" />
                              <span>
                                {creatingPrivateRoomAgentId === ag.agent_id
                                  ? '建房中'
                                  : '私聊'}
                              </span>
                            </button>
                          )}
                        </div>
                      )}
                    </div>

                    <div className="flex items-center justify-between gap-1.5 text-[10.5px]">
                      {ag.is_locked ? (
                        <span className="inline-flex items-center gap-1 text-amber-600 dark:text-amber-400 truncate">
                          <Lock className="w-3 h-3 shrink-0" />
                          <span className="truncate">
                            锁定「{ag.active_room_name || ag.active_room_id || '房间'}」
                          </span>
                          {hasActiveActivation && (
                            <span className="font-mono-code shrink-0">·执行中</span>
                          )}
                          {activeBgCount > 0 && (
                            <span className="font-mono-code shrink-0">
                              ·后台{activeBgCount}
                            </span>
                          )}
                          {countdown && (
                            <span className="font-mono-code shrink-0">
                              {countdown}
                            </span>
                          )}
                        </span>
                      ) : (
                        <span className="text-[var(--text-muted)] truncate">
                          {ag.active_room_name
                            ? `当前会话: 「${ag.active_room_name}」`
                            : '待命 · 可随时切入任一已加入房间'}
                        </span>
                      )}
                      {totalUnread > 0 && (
                        <span className="px-1.5 py-0 rounded-full bg-blue-500/12 text-blue-600 dark:text-blue-400 font-mono-code text-[9.5px] shrink-0">
                          未读 {totalUnread}
                        </span>
                      )}
                    </div>

                    {joinedRooms.length > 0 && (
                      <div className="flex flex-wrap gap-1 pt-0.5">
                        {joinedRooms.map((jr) => (
                          <button
                            key={jr.room_id}
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              onSelectRoom(jr.room_id);
                            }}
                            title={`跳转到房间「${jr.room_name}」`}
                            className={`px-1.5 py-0.5 rounded-md text-[10px] border inline-flex items-center gap-1 max-w-full cursor-pointer transition-colors ${
                              jr.is_active_room
                                ? 'bg-blue-500/10 border-blue-500/35 text-blue-600 dark:text-blue-300 font-medium'
                                : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                            }`}
                          >
                            {jr.is_active_room && (
                              <span className="w-1.5 h-1.5 rounded-full bg-blue-500 shrink-0" />
                            )}
                            <span className="truncate max-w-[115px]">{jr.room_name}</span>
                            {jr.waiting_mention_count > 0 ? (
                              <span className="px-1 rounded bg-amber-500 text-black font-mono-code text-[9px] font-bold">
                                @{jr.waiting_mention_count}
                              </span>
                            ) : jr.unread_count > 0 ? (
                              <span className="font-mono-code text-[9px] text-[var(--text-muted)]">
                                +{jr.unread_count}
                              </span>
                            ) : null}
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        ) : (
          <div>
            {/* Collapsible Rooms Root Section */}
            <button
              onClick={() => setRoomsSectionOpen(!roomsSectionOpen)}
              className="w-full px-2 py-1.5 flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)] hover:text-[var(--text-secondary)] cursor-pointer"
            >
            <span className="flex items-center gap-1.5">
              {roomsSectionOpen ? (
                <ChevronDown className="w-3.5 h-3.5" />
              ) : (
                <ChevronRight className="w-3.5 h-3.5" />
              )}
              协同聊天室 ({roomsLoading && rooms.length === 0 ? '…' : rooms.length})
            </span>
            <span className="flex items-center gap-1">
              {onRefreshRooms && (
                <span
                  role="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onRefreshRooms();
                  }}
                  title="刷新聊天室列表"
                  className="text-[var(--text-muted)] hover:text-[var(--text-primary)] p-1 rounded hover:bg-[var(--bg-hover)] cursor-pointer"
                >
                  <RefreshCw className={`w-3 h-3 ${roomsLoading ? 'animate-spin' : ''}`} />
                </span>
              )}
              <span
                onClick={(e) => {
                  e.stopPropagation();
                  onOpenCreateRoom();
                }}
                className="text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] px-1.5 py-0.5 rounded hover:bg-[var(--bg-hover)]"
              >
                + 新建
              </span>
            </span>
          </button>

          {roomsSectionOpen && (
            <div className="mt-1 space-y-2">
              {groupedRooms.length === 0 ? (
                roomsLoading ? (
                  <div className="px-2.5 py-3 space-y-2">
                    <div className="flex items-center gap-2 text-xs text-[var(--text-muted)] px-1">
                      <RefreshCw className="w-3.5 h-3.5 animate-spin shrink-0" />
                      <span>正在加载聊天室列表...</span>
                    </div>
                    <div className="h-11 rounded-xl bg-[var(--bg-surface)] animate-pulse" />
                    <div className="h-11 rounded-xl bg-[var(--bg-surface)] animate-pulse opacity-75" />
                    <div className="h-11 rounded-xl bg-[var(--bg-surface)] animate-pulse opacity-50" />
                  </div>
                ) : (
                  <div className="px-3 py-6 text-center text-xs text-[var(--text-muted)]">
                    暂无聊天室，点击右上角新建
                  </div>
                )
              ) : (
                groupedRooms.map((group) => {
                  const isGroupCollapsed = Boolean(collapsedGroups[group.key]);
                  const isShowAll = Boolean(showAllInGroup[group.key]);
                  const visibleRooms = isShowAll
                    ? group.rooms
                    : group.rooms.slice(0, MAX_VISIBLE_ROOMS_PER_GROUP);
                  const hiddenCount =
                    group.rooms.length - MAX_VISIBLE_ROOMS_PER_GROUP;

                  return (
                    <div
                      key={group.key}
                      className={`rounded-xl transition-opacity ${
                        !group.isOnline ? 'opacity-65' : ''
                      }`}
                    >
                      {/* Level 1 Header: prominent folder basename + subtle node · parentPath */}
                      <div
                        onClick={() => toggleGroupCollapse(group.key)}
                        title={
                          group.isFloating
                            ? '浮动聊天室 (不固定绑定节点与目录)'
                            : `${group.displayTitle}${group.isOnline ? ' (节点在线)' : ' (节点离线)'}`
                        }
                        className="group/hdr flex items-center justify-between gap-1.5 px-2 py-1.5 rounded-lg hover:bg-[var(--bg-hover)] cursor-pointer text-[var(--text-secondary)] transition-colors"
                      >
                        <div className="flex items-start gap-1.5 min-w-0 flex-1">
                          {isGroupCollapsed ? (
                            <ChevronRight className="w-3.5 h-3.5 mt-0.5 shrink-0 text-[var(--text-muted)]" />
                          ) : (
                            <ChevronDown className="w-3.5 h-3.5 mt-0.5 shrink-0 text-[var(--text-muted)]" />
                          )}
                          {group.isFloating ? (
                            <Globe className="w-3.5 h-3.5 mt-0.5 shrink-0 text-amber-500" />
                          ) : (
                            <span className="relative mt-0.5 shrink-0 flex items-center">
                              <FolderGit2
                                className={`w-3.5 h-3.5 ${
                                  group.isOnline
                                    ? 'text-emerald-600 dark:text-emerald-400'
                                    : 'text-rose-500'
                                }`}
                              />
                              <span
                                className={`-ml-1 -mt-2 w-1.5 h-1.5 rounded-full border border-[var(--bg-sidebar)] ${
                                  group.isOnline ? 'bg-emerald-500' : 'bg-rose-500'
                                }`}
                              />
                            </span>
                          )}
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5 min-w-0">
                              <span className="text-[12px] font-semibold text-[var(--text-primary)] truncate">
                                {group.folderName}
                              </span>
                              {!group.isOnline && (
                                <span className="shrink-0 text-[9.5px] px-1 py-0.2 rounded bg-rose-500/15 text-rose-500 font-medium">
                                  离线
                                </span>
                              )}
                            </div>
                            <div className="font-mono-code text-[10px] text-[var(--text-muted)] truncate">
                              {group.isFloating
                                ? 'Floating · 浮动空间'
                                : `${group.nodeId || ''}${
                                    group.parentPath ? ` · ${group.parentPath}` : ''
                                  }`}
                            </div>
                          </div>
                        </div>

                        <div className="flex items-center gap-1 shrink-0">
                          <span className="text-[10px] text-[var(--text-muted)] font-mono-code">
                            {group.rooms.length}
                          </span>
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              if (group.isFloating) {
                                onOpenCreateRoom({
                                  nodeId: '__floating__',
                                  workspacePath: '',
                                });
                              } else {
                                onOpenCreateRoom({
                                  nodeId: group.nodeId || '',
                                  workspacePath: group.workspacePath || '',
                                });
                              }
                            }}
                            title={
                              group.isFloating
                                ? '新建浮动聊天室'
                                : `在 ${group.displayTitle} 下新建聊天室`
                            }
                            className="w-5 h-5 rounded-md flex items-center justify-center text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-active)] transition-colors cursor-pointer"
                          >
                            <Plus className="w-3.5 h-3.5" />
                          </button>
                        </div>
                      </div>

                      {/* Level 2: Rooms List (up to 5 + Show more) */}
                      {!isGroupCollapsed && (
                        <div className="mt-0.5 pl-3 pr-0.5 space-y-0.5 border-l border-[var(--border-subtle)] ml-3.5">
                          {visibleRooms.map((item) => {
                            const r = item.room;
                            const count = item.agents.length;
                            const isActive = currentRoomId === r.room_id;
                            const hasPermAlert = item.agents.some(
                              (a) => a.runtime_state === 'waiting_permission'
                            );
                            const hasThinking = item.agents.some(
                              (a) => a.runtime_state === 'thinking'
                            );
                            const preview = item.last_message
                              ? `@${item.last_message.sender_name}: ${item.last_message.content.slice(0, 30)}`
                              : '暂无消息';

                            return (
                              <div
                                key={r.room_id}
                                onClick={() => onSelectRoom(r.room_id)}
                                className={`group px-2 py-1.5 rounded-lg cursor-pointer transition-colors ${
                                  isActive
                                    ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                                    : 'hover:bg-[var(--bg-hover)] text-[var(--text-secondary)]'
                                }`}
                              >
                                <div className="flex items-center justify-between gap-1.5">
                                  <div className="flex items-center gap-1.5 min-w-0">
                                    <Hash className="w-3 h-3 shrink-0 text-[var(--text-muted)]" />
                                    <span
                                      className={`text-[12.5px] truncate ${
                                        isActive
                                          ? 'font-semibold text-[var(--text-primary)]'
                                          : 'font-medium'
                                      }`}
                                    >
                                      {r.name}
                                    </span>
                                  </div>
                                  <div className="flex items-center gap-1 shrink-0">
                                    {hasPermAlert && (
                                      <span
                                        className="w-2 h-2 rounded-full bg-amber-500 animate-pulse"
                                        title="有待审批的沙箱权限请求"
                                      />
                                    )}
                                    {!hasPermAlert && hasThinking && (
                                      <span
                                        className="w-2 h-2 rounded-full bg-blue-500 animate-pulse"
                                        title="Agent 思考中"
                                      />
                                    )}
                                    <span
                                      className={`text-[9.5px] px-1.5 py-0.2 rounded-full font-medium ${
                                        count <= 1
                                          ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                                          : 'bg-violet-500/12 text-violet-600 dark:text-violet-400'
                                      }`}
                                    >
                                      {count <= 1 ? '单聊' : `${count}人`}
                                    </span>
                                  </div>
                                </div>
                                <div className="mt-0.5 pl-4 text-[11px] text-[var(--text-muted)] truncate">
                                  {preview}
                                </div>
                              </div>
                            );
                          })}

                          {/* Show more / Show less toggle when > 5 rooms */}
                          {hiddenCount > 0 && (
                            <button
                              type="button"
                              onClick={() => toggleShowMore(group.key)}
                              className="w-full px-2 py-1 rounded-lg flex items-center gap-1.5 text-[11px] font-medium text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] transition-colors cursor-pointer"
                            >
                              {isShowAll ? (
                                <>
                                  <ChevronUp className="w-3 h-3 shrink-0" />
                                  <span>收起 (Show less)</span>
                                </>
                              ) : (
                                <>
                                  <MoreHorizontal className="w-3.5 h-3.5 shrink-0" />
                                  <span>Show more ({hiddenCount})</span>
                                </>
                              )}
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          )}
          </div>
        )}
      </div>

      {/* Cluster Nodes Status Bar */}
      {clusterNodes.length > 0 && (
        <div className="px-3 py-2 border-t border-[var(--border-subtle)] bg-[var(--bg-surface)]/50 space-y-1 shrink-0">
          <div className="flex items-center justify-between text-[10px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            <span>集群节点 ({clusterNodes.length})</span>
            <span>
              {clusterNodes.filter((n) => n.status.phase === 'ready').length}/
              {clusterNodes.length} 在线
            </span>
          </div>
          <div className="space-y-1">
            {clusterNodes.map((node) => {
              const isReady = node.status.phase === 'ready';
              const active = node.status.active_runners || 0;
              const max = node.status.max_concurrent_runners || 0;
              return (
                <div
                  key={node.metadata.id}
                  title={
                    isReady
                      ? `节点在线 (${node.status.os}/${node.status.arch}) · 并发运行 ${active}/${max}`
                      : `节点断联 (${node.status.phase}) · 运行中任务享有 5 分钟重连宽限期`
                  }
                  className={`px-2 py-1 rounded-md border text-[11px] font-mono-code flex items-center justify-between gap-1.5 ${
                    isReady
                      ? 'bg-[var(--bg-main)] border-[var(--border-subtle)] text-[var(--text-primary)]'
                      : 'bg-rose-500/10 border-rose-500/30 text-rose-600 dark:text-rose-400'
                  }`}
                >
                  <div className="flex items-center gap-1.5 min-w-0">
                    <span
                      className={`w-2 h-2 rounded-full shrink-0 ${
                        isReady
                          ? active > 0
                            ? 'bg-blue-500 animate-ping'
                            : 'bg-emerald-500'
                          : 'bg-rose-500 animate-pulse'
                      }`}
                    />
                    <span className="truncate font-semibold">{node.metadata.id}</span>
                  </div>
                  <div className="flex items-center gap-1 shrink-0 text-[10px]">
                    {isReady ? (
                      <span
                        className={
                          active > 0
                            ? 'text-blue-600 dark:text-blue-400 font-semibold'
                            : 'text-emerald-600 dark:text-emerald-400'
                        }
                      >
                        {active > 0 ? `运行 ${active}/${max}` : 'Ready'}
                      </span>
                    ) : (
                      <div className="flex items-center gap-1">
                        <span className="px-1 py-0.1 rounded bg-rose-500/20 text-rose-600 dark:text-rose-300 font-semibold">
                          断联 (宽限中)
                        </span>
                        {principal?.is_admin && onDeleteNode && (
                          <button
                            type="button"
                            disabled={deletingNodeId === node.metadata.id}
                            onClick={(e) => {
                              e.stopPropagation();
                              if (
                                window.confirm(
                                  `确认剔除断联节点「${node.metadata.id}」？\n（仅当没有关联房间绑定在此节点上时才允许剔除）`
                                )
                              ) {
                                onDeleteNode(node.metadata.id);
                              }
                            }}
                            title="剔除断联节点（需先迁移或删除关联房间）"
                            className="p-0.5 rounded text-rose-500 hover:text-rose-600 hover:bg-rose-500/20 disabled:opacity-50 cursor-pointer"
                          >
                            <Trash2 className="w-3 h-3" />
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      {/* Bottom Footer Controls */}
      <div className="p-2.5 pb-[calc(2rem+env(safe-area-inset-bottom,0px))] md:pb-2.5 border-t border-[var(--border-subtle)] space-y-1.5 shrink-0">
        {principal && (
          <div className="px-2 py-1 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] flex items-center justify-between gap-1.5 text-[11px]">
            <div className="flex items-center gap-1.5 min-w-0">
              <span>{principal.is_admin ? '👑' : '👤'}</span>
              <span className="font-semibold text-[var(--text-primary)] truncate">
                @{principal.display_name}
              </span>
              {!principal.is_admin && (
                <span className="text-[9.5px] px-1 py-0.1 rounded bg-blue-500/12 text-blue-600 dark:text-blue-400">
                  {principal.max_approval_scope}
                </span>
              )}
            </div>
            {authRequired && onLogout && (
              <button
                type="button"
                onClick={onLogout}
                title="切换访问 Token / 退出登录"
                className="p-1 rounded hover:bg-[var(--bg-hover)] text-[var(--text-muted)] hover:text-rose-500 cursor-pointer shrink-0"
              >
                <LogOut className="w-3 h-3" />
              </button>
            )}
          </div>
        )}

        {footerContributions
          .filter((c) => !c.require_admin || principal?.is_admin)
          .map((c) => (
            <button
              key={c.id}
              type="button"
              onClick={() => onOpenExtensionModal?.(c)}
              className="w-full px-2.5 py-1.5 rounded-lg text-xs font-medium flex items-center gap-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer transition-colors"
            >
              <KeyRound className="w-3.5 h-3.5 text-amber-500 shrink-0" />
              <span className="truncate">{c.title}</span>
            </button>
          ))}

        <div className="flex items-center gap-1.5">
          {(!principal || principal.is_admin) && (
            <button
              onClick={onOpenManagerSettings}
              title="全局默认模型、集群节点、快捷键与 @Manager 管家设置"
              className="flex-1 px-2.5 py-1.5 rounded-lg text-xs font-medium flex items-center gap-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer transition-colors"
            >
              <Settings className="w-3.5 h-3.5" />
              <span>全局设置</span>
            </button>
          )}

          <button
            onClick={onToggleTheme}
            className="px-2.5 py-1.5 rounded-lg text-xs font-medium flex items-center gap-1.5 text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer transition-colors"
            title="切换深浅色主题"
          >
            {theme === 'dark' ? (
              <>
                <Sun className="w-3.5 h-3.5 text-amber-400" />
                <span>浅色</span>
              </>
            ) : (
              <>
                <Moon className="w-3.5 h-3.5" />
                <span>深色</span>
              </>
            )}
          </button>
        </div>
      </div>
    </aside>
  );
};
