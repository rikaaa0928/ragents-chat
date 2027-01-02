import React from 'react';
import { RefreshCw, Trash2 } from 'lucide-react';
import { Room, RoomPendingPoolResponse } from '../../types';

interface GovernancePoolTabProps {
  room: Room;
  waitingPoolCount: number;
  pendingPool: RoomPendingPoolResponse | null;
  withdrawingPoolSeq: number | null;
  poolError: string | null;
  setWithdrawingPoolSeq: (v: number | null) => void;
  setPoolError: (v: string | null) => void;
  onInspectAgent?: (agentId: string) => void;
  onRefreshPendingPool?: () => Promise<void> | void;
  onWithdrawPendingPoolMessage?: (msgSeq: number) => Promise<void> | void;
}

export const GovernancePoolTab: React.FC<GovernancePoolTabProps> = ({
  room,
  waitingPoolCount,
  pendingPool,
  withdrawingPoolSeq,
  poolError,
  setWithdrawingPoolSeq,
  setPoolError,
  onInspectAgent,
  onRefreshPendingPool,
  onWithdrawPendingPoolMessage,
}) => (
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
                        {ag.active_room_id && ag.active_room_id !== room.room_id && (
                          <span
                            className={`px-1.5 py-0 rounded-full text-[10px] font-medium ${
                              ag.is_locked_elsewhere
                                ? 'bg-violet-500/15 text-violet-600 dark:text-violet-300'
                                : 'bg-sky-500/12 text-sky-600 dark:text-sky-300'
                            }`}
                            title={
                              ag.is_locked_elsewhere
                                ? `当前锁定在其他房间: ${ag.active_room_name || ''}`
                                : `当前处于其他房间（空闲/Free）: ${ag.active_room_name || ''}`
                            }
                          >
                            {ag.is_locked_elsewhere ? '🔒' : '📍'} 位于「
                            {ag.active_room_name || '他房'}」
                            {!ag.is_locked_elsewhere ? ' (空闲)' : ''}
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
);
