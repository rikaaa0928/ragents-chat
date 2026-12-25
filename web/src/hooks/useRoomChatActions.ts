import React, { useCallback } from 'react';
import { InspectorSnapshot, RoomAgent, RoomDetailResponse, RoomListItem } from '../types';
import { UploadedTempAttachment } from '../components/ChatArea';
import { ActiveModalType } from '../components/Modals';
import { LiveStreamBufferStore } from '../utils/liveStreamStore';
import { AppSharedRefs, isMobileViewport } from './appHelpers';

interface UseRoomChatActionsArgs {
  refs: AppSharedRefs;
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  pushApiError: (method: string, path: string, status: number | string, message: string) => void;
  liveStreamStore: LiveStreamBufferStore;
  authToken: string;
  refreshAvailableModels: () => Promise<any>;
  refreshInspectorSnapshot: (agentId: string, sessionId?: string | null, resetBuffers?: boolean) => Promise<void>;
  subscribeInspectorStream: (agentId: string, sessionId?: string | null) => void;
  refreshRooms: () => Promise<void>;
  handleSelectRoom: (roomId: string) => Promise<void>;
  refreshGlobalAgents: () => Promise<void>;
  subscribeRoomStream: (roomId: string) => void;
  loadingEarlierRef: React.MutableRefObject<boolean>;
  setCurrentRoomId: React.Dispatch<React.SetStateAction<string | null>>;
  setCurrentDetail: React.Dispatch<React.SetStateAction<RoomDetailResponse | null>>;
  setGlobalAgents: React.Dispatch<React.SetStateAction<RoomAgent[]>>;
  setInspectorSnap: React.Dispatch<React.SetStateAction<InspectorSnapshot | null>>;
  setLoadingEarlierMessages: React.Dispatch<React.SetStateAction<boolean>>;
  setRoomsList: React.Dispatch<React.SetStateAction<RoomListItem[]>>;
  setInspectedAgentId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectedSessionId: React.Dispatch<React.SetStateAction<string | null>>;
  setSidebarCollapsed: React.Dispatch<React.SetStateAction<boolean>>;
  setWorkbenchTab: React.Dispatch<React.SetStateAction<string>>;
  setWorkbenchOpen: React.Dispatch<React.SetStateAction<boolean>>;
  setLeadAutoPreselected: React.Dispatch<React.SetStateAction<boolean>>;
  setSelectedMentions: React.Dispatch<React.SetStateAction<Set<string>>>;
  setActiveModal: React.Dispatch<React.SetStateAction<ActiveModalType>>;
  setCreatingPrivateRoomAgentId: React.Dispatch<React.SetStateAction<string | null>>;
}

