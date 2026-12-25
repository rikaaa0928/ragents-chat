import React from 'react';
import { Crown, Lock, MessageSquarePlus, Plus, Settings, Sparkles, Trash2, Unlock } from 'lucide-react';
import { AgentTokenUsage, Room, RoomAgent } from '../../types';
import { formatLockCountdown, getAgentDisplayName } from '../../utils/agentDisplay';
import { formatCompactTokens } from './formatters';

interface InspectorRosterTabProps {
  room: Room | null;
  managerAgent: RoomAgent | null;
  agentActivities: Record<string, string>;
  agents: RoomAgent[];
  inspectedAgent: RoomAgent | null;
  roomLastSeq: number;
  nowMs: number;
  creatingPrivateRoomAgentId?: string | null;
  onSelectAgent: (agentId: string, sessionId?: string) => void;
  onSelectWorkbenchTab: (tabId: string) => void;
  onOpenRecruitModal: () => void;
  onOpenAddAgentModal: () => void;
  onOpenManagerSettings: () => void;
  onReleaseAgentLock?: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  onRemoveAgent: (agentId: string) => void;
}

export const InspectorRosterTab: React.FC<InspectorRosterTabProps> = ({
  room,
  managerAgent,
  agentActivities,
  agents,
  inspectedAgent,
  roomLastSeq,
  nowMs,
  creatingPrivateRoomAgentId = null,
  onSelectAgent,
  onSelectWorkbenchTab,
  onOpenRecruitModal,
  onOpenAddAgentModal,
  onOpenManagerSettings,
  onReleaseAgentLock,
  onCreatePrivateRoom,
  onRemoveAgent,
}) => {
  const renderRosterTokenSummary = (usage?: AgentTokenUsage) => {
    const u = usage || { current_context_tokens: 0, last_usage: null, total_usage: { input_tokens: 0, output_tokens: 0, total_tokens: 0, cached_tokens: 0, reasoning_tokens: 0 }, turn_count: 0 };
    const last = u.last_usage; const tot = u.total_usage;
    const tip = last ? `最近: ${last.input_tokens.toLocaleString()} / ${last.output_tokens.toLocaleString()}\n总计: ${tot.total_tokens.toLocaleString()}` : `总计: ${tot.total_tokens.toLocaleString()}`;
    return (
      <div title={tip} className="px-2 py-1 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-[10px] text-[var(--text-secondary)] flex items-center justify-between gap-2">
        <span>Ctx <strong className="text-[var(--text-primary)]">{formatCompactTokens(u.current_context_tokens)}</strong></span>
        <span className="text-[var(--text-muted)]">·</span>
        <span>Tot <strong className="text-[var(--text-primary)]">{formatCompactTokens(tot.total_tokens)}</strong></span>
        <span className="ml-auto text-[var(--text-muted)]">{u.turn_count}轮</span>
      </div>
    );
  };

  const renderStatusDot = (state: RoomAgent['runtime_state'], bgCount = 0) => {
    if (state === 'thinking') return <span className="w-2 h-2 rounded-full bg-blue-500 animate-ping inline-block shrink-0" />;
    if (state === 'waiting_permission') return <span className="w-2 h-2 rounded-full bg-amber-500 animate-pulse inline-block shrink-0" />;
    if (bgCount > 0) return <span className="w-2 h-2 rounded-full bg-cyan-500 animate-pulse inline-block shrink-0" title={`有 ${bgCount} 个后台进程运行中`} />;
    return <span className="w-2 h-2 rounded-full bg-emerald-500 inline-block shrink-0" />;
  };

  return (
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-[var(--bg-sidebar)]">
          <div className="px-3.5 py-2.5 border-b border-[var(--border-subtle)] bg-[var(--bg-main)] flex items-center justify-between gap-2 shrink-0">
            <span className="font-semibold text-[12.5px] text-[var(--text-primary)]">
              房间成员 ({agents.length}
              {managerAgent ? ' + 管家' : ''})
            </span>
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                onClick={onOpenRecruitModal}
                className="px-2.5 py-1 rounded-lg text-[11px] font-medium bg-violet-500/12 text-violet-600 dark:text-violet-300 hover:bg-violet-500/20 flex items-center gap-1 cursor-pointer transition-colors"
                title="让 @Manager 招募新专家"
              >
                <Sparkles className="w-3 h-3" />
                <span>招募</span>
              </button>
              <button
                onClick={onOpenAddAgentModal}
                className="px-2.5 py-1 rounded-lg text-[11px] font-medium bg-[var(--bg-surface)] text-[var(--text-primary)] hover:bg-[var(--bg-surface-2)] border border-[var(--border-subtle)] flex items-center gap-0.5 cursor-pointer transition-colors"
                title="手动添加 Agent"
              >
                <Plus className="w-3 h-3" />
                <span>添加</span>
              </button>
            </div>
          </div>

          <div className="flex-1 min-h-0 overflow-y-auto p-3 space-y-2.5">
            {managerAgent && (
              <div
                onClick={() => {
                  onSelectAgent(managerAgent.agent_id);
                  onSelectWorkbenchTab('inspector');
                }}
                className={`p-2.5 rounded-xl border border-dashed cursor-pointer transition-all space-y-2 ${
                  inspectedAgent?.agent_id === managerAgent.agent_id
                    ? 'border-violet-500 bg-violet-500/10 shadow-xs'
                    : 'border-violet-500/35 bg-violet-500/[0.04] hover:bg-violet-500/[0.08]'
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 text-xs font-semibold text-violet-600 dark:text-violet-300 min-w-0">
                    {renderStatusDot(managerAgent.runtime_state)}
                    <span className="truncate">🎩 @Manager</span>
                  </div>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      onOpenManagerSettings();
                    }}
                    className="px-2 py-0.5 rounded-md text-[10.5px] bg-[var(--bg-main)] hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] border border-[var(--border-subtle)] flex items-center gap-1 shrink-0 cursor-pointer"
                  >
                    <Settings className="w-3 h-3" />
                    <span>设置</span>
                  </button>
                </div>
                <div className="text-[11px] text-[var(--text-muted)] font-mono-code flex items-center justify-between gap-2">
                  <span className="truncate">{managerAgent.model}</span>
                  <span className="shrink-0">
                    #{managerAgent.last_delivered_seq}/#{roomLastSeq}
                  </span>
                </div>
                {renderRosterTokenSummary(managerAgent.token_usage)}
              </div>
            )}

            {agents.map((a, idx) => {
              const isSelected = inspectedAgent?.agent_id === a.agent_id;
              const unread = Math.max(0, roomLastSeq - (a.last_delivered_seq || 0));
              const activity = agentActivities[a.agent_id] || '';
              const dispName = getAgentDisplayName(a);
              const activeBgCount = a.running_background_process_count || 0;
              const hasActiveActivation =
                a.runtime_state !== 'idle' || Boolean(a.active_activation_id);
              const hasActiveWork = hasActiveActivation || activeBgCount > 0;
              const lockedElsewhere =
                Boolean(a.is_locked) && a.active_room_id !== room?.room_id;
              const lockedHere =
                Boolean(a.is_locked) && a.active_room_id === room?.room_id;
              const countdown =
                a.is_locked && !hasActiveWork
                  ? formatLockCountdown(a.room_locked_until, nowMs)
                  : null;
              const joinedCount = a.joined_rooms?.length || 1;
              return (
                <div
                  key={a.agent_id}
                  onClick={() => {
                    onSelectAgent(a.agent_id);
                    onSelectWorkbenchTab('inspector');
                  }}
                  className={`p-2.5 rounded-xl border cursor-pointer transition-all space-y-2 ${
                    isSelected
                      ? 'bg-[var(--bg-main)] border-[var(--border-default)] shadow-xs'
                      : lockedElsewhere
                      ? 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] opacity-85 hover:opacity-100 hover:bg-[var(--bg-hover)]'
                      : 'bg-[var(--bg-main)] border-[var(--border-subtle)] hover:bg-[var(--bg-hover)]'
                  }`}
                >
                  <div className="flex items-center justify-between gap-1.5">
                    <div className="flex items-center gap-1.5 text-xs font-semibold text-[var(--text-primary)] min-w-0 flex-wrap">
                      {renderStatusDot(a.runtime_state, activeBgCount)}
                      <span className="truncate">
                        {a.avatar} @{dispName}
                      </span>
                      {idx === 0 && agents.length > 1 && (
                        <span className="px-1.5 py-0.2 rounded bg-blue-500/12 text-blue-600 dark:text-blue-400 text-[9.5px] font-medium inline-flex items-center gap-0.5 shrink-0">
                          <Crown className="w-2.5 h-2.5" />
                          主导
                        </span>
                      )}
                      {joinedCount > 1 && (
                        <span
                          className="px-1.5 py-0.2 rounded bg-violet-500/12 text-violet-600 dark:text-violet-300 text-[9.5px] font-medium shrink-0"
                          title={`该智能体共加入了 ${joinedCount} 个房间`}
                        >
                          跨{joinedCount}房
                        </span>
                      )}
                      {(a.active_schedule_count || 0) > 0 && (
                        <span
                          className="px-1.5 py-0.2 rounded bg-emerald-500/12 text-emerald-600 dark:text-emerald-400 text-[9.5px] font-mono-code inline-flex items-center gap-0.5 shrink-0"
                          title={`该 Agent 拥有 ${a.active_schedule_count} 个启用中的定时任务`}
                        >
                          ⏰{a.active_schedule_count}
                        </span>
                      )}
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      <span className="text-[10px] text-[var(--text-muted)]">
                        透视 →
                      </span>
                      <button
                        onClick={(e) => {
                          e.stopPropagation();
                          onRemoveAgent(a.agent_id);
                        }}
                        className="p-1 rounded-md text-[var(--text-muted)] hover:text-red-500 hover:bg-red-500/10 cursor-pointer transition-colors"
                        title={
                          joinedCount > 1
                            ? '从本房间移出（该智能体仍保留在其他已加入房间）'
                            : '从本房间移除（最后一个房间，将销毁该智能体及会话）'
                        }
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  </div>

                  {/* Lock / Free status bar */}
                  <div className="flex items-center justify-between gap-1.5 text-[10px]">
                    {lockedElsewhere ? (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-amber-500/12 text-amber-700 dark:text-amber-300 truncate">
                        <Lock className="w-2.5 h-2.5 shrink-0" />
                        <span className="truncate">
                          锁定于「{a.active_room_name || '其他房间'}」
                        </span>
                        {hasActiveActivation && <span className="font-mono-code">·执行中</span>}
                        {activeBgCount > 0 && (
                          <span className="font-mono-code">·后台{activeBgCount}</span>
                        )}
                        {countdown && <span className="font-mono-code">{countdown}</span>}
                      </span>
                    ) : lockedHere ? (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-blue-500/10 text-blue-600 dark:text-blue-300">
                        <Lock className="w-2.5 h-2.5 shrink-0" />
                        <span>本房锁定中</span>
                        {hasActiveActivation && <span className="font-mono-code">·执行中</span>}
                        {activeBgCount > 0 && (
                          <span className="font-mono-code">·后台{activeBgCount}</span>
                        )}
                        {countdown && <span className="font-mono-code">{countdown}</span>}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-emerald-500/12 text-emerald-600 dark:text-emerald-400">
                        <span>🕊️ Free</span>
                        {a.active_room_id && a.active_room_id !== room?.room_id && (
                          <span className="text-[var(--text-muted)]">
                            (位于「{a.active_room_name || '他房'}」)
                          </span>
                        )}
                      </span>
                    )}

                    <div className="flex items-center gap-1 shrink-0">
                      {(a.waiting_here_count || 0) > 0 && (
                        <span className="px-1.5 py-0.5 rounded bg-amber-500 text-black font-mono-code font-bold text-[9.5px]">
                          @{a.waiting_here_count}
                        </span>
                      )}
                      {a.is_locked && !hasActiveWork && onReleaseAgentLock ? (
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            onReleaseAgentLock(a.agent_id);
                          }}
                          title="手动释放锁定，进入 Free 状态"
                          className="px-1.5 py-0.5 rounded bg-amber-500/15 hover:bg-amber-500/25 text-amber-700 dark:text-amber-300 font-medium inline-flex items-center gap-0.5 cursor-pointer"
                        >
                          <Unlock className="w-2.5 h-2.5" />
                          <span>释放</span>
                        </button>
                      ) : (
                        !a.is_locked &&
                        onCreatePrivateRoom && (
                          <button
                            type="button"
                            disabled={
                              hasActiveWork ||
                              creatingPrivateRoomAgentId === a.agent_id
                            }
                            onClick={(e) => {
                              e.stopPropagation();
                              onCreatePrivateRoom(a.agent_id);
                            }}
                            title={
                              hasActiveWork
                                ? '该智能体当前仍有运行中任务或后台进程，请等待空闲后再建私聊房'
                                : '一键创建只有你和该 Free 智能体的 1v1 私聊房间'
                            }
                            className="px-1.5 py-0.5 rounded bg-violet-500/12 hover:bg-violet-500/22 border border-violet-500/30 text-violet-700 dark:text-violet-300 font-medium inline-flex items-center gap-0.5 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed transition-colors"
                          >
                            <MessageSquarePlus className="w-2.5 h-2.5" />
                            <span>
                              {creatingPrivateRoomAgentId === a.agent_id
                                ? '建房中'
                                : '私聊'}
                            </span>
                          </button>
                        )
                      )}
                    </div>
                  </div>

                  {a.role_title && (
                    <div className="text-[11px] text-[var(--text-secondary)] truncate">
                      {a.role_title}
                    </div>
                  )}

                  <div className="flex items-center justify-between gap-1.5 text-[10.5px] text-[var(--text-muted)]">
                    <span className="truncate font-mono-code text-[var(--text-secondary)]">
                      {a.model}
                    </span>
                    <span className="shrink-0 font-mono-code">
                      {a.runtime_state === 'thinking'
                        ? '🔵思考'
                        : a.runtime_state === 'waiting_permission'
                        ? '🟠待批'
                        : activeBgCount > 0
                        ? `⚙️后台(${activeBgCount})`
                        : '🟢空闲'}{' '}
                      · #{a.last_delivered_seq}/#{roomLastSeq}
                      {unread > 0 ? `(+${unread})` : ''}
                    </span>
                  </div>

                  {renderRosterTokenSummary(a.token_usage)}

                  {activity && (
                    <div className="text-[10.5px] text-blue-500 font-medium truncate">
                      {activity}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
  );
};
