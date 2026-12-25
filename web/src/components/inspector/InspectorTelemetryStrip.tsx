import React, { useEffect, useMemo, useState } from 'react';
import { Check, ChevronDown, ChevronUp, Clock, Coins, Copy, Inbox, Layers, ListOrdered, OctagonX, RefreshCw, Square, Terminal, Trash2, Zap } from 'lucide-react';
import { BaseQueuedMessageEntry, InspectorSnapshot, ManagedProcessInfo, RoomAgent } from '../../types';
import { copyTextToClipboard } from '../../utils/clipboard';
import { formatCompactTokens, formatProcessDuration } from './formatters';

interface InspectorTelemetryStripProps {
  inspector: InspectorSnapshot | null;
  inspectedAgent: RoomAgent;
  inspectorColumnOpen: boolean;
  onWithdrawQueuedMessage: (agentId: string, queueId: number) => void;
  onRefreshProcesses?: (agentId: string, sessionId?: string | null) => Promise<void> | void;
  onStopBackgroundProcess?: (agentId: string, processId: string, sessionId?: string | null) => Promise<void> | void;
}

export const InspectorTelemetryStrip: React.FC<InspectorTelemetryStripProps> = ({
  inspector,
  inspectedAgent,
  inspectorColumnOpen,
  onWithdrawQueuedMessage,
  onRefreshProcesses,
  onStopBackgroundProcess,
}) => {
  const [telemetrySection, setTelemetrySection] = useState<null | 'tokens' | 'queues' | 'processes'>(null);
  const [queueTab, setQueueTab] = useState<'all' | 'realtime' | 'pending'>('all');
  const [refreshingBgProcesses, setRefreshingBgProcesses] = useState(false);
  const [stoppingProcessIds, setStoppingProcessIds] = useState<Record<string, boolean>>({});
  const [bgSnapshotAtMs, setBgSnapshotAtMs] = useState<number>(() => Date.now());
  const [bgTickNowMs, setBgTickNowMs] = useState<number>(() => Date.now());
  const [copiedBlockId, setCopiedBlockId] = useState<string | null>(null);

  const realtimeQueue: BaseQueuedMessageEntry[] = inspector?.message_queues?.realtime_messages || [];
  const pendingQueue: BaseQueuedMessageEntry[] = inspector?.message_queues?.pending_messages || [];
  const rtQueuedCount = realtimeQueue.length;
  const pdQueuedCount = pendingQueue.length;
  const bgProcessInfo = inspector?.background_processes || null;
  const runningBgProcesses: ManagedProcessInfo[] = useMemo(() => {
    const list = bgProcessInfo?.processes || [];
    return list.filter((p) => p.phase === 'running').sort((a, b) => String(b.started_at || '').localeCompare(String(a.started_at || '')));
  }, [bgProcessInfo]);
  const runningBgCount = runningBgProcesses.length;

  useEffect(() => { const now = Date.now(); setBgSnapshotAtMs(now); setBgTickNowMs(now); }, [bgProcessInfo]);
  useEffect(() => {
    if (!inspectorColumnOpen || runningBgCount === 0) return;
    const timer = window.setInterval(() => setBgTickNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [inspectorColumnOpen, runningBgCount]);
  useEffect(() => { if (rtQueuedCount + pdQueuedCount > 0) setTelemetrySection('queues'); }, [rtQueuedCount, pdQueuedCount]);

                const u = inspectedAgent.token_usage || {
                  current_context_tokens: 0,
                  last_usage: null,
                  total_usage: {
                    input_tokens: 0,
                    output_tokens: 0,
                    total_tokens: 0,
                    cached_tokens: 0,
                    reasoning_tokens: 0,
                  },
                  turn_count: 0,
                };
                const last = u.last_usage;
                const tot = u.total_usage;
                const filteredQueueEntries =
                  queueTab === 'realtime'
                    ? realtimeQueue
                    : queueTab === 'pending'
                    ? pendingQueue
                    : [...realtimeQueue, ...pendingQueue].sort(
                        (a, b) => a.id - b.id
                      );
                const totalQueued = rtQueuedCount + pdQueuedCount;

                return (
                  <div className="border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] shrink-0 text-[11px]">
                    {/* 1-Line Collapsible Summary Chips */}
                    <div className="px-3 py-1.5 flex items-center flex-wrap gap-1.5">
                      <button
                        type="button"
                        onClick={() =>
                          setTelemetrySection((prev) =>
                            prev === 'tokens' ? null : 'tokens'
                          )
                        }
                        className={`px-2 py-1 rounded-lg border text-[10.5px] font-mono-code flex items-center gap-1 shrink-0 cursor-pointer transition-colors ${
                          telemetrySection === 'tokens'
                            ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                            : 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                        title={`当前上下文 ${formatCompactTokens(u.current_context_tokens)} · ${u.turn_count}轮 · 累计总计 ${formatCompactTokens(tot.total_tokens)}（点击展开 Token 明细）`}
                      >
                        <Layers className="w-3 h-3 text-emerald-500 shrink-0" />
                        <span>
                          Ctx{' '}
                          <strong className="text-emerald-600 dark:text-emerald-400">
                            {formatCompactTokens(u.current_context_tokens)}
                          </strong>
                          {' · '}
                          {u.turn_count}轮
                        </span>
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          setTelemetrySection((prev) =>
                            prev === 'queues' ? null : 'queues'
                          )
                        }
                        className={`px-2 py-1 rounded-lg border text-[10.5px] flex items-center gap-1 shrink-0 cursor-pointer transition-colors ${
                          telemetrySection === 'queues'
                            ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                            : totalQueued > 0
                            ? 'bg-amber-500/12 border-amber-500/40 text-amber-700 dark:text-amber-300 animate-pulse'
                            : 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                        title={`实时排队 ${rtQueuedCount} · 阻塞排队 ${pdQueuedCount}（点击展开底层 ragent-base 队列）`}
                      >
                        {rtQueuedCount > 0 ? (
                          <Zap className="w-3 h-3 text-amber-500 shrink-0" />
                        ) : (
                          <Clock className="w-3 h-3 text-blue-500 shrink-0" />
                        )}
                        <span>
                          {totalQueued > 0
                            ? `队列 ${totalQueued} (实${rtQueuedCount}·阻${pdQueuedCount})`
                            : '队列 0'}
                        </span>
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          setTelemetrySection((prev) =>
                            prev === 'processes' ? null : 'processes'
                          )
                        }
                        className={`px-2 py-1 rounded-lg border text-[10.5px] flex items-center gap-1 shrink-0 cursor-pointer transition-colors ${
                          telemetrySection === 'processes'
                            ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                            : runningBgCount > 0
                            ? 'bg-emerald-500/12 border-emerald-500/40 text-emerald-700 dark:text-emerald-300'
                            : 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                        title="点击展开/收起当前会话后台进程列表 (ProcessManager)"
                      >
                        <Terminal
                          className={`w-3 h-3 shrink-0 ${
                            runningBgCount > 0
                              ? 'text-emerald-500 animate-pulse'
                              : 'text-[var(--text-muted)]'
                          }`}
                        />
                        <span>
                          {runningBgCount > 0 ? `进程 ${runningBgCount} 运行` : '进程 0'}
                        </span>
                      </button>
                    </div>

                    {/* Expanded Telemetry Detail: Tokens */}
                    {telemetrySection === 'tokens' && (
                      <div className="px-3 pb-2.5">
                        <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code space-y-1 text-[10.5px]">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <span className="text-[var(--text-secondary)]">
                              当前上下文 Token:{' '}
                              <strong className="text-emerald-600 dark:text-emerald-400 text-[11.5px]">
                                {(u.current_context_tokens || 0).toLocaleString()}
                              </strong>
                            </span>
                            <span className="text-[var(--text-muted)]">
                              已完成调用:{' '}
                              <strong className="text-[var(--text-primary)]">
                                {u.turn_count}
                              </strong>{' '}
                              轮 · 累计总计:{' '}
                              <strong className="text-[var(--text-primary)]">
                                {(tot.total_tokens || 0).toLocaleString()}
                              </strong>
                            </span>
                          </div>

                          <div className="grid grid-cols-1 gap-0.5 pt-1 border-t border-[var(--border-subtle)] text-[10px]">
                            <div className="flex flex-wrap items-center justify-between gap-1">
                              <span className="text-[var(--text-muted)]">最近单次:</span>
                              {last ? (
                                <span className="text-[var(--text-secondary)]">
                                  请求{' '}
                                  <strong className="text-[var(--text-primary)]">
                                    {last.input_tokens.toLocaleString()}
                                  </strong>
                                  <span className="text-cyan-600 dark:text-cyan-400">
                                    {' '}
                                    (缓存 {last.cached_tokens.toLocaleString()})
                                  </span>
                                  {' · '}响应{' '}
                                  <strong className="text-[var(--text-primary)]">
                                    {last.output_tokens.toLocaleString()}
                                  </strong>
                                  <span className="text-violet-600 dark:text-violet-400">
                                    {' '}
                                    (思考 {last.reasoning_tokens.toLocaleString()})
                                  </span>
                                  {' · '}合{' '}
                                  <strong className="text-[var(--text-primary)]">
                                    {last.total_tokens.toLocaleString()}
                                  </strong>
                                </span>
                              ) : (
                                <span className="text-[var(--text-muted)]">暂无记录</span>
                              )}
                            </div>

                            <div className="flex flex-wrap items-center justify-between gap-1">
                              <span className="text-[var(--text-muted)]">累计总计:</span>
                              <span className="text-[var(--text-secondary)]">
                                请求{' '}
                                <strong className="text-[var(--text-primary)]">
                                  {tot.input_tokens.toLocaleString()}
                                </strong>
                                <span className="text-cyan-600 dark:text-cyan-400">
                                  {' '}
                                  (缓存 {tot.cached_tokens.toLocaleString()})
                                </span>
                                {' · '}响应{' '}
                                <strong className="text-[var(--text-primary)]">
                                  {tot.output_tokens.toLocaleString()}
                                </strong>
                                <span className="text-violet-600 dark:text-violet-400">
                                  {' '}
                                  (思考 {tot.reasoning_tokens.toLocaleString()})
                                </span>
                                {' · '}总{' '}
                                <strong className="text-[var(--text-primary)]">
                                  {tot.total_tokens.toLocaleString()}
                                </strong>
                              </span>
                            </div>
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Expanded Telemetry Detail: ragent-base Queues */}
                    {telemetrySection === 'queues' && (
                      <div className="px-3 pb-2.5">
                        <div className="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] overflow-hidden">
                          <div className="px-2.5 py-1.5 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2">
                            <span className="font-semibold text-[var(--text-primary)] text-[11px]">
                              底层会话队列 (ragent-base)
                            </span>
                            <div className="flex items-center gap-1">
                              {(
                                [
                                  { key: 'all', label: `全部 (${totalQueued})` },
                                  { key: 'realtime', label: `实时 (${rtQueuedCount})` },
                                  { key: 'pending', label: `阻塞 (${pdQueuedCount})` },
                                ] as const
                              ).map((t) => (
                                <button
                                  key={t.key}
                                  type="button"
                                  onClick={() => setQueueTab(t.key)}
                                  className={`px-1.5 py-0.5 rounded text-[10px] cursor-pointer ${
                                    queueTab === t.key
                                      ? 'bg-[var(--bg-active)] text-[var(--text-primary)] font-semibold'
                                      : 'text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                                  }`}
                                >
                                  {t.label}
                                </button>
                              ))}
                            </div>
                          </div>

                          <div className="px-2.5 py-2 max-h-[160px] overflow-y-auto space-y-1">
                            {filteredQueueEntries.length === 0 ? (
                              <div className="py-2 text-center text-[10.5px] text-[var(--text-muted)]">
                                当前底层
                                {queueTab === 'realtime'
                                  ? '实时'
                                  : queueTab === 'pending'
                                  ? '阻塞'
                                  : ''}
                                队列为空
                              </div>
                            ) : (
                              filteredQueueEntries.map((entry) => {
                                const disabledSpeak =
                                  entry.tool_policy?.disabled_tools?.includes(
                                    'chatroom_speak'
                                  );
                                const enabledSpeak =
                                  entry.tool_policy?.enabled_tools?.includes(
                                    'chatroom_speak'
                                  );
                                const tsShort = entry.created_at
                                  ? new Date(entry.created_at).toLocaleTimeString([], {
                                      hour12: false,
                                      hour: '2-digit',
                                      minute: '2-digit',
                                      second: '2-digit',
                                    })
                                  : '';
                                return (
                                  <div
                                    key={`${entry.queue_kind}-${entry.id}`}
                                    className={`p-1.5 rounded-lg border text-[10.5px] space-y-0.5 ${
                                      entry.queue_kind === 'realtime'
                                        ? 'bg-amber-500/10 border-amber-500/40'
                                        : 'bg-blue-500/8 border-blue-500/35'
                                    }`}
                                  >
                                    <div className="flex items-center justify-between gap-1.5">
                                      <div className="flex items-center gap-1 min-w-0 flex-wrap">
                                        <span className="font-mono-code font-semibold text-[var(--text-muted)] text-[9.5px]">
                                          Q#{entry.id}
                                        </span>
                                        {entry.msg_seqs.length > 0 && (
                                          <span className="font-mono-code font-semibold text-[var(--text-primary)]">
                                            {entry.msg_seqs.map((s) => `#${s}`).join(',')}
                                          </span>
                                        )}
                                        <span className="font-medium text-[var(--text-secondary)] truncate">
                                          {entry.sender_label}
                                        </span>
                                        {entry.queue_kind === 'realtime' ? (
                                          <span className="inline-flex items-center gap-0.5 px-1 py-0.1 rounded bg-amber-500/15 text-amber-600 dark:text-amber-400 text-[9.5px] font-medium">
                                            <Zap className="w-2.5 h-2.5" />
                                            实时
                                          </span>
                                        ) : (
                                          <span className="inline-flex items-center gap-0.5 px-1 py-0.1 rounded bg-blue-500/15 text-blue-600 dark:text-blue-300 text-[9.5px] font-medium">
                                            <Clock className="w-2.5 h-2.5" />
                                            阻塞
                                          </span>
                                        )}
                                        {disabledSpeak && (
                                          <span className="px-1 py-0 rounded bg-zinc-500/15 text-zinc-600 dark:text-zinc-300 text-[9.5px]">
                                            🔇 禁言只读
                                          </span>
                                        )}
                                        {enabledSpeak && !disabledSpeak && (
                                          <span className="px-1 py-0 rounded bg-emerald-500/15 text-emerald-600 dark:text-emerald-300 text-[9.5px]">
                                            🔊 允许发言
                                          </span>
                                        )}
                                        {tsShort && (
                                          <span className="font-mono-code text-[9.5px] text-[var(--text-muted)]">
                                            {tsShort}
                                          </span>
                                        )}
                                      </div>

                                      <div className="flex items-center gap-1 shrink-0">
                                        <span
                                          className={`inline-flex items-center gap-1 px-1.5 py-0.2 rounded-full text-[9.5px] font-semibold ${
                                            entry.queue_kind === 'realtime'
                                              ? 'bg-amber-500 text-black'
                                              : 'bg-blue-600 text-white'
                                          }`}
                                        >
                                          <span className="w-1.5 h-1.5 rounded-full bg-current animate-ping" />
                                          <span>{entry.status_label}</span>
                                        </span>
                                        <button
                                          type="button"
                                          onClick={(e) => {
                                            e.stopPropagation();
                                            onWithdrawQueuedMessage(
                                              inspectedAgent.agent_id,
                                              entry.id
                                            );
                                          }}
                                          title="从底层会话队列中撤回此未消费条目"
                                          className="px-1.5 py-0.2 rounded text-[9.5px] font-semibold bg-red-600/90 hover:bg-red-500 text-white cursor-pointer transition-colors"
                                        >
                                          撤回
                                        </button>
                                      </div>
                                    </div>

                                    <div className="text-[11px] text-[var(--text-primary)] break-words line-clamp-2 font-sans">
                                      {entry.preview}
                                    </div>
                                  </div>
                                );
                              })
                            )}
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Expanded Telemetry Detail: Background Processes */}
                    {telemetrySection === 'processes' && (
                      <div className="px-3 pb-2.5">
                        <div className="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] overflow-hidden">
                          <div className="px-2.5 py-1.5 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2">
                            <div className="flex items-center gap-1.5 min-w-0">
                              <span className="font-semibold text-[var(--text-primary)] text-[11px]">
                                运行中后台进程 ({runningBgCount})
                              </span>
                              {bgProcessInfo && !bgProcessInfo.node_online && (
                                <span className="px-1.5 py-0 rounded-full text-[9.5px] font-medium bg-amber-500/15 text-amber-600 dark:text-amber-400 border border-amber-500/35">
                                  节点离线
                                </span>
                              )}
                            </div>
                            {onRefreshProcesses && (
                              <button
                                type="button"
                                disabled={refreshingBgProcesses}
                                onClick={async () => {
                                  setRefreshingBgProcesses(true);
                                  try {
                                    await onRefreshProcesses(
                                      inspectedAgent.agent_id,
                                      inspector?.selected_session_id || null
                                    );
                                  } finally {
                                    setRefreshingBgProcesses(false);
                                  }
                                }}
                                className="p-1 rounded text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer disabled:opacity-50"
                                title="刷新后台进程状态"
                              >
                                <RefreshCw
                                  className={`w-3 h-3 ${
                                    refreshingBgProcesses ? 'animate-spin' : ''
                                  }`}
                                />
                              </button>
                            )}
                          </div>

                          <div className="px-2.5 py-2 max-h-[220px] overflow-y-auto space-y-1.5">
                            {bgProcessInfo?.error && (
                              <div className="px-2 py-1 rounded bg-red-500/10 border border-red-500/30 text-[10.5px] text-red-600 dark:text-red-400">
                                {bgProcessInfo.error}
                              </div>
                            )}
                            {runningBgProcesses.length === 0 ? (
                              <div className="py-2 text-center text-[10.5px] text-[var(--text-muted)]">
                                {bgProcessInfo && !bgProcessInfo.node_online
                                  ? '节点离线，无法获取实时后台进程列表'
                                  : '当前会话暂无运行中的后台进程'}
                              </div>
                            ) : (
                              runningBgProcesses.map((proc) => {
                                const isStopping = Boolean(
                                  stoppingProcessIds[proc.process_id]
                                );
                                const displayDurationMs = Math.max(
                                  0,
                                  (proc.duration_ms || 0) +
                                    Math.max(0, bgTickNowMs - bgSnapshotAtMs)
                                );
                                const startedShort = proc.started_at
                                  ? new Date(proc.started_at).toLocaleTimeString([], {
                                      hour12: false,
                                      hour: '2-digit',
                                      minute: '2-digit',
                                      second: '2-digit',
                                    })
                                  : '';
                                const copyKey = `bgproc:${proc.process_id}`;

                                return (
                                  <div
                                    key={proc.process_id}
                                    className="p-2 rounded-lg border text-[10.5px] space-y-1 bg-emerald-500/8 border-emerald-500/35"
                                  >
                                    <div className="flex items-center justify-between gap-1.5">
                                      <div className="flex items-center gap-1 flex-wrap min-w-0">
                                        <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded-full text-[9.5px] font-semibold border bg-emerald-500/15 text-emerald-600 dark:text-emerald-400 border-emerald-500/35">
                                          <span className="w-1.5 h-1.5 rounded-full bg-emerald-500 animate-ping" />
                                          <span>运行中</span>
                                        </span>
                                        <span
                                          className={`px-1.5 py-0.2 rounded text-[9.5px] font-medium ${
                                            proc.lifecycle === 'session'
                                              ? 'bg-blue-500/15 text-blue-600 dark:text-blue-400'
                                              : 'bg-amber-500/15 text-amber-600 dark:text-amber-400'
                                          }`}
                                          title={
                                            proc.lifecycle === 'session'
                                              ? 'Session 生命周期：跨回合持续运行'
                                              : 'Activation 生命周期：本轮结束后自动清理'
                                          }
                                        >
                                          {proc.lifecycle === 'session'
                                            ? 'Session'
                                            : 'Activation'}
                                        </span>
                                        {proc.pid != null && (
                                          <span className="font-mono-code text-[10px] text-[var(--text-muted)]">
                                            PID {proc.pid}
                                          </span>
                                        )}
                                        {startedShort && (
                                          <span className="font-mono-code text-[10px] text-[var(--text-muted)]">
                                            {startedShort}
                                          </span>
                                        )}
                                      </div>

                                      <div className="flex items-center gap-1.5 shrink-0">
                                        <span
                                          className="font-mono-code tabular-nums text-[10.5px] font-semibold text-[var(--text-primary)]"
                                          title={`ID: ${proc.process_id}`}
                                        >
                                          ⏱ {formatProcessDuration(displayDurationMs)}
                                        </span>
                                        {onStopBackgroundProcess && (
                                          <button
                                            type="button"
                                            disabled={isStopping}
                                            onClick={async (e) => {
                                              e.stopPropagation();
                                              setStoppingProcessIds((prev) => ({
                                                ...prev,
                                                [proc.process_id]: true,
                                              }));
                                              try {
                                                await onStopBackgroundProcess(
                                                  inspectedAgent.agent_id,
                                                  proc.process_id,
                                                  inspector?.selected_session_id || null
                                                );
                                              } finally {
                                                setStoppingProcessIds((prev) => {
                                                  const next = { ...prev };
                                                  delete next[proc.process_id];
                                                  return next;
                                                });
                                              }
                                            }}
                                            title={`手动停止后台进程 ${proc.process_id}`}
                                            className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-red-600/90 hover:bg-red-500 text-white cursor-pointer disabled:opacity-50 transition-colors"
                                          >
                                            <OctagonX className="w-2.5 h-2.5" />
                                            <span>{isStopping ? '停止中...' : '停止'}</span>
                                          </button>
                                        )}
                                      </div>
                                    </div>

                                    <div className="flex items-start justify-between gap-1.5 bg-[var(--bg-main)]/80 border border-[var(--border-subtle)] rounded px-1.5 py-1">
                                      <code className="font-mono-code text-[10.5px] text-[var(--text-primary)] break-all leading-snug flex-1">
                                        {proc.command}
                                      </code>
                                      <button
                                        type="button"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          void copyTextToClipboard(proc.command).then(
                                            () => {
                                              setCopiedBlockId(copyKey);
                                              window.setTimeout(() => {
                                                setCopiedBlockId((cur) =>
                                                  cur === copyKey ? null : cur
                                                );
                                              }, 1500);
                                            }
                                          );
                                        }}
                                        className="p-0.5 rounded text-[var(--text-muted)] hover:text-[var(--text-primary)] cursor-pointer shrink-0"
                                        title={`复制命令 (${proc.process_id})`}
                                      >
                                        {copiedBlockId === copyKey ? (
                                          <Check className="w-3 h-3 text-emerald-500" />
                                        ) : (
                                          <Copy className="w-3 h-3" />
                                        )}
                                      </button>
                                    </div>
                                  </div>
                                );
                              })
                            )}
                          </div>
                        </div>
                      </div>
                    )}
                  </div>
                );

};
