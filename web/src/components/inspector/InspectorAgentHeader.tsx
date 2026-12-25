import React from 'react';
import { ChevronDown, ChevronUp, Lock, MessageSquarePlus, OctagonX, RotateCcw, SlidersHorizontal, Unlock } from 'lucide-react';
import { InspectorSnapshot, Room, RoomAgent } from '../../types';
import { formatLockCountdown, getAgentDisplayName, isManagerAgent } from '../../utils/agentDisplay';

interface InspectorAgentHeaderProps {
  room: Room | null;
  inspector: InspectorSnapshot | null;
  inspectedAgent: RoomAgent;
  nowMs: number;
  configDrawerOpen: boolean;
  setConfigDrawerOpen: (v: boolean) => void;
  creatingPrivateRoomAgentId?: string | null;
  latestFailedOrInterruptedEvent: NonNullable<InspectorSnapshot['events']>[number] | null;
  getAlertKey: (env: { event_id?: string; event_seq?: number; created_at?: string }) => string;
  dismissInspectorAlert: (alertKey: string) => void;
  onSelectRoom?: (roomId: string) => void;
  onReleaseAgentLock?: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  onCancelAgent: (agentId: string) => void;
  onRetryAgent?: (agentId: string) => void;
  renderStatusDot: (state: RoomAgent['runtime_state'], bgCount?: number) => React.ReactNode;
}

