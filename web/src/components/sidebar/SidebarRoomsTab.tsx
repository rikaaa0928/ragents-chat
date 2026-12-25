import React from 'react';
import {
  ChevronDown,
  ChevronRight,
  ChevronUp,
  FolderGit2,
  Globe,
  Hash,
  MoreHorizontal,
  Plus,
  RefreshCw,
} from 'lucide-react';
import { CreateRoomPreset } from '../../types';
import { MAX_VISIBLE_ROOMS_PER_GROUP, RoomGroup } from './types';

interface SidebarRoomsTabProps {
  roomsCount: number;
  roomsLoading: boolean;
  roomsSectionOpen: boolean;
  onToggleRoomsSection: () => void;
  onRefreshRooms?: () => void;
  onOpenCreateRoom: (preset?: CreateRoomPreset) => void;
  groupedRooms: RoomGroup[];
  collapsedGroups: Record<string, boolean>;
  showAllInGroup: Record<string, boolean>;
  currentRoomId: string | null;
  onToggleGroupCollapse: (key: string) => void;
  onToggleShowMore: (key: string) => void;
  onSelectRoom: (roomId: string) => void;
}

export const SidebarRoomsTab: React.FC<SidebarRoomsTabProps> = ({
  roomsCount,
  roomsLoading,
  roomsSectionOpen,
  onToggleRoomsSection,
  onRefreshRooms,
  onOpenCreateRoom,
  groupedRooms,
  collapsedGroups,
  showAllInGroup,
  currentRoomId,
  onToggleGroupCollapse,
  onToggleShowMore,
  onSelectRoom,
}) => (
          <div>
            {/* Collapsible Rooms Root Section */}
            <button
              onClick={onToggleRoomsSection}
              className="w-full px-2 py-1.5 flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)] hover:text-[var(--text-secondary)] cursor-pointer"
            >
            <span className="flex items-center gap-1.5">
              {roomsSectionOpen ? (
                <ChevronDown className="w-3.5 h-3.5" />
              ) : (
                <ChevronRight className="w-3.5 h-3.5" />
              )}
              协同聊天室 ({roomsLoading && roomsCount === 0 ? '…' : roomsCount})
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
                        onClick={() => onToggleGroupCollapse(group.key)}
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
                              onClick={() => onToggleShowMore(group.key)}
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
);
