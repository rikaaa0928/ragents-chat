import React from 'react';
import { Bot, Lock, MessageSquarePlus, RefreshCw, Unlock } from 'lucide-react';
import { RoomAgent } from '../../types';
import { formatLockCountdown, getAgentDisplayName } from '../../utils/agentDisplay';

interface SidebarAgentsTabProps {
  globalAgents: RoomAgent[];
  roomsLoading: boolean;
  inspectedAgentId: string | null;
  nowMs: number;
  creatingPrivateRoomAgentId: string | null;
  onSelectGlobalAgent: (agentId: string) => void;
  onReleaseAgentLock: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  onSelectRoom: (roomId: string) => void;
}

export const SidebarAgentsTab: React.FC<SidebarAgentsTabProps> = ({
  globalAgents,
  roomsLoading,
  inspectedAgentId,
  nowMs,
  creatingPrivateRoomAgentId,
  onSelectGlobalAgent,
  onReleaseAgentLock,
  onCreatePrivateRoom,
  onSelectRoom,
}) => (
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
);
