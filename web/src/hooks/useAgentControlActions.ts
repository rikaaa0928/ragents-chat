import React, { useCallback } from 'react';
import { InspectorSnapshot, Room, RoomAgent, RoomDetailResponse, RoomListItem, RoomPromptMutationPayload, ScheduleDeliveryMode } from '../types';
import { AppSharedRefs, mergeGlobalAgentIntoRoom } from './appHelpers';

interface UseAgentControlActionsArgs {
  refs: AppSharedRefs;
  currentRoomId: string | null;
  currentDetail: RoomDetailResponse | null;
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  refreshAvailableModels: () => Promise<any>;
  refreshGlobalAgents: () => Promise<void>;
  refreshInspectorSnapshot: (agentId: string, sessionId?: string | null, resetBuffers?: boolean) => Promise<void>;
  refreshInspectorQueues: (agentId: string) => Promise<void>;
  refreshInspectorProcesses: (agentId: string, sessionId?: string | null) => Promise<void>;
  refreshPendingPool: (roomId?: string) => Promise<void>;
  setInspectorSnap: React.Dispatch<React.SetStateAction<InspectorSnapshot | null>>;
  setCurrentDetail: React.Dispatch<React.SetStateAction<RoomDetailResponse | null>>;
  setGlobalAgents: React.Dispatch<React.SetStateAction<RoomAgent[]>>;
  setRoomsList: React.Dispatch<React.SetStateAction<RoomListItem[]>>;
  setRestoredDraft: React.Dispatch<React.SetStateAction<{ text: string; seq: number } | null>>;
}