export function useRoomChatActions({
  refs,
  apiFetch,
  pushApiError,
  liveStreamStore,
  authToken,
  refreshAvailableModels,
  refreshInspectorSnapshot,
  subscribeInspectorStream,
  refreshRooms,
  handleSelectRoom,
  refreshGlobalAgents,
  subscribeRoomStream,
  loadingEarlierRef,
  setCurrentRoomId,
  setCurrentDetail,
  setGlobalAgents,
  setInspectorSnap,
  setLoadingEarlierMessages,
  setRoomsList,
  setInspectedAgentId,
  setInspectedSessionId,
  setSidebarCollapsed,
  setWorkbenchTab,
  setWorkbenchOpen,
  setLeadAutoPreselected,
  setSelectedMentions,
  setActiveModal,
  setCreatingPrivateRoomAgentId,
}: UseRoomChatActionsArgs) {
  const {
    currentRoomIdRef,
    currentDetailRef,
    selectedMentionsRef,
    leadAutoPreselectedRef,
    principalRef,
    inspectorEsRef,
    authTokenRef,
    inspectedAgentIdRef,
    inspectedSessionIdRef,
    inspectorColumnOpenRef,
    workbenchOpenRef,
    workbenchTabRef,
  } = refs;

  const handleInspectAgent = useCallback(
    async (
      agentId: string,
      sessionId?: string,
      autoOpenPane = true
    ) => {
      const nextSessionId = sessionId || null;
      const sameSelection =
        inspectedAgentIdRef.current === agentId &&
        inspectedSessionIdRef.current === nextSessionId &&
        inspectorColumnOpenRef.current ===
          (autoOpenPane ? true : inspectorColumnOpenRef.current);
      inspectedAgentIdRef.current = agentId;
      inspectedSessionIdRef.current = nextSessionId;
      setInspectedAgentId(agentId);
      setInspectedSessionId(nextSessionId);
      liveStreamStore.reset();
      if (autoOpenPane) {
        if (isMobileViewport()) {
          setSidebarCollapsed(true);
        }
        setWorkbenchTab('inspector');
        setWorkbenchOpen(true);
      }
      if (sameSelection && inspectorColumnOpenRef.current) {
        await refreshInspectorSnapshot(agentId, nextSessionId);
        subscribeInspectorStream(agentId, nextSessionId);
      }
    },
    [liveStreamStore, refreshInspectorSnapshot, subscribeInspectorStream]
  );

  const handleToggleMention = useCallback((name: string) => {
    const agents = currentDetailRef.current?.agents || [];
    const wasLeadAuto = leadAutoPreselectedRef.current;
    if (wasLeadAuto) {
      setLeadAutoPreselected(false);
    }
    setSelectedMentions((prev) => {
      const next = new Set(prev);
      if (wasLeadAuto && agents.length > 0 && name !== agents[0].name) {
        next.clear();
        next.add(name);
        return next;
      }
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  }, []);

  const handleSendMessage = useCallback(
    async (content: string, isRealtime: boolean) => {
      const detail = currentDetailRef.current;
      const roomId = currentRoomIdRef.current;
      if (!detail || !roomId) return;
      const lowerContent = content.toLowerCase();
      const hasInlineMention =
        content.includes('@') &&
        (['manager', ...detail.agents.map((a) => a.name.toLowerCase())].some(
          (name) => {
            const needle = `@${name}`;
            const idx = lowerContent.indexOf(needle);
            if (idx === -1) return false;
            const nextCh = content.slice(
              idx + needle.length,
              idx + needle.length + 1
            );
            return !nextCh || /[\s,，:：;；!?！？()（）\[\]{}<>]/.test(nextCh);
          }
        ) || content.trimStart().startsWith('@'));
      const mentions =
        leadAutoPreselectedRef.current && hasInlineMention
          ? []
          : Array.from(selectedMentionsRef.current);

      await apiFetch(`/api/v1/rooms/${roomId}/messages`, {
        method: 'POST',
        body: JSON.stringify({
          sender_name: principalRef.current?.display_name || 'Human',
          content,
          mentions,
          is_realtime: isRealtime,
        }),
      });
      if (detail.agents.length > 0) {
        setSelectedMentions(new Set([detail.agents[0].name]));
        setLeadAutoPreselected(true);
      }
    },
    [apiFetch]
  );

  const handleUploadTempFile = useCallback(
    async (file: File): Promise<UploadedTempAttachment> => {
      const roomId = currentRoomIdRef.current;
      if (!roomId) {
        throw new Error('请先选择聊天室');
      }
      const fname = file.name || `upload-${Date.now()}.bin`;
      const q = `?filename=${encodeURIComponent(fname)}&sub_dir=uploads&dedupe=1`;
      const headers: Record<string, string> = {
        'Content-Type': file.type || 'application/octet-stream',
      };
      if (authTokenRef.current) {
        headers['Authorization'] = `Bearer ${authTokenRef.current}`;
      }
      const res = await fetch(
        `/api/v1/ext/workspace_fs/rooms/${encodeURIComponent(roomId)}/upload-raw${q}`,
        {
          method: 'PUT',
          headers,
          body: file,
        }
      );
      if (!res.ok) {
        const errText = await res.text();
        pushApiError(
          'PUT',
          `/api/v1/ext/workspace_fs/rooms/${roomId}/upload-raw`,
          res.status,
          errText || `HTTP ${res.status}`
        );
        throw new Error(errText || `HTTP ${res.status}`);
      }
      const data = await res.json();
      window.dispatchEvent(
        new CustomEvent('ragents-workspace-fs-uploaded', {
          detail: { roomId, ...data },
        })
      );
      return data;
    },
    [pushApiError]
  );

  const handleRetryAgent = useCallback(
    async (agentId: string, dismissMsgSeq?: number) => {
      await apiFetch(`/api/v1/agents/${encodeURIComponent(agentId)}/retry`, {
        method: 'POST',
        body: JSON.stringify({ dismiss_msg_seq: dismissMsgSeq ?? null }),
      });
      if (dismissMsgSeq) {
        setCurrentDetail((prev) =>
          prev
            ? {
                ...prev,
                messages: prev.messages.filter(
                  (m) => m.msg_seq !== dismissMsgSeq
                ),
              }
            : prev
        );
      }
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

  const handleInspectAgentOpen = useCallback(
    (id: string) => handleInspectAgent(id, undefined, true),
    [handleInspectAgent]
  );

  const handleSelectInspectorAgent = useCallback(
    (id: string, sessId?: string) => handleInspectAgent(id, sessId, true),
    [handleInspectAgent]
  );

  const handleOpenRecruitModal = useCallback(() => setActiveModal('recruit'), []);

  const handleCloseWorkbench = useCallback(() => setWorkbenchOpen(false), []);
  const handleSelectWorkbenchTab = useCallback((tabId: string) => {
    if (isMobileViewport()) {
      setSidebarCollapsed(true);
    }
    setWorkbenchTab(tabId);
    setWorkbenchOpen(true);
  }, []);
  const handleToggleWorkbenchTab = useCallback((tabId: string) => {
    if (workbenchOpenRef.current && workbenchTabRef.current === tabId) {
      setWorkbenchOpen(false);
      return;
    }
    if (isMobileViewport()) {
      setSidebarCollapsed(true);
    }
    setWorkbenchTab(tabId);
    setWorkbenchOpen(true);
  }, []);

  const handleOpenAddAgentModal = useCallback(async () => {
    await Promise.all([refreshAvailableModels(), refreshGlobalAgents()]);
    setActiveModal('addAgent');
  }, [refreshAvailableModels, refreshGlobalAgents]);

  const handleSelectGlobalAgent = useCallback(
    (agentId: string) => {
      if (isMobileViewport()) {
        setSidebarCollapsed(true);
      }
      void handleInspectAgent(agentId, undefined, true);
    },
    [handleInspectAgent]
  );

  const handleReleaseAgentLock = useCallback(
    async (agentId: string) => {
      const updated: RoomAgent = await apiFetch(
        `/api/v1/agents/${encodeURIComponent(agentId)}/release-lock`,
        {
          method: 'POST',
          body: JSON.stringify({ cancel_active: false }),
        }
      );
      setGlobalAgents((prev) =>
        prev.map((a) => (a.agent_id === agentId ? updated : a))
      );
      if (inspectedAgentIdRef.current === agentId) {
        setInspectorSnap((prev) =>
          prev && prev.agent.agent_id === agentId ? { ...prev, agent: updated } : prev
        );
      }
      await refreshGlobalAgents();
    },
    [apiFetch, refreshGlobalAgents]
  );

  const handleCreatePrivateRoom = useCallback(
    async (agentId: string) => {
      setCreatingPrivateRoomAgentId(agentId);
      try {
        const detail: RoomDetailResponse = await apiFetch(
          `/api/v1/agents/${encodeURIComponent(agentId)}/private-room`,
          {
            method: 'POST',
            body: JSON.stringify({
              source_room_id: currentRoomIdRef.current || null,
            }),
          }
        );
        const newRoomId = detail.room.room_id;
        currentRoomIdRef.current = newRoomId;
        setCurrentRoomId(newRoomId);
        loadingEarlierRef.current = false;
        setLoadingEarlierMessages(false);
        if (inspectorEsRef.current) {
          inspectorEsRef.current.close();
          inspectorEsRef.current = null;
        }
        setCurrentDetail(detail);
        if (detail.agents.length > 0) {
          setSelectedMentions(new Set([detail.agents[0].name]));
          setLeadAutoPreselected(true);
          const defaultAgentId = detail.agents[0].agent_id;
          inspectedAgentIdRef.current = defaultAgentId;
          inspectedSessionIdRef.current = null;
          setInspectedAgentId(defaultAgentId);
          setInspectedSessionId(null);
        } else {
          setSelectedMentions(new Set());
          setLeadAutoPreselected(false);
          inspectedAgentIdRef.current = null;
          setInspectedAgentId(null);
        }
        setInspectorSnap(null);
        subscribeRoomStream(newRoomId);
        if (isMobileViewport()) {
          setSidebarCollapsed(true);
        }
        const list: RoomListItem[] = await apiFetch('/api/v1/rooms');
        setRoomsList(list);
        await refreshGlobalAgents();
      } finally {
        setCreatingPrivateRoomAgentId(null);
      }
    },
    [apiFetch, refreshGlobalAgents, subscribeRoomStream]
  );

  const handleOpenManagerSettings = useCallback(async () => {
    await refreshAvailableModels();
    setActiveModal('managerSettings');
  }, [refreshAvailableModels]);

  return {
    handleInspectAgent,
    handleToggleMention,
    handleSendMessage,
    handleUploadTempFile,
    handleRetryAgent,
    handleInspectAgentOpen,
    handleSelectInspectorAgent,
    handleOpenRecruitModal,
    handleCloseWorkbench,
    handleSelectWorkbenchTab,
    handleToggleWorkbenchTab,
    handleOpenAddAgentModal,
    handleSelectGlobalAgent,
    handleReleaseAgentLock,
    handleCreatePrivateRoom,
    handleOpenManagerSettings,
  };
}
