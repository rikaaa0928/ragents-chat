import React, { useEffect, useRef } from 'react';
import { Eye, MessageSquareMore, Repeat, Users } from 'lucide-react';
import { FlowLogEntry, Room } from '../../types';

interface InspectorFlowTabProps {
  room: Room | null;
  flowLogs: FlowLogEntry[];
  flowColumnOpen: boolean;
}

export const InspectorFlowTab: React.FC<InspectorFlowTabProps> = ({
  room,
  flowLogs,
  flowColumnOpen,
}) => {
  const flowScrollRef = useRef<HTMLDivElement | null>(null);
  const prevFlowOpenRef = useRef(false);
  const latestFlow = flowLogs.length > 0 ? flowLogs[flowLogs.length - 1] : null;

  useEffect(() => {
    const justOpened = flowColumnOpen && !prevFlowOpenRef.current;
    prevFlowOpenRef.current = flowColumnOpen;
    const el = flowScrollRef.current;
    if (!flowColumnOpen || !el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (justOpened || distanceFromBottom <= 40) el.scrollTop = el.scrollHeight;
  }, [flowLogs.length, flowColumnOpen]);

  return (
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-[var(--bg-sidebar)]">
          {room && (
            <div className="p-3 border-b border-[var(--border-subtle)] space-y-2 text-[11px] shrink-0">
              <div className="grid grid-cols-2 gap-1.5">
                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <Eye className="w-3 h-3 text-emerald-500" />
                    <span>空闲窥屏</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    {room.peek_enabled
                      ? `${room.peek_idle_mode === 'per_agent' ? '单体' : '全局'} ${room.peek_idle_secs}s · ≥${room.peek_msg_interval}条`
                      : `已关闭 (上文≤${room.non_peek_context_limit}条)`}
                  </div>
                </div>

                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <MessageSquareMore className="w-3 h-3 text-violet-500" />
                    <span>主动插话</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    {room.peek_enabled && room.interject_enabled
                      ? `插话率 ${100 - room.mute_probability}%`
                      : '仅只读窥屏'}
                  </div>
                </div>

                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <Repeat className="w-3 h-3 text-blue-500" />
                    <span>连续接力</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    {room.consecutive_agent_msgs} /{' '}
                    {room.max_agent_relay_depth > 0 ? room.max_agent_relay_depth : '∞'}{' '}
                    轮
                  </div>
                </div>

                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <Users className="w-3 h-3 text-[var(--text-muted)]" />
                    <span>房间消息</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    #{room.last_msg_seq}
                  </div>
                </div>
              </div>

              {latestFlow && (
                <div className="p-2 rounded-lg bg-violet-500/10 border border-violet-500/25 text-violet-600 dark:text-violet-300 font-medium leading-snug">
                  最新: {latestFlow.status}
                </div>
              )}
            </div>
          )}

          <div
            ref={flowScrollRef}
            className="flex-1 min-h-0 overflow-y-auto p-3 font-mono-code text-[11px] leading-relaxed space-y-2"
          >
            {flowLogs.length === 0 ? (
              <div className="py-12 text-center text-[var(--text-muted)] font-sans text-xs">
                暂无调度/窥屏轨迹记录
              </div>
            ) : (
              flowLogs.map((entry, idx) => {
                const timeStr = entry.timestamp
                  ? new Date(entry.timestamp).toLocaleTimeString([], {
                      hour: '2-digit',
                      minute: '2-digit',
                      second: '2-digit',
                    })
                  : '';
                return (
                  <div
                    key={idx}
                    className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[var(--text-secondary)] break-words"
                  >
                    <div className="text-[10px] text-[var(--text-muted)] mb-0.5">
                      [{timeStr}]
                    </div>
                    <div>{entry.status}</div>
                  </div>
                );
              })
            )}
          </div>
        </div>
  );
};