export function useAgentControlActions({
  refs,
  currentRoomId,
  currentDetail,
  apiFetch,
  refreshAvailableModels,
  refreshGlobalAgents,
  refreshInspectorSnapshot,
  refreshInspectorQueues,
  refreshInspectorProcesses,
  refreshPendingPool,
  setInspectorSnap,
  setCurrentDetail,
  setGlobalAgents,
  setRoomsList,
  setRestoredDraft,
}: UseAgentControlActionsArgs) {
  const {
    currentRoomIdRef,
    inspectorSnapRef,
    inspectedAgentIdRef,
    inspectedSessionIdRef,
  } = refs;

  const handleRemoveAgent = useCallback(
    async (agentId: string) => {
      const snap = inspectorSnapRef.current;
      const targetRoomId =
        (snap?.agent.agent_id === agentId ? snap.agent.room_id : null) ||
        currentRoomIdRef.current;
      if (!targetRoomId) return;
      await apiFetch(`/api/v1/rooms/${targetRoomId}/agents/${agentId}`, {
        method: 'DELETE',
      });
    },
    [apiFetch]
  );

  const handleUpdateAgentConfig = useCallback(
    async (agentId: string, patch: any) => {
      const updated = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}`,
        {
          method: 'PATCH',
          body: JSON.stringify(patch),
        }
      );
      setGlobalAgents((prev) =>
        prev.map((a) => (a.agent_id === agentId ? updated : a))
      );
      setInspectorSnap((prev) =>
        prev && prev.agent.agent_id === agentId ? { ...prev, agent: updated } : prev
      );
      setCurrentDetail((prev) => {
        if (!prev) return prev;
        if (prev.manager_agent?.agent_id === agentId) {
          return { ...prev, manager_agent: updated };
        }
        return {
          ...prev,
          agents: prev.agents.map((a) =>
            a.agent_id === agentId ? mergeGlobalAgentIntoRoom(prev.room.room_id, updated) : a
          ),
        };
      });
      if (inspectedAgentIdRef.current === agentId) {
        await refreshInspectorSnapshot(
          agentId,
          inspectedSessionIdRef.current,
          false
        );
      }
    },
    [apiFetch, refreshInspectorSnapshot]
  );

  const handleResolvePermission = useCallback(
    async (
      actId: string,
      reqId: string,
      decision: string,
      overridePath: string | null,
      message?: string | null
    ) => {
      const targetAgentId = inspectedAgentIdRef.current;
      if (!targetAgentId) return;
      const trimmedMessage =
        decision === 'deny' ? message?.trim() || null : null;
      await apiFetch(`/api/v1/agents/${targetAgentId}/approve`, {
        method: 'POST',
        body: JSON.stringify({
          activation_id: actId,
          request_id: reqId,
          decision,
          override_path: overridePath,
          ...(trimmedMessage ? { message: trimmedMessage } : {}),
        }),
      });
      await refreshInspectorSnapshot(targetAgentId, inspectedSessionIdRef.current);
    },
    [apiFetch, refreshInspectorSnapshot]
  );

  const handleCancelAgent = useCallback(
    async (agentId: string) => {
      await apiFetch(`/api/v1/agents/${agentId}/cancel`, { method: 'POST' });
    },
    [apiFetch]
  );

  const handleRevokePermissionRule = useCallback(
    async (agentId: string, rule: any, sessionId?: string) => {
      const updatedSummary = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/permissions/revoke`,
        {
          method: 'POST',
          body: JSON.stringify({
            scope: rule.scope,
            category: rule.category,
            list_kind: rule.list_kind,
            rule: rule.rule,
            session_id: sessionId || null,
          }),
        }
      );
      setInspectorSnap((prev) =>
        prev
          ? {
              ...prev,
              permission_summary: updatedSummary,
            }
          : prev
      );
    },
    [apiFetch]
  );

  const handleToggleSchedule = useCallback(
    async (agentId: string, scheduleId: string, enabled: boolean) => {
      const updated = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/schedules/${encodeURIComponent(scheduleId)}`,
        {
          method: 'PATCH',
          body: JSON.stringify({ enabled }),
        }
      );
      setInspectorSnap((prev) =>
        prev && prev.agent.agent_id === agentId
          ? {
              ...prev,
              schedules: (prev.schedules || []).map((s) =>
                s.schedule_id === scheduleId ? updated : s
              ),
            }
          : prev
      );
    },
    [apiFetch]
  );

  const handleUpdateScheduleDeliveryMode = useCallback(
    async (
      agentId: string,
      scheduleId: string,
      deliveryMode: ScheduleDeliveryMode
    ) => {
      const updated = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/schedules/${encodeURIComponent(scheduleId)}`,
        {
          method: 'PATCH',
          body: JSON.stringify({ delivery_mode: deliveryMode }),
        }
      );
      setInspectorSnap((prev) =>
        prev && prev.agent.agent_id === agentId
          ? {
              ...prev,
              schedules: (prev.schedules || []).map((s) =>
                s.schedule_id === scheduleId ? updated : s
              ),
            }
          : prev
      );
    },
    [apiFetch]
  );

  const handleRunScheduleNow = useCallback(
    async (agentId: string, scheduleId: string) => {
      const updated = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/schedules/${encodeURIComponent(scheduleId)}/run`,
        {
          method: 'POST',
        }
      );
      setInspectorSnap((prev) =>
        prev && prev.agent.agent_id === agentId
          ? {
              ...prev,
              schedules: (prev.schedules || []).map((s) =>
                s.schedule_id === scheduleId ? updated : s
              ),
            }
          : prev
      );
    },
    [apiFetch]
  );

  const handleDeleteSchedule = useCallback(
    async (agentId: string, scheduleId: string) => {
      const remaining = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/schedules/${encodeURIComponent(scheduleId)}`,
        {
          method: 'DELETE',
        }
      );
      setInspectorSnap((prev) =>
        prev && prev.agent.agent_id === agentId
          ? {
              ...prev,
              schedules: Array.isArray(remaining)
                ? remaining
                : (prev.schedules || []).filter(
                    (s) => s.schedule_id !== scheduleId
                  ),
            }
          : prev
      );
    },
    [apiFetch]
  );

  const handleWithdrawQueuedMessage = useCallback(
    async (agentId: string, queueId: number) => {
      const res = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/queue/${queueId}/withdraw`,
        { method: 'POST' }
      );
      if (res?.message_queues) {
        setInspectorSnap((prev) =>
          prev && prev.agent.agent_id === agentId
            ? { ...prev, message_queues: res.message_queues }
            : prev
        );
      }
      const removedSeq = res?.withdrawn_message?.msg_seq;
      if (typeof removedSeq === 'number') {
        setCurrentDetail((prev) =>
          prev
            ? {
                ...prev,
                messages: prev.messages.filter((m) => m.msg_seq !== removedSeq),
              }
            : prev
        );
      }
      if (
        res?.withdrawn_message?.sender_kind === 'human' &&
        res?.withdrawn_message?.content
      ) {
        setRestoredDraft({
          text: String(res.withdrawn_message.content),
          seq: Date.now(),
        });
      }
    },
    [apiFetch]
  );

  const handleStopBackgroundProcess = useCallback(
    async (
      agentId: string,
      processId: string,
      sessionId: string | null = null
    ) => {
      const q = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : '';
      const res = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/processes/${encodeURIComponent(
          processId
        )}/stop${q}`,
        { method: 'POST' }
      );
      if (res?.background_processes) {
        setInspectorSnap((prev) =>
          prev && prev.agent.agent_id === agentId
            ? { ...prev, background_processes: res.background_processes }
            : prev
        );
      } else {
        await refreshInspectorProcesses(agentId, sessionId);
      }
    },
    [apiFetch, refreshInspectorProcesses]
  );

  const handleWithdrawPendingPoolMessage = useCallback(
    async (msgSeq: number) => {
      if (!currentRoomId) return;
      const res = await apiFetch(
        `/api/v1/rooms/${encodeURIComponent(currentRoomId)}/pending-pool/${msgSeq}/withdraw`,
        { method: 'POST' }
      );
      setCurrentDetail((prev) =>
        prev && prev.room.room_id === currentRoomId
          ? {
              ...prev,
              messages: prev.messages.filter((m) => m.msg_seq !== msgSeq),
              pending_pool: res?.pending_pool || prev.pending_pool,
            }
          : prev
      );
      if (
        res?.withdrawn_message?.sender_kind === 'human' &&
        res?.withdrawn_message?.content
      ) {
        setRestoredDraft({
          text: String(res.withdrawn_message.content),
          seq: Date.now(),
        });
      }
    },
    [apiFetch, currentRoomId]
  );

  const handleUpdateRoomControls = async (patch: Partial<Room>) => {
    if (!currentRoomId || !currentDetail) return;
    const updated = await apiFetch(`/api/v1/rooms/${currentRoomId}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    });
    setCurrentDetail((prev) => (prev ? { ...prev, room: updated } : null));
  };

  const handleMutateRoomPrompts = useCallback(
    async (payload: RoomPromptMutationPayload): Promise<Room | null> => {
      if (!currentRoomId) return null;
      const updated: Room = await apiFetch(
        `/api/v1/rooms/${currentRoomId}/prompts`,
        {
          method: 'POST',
          body: JSON.stringify(payload),
        }
      );
      setCurrentDetail((prev) => (prev ? { ...prev, room: updated } : null));
      setRoomsList((list) =>
        list.map((r) =>
          r.room.room_id === updated.room_id ? { ...r, room: updated } : r
        )
      );
      return updated;
    },
    [apiFetch, currentRoomId]
  );

  const handleResumeRelay = async () => {
    if (!currentRoomId) return;
    const updated = await apiFetch(`/api/v1/rooms/${currentRoomId}/resume-relay`, {
      method: 'POST',
    });
    setCurrentDetail((prev) => (prev ? { ...prev, room: updated } : null));
  };

  return {
    handleRemoveAgent,
    handleUpdateAgentConfig,
    handleResolvePermission,
    handleCancelAgent,
    handleRevokePermissionRule,
    handleToggleSchedule,
    handleUpdateScheduleDeliveryMode,
    handleRunScheduleNow,
    handleDeleteSchedule,
    handleWithdrawQueuedMessage,
    handleStopBackgroundProcess,
    handleWithdrawPendingPoolMessage,
    handleUpdateRoomControls,
    handleMutateRoomPrompts,
    handleResumeRelay,
  };
}
