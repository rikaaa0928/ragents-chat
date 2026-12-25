import React, { useCallback, useEffect, useRef } from 'react';
import {
  ChatPrincipal,
  ExtensionManifest,
  InspectorSnapshot,
  RoomDetailResponse,
  RoomListItem,
  RoomMessagesPageResponse,
  RoomAgent,
  UiContribution,
} from '../types';
import { ActiveModalType } from '../components/Modals';
import { AppSharedRefs } from './appHelpers';

interface UseAppBootstrapArgs {
  refs: AppSharedRefs;
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  pushApiError: (method: string, path: string, status: number | string, message: string) => void;
  onReconnectResyncRef: React.MutableRefObject<() => void>;
  activeModal: ActiveModalType;
  activeExtModal: UiContribution | null;
  applyManagerSettingsPayload: (data: any) => void;
  refreshAvailableModels: () => Promise<any>;
  refreshGlobalAgents: () => Promise<void>;
  subscribeRoomStream: (roomId: string) => void;
  subscribeGlobalStream: () => void;
  setExtManifest: React.Dispatch<React.SetStateAction<ExtensionManifest | null>>;
  setPrincipal: React.Dispatch<React.SetStateAction<ChatPrincipal | null>>;
  setActiveModal: React.Dispatch<React.SetStateAction<ActiveModalType>>;
  setRoomsList: React.Dispatch<React.SetStateAction<RoomListItem[]>>;
  setRoomsLoading: React.Dispatch<React.SetStateAction<boolean>>;
  setRoomDetailLoading: React.Dispatch<React.SetStateAction<boolean>>;
  setGlobalAgents: React.Dispatch<React.SetStateAction<RoomAgent[]>>;
  setCurrentRoomId: React.Dispatch<React.SetStateAction<string | null>>;
  setCurrentDetail: React.Dispatch<React.SetStateAction<RoomDetailResponse | null>>;
  setLoadingEarlierMessages: React.Dispatch<React.SetStateAction<boolean>>;
  loadingEarlierRef: React.MutableRefObject<boolean>;
  setSelectedMentions: React.Dispatch<React.SetStateAction<Set<string>>>;
  setLeadAutoPreselected: React.Dispatch<React.SetStateAction<boolean>>;
  setInspectedAgentId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectedSessionId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectorSnap: React.Dispatch<React.SetStateAction<InspectorSnapshot | null>>;
  setDeletingNodeId: React.Dispatch<React.SetStateAction<string | null>>;
}