export const InspectorAgentHeader: React.FC<InspectorAgentHeaderProps> = ({
  room,
  inspector,
  inspectedAgent,
  nowMs,
  configDrawerOpen,
  setConfigDrawerOpen,
  creatingPrivateRoomAgentId = null,
  latestFailedOrInterruptedEvent,
  getAlertKey,
  dismissInspectorAlert,
  onSelectRoom,
  onReleaseAgentLock,
  onCreatePrivateRoom,
  onCancelAgent,
  onRetryAgent,
  renderStatusDot,
}) => (
  <>
              {/* Active Agent Sub-Header & Quick Actions */}
              <div className="px-3.5 py-2 border-b border-[var(--border-subtle)] bg-[var(--bg-main)] flex items-center justify-between gap-2 shrink-0">
                <div className="flex items-center gap-1.5 min-w-0 overflow-hidden">
                  {renderStatusDot(
                    inspectedAgent.runtime_state,
                    inspectedAgent.running_background_process_count || 0
                  )}
                  <span className="text-sm shrink-0">
                    {isManagerAgent(inspectedAgent) ? '🎩' : inspectedAgent.avatar}
                  </span>
                  <span className="font-semibold text-[13px] text-[var(--text-primary)] shrink-0">
                    @{getAgentDisplayName(inspectedAgent)}
                  </span>
                  <span
                    className="text-[10.5px] text-[var(--text-muted)] font-mono-code truncate min-w-0"
                    title={inspector?.selected_session_id || ''}
                  >
                    {inspector?.selected_session_id}
                  </span>
                </div>

                <div className="flex items-center gap-1 shrink-0">
                  {inspectedAgent.active_activation_id && (
                    <button
                      onClick={() => onCancelAgent(inspectedAgent.agent_id)}
                      className="px-2 py-1 rounded-lg text-[11px] font-medium bg-red-500/15 text-red-600 dark:text-red-400 hover:bg-red-500 hover:text-white flex items-center gap-1 cursor-pointer transition-colors"
                      title="紧急中止当前 Agent 执行回合"
                    >
                      <OctagonX className="w-3 h-3" />
                      <span>中止</span>
                    </button>
                  )}
                  {!inspectedAgent.active_activation_id &&
                    onRetryAgent &&
                    latestFailedOrInterruptedEvent && (
                      <button
                        type="button"
                        onClick={() => {
                          dismissInspectorAlert(getAlertKey(latestFailedOrInterruptedEvent));
                          onRetryAgent(inspectedAgent.agent_id);
                        }}
                        className="px-2 py-1 rounded-lg text-[11px] font-semibold bg-amber-500 hover:bg-amber-400 text-black flex items-center gap-1 cursor-pointer transition-colors"
                        title="直接重试最近中断或报错的执行回合"
                      >
                        <RotateCcw className="w-3 h-3 stroke-[2.5]" />
                        <span>继续重试</span>
                      </button>
                    )}

                  <button
                    onClick={() => setConfigDrawerOpen(!configDrawerOpen)}
                    className={`h-7 px-2.5 rounded-lg text-[11px] font-medium flex items-center gap-1 border cursor-pointer transition-colors ${
                      configDrawerOpen
                        ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] border-transparent'
                        : 'bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] border-[var(--border-subtle)]'
                    }`}
                    title="展开/折叠 Agent 模型配置、System Prompt、权限与血缘"
                  >
                    <SlidersHorizontal className="w-3 h-3" />
                    <span>透视配置</span>
                    {configDrawerOpen ? (
                      <ChevronUp className="w-3 h-3" />
                    ) : (
                      <ChevronDown className="w-3 h-3" />
                    )}
                  </button>
                </div>
              </div>

              {/* Active Room / Lock Status & Multi-Room Strip (Standard Agents) */}
              {!isManagerAgent(inspectedAgent) && (() => {
                const activeBgCount = inspectedAgent.running_background_process_count || 0;
                const hasActiveActivation =
                  inspectedAgent.runtime_state !== 'idle' ||
                  Boolean(inspectedAgent.active_activation_id);
                const hasActiveWork = hasActiveActivation || activeBgCount > 0;
                const lockCountdown = !hasActiveWork
                  ? formatLockCountdown(inspectedAgent.room_locked_until, nowMs)
                  : null;
                return (
                <div className="px-3.5 py-1.5 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)]/70 flex flex-wrap items-center justify-between gap-1.5 text-[10.5px] shrink-0">
                  <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                    {inspectedAgent.is_locked ? (
                      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-amber-500/12 border border-amber-500/30 text-amber-700 dark:text-amber-300 font-medium">
                        <Lock className="w-3 h-3 shrink-0" />
                        <span className="truncate max-w-[180px]">
                          锁定「{inspectedAgent.active_room_name || inspectedAgent.active_room_id}」
                        </span>
                        {hasActiveActivation && (
                          <span className="font-mono-code">· 执行中</span>
                        )}
                        {activeBgCount > 0 && (
                          <span className="font-mono-code">· 后台({activeBgCount})</span>
                        )}
                        {lockCountdown && (
                          <span className="font-mono-code">
                            · {lockCountdown}
                          </span>
                        )}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-emerald-500/12 border border-emerald-500/30 text-emerald-700 dark:text-emerald-300 font-medium">
                        <span>🕊️ Free</span>
                        {inspectedAgent.active_room_name && (
                          <span className="text-[var(--text-muted)] font-normal">
                            · 当前位于「{inspectedAgent.active_room_name}」
                          </span>
                        )}
                      </span>
                    )}

                    {inspectedAgent.active_room_id &&
                      inspectedAgent.active_room_id !== room?.room_id &&
                      onSelectRoom && (
                        <button
                          type="button"
                          onClick={() => onSelectRoom(inspectedAgent.active_room_id!)}
                          className="px-2 py-0.5 rounded-md bg-blue-500/12 hover:bg-blue-500/20 text-blue-600 dark:text-blue-300 font-medium cursor-pointer"
                          title="在左侧主聊天区切换到该智能体当前所在房间"
                        >
                          跳转当前房间 →
                        </button>
                      )}
                  </div>

                  {inspectedAgent.is_locked && !hasActiveWork && onReleaseAgentLock ? (
                    <button
                      type="button"
                      onClick={() => onReleaseAgentLock(inspectedAgent.agent_id)}
                      className="px-2 py-0.5 rounded-md bg-amber-500/15 hover:bg-amber-500/25 border border-amber-500/35 text-amber-700 dark:text-amber-300 font-medium inline-flex items-center gap-1 cursor-pointer shrink-0"
                      title="手动解除房间锁定，立即转为 Free 状态按优先级接取待办"
                    >
                      <Unlock className="w-3 h-3" />
                      <span>释放锁定</span>
                    </button>
                  ) : inspectedAgent.is_locked && hasActiveWork ? (
                    <span
                      className="px-2 py-0.5 rounded-md bg-blue-500/12 border border-blue-500/25 text-blue-600 dark:text-blue-300 font-medium shrink-0"
                      title="当前仍有活跃回合或后台进程，全部完成后才开始计算空闲锁定时间"
                    >
                      {activeBgCount > 0 && !hasActiveActivation
                        ? `⚙️ 后台任务 (${activeBgCount})`
                        : '⚡ 任务执行中'}
                    </span>
                  ) : (
                    !inspectedAgent.is_locked &&
                    onCreatePrivateRoom && (
                      <button
                        type="button"
                        disabled={
                          hasActiveWork ||
                          creatingPrivateRoomAgentId === inspectedAgent.agent_id
                        }
                        onClick={() => onCreatePrivateRoom(inspectedAgent.agent_id)}
                        className="px-2 py-0.5 rounded-md bg-violet-500/12 hover:bg-violet-500/22 border border-violet-500/30 text-violet-700 dark:text-violet-300 font-medium inline-flex items-center gap-1 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed shrink-0 transition-colors"
                        title={
                          hasActiveWork
                            ? '该智能体当前仍有运行中任务或后台进程，请等待空闲后再建私聊房'
                            : '一键创建只有你和该 Free 智能体的 1v1 私聊房间'
                        }
                      >
                        <MessageSquarePlus className="w-3 h-3" />
                        <span>
                          {creatingPrivateRoomAgentId === inspectedAgent.agent_id
                            ? '创建私聊中...'
                            : '私聊建房'}
                        </span>
                      </button>
                    )
                  )}
                </div>
                );
              })()}

  </>
);
