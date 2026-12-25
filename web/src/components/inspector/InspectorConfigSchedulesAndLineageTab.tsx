import React from 'react';
import { CalendarClock, CheckCircle2, Lock, PauseCircle, Play, Trash2 } from 'lucide-react';
import { InspectorSnapshot, RoomAgent, ScheduleDeliveryMode } from '../../types';

interface InspectorConfigSchedulesAndLineageTabProps {
  activeConfigTab: 'schedules' | 'lineage';
  inspector: InspectorSnapshot | null;
  inspectedAgent: RoomAgent;
  onSelectAgent: (agentId: string, sessionId?: string) => void;
  onToggleSchedule?: (agentId: string, scheduleId: string, enabled: boolean) => void;
  onUpdateScheduleDeliveryMode?: (agentId: string, scheduleId: string, deliveryMode: ScheduleDeliveryMode) => void;
  onRunScheduleNow?: (agentId: string, scheduleId: string) => void;
  onDeleteSchedule?: (agentId: string, scheduleId: string) => void;
}

export const InspectorConfigSchedulesAndLineageTab: React.FC<InspectorConfigSchedulesAndLineageTabProps> = ({
  activeConfigTab,
  inspector,
  inspectedAgent,
  onSelectAgent,
  onToggleSchedule,
  onUpdateScheduleDeliveryMode,
  onRunScheduleNow,
  onDeleteSchedule,
}) => (
  <>
                  {/* Config Tab 4: Scheduled Tasks */}
                  {activeConfigTab === 'schedules' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-semibold text-[11.5px] text-[var(--text-primary)]">
                          ⏰ @{inspectedAgent.name} 的自治定时任务
                        </span>
                        <span className="text-[10px] text-[var(--text-muted)]">
                          可直接在对话中让 Agent 调用 chatroom_schedule 创建/修改
                        </span>
                      </div>

                      {(inspector?.schedules || []).length === 0 ? (
                        <div className="py-4 px-3 text-center rounded-lg border border-dashed border-[var(--border-subtle)] text-[11px] text-[var(--text-muted)]">
                          当前 Agent 暂无定时任务。你可以在群聊中对 @{inspectedAgent.name}{' '}
                          说「每天早上 9 点帮我查看某条消息」让其自动创建。
                        </div>
                      ) : (
                        <div className="space-y-1.5 max-h-60 overflow-y-auto pr-0.5">
                          {(inspector?.schedules || []).map((sched) => (
                            <div
                              key={sched.schedule_id}
                              className={`rounded-lg border p-2 space-y-1.5 text-[11px] ${
                                sched.enabled
                                  ? 'border-[var(--border-subtle)] bg-[var(--bg-sidebar)]'
                                  : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] opacity-70'
                              }`}
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0">
                                  <span
                                    className={`px-1.5 py-0.5 rounded text-[9.5px] font-medium shrink-0 ${
                                      sched.enabled
                                        ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                                        : 'bg-zinc-500/15 text-zinc-500'
                                    }`}
                                  >
                                    {sched.enabled ? '启用中' : '已暂停'}
                                  </span>
                                  <span className="font-semibold text-[var(--text-primary)] truncate">
                                    {sched.title}
                                  </span>
                                </div>
                                <div className="flex items-center gap-1 shrink-0">
                                  {onRunScheduleNow && (
                                    <button
                                      type="button"
                                      onClick={() =>
                                        onRunScheduleNow(
                                          inspectedAgent.agent_id,
                                          sched.schedule_id
                                        )
                                      }
                                      className="px-1.5 py-0.5 rounded bg-blue-500/15 hover:bg-blue-500/25 text-blue-600 dark:text-blue-300 text-[10px] font-medium cursor-pointer"
                                      title="立即唤醒 Agent 执行一次该定时任务"
                                    >
                                      ▶ 立即执行
                                    </button>
                                  )}
                                  {onToggleSchedule && (
                                    <button
                                      type="button"
                                      onClick={() =>
                                        onToggleSchedule(
                                          inspectedAgent.agent_id,
                                          sched.schedule_id,
                                          !sched.enabled
                                        )
                                      }
                                      className="px-1.5 py-0.5 rounded bg-[var(--bg-main)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] text-[10px] cursor-pointer"
                                    >
                                      {sched.enabled ? '暂停' : '恢复'}
                                    </button>
                                  )}
                                  {onDeleteSchedule && (
                                    <button
                                      type="button"
                                      onClick={() =>
                                        onDeleteSchedule(
                                          inspectedAgent.agent_id,
                                          sched.schedule_id
                                        )
                                      }
                                      className="px-1.5 py-0.5 rounded text-rose-500 hover:bg-rose-500/15 text-[10px] cursor-pointer"
                                      title="删除该定时任务"
                                    >
                                      删除
                                    </button>
                                  )}
                                </div>
                              </div>

                              <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[10px] font-mono-code text-[var(--text-muted)]">
                                <span>规则: {sched.schedule_summary}</span>
                                {onUpdateScheduleDeliveryMode ? (
                                  <button
                                    type="button"
                                    onClick={() =>
                                      onUpdateScheduleDeliveryMode(
                                        inspectedAgent.agent_id,
                                        sched.schedule_id,
                                        sched.delivery_mode === 'realtime'
                                          ? 'pending'
                                          : 'realtime'
                                      )
                                    }
                                    title="点击切换触发时的队列投递策略：阻塞排队 (pending) / 实时插队 (realtime)"
                                    className={`px-1.5 py-0 rounded border text-[9.5px] font-sans cursor-pointer transition-colors ${
                                      sched.delivery_mode === 'realtime'
                                        ? 'bg-amber-500/15 text-amber-600 dark:text-amber-300 border-amber-500/35 hover:bg-amber-500/25'
                                        : 'bg-blue-500/12 text-blue-600 dark:text-blue-300 border-blue-500/30 hover:bg-blue-500/20'
                                    }`}
                                  >
                                    {sched.delivery_mode === 'realtime'
                                      ? '⚡ 实时插队'
                                      : '⏳ 阻塞排队'}
                                  </button>
                                ) : (
                                  <span>
                                    投递:{' '}
                                    {sched.delivery_mode === 'realtime'
                                      ? '⚡ 实时插队'
                                      : '⏳ 阻塞排队'}
                                  </span>
                                )}
                                <span>已执行: {sched.run_count}次</span>
                                {sched.next_run_at && sched.enabled && (
                                  <span className="text-cyan-600 dark:text-cyan-400">
                                    下次: {new Date(sched.next_run_at).toLocaleString()}
                                  </span>
                                )}
                                {sched.last_run_at && (
                                  <span>
                                    上次: {new Date(sched.last_run_at).toLocaleString()}
                                  </span>
                                )}
                              </div>

                              <div className="px-2 py-1 rounded bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[10.5px] text-[var(--text-secondary)] whitespace-pre-wrap break-words font-mono-code">
                                {sched.task_prompt}
                              </div>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}

                  {/* Config Tab 5: Session Compaction Lineage */}
                  {activeConfigTab === 'lineage' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                      <div className="flex items-center gap-1.5 overflow-x-auto pb-0.5">
                        {(inspectedAgent.session_chain || []).map((entry, idx) => {
                          const isCompactSel =
                            inspector?.selected_session_id === entry.compaction_session_id;
                          const isWorkSel =
                            inspector?.selected_session_id === entry.working_session_id;
                          const isLatest =
                            entry.working_session_id === inspectedAgent.active_session_id;

                          return (
                            <React.Fragment key={entry.generation}>
                              {idx > 0 && (
                                <span className="text-[10px] text-[var(--text-muted)]">
                                  ➔
                                </span>
                              )}
                              {entry.compaction_session_id && (
                                <>
                                  <button
                                    onClick={() =>
                                      onSelectAgent(
                                        inspectedAgent.agent_id,
                                        entry.compaction_session_id!
                                      )
                                    }
                                    className={`px-2 py-0.5 rounded-md text-[11px] font-medium shrink-0 cursor-pointer ${
                                      isCompactSel
                                        ? 'bg-amber-500 text-black'
                                        : 'bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                                    }`}
                                  >
                                    📦 Compact #{entry.generation}
                                  </button>
                                  <span className="text-[10px] text-[var(--text-muted)]">
                                    ➔
                                  </span>
                                </>
                              )}
                              <button
                                onClick={() =>
                                  onSelectAgent(
                                    inspectedAgent.agent_id,
                                    entry.working_session_id
                                  )
                                }
                                title={
                                  entry.room_name
                                    ? `房间: ${entry.room_name} (${entry.transition_reason || 'init'})`
                                    : undefined
                                }
                                className={`px-2 py-0.5 rounded-md text-[11px] font-medium shrink-0 cursor-pointer ${
                                  isWorkSel
                                    ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                                    : 'bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                                }`}
                              >
                                Gen {entry.generation}
                                {entry.room_name ? ` · ${entry.room_name}` : ''}
                                {isLatest ? ' (当前)' : ''}
                              </button>
                            </React.Fragment>
                          );
                        })}
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)] flex items-center gap-1">
                        <Lock className="w-3 h-3 shrink-0" />
                        <span>只读透视模式：禁止在此处私聊，一切对话请在左侧聊天室进行。</span>
                      </div>
                    </div>
                  )}
  </>
);
