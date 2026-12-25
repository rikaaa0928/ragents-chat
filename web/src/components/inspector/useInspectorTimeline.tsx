import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { RotateCcw, ShieldAlert, X } from 'lucide-react';
import { ContextItem, InspectorSnapshot, RoomAgent } from '../../types';
import { copyTextToClipboard } from '../../utils/clipboard';
import { useStickyAutoScroll } from '../../hooks/useStickyAutoScroll';

interface UseInspectorTimelineArgs {
  inspectorColumnOpen: boolean;
  workbenchOpen: boolean;
  workbenchTab: string;
  inspector: InspectorSnapshot | null;
  agents: RoomAgent[];
  onRetryAgent?: (agentId: string) => void;
}

export function useInspectorTimeline({
  inspectorColumnOpen,
  workbenchOpen,
  workbenchTab,
  inspector,
  agents,
  onRetryAgent,
}: UseInspectorTimelineArgs) {
  const [collapseMode, setCollapseMode] = useState<'default' | 'collapsed' | 'expanded'>('default');
  const [manualCollapseOverrides, setManualCollapseOverrides] = useState<Record<string, boolean>>({});
  const [logFilter, setLogFilter] = useState<'all' | 'thought' | 'tool' | 'context'>('all');
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [copiedBlockId, setCopiedBlockId] = useState<string | null>(null);
  const [rawBlockIds, setRawBlockIds] = useState<Record<string, boolean>>({});
  const [dismissedAlertIds, setDismissedAlertIds] = useState<Set<string>>(() => {
    try {
      const raw = localStorage.getItem('ragents_dismissed_inspector_alerts');
      if (raw) { const arr = JSON.parse(raw); if (Array.isArray(arr)) return new Set(arr.map(String)); }
    } catch (_) {}
    return new Set();
  });

  const dismissInspectorAlert = (alertKey: string) => {
    setDismissedAlertIds((prev) => {
      const next = new Set(prev); next.add(alertKey);
      try { localStorage.setItem('ragents_dismissed_inspector_alerts', JSON.stringify(Array.from(next).slice(-500))); } catch (_) {}
      return next;
    });
  };

  const inspectedAgent = inspector?.agent || null;
  const items: ContextItem[] = inspector?.context?.effective_items || [];
  const serverTimestamps = inspector?.item_timestamps || [];
  const localBatches = inspector?.context?.local_batches || [];

  const inspectorResetKey = `${inspectedAgent?.agent_id || ''}:${inspector?.selected_session_id || ''}`;
  const {
    containerRef: logScrollRef,
    contentRef: logContentRef,
    pinnedRef: logPinnedToBottomRef,
    isPinned: logPinnedToBottom,
    scrollToBottom: scrollLogToBottom,
    scrollContainerProps: logScrollContainerProps,
  } = useStickyAutoScroll({
    repinThresholdPx: 12,
    resetKey: inspectorResetKey,
    enabled: inspectorColumnOpen && Boolean(inspectedAgent),
  });

  const mentionSignature = agents
    .map((a) => `${a.agent_id}\0${a.name}\0${a.role_title}\0${a.model}`)
    .join('\n');
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const stableMentionAgents = useMemo(() => agents, [mentionSignature]);

  const itemTimestampMap = useMemo(() => {
    const byId = new Map<string, string>();
    const byCallKey = new Map<string, string>();
    const positionalTimes: string[] = [];

    for (const b of localBatches) {
      const ts = b.created_at || '';
      for (const bItem of b.items || []) {
        positionalTimes.push(ts);
        if (bItem.id && ts && !byId.has(bItem.id)) {
          byId.set(bItem.id, ts);
        }
        if (bItem.call_id && ts) {
          const prefix =
            bItem.type === 'function_call_output' ? 'fco:' : 'fc:';
          const key = `${prefix}${bItem.call_id}`;
          if (!byCallKey.has(key)) {
            byCallKey.set(key, ts);
          }
        }
      }
    }

    for (const env of inspector?.events || []) {
      const ts = env.created_at || env.timestamp || '';
      if (!ts) continue;
      for (const evItem of env.event?.items || []) {
        if (evItem.id && !byId.has(evItem.id)) {
          byId.set(evItem.id, ts);
        }
        if (evItem.call_id) {
          const prefix =
            evItem.type === 'function_call_output' ? 'fco:' : 'fc:';
          const key = `${prefix}${evItem.call_id}`;
          if (!byCallKey.has(key)) {
            byCallKey.set(key, ts);
          }
        }
      }
    }

    const sessionChainEntry = (inspectedAgent?.session_chain || []).find(
      (c) => c.working_session_id === inspector?.selected_session_id
    );
    const sessionCreatedAt = sessionChainEntry?.created_at || '';
    const offset = Math.max(0, items.length - positionalTimes.length);

    return items.map((it, idx) => {
      if (it.created_at) return it.created_at;
      if (serverTimestamps[idx]) return serverTimestamps[idx];
      if (it.id && byId.has(it.id)) return byId.get(it.id)!;
      if (it.call_id) {
        const prefix = it.type === 'function_call_output' ? 'fco:' : 'fc:';
        const key = `${prefix}${it.call_id}`;
        if (byCallKey.has(key)) return byCallKey.get(key)!;
      }
      if (idx >= offset && positionalTimes[idx - offset]) {
        return positionalTimes[idx - offset];
      }
      if (idx === 0 && sessionCreatedAt) {
        return sessionCreatedAt;
      }
      return '';
    });
  }, [
    items,
    serverTimestamps,
    localBatches,
    inspector?.events,
    inspectedAgent?.session_chain,
    inspector?.selected_session_id,
  ]);

  const getAlertKey = (env: {
    event_id?: string;
    event_seq?: number;
    created_at?: string;
  }) =>
    String(
      env.event_id ||
        `${inspector?.selected_session_id || 'sess'}-${env.event_seq ?? ''}-${env.created_at ?? ''}`
    );

  const alertsByItemIndex = useMemo(() => {
    const map = new Map<
      number,
      NonNullable<InspectorSnapshot['events']>[number][]
    >();
    const allEvents = inspector?.events || [];
    if (allEvents.length === 0) return map;

    let totalEventItems = 0;
    for (const env of allEvents) {
      const evItems = env.event?.items;
      if (Array.isArray(evItems)) {
        totalEventItems += evItems.length;
      }
    }
    const baseOffset = Math.max(0, items.length - totalEventItems);

    let seenEventItems = 0;
    let lastAnchorId: string | null = null;
    let lastAnchorCallId: string | null = null;

    for (const env of allEvents) {
      const ev = env.event;
      if (!ev) continue;
      const evType = ev.type || ev.kind;

      if (typeof ev.call_id === 'string' && ev.call_id) {
        lastAnchorCallId = ev.call_id;
      }

      if (Array.isArray(ev.items)) {
        for (const rawIt of ev.items) {
          seenEventItems += 1;
          if (rawIt && typeof rawIt === 'object') {
            const it = rawIt as { id?: unknown; call_id?: unknown };
            if (typeof it.id === 'string' && it.id) {
              lastAnchorId = it.id;
            }
            if (typeof it.call_id === 'string' && it.call_id) {
              lastAnchorCallId = it.call_id;
            }
          }
        }
      }

      if (evType === 'activation_interrupted' || evType === 'activation_failed') {
        const alertKey = getAlertKey(env);
        if (dismissedAlertIds.has(alertKey)) {
          continue;
        }

        let targetIdx = -1;
        if (lastAnchorCallId) {
          for (let i = items.length - 1; i >= 0; i--) {
            if (items[i].call_id === lastAnchorCallId) {
              targetIdx = i;
              break;
            }
          }
        }
        if (targetIdx === -1 && lastAnchorId) {
          for (let i = items.length - 1; i >= 0; i--) {
            if (items[i].id === lastAnchorId) {
              targetIdx = i;
              break;
            }
          }
        }
        if (targetIdx === -1 && items.length > 0) {
          targetIdx =
            seenEventItems > 0
              ? Math.min(items.length - 1, Math.max(0, baseOffset + seenEventItems - 1))
              : items.length - 1;
        }

        const list = map.get(targetIdx) || [];
        list.push(env);
        map.set(targetIdx, list);
      }
    }

    return map;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [items, inspector?.events, inspector?.selected_session_id, dismissedAlertIds]);

  const latestFailedOrInterruptedEvent = (() => {
    const allEvents = inspector?.events || [];
    for (let i = allEvents.length - 1; i >= 0; i--) {
      const env = allEvents[i];
      const evType = env.event?.type || env.event?.kind;
      if (
        evType === 'activation_failed' ||
        evType === 'activation_interrupted'
      ) {
        return env;
      }
      if (
        evType === 'activation_completed' ||
        evType === 'activation_started' ||
        evType === 'activation_cancelled'
      ) {
        return null;
      }
    }
    return null;
  })();

  const renderInlineAlertCard = (
    env: NonNullable<InspectorSnapshot['events']>[number],
    fallbackIdx: number
  ) => {
    const t = env.event?.type || env.event?.kind;
    const isInt = t === 'activation_interrupted';
    const detail = String(
      (isInt ? env.event?.reason : env.event?.error) || ''
    );
    const timeStr = env.created_at
      ? new Date(env.created_at).toLocaleString()
      : '';
    const alertKey = getAlertKey(env);

    return (
      <div
        key={`inline-alert-${alertKey}-${fallbackIdx}`}
        className={`rounded-xl border p-2.5 space-y-1 text-[11px] ${
          isInt
            ? 'border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300'
            : 'border-rose-500/40 bg-rose-500/10 text-rose-700 dark:text-rose-300'
        }`}
      >
        <div className="flex items-center justify-between gap-2 font-semibold">
          <span className="flex items-center gap-1.5 min-w-0">
            <ShieldAlert className="w-3.5 h-3.5 shrink-0" />
            <span className="truncate">
              {isInt
                ? '⚠️ 任务中断 (Activation Interrupted)'
                : '❌ 任务报错 (Activation Failed)'}
            </span>
          </span>
          <div className="flex items-center gap-1.5 shrink-0">
            <span className="text-[10px] font-mono-code opacity-80">
              {timeStr}
            </span>
            {onRetryAgent && inspectedAgent && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  dismissInspectorAlert(alertKey);
                  onRetryAgent(inspectedAgent.agent_id);
                }}
                title="直接重试该中断/失败的回合（无需重新输入）"
                className="px-2 py-0.5 rounded-md bg-amber-500 hover:bg-amber-400 text-black font-semibold text-[10px] inline-flex items-center gap-1 cursor-pointer transition-colors"
              >
                <RotateCcw className="w-2.5 h-2.5 stroke-[2.5]" />
                <span>重试</span>
              </button>
            )}
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                dismissInspectorAlert(alertKey);
              }}
              title="关闭并不再展示此通知"
              className="w-5 h-5 rounded-md flex items-center justify-center hover:bg-black/10 dark:hover:bg-white/10 cursor-pointer transition-colors"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
        <div className="font-mono-code text-[10.5px] break-words">
          {detail}
        </div>
      </div>
    );
  };

  useEffect(() => {
    setManualCollapseOverrides({});
  }, [inspectedAgent?.agent_id, inspector?.selected_session_id]);

  useEffect(() => {
    if (logPinnedToBottomRef.current) {
      scrollLogToBottom();
    }
  }, [items.length, inspectorColumnOpen, logPinnedToBottomRef, scrollLogToBottom]);

  const anyCountdownActive =
    workbenchOpen &&
    (workbenchTab === 'inspector' || workbenchTab === 'roster') &&
    (Boolean(inspectedAgent?.is_locked && inspectedAgent?.room_locked_until) ||
      agents.some((a) => Boolean(a.is_locked && a.room_locked_until)));

  useEffect(() => {
    if (!anyCountdownActive) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [anyCountdownActive]);

  const toggleBlockCollapse = useCallback((id: string, currentlyCollapsed: boolean) => {
    if (typeof window !== 'undefined' && window.getSelection()?.toString()) {
      return;
    }
    setManualCollapseOverrides((prev) => ({
      ...prev,
      [id]: !currentlyCollapsed,
    }));
  }, []);

  const handleToggleRawBlock = useCallback((id: string) => {
    setRawBlockIds((prev) => ({
      ...prev,
      [id]: !prev[id],
    }));
  }, []);

  const handleCopyBlock = useCallback((id: string, text: string) => {
    copyTextToClipboard(text).then((ok) => {
      if (!ok) return;
      setCopiedBlockId(id);
      window.setTimeout(() => {
        setCopiedBlockId((cur) => (cur === id ? null : cur));
      }, 1500);
    });
  }, []);

  const handleSelectCollapseMode = (mode: 'default' | 'collapsed' | 'expanded') => {
    setCollapseMode(mode);
    setManualCollapseOverrides({});
  };

  return {
    inspectedAgent,
    items,
    collapseMode,
    manualCollapseOverrides,
    logFilter,
    setLogFilter,
    nowMs,
    copiedBlockId,
    rawBlockIds,
    logScrollRef,
    logContentRef,
    logPinnedToBottom,
    scrollLogToBottom,
    logScrollContainerProps,
    stableMentionAgents,
    itemTimestampMap,
    alertsByItemIndex,
    latestFailedOrInterruptedEvent,
    getAlertKey,
    dismissInspectorAlert,
    renderInlineAlertCard,
    toggleBlockCollapse,
    handleToggleRawBlock,
    handleCopyBlock,
    handleSelectCollapseMode,
  };
}