export function useAppBootstrap({
  refs,
  apiFetch,
  pushApiError,
  onReconnectResyncRef,
  activeModal,
  activeExtModal,
  applyManagerSettingsPayload,
  refreshAvailableModels,
  refreshGlobalAgents,
  subscribeRoomStream,
  subscribeGlobalStream,
  setExtManifest,
  setPrincipal,
  setActiveModal,
  setRoomsList,
  setRoomsLoading,
  setRoomDetailLoading,
  setGlobalAgents,
  setCurrentRoomId,
  setCurrentDetail,
  setLoadingEarlierMessages,
  loadingEarlierRef,
  setSelectedMentions,
  setLeadAutoPreselected,
  setInspectedAgentId,
  setInspectedSessionId,
  setInspectorSnap,
  setDeletingNodeId,
}: UseAppBootstrapArgs) {
  const {
    globalEsRef,
    roomEsRef,
    inspectorEsRef,
    currentRoomIdRef,
    currentDetailRef,
    managerSettingsRef,
    authTokenRef,
    inspectedAgentIdRef,
    inspectedSessionIdRef,
  } = refs;

  const handleSelectRoom = useCallback(
    async (roomId: string, prefetchedDetail?: RoomDetailResponse | null) => {
      currentRoomIdRef.current = roomId;
      setCurrentRoomId(roomId);
      loadingEarlierRef.current = false;
      setLoadingEarlierMessages(false);
      if (inspectorEsRef.current) {
        inspectorEsRef.current.close();
        inspectorEsRef.current = null;
      }
      inspectedAgentIdRef.current = null;
      setInspectedAgentId(null);
      setInspectorSnap(null);

      let detail: RoomDetailResponse | null = prefetchedDetail || null;
      if (!detail) {
        setRoomDetailLoading(true);
        try {
          const limit = managerSettingsRef.current.default_room_page_size ?? 50;
          detail = await apiFetch(`/api/v1/rooms/${roomId}?limit=${limit}`);
        } finally {
          if (currentRoomIdRef.current === roomId) {
            setRoomDetailLoading(false);
          }
        }
      } else {
        setRoomDetailLoading(false);
      }
      if (!detail || currentRoomIdRef.current !== roomId) return;
      setCurrentDetail(detail);
      if (detail.agents.length > 0) {
        setSelectedMentions(new Set([detail.agents[0].name]));
        setLeadAutoPreselected(true);
      } else {
        setSelectedMentions(new Set());
        setLeadAutoPreselected(false);
      }
      subscribeRoomStream(roomId);
      if (detail.agents.length > 0) {
        const defaultAgentId = detail.agents[0].agent_id;
        inspectedAgentIdRef.current = defaultAgentId;
        inspectedSessionIdRef.current = null;
        setInspectedAgentId(defaultAgentId);
        setInspectedSessionId(null);
      }
    },
    [apiFetch, subscribeRoomStream]
  );

  const handleLoadEarlierMessages = useCallback(async () => {
    const detail = currentDetailRef.current;
    const roomId = currentRoomIdRef.current;
    if (!detail || !roomId || !detail.has_earlier_messages || loadingEarlierRef.current) {
      return;
    }
    const beforeSeq = detail.earliest_loaded_seq ?? detail.messages[0]?.msg_seq;
    if (!beforeSeq || beforeSeq <= 1) return;
    loadingEarlierRef.current = true;
    setLoadingEarlierMessages(true);
    try {
      const limit = managerSettingsRef.current.default_room_page_size ?? 50;
      const page: RoomMessagesPageResponse = await apiFetch(
        `/api/v1/rooms/${encodeURIComponent(roomId)}/messages?before_seq=${beforeSeq}&limit=${limit}`
      );
      if (currentRoomIdRef.current !== roomId) return;
      setCurrentDetail((prev) => {
        if (!prev || prev.room.room_id !== roomId) return prev;
        const seen = new Set(prev.messages.map((m) => m.msg_seq));
        const older = (page.messages || []).filter((m) => !seen.has(m.msg_seq));
        const merged = [...older, ...prev.messages].sort(
          (a, b) => a.msg_seq - b.msg_seq
        );
        return {
          ...prev,
          messages: merged,
          has_earlier_messages: page.has_earlier,
          earliest_loaded_seq:
            page.earliest_seq ?? merged[0]?.msg_seq ?? prev.earliest_loaded_seq,
          total_messages: page.total_messages ?? prev.total_messages,
        };
      });
    } finally {
      loadingEarlierRef.current = false;
      setLoadingEarlierMessages(false);
    }
  }, [apiFetch]);

  const refreshRooms = useCallback(async () => {
    setRoomsLoading(true);
    try {
      const savedRoomId = currentRoomIdRef.current;
      const limit = managerSettingsRef.current.default_room_page_size ?? 50;
      const listPromise: Promise<RoomListItem[]> = apiFetch('/api/v1/rooms');
      const agentsPromise = apiFetch('/api/v1/agents').catch(() => null);
      const savedDetailPromise: Promise<RoomDetailResponse | null> = savedRoomId
        ? apiFetch(`/api/v1/rooms/${savedRoomId}?limit=${limit}`).catch(() => null)
        : Promise.resolve(null);

      const [list, agentsRes, prefetchedSavedDetail] = await Promise.all([
        listPromise,
        agentsPromise,
        savedDetailPromise,
      ]);
      setRoomsList(list);
      if (Array.isArray(agentsRes)) {
        setGlobalAgents(agentsRes);
      }
      if (list.length > 0) {
        const targetId =
          savedRoomId && list.some((r) => r.room.room_id === savedRoomId)
            ? savedRoomId
            : list[0].room.room_id;
        const matchedPrefetch =
          targetId === savedRoomId ? prefetchedSavedDetail : null;
        await handleSelectRoom(targetId, matchedPrefetch);
      } else {
        setCurrentRoomId(null);
        setCurrentDetail(null);
        setRoomDetailLoading(false);
      }
    } finally {
      setRoomsLoading(false);
    }
  }, [apiFetch, handleSelectRoom]);

  useEffect(() => {
    onReconnectResyncRef.current = () => {
      void Promise.all([refreshAvailableModels(), refreshRooms()]);
    };
  }, [refreshAvailableModels, refreshRooms]);

  const handleDeleteNode = useCallback(
    async (nodeId: string) => {
      setDeletingNodeId(nodeId);
      try {
        await apiFetch(`/api/v1/nodes/${encodeURIComponent(nodeId)}`, {
          method: 'DELETE',
        });
        await refreshAvailableModels();
        await refreshRooms();
      } catch (_) {
        // error is already surfaced by apiFetch
      } finally {
        setDeletingNodeId(null);
      }
    },
    [apiFetch, refreshAvailableModels, refreshRooms]
  );

  useEffect(() => {
    (async () => {
      try {
        const savedTok = localStorage.getItem('ragents_chat_token') || authTokenRef.current;
        const savedRoomId = currentRoomIdRef.current;
        const baseHeaders: Record<string, string> = {};
        if (savedTok) {
          baseHeaders['Authorization'] = `Bearer ${savedTok}`;
        }

        const safeFetchJson = async (url: string) => {
          const r = await fetch(url, { headers: baseHeaders });
          if (!r.ok) return null;
          return r.json();
        };

        // When a local token exists, speculatively fire bootstrap APIs in parallel with auth/status
        // so cold page loads finish in 1 round-trip instead of 5 serial round-trips.
        const speculativeSettings = savedTok
          ? safeFetchJson('/api/v1/settings/manager').catch(() => null)
          : null;
        const speculativeRooms = savedTok
          ? safeFetchJson('/api/v1/rooms').catch(() => null)
          : null;
        const speculativeAgents = savedTok
          ? safeFetchJson('/api/v1/agents').catch(() => null)
          : null;
        const speculativeDetail =
          savedTok && savedRoomId
            ? safeFetchJson(
                `/api/v1/rooms/${encodeURIComponent(savedRoomId)}?limit=${
                  managerSettingsRef.current.default_room_page_size ?? 50
                }`
              ).catch(() => null)
            : null;

        const res = await fetch('/api/v1/auth/status', {
          headers: baseHeaders,
        });
        if (!res.ok) {
          const text = await res.text().catch(() => res.statusText);
          pushApiError('GET', '/api/v1/auth/status', res.status, text);
          setRoomsLoading(false);
          setRoomDetailLoading(false);
          return;
        }
        const st = await res.json();
        if (st.manifest) {
          setExtManifest(st.manifest);
        }
        if (st.principal) {
          setPrincipal(st.principal);
        }
        if (st.auth_required && !st.authenticated) {
          setRoomsLoading(false);
          setRoomDetailLoading(false);
          setActiveModal('auth');
          return;
        }

        if (savedTok && speculativeRooms) {
          const [settingsData, roomsData, agentsData, detailData] =
            await Promise.all([
              speculativeSettings,
              speculativeRooms,
              speculativeAgents,
              speculativeDetail,
            ]);
          if (settingsData) {
            applyManagerSettingsPayload(settingsData);
          } else {
            void refreshAvailableModels();
          }
          if (Array.isArray(roomsData)) {
            setRoomsList(roomsData);
            if (Array.isArray(agentsData)) {
              setGlobalAgents(agentsData);
            } else {
              void refreshGlobalAgents();
            }
            setRoomsLoading(false);
            if (roomsData.length > 0) {
              const targetId =
                savedRoomId &&
                roomsData.some((r: RoomListItem) => r.room.room_id === savedRoomId)
                  ? savedRoomId
                  : roomsData[0].room.room_id;
              const matchedDetail =
                targetId === savedRoomId ? detailData : null;
              await handleSelectRoom(targetId, matchedDetail);
            } else {
              setCurrentRoomId(null);
              setCurrentDetail(null);
              setRoomDetailLoading(false);
            }
          } else {
            await refreshRooms();
          }
        } else {
          await Promise.all([refreshAvailableModels(), refreshRooms()]);
        }
        subscribeGlobalStream();
      } catch (e: unknown) {
        console.error(e);
        setRoomsLoading(false);
        setRoomDetailLoading(false);
      }
    })();
    return () => {
      globalEsRef.current?.close();
      roomEsRef.current?.close();
      inspectorEsRef.current?.close();
    };
  }, []);

  // Periodically refresh cluster node status (Ready / NotReady, active runners, heartbeats)
  useEffect(() => {
    const timer = setInterval(() => {
      if (
        !activeModal &&
        !activeExtModal &&
        document.visibilityState !== 'hidden'
      ) {
        refreshAvailableModels();
      }
    }, 8000);
    return () => clearInterval(timer);
  }, [activeModal, activeExtModal, refreshAvailableModels]);

  return { handleSelectRoom, handleLoadEarlierMessages, refreshRooms, handleDeleteNode };
}
