import React, { useState, useMemo, useEffect } from 'react';
import {
  PanelLeftClose,
  SquarePen,
  Settings,
  Sun,
  Moon,
  KeyRound,
  LogOut,
  Trash2,
  Bot,
  MessageSquare,
} from 'lucide-react';
import {
  RoomGroup,
  SidebarProps,
  getRoomTimestamp,
  normalizeGroupWorkspacePath,
  splitWorkspaceFolder,
} from './sidebar/types';
import { SidebarAgentsTab } from './sidebar/SidebarAgentsTab';
import { SidebarRoomsTab } from './sidebar/SidebarRoomsTab';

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
          <SidebarAgentsTab
            globalAgents={globalAgents}
            roomsLoading={roomsLoading}
            inspectedAgentId={inspectedAgentId}
            nowMs={nowMs}
            creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
            onSelectGlobalAgent={onSelectGlobalAgent}
            onReleaseAgentLock={onReleaseAgentLock}
            onCreatePrivateRoom={onCreatePrivateRoom}
            onSelectRoom={onSelectRoom}
          />
        ) : (
          <SidebarRoomsTab
            roomsCount={rooms.length}
            roomsLoading={roomsLoading}
            roomsSectionOpen={roomsSectionOpen}
            onToggleRoomsSection={() => setRoomsSectionOpen(!roomsSectionOpen)}
            onRefreshRooms={onRefreshRooms}
            onOpenCreateRoom={onOpenCreateRoom}
            groupedRooms={groupedRooms}
            collapsedGroups={collapsedGroups}
            showAllInGroup={showAllInGroup}
            currentRoomId={currentRoomId}
            onToggleGroupCollapse={toggleGroupCollapse}
            onToggleShowMore={toggleShowMore}
            onSelectRoom={onSelectRoom}
          />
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
