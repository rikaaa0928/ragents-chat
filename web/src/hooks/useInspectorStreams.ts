import React, { useCallback, useEffect } from 'react';
import {
  AgentMessageQueueSnapshot,
  InspectorSnapshot,
  RoomDetailResponse,
  RoomPendingPoolResponse,
} from '../types';
import { LiveStreamBufferStore } from '../utils/liveStreamStore';
import { AppSharedRefs, mergeInspectorSnapshot } from './appHelpers';

interface UseInspectorStreamsArgs {
  refs: AppSharedRefs;
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  liveStreamStore: LiveStreamBufferStore;
  inspectorColumnOpen: boolean;
  inspectedAgentId: string | null;
  inspectedSessionId: string | null;
  setInspectedAgentId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectedSessionId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectorSnap: React.Dispatch<React.SetStateAction<InspectorSnapshot | null>>;
  setCurrentDetail: React.Dispatch<React.SetStateAction<RoomDetailResponse | null>>;
}

export function useInspectorStreams({
  refs,
  apiFetch,
  liveStreamStore,
  inspectorColumnOpen,
  inspectedAgentId,
  inspectedSessionId,
  setInspectedAgentId,
  setInspectedSessionId,
  setInspectorSnap,
  setCurrentDetail,
}: UseInspectorStreamsArgs) {
  const {
    inspectorEsRef,
    inspectorAbortRef,
    inspectorRefreshTimerRef,
    pendingPoolRefreshTimerRef,
    currentRoomIdRef,
    inspectorSnapRef,
    inspectedAgentIdRef,
    inspectedSessionIdRef,
    inspectorColumnOpenRef,
  } = refs;

  const refreshInspectorSnapshot = useCallback(
    async (
      agentId: string,
      sessionId: string | null = null,
      resetBuffers = true
    ) => {
      if (inspectorRefreshTimerRef.current !== null) {
        window.clearTimeout(inspectorRefreshTimerRef.current);
        inspectorRefreshTimerRef.current = null;
      }
      if (inspectorAbortRef.current) {
        inspectorAbortRef.current.abort();
      }
      const abortCtrl = new AbortController();
      inspectorAbortRef.current = abortCtrl;

      const q = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : '';
      let snap: any;
      try {
        snap = await apiFetch(`/api/v1/agents/${agentId}/inspector${q}`, {
          signal: abortCtrl.signal,
        });
      } catch (err: unknown) {
        if (abortCtrl.signal.aborted) {
          return;
        }
        throw err;
      } finally {
        if (inspectorAbortRef.current === abortCtrl) {
          inspectorAbortRef.current = null;
        }
      }
      // Guard against stale out-of-order responses from another agent selection
      if (
        inspectedAgentIdRef.current &&
        snap?.agent?.agent_id &&
        snap.agent.agent_id !== inspectedAgentIdRef.current
      ) {
        return;
      }
      const normalized: InspectorSnapshot = {
        agent: snap.agent,
        selected_session_id: snap.selected_session_id,
        session: snap.session || null,
        can_edit_prompt: Boolean(snap.can_edit_prompt),
        pending_permissions: snap.pending_permissions || [],
        context: {
          effective_items: snap.context?.effective_items || [],
          local_batches: snap.context?.local_batches || [],
        },
        item_timestamps: snap.item_timestamps || [],
        events: snap.events || [],
        message_queues: snap.message_queues || {
          realtime_messages: [],
          pending_messages: [],
        },
        permission_summary: snap.permission_summary || {
          defaults: {},
          rules: [],
        },
        schedules: snap.schedules || [],
        background_processes: snap.background_processes || undefined,
      };
      inspectedAgentIdRef.current = snap.agent.agent_id;
      inspectedSessionIdRef.current = sessionId;
      setInspectedAgentId(snap.agent.agent_id);
      setInspectedSessionId(sessionId);
      setInspectorSnap((prev) => mergeInspectorSnapshot(prev, normalized));
      if (resetBuffers) {
        liveStreamStore.reset();
      }
    },
    [apiFetch, liveStreamStore]
  );

  const refreshInspectorQueues = useCallback(
    async (agentId: string) => {
      if (!inspectorColumnOpenRef.current) return;
      if (inspectedAgentIdRef.current !== agentId) return;
      try {
        const queues: AgentMessageQueueSnapshot = await apiFetch(
          `/api/v1/agents/${encodeURIComponent(agentId)}/queues`
        );
        setInspectorSnap((prev) =>
          prev && prev.agent.agent_id === agentId
            ? { ...prev, message_queues: queues }
            : prev
        );
      } catch {
        // Ignore transient fetch errors during SSE refresh
      }
    },
    [apiFetch]
  );

  const refreshInspectorProcesses = useCallback(
    async (agentId: string, sessionId: string | null = null) => {
      if (!inspectorColumnOpenRef.current) return;
      if (inspectedAgentIdRef.current !== agentId) return;
      try {
        const q = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : '';
        const procs = await apiFetch(
          `/api/v1/agents/${encodeURIComponent(agentId)}/processes${q}`
        );
        setInspectorSnap((prev) =>
          prev && prev.agent.agent_id === agentId
            ? { ...prev, background_processes: procs }
            : prev
        );
      } catch {
        // Ignore transient fetch errors during SSE refresh
      }
    },
    [apiFetch]
  );

  const refreshPendingPool = useCallback(
    async (roomIdOverride?: string) => {
      const targetRoomId = roomIdOverride || currentRoomIdRef.current;
      if (!targetRoomId) return;
      try {
        const pool: RoomPendingPoolResponse = await apiFetch(
          `/api/v1/rooms/${encodeURIComponent(targetRoomId)}/pending-pool`
        );
        if (currentRoomIdRef.current !== targetRoomId) return;
        setCurrentDetail((prev) =>
          prev && prev.room.room_id === targetRoomId
            ? { ...prev, pending_pool: pool }
            : prev
        );
      } catch {
        // Ignore transient pending-pool fetch errors
      }
    },
    [apiFetch]
  );

  const schedulePendingPoolRefresh = useCallback(
    (roomId: string, delayMs = 120) => {
      if (pendingPoolRefreshTimerRef.current !== null) {
        window.clearTimeout(pendingPoolRefreshTimerRef.current);
      }
      pendingPoolRefreshTimerRef.current = window.setTimeout(() => {
        pendingPoolRefreshTimerRef.current = null;
        if (currentRoomIdRef.current !== roomId) return;
        void refreshPendingPool(roomId);
      }, delayMs);
    },
    [refreshPendingPool]
  );

  const scheduleInspectorRefresh = useCallback(
    (
      agentId: string,
      sessionId: string | null = null,
      delayMs = 160
    ) => {
      if (inspectorRefreshTimerRef.current !== null) {
        window.clearTimeout(inspectorRefreshTimerRef.current);
      }
      inspectorRefreshTimerRef.current = window.setTimeout(() => {
        inspectorRefreshTimerRef.current = null;
        if (!inspectorColumnOpenRef.current) return;
        if (inspectedAgentIdRef.current !== agentId) return;
        refreshInspectorSnapshot(agentId, sessionId, false).catch(() => {});
      }, delayMs);
    },
    [refreshInspectorSnapshot]
  );

  const subscribeInspectorStream = useCallback(
    (agentId: string, sessionId: string | null = null) => {
      if (inspectorEsRef.current) {
        inspectorEsRef.current.close();
      }
      const q = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : '';
      const es = new EventSource(`/api/v1/agents/${agentId}/inspector/stream${q}`);
      inspectorEsRef.current = es;

      const appendContextItems = (
        items: InspectorSnapshot['context']['effective_items'],
        ts?: string
      ) => {
        if (!items || items.length === 0) return;
        const stamp = ts || new Date().toISOString();
        setInspectorSnap((prev) => {
          if (!prev) return prev;
          const existing = prev.context?.effective_items || [];
          const existingIds = new Set(
            existing.map((it) => it.id).filter(Boolean)
          );
          const filtered = items
            .filter((it) => !it.id || !existingIds.has(it.id))
            .map((it) => (it.created_at ? it : { ...it, created_at: stamp }));
          if (filtered.length === 0) return prev;
          return {
            ...prev,
            context: {
              ...prev.context,
              effective_items: [...existing, ...filtered],
            },
          };
        });
      };

      es.onmessage = (e) => {
        try {
          const env = JSON.parse(e.data);
          const ev = env.event;
          if (!ev) return;
          const evType = ev.type || ev.kind;

          if (evType === 'model_reasoning_delta') {
            liveStreamStore.appendReasoning(ev.delta || '');
          } else if (evType === 'model_text_delta') {
            liveStreamStore.appendText(ev.delta || '');
          } else if (evType === 'activation_submitted') {
            if (ev.items && ev.items.length > 0) {
              appendContextItems(ev.items, env.created_at);
            }
            if (inspectorColumnOpenRef.current) {
              scheduleInspectorRefresh(agentId, sessionId, 160);
            }
          } else if (
            evType === 'activation_started' ||
            evType === 'realtime_messages_drained' ||
            evType === 'session_queue_updated'
          ) {
            if (inspectorColumnOpenRef.current) {
              void refreshInspectorQueues(agentId);
              if (evType !== 'session_queue_updated') {
                scheduleInspectorRefresh(agentId, sessionId, 160);
              }
            }
          } else if (evType === 'turn_started') {
            liveStreamStore.reset();
          } else if (evType === 'turn_completed') {
            liveStreamStore.reset();
            if (ev.items && ev.items.length > 0) {
              appendContextItems(ev.items, env.created_at);
            }
          } else if (evType === 'tool_call_finished') {
            if (ev.items && ev.items.length > 0) {
              appendContextItems(ev.items, env.created_at);
            }
          } else if (
            evType === 'background_process_started' ||
            evType === 'background_process_exited'
          ) {
            if (inspectorColumnOpenRef.current) {
              void refreshInspectorProcesses(agentId, sessionId);
            }
          } else if (
            evType === 'session_compacted' ||
            evType === 'permission_requested' ||
            evType === 'permission_resolved' ||
            evType === 'activation_completed' ||
            evType === 'activation_failed' ||
            evType === 'activation_interrupted' ||
            evType === 'activation_cancelled'
          ) {
            if (inspectorColumnOpenRef.current) {
              refreshInspectorSnapshot(
                agentId,
                sessionId,
                evType !== 'permission_requested' &&
                  evType !== 'permission_resolved'
              );
            }
          }
        } catch (err) {
          console.error(err);
        }
      };
    },
    [
      liveStreamStore,
      refreshInspectorProcesses,
      refreshInspectorQueues,
      refreshInspectorSnapshot,
      scheduleInspectorRefresh,
    ]
  );

  // Manage Inspector snapshot & SSE stream lazily based on whether the Inspector column is open
  useEffect(() => {
    if (!inspectorColumnOpen || !inspectedAgentId) {
      if (inspectorEsRef.current) {
        inspectorEsRef.current.close();
        inspectorEsRef.current = null;
      }
      if (inspectorAbortRef.current) {
        inspectorAbortRef.current.abort();
        inspectorAbortRef.current = null;
      }
      if (inspectorRefreshTimerRef.current !== null) {
        window.clearTimeout(inspectorRefreshTimerRef.current);
        inspectorRefreshTimerRef.current = null;
      }
      return;
    }
    refreshInspectorSnapshot(inspectedAgentId, inspectedSessionId);
    subscribeInspectorStream(inspectedAgentId, inspectedSessionId);
  }, [
    inspectorColumnOpen,
    inspectedAgentId,
    inspectedSessionId,
    refreshInspectorSnapshot,
    subscribeInspectorStream,
  ]);

  return {
    refreshInspectorSnapshot,
    refreshInspectorQueues,
    refreshInspectorProcesses,
    refreshPendingPool,
    schedulePendingPoolRefresh,
    scheduleInspectorRefresh,
    subscribeInspectorStream,
  };
}
