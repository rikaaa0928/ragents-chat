import React, { useState, useEffect, useRef, useCallback } from 'react';
import {
  Room,
  RoomAgent,
  RoomListItem,
  RoomDetailResponse,
  RoomMessagesPageResponse,
  RoomPromptMutationPayload,
  RoomPendingPoolResponse,
  AgentMessageQueueSnapshot,
  ScheduleDeliveryMode,
  InspectorSnapshot,
  ManagerSettings,
  ClusterNode,
  ClusterModelsResponse,
  CreateRoomPreset,
  SendShortcutMode,
  ChatPrincipal,
  ExtensionManifest,
  UiContribution,
} from './types';
import { Sidebar } from './components/Sidebar';
import { TopHeader } from './components/TopHeader';
import { ChatArea, UploadedTempAttachment } from './components/ChatArea';
import { RightInspectorPane } from './components/RightInspectorPane';
import { Modals, ActiveModalType } from './components/Modals';
import { ExtensionSlotHost } from './components/ExtensionSlotHost';
import { LiveStreamBufferStore } from './utils/liveStreamStore';
import { isManagerAgent } from './utils/agentDisplay';
import { X } from 'lucide-react';

function mergeGlobalAgentIntoRoom(
  roomId: string,
  globalAg: RoomAgent
): RoomAgent {
  const badge = (globalAg.joined_rooms || []).find((jr) => jr.room_id === roomId);
  return {
    ...globalAg,
    room_id: roomId,
    last_delivered_seq: badge ? badge.last_delivered_seq : globalAg.last_delivered_seq,
    waiting_here_count: badge ? badge.waiting_mention_count : globalAg.waiting_here_count,
    is_locked_here: Boolean(globalAg.is_locked && globalAg.active_room_id === roomId),
  };
}

function reuseUnchangedArrayElements<T>(prev: T[], next: T[]): T[] {
  if (prev.length === next.length && JSON.stringify(prev) === JSON.stringify(next)) {
    return prev;
  }
  return next.map((item, idx) => {
    const prevItem = prev[idx];
    if (prevItem !== undefined && JSON.stringify(prevItem) === JSON.stringify(item)) {
      return prevItem;
    }
    return item;
  });
}

function mergeInspectorSnapshot(
  prev: InspectorSnapshot | null,
  next: InspectorSnapshot
): InspectorSnapshot {
  if (!prev || prev.selected_session_id !== next.selected_session_id) {
    return next;
  }
  const prevItems = prev.context?.effective_items || [];
  const nextItems = next.context?.effective_items || [];
  const mergedItems = reuseUnchangedArrayElements(prevItems, nextItems);

  const prevTimestamps = prev.item_timestamps || [];
  const nextTimestamps = next.item_timestamps || [];
  const mergedTimestamps = reuseUnchangedArrayElements(prevTimestamps, nextTimestamps);

  const prevEvents = prev.events || [];
  const nextEvents = next.events || [];
  const mergedEvents = reuseUnchangedArrayElements(prevEvents, nextEvents);

  const sameAgent = JSON.stringify(prev.agent) === JSON.stringify(next.agent);
  const sameQueues =
    JSON.stringify(prev.message_queues) === JSON.stringify(next.message_queues);
  const samePerms =
    JSON.stringify(prev.pending_permissions) === JSON.stringify(next.pending_permissions);
  const samePermSummary =
    JSON.stringify(prev.permission_summary) === JSON.stringify(next.permission_summary);
  const sameSchedules =
    JSON.stringify(prev.schedules) === JSON.stringify(next.schedules);
  const sameSession =
    JSON.stringify(prev.session) === JSON.stringify(next.session);
  const sameBatches =
    JSON.stringify(prev.context?.local_batches) ===
    JSON.stringify(next.context?.local_batches);
  const sameBgProcesses =
    JSON.stringify(prev.background_processes) ===
    JSON.stringify(next.background_processes);

  return {
    ...next,
    agent: sameAgent ? prev.agent : next.agent,
    session: sameSession ? prev.session : next.session,
    pending_permissions: samePerms ? prev.pending_permissions : next.pending_permissions,
    context: {
      effective_items: mergedItems,
      local_batches: sameBatches
        ? prev.context?.local_batches
        : next.context?.local_batches,
    },
    item_timestamps: mergedTimestamps,
    events: mergedEvents,
    message_queues: sameQueues ? prev.message_queues : next.message_queues,
    permission_summary: samePermSummary
      ? prev.permission_summary
      : next.permission_summary,
    schedules: sameSchedules ? prev.schedules : next.schedules,
    background_processes: sameBgProcesses
      ? prev.background_processes
      : next.background_processes,
  };
}

const DEFAULT_MANAGER_SETTINGS: ManagerSettings = {
  manager_model: '',
  default_agent_model: '',
  default_reasoning_effort: null,
  default_reasoning_summary: null,
  default_node_id: null,
  default_workspace_root: null,
  max_agent_relay_depth: 0,
  default_agent_room_lock_secs: 3600,
  default_agent_join_context_limit: 10,
  default_room_page_size: 50,
  manager_system_prompt: '',
};

export const App: React.FC = () => {
  // Theme State
  const [theme, setTheme] = useState<'light' | 'dark'>(() => {
    const saved = localStorage.getItem('ragents_chat_theme');
    return saved === 'dark' ? 'dark' : 'light';
  });

  // Send Shortcut Mode ('enter_send': Enter发送/Shift+Enter换行 | 'shift_enter_send': Shift+Enter发送/Enter换行)
  const [sendShortcutMode, setSendShortcutMode] = useState<SendShortcutMode>(() => {
    const saved = localStorage.getItem('ragents_chat_send_shortcut');
    return saved === 'shift_enter_send' ? 'shift_enter_send' : 'enter_send';
  });

  useEffect(() => {
    localStorage.setItem('ragents_chat_send_shortcut', sendShortcutMode);
  }, [sendShortcutMode]);

  useEffect(() => {
    if (theme === 'dark') {
      document.documentElement.setAttribute('data-theme', 'dark');
    } else {
      document.documentElement.removeAttribute('data-theme');
    }
    localStorage.setItem('ragents_chat_theme', theme);
  }, [theme]);

  // Layout Collapsible States (Right-side columns default to closed for clean Codex focus!)
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth < 768 : false
  );
  const [activeExtModal, setActiveExtModal] = useState<UiContribution | null>(null);
  const [workbenchOpen, setWorkbenchOpen] = useState(false);
  const [workbenchTab, setWorkbenchTab] = useState<string>('inspector');
  const [activeModal, setActiveModal] = useState<ActiveModalType>(null);
  const [createRoomPreset, setCreateRoomPreset] = useState<CreateRoomPreset | null>(null);

  const inspectorColumnOpen = workbenchOpen && workbenchTab === 'inspector';

  // Track dynamic visualViewport height on mobile browsers so bottom navigation bars / keyboards never obscure the bottom composer
  useEffect(() => {
    const updateViewportHeight = () => {
      const vh = window.visualViewport?.height || window.innerHeight;
      if (vh > 0) {
        document.documentElement.style.setProperty('--app-height', `${vh}px`);
      }
    };
    updateViewportHeight();
    window.addEventListener('resize', updateViewportHeight);
    window.visualViewport?.addEventListener('resize', updateViewportHeight);
    window.visualViewport?.addEventListener('scroll', updateViewportHeight);
    return () => {
      window.removeEventListener('resize', updateViewportHeight);
      window.visualViewport?.removeEventListener('resize', updateViewportHeight);
      window.visualViewport?.removeEventListener('scroll', updateViewportHeight);
    };
  }, []);

  const isMobileViewport = () =>
    typeof window !== 'undefined' && window.innerWidth < 768;

  // Core State
  const [authToken, setAuthToken] = useState(
    () => localStorage.getItem('ragents_chat_token') || ''
  );
  const [principal, setPrincipal] = useState<ChatPrincipal | null>(null);
  const [extManifest, setExtManifest] = useState<ExtensionManifest | null>(null);
  const [roomsList, setRoomsList] = useState<RoomListItem[]>([]);
  const [roomsLoading, setRoomsLoading] = useState<boolean>(true);
  const [roomDetailLoading, setRoomDetailLoading] = useState<boolean>(() =>
    Boolean(localStorage.getItem('ragents_chat_room_id'))
  );
  const [authSubmitting, setAuthSubmitting] = useState<boolean>(false);
  const [globalAgents, setGlobalAgents] = useState<RoomAgent[]>([]);
  const [currentRoomId, setCurrentRoomId] = useState<string | null>(
    () => localStorage.getItem('ragents_chat_room_id') || null
  );
  const [currentDetail, setCurrentDetail] = useState<RoomDetailResponse | null>(null);
  const [loadingEarlierMessages, setLoadingEarlierMessages] = useState(false);
  const loadingEarlierRef = useRef(false);
  const [selectedMentions, setSelectedMentions] = useState<Set<string>>(new Set());
  const [leadAutoPreselected, setLeadAutoPreselected] = useState(false);

  const [inspectedAgentId, setInspectedAgentId] = useState<string | null>(null);
  const [inspectedSessionId, setInspectedSessionId] = useState<string | null>(null);
  const [inspectorSnap, setInspectorSnap] = useState<InspectorSnapshot | null>(null);
  const pendingPoolRefreshTimerRef = useRef<number | null>(null);
  const [agentActivities, setAgentActivities] = useState<Record<string, string>>({});
  const [peekStatusBanner, setPeekStatusBanner] = useState('');
  const liveStreamStoreRef = useRef<LiveStreamBufferStore | null>(null);
  if (!liveStreamStoreRef.current) {
    liveStreamStoreRef.current = new LiveStreamBufferStore();
  }
  const liveStreamStore = liveStreamStoreRef.current;
  const [restoredDraft, setRestoredDraft] = useState<{
    text: string;
    seq: number;
  } | null>(null);

  const [availableModels, setAvailableModels] = useState<string[]>([]);
  const [clusterModels, setClusterModels] =
    useState<ClusterModelsResponse | null>(null);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [deletingNodeId, setDeletingNodeId] = useState<string | null>(null);
  const [creatingPrivateRoomAgentId, setCreatingPrivateRoomAgentId] = useState<string | null>(null);
  const [clusterNodes, setClusterNodes] = useState<ClusterNode[]>([]);
  const [managerSettings, setManagerSettings] = useState<ManagerSettings>(
    DEFAULT_MANAGER_SETTINGS
  );
  const [apiErrors, setApiErrors] = useState<
    Array<{
      id: string;
      method: string;
      path: string;
      status: number | string;
      message: string;
      time: string;
    }>
  >([]);

  const pushApiError = useCallback(
    (method: string, path: string, status: number | string, message: string) => {
      const now = new Date().toLocaleTimeString();
      setApiErrors((prev) => [
        {
          id: `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
          method,
          path,
          status,
          message,
          time: now,
        },
        ...prev.filter((e) => !(e.path === path && e.message === message)).slice(0, 4),
      ]);
    },
    []
  );

  const globalEsRef = useRef<EventSource | null>(null);
  const roomEsRef = useRef<EventSource | null>(null);
  const inspectorEsRef = useRef<EventSource | null>(null);
  const inspectorAbortRef = useRef<AbortController | null>(null);
  const inspectorRefreshTimerRef = useRef<number | null>(null);
  const currentRoomIdRef = useRef<string | null>(currentRoomId);
  const currentDetailRef = useRef<RoomDetailResponse | null>(currentDetail);
  const selectedMentionsRef = useRef<Set<string>>(selectedMentions);
  const leadAutoPreselectedRef = useRef<boolean>(leadAutoPreselected);
  const principalRef = useRef<ChatPrincipal | null>(principal);
  const managerSettingsRef = useRef<ManagerSettings>(managerSettings);
  const inspectorSnapRef = useRef<InspectorSnapshot | null>(inspectorSnap);
  const authTokenRef = useRef<string>(authToken);
  const inspectedAgentIdRef = useRef<string | null>(null);
  const inspectedSessionIdRef = useRef<string | null>(null);
  const inspectorColumnOpenRef = useRef<boolean>(inspectorColumnOpen);
  const workbenchOpenRef = useRef<boolean>(workbenchOpen);
  const workbenchTabRef = useRef<string>(workbenchTab);

  useEffect(() => {
    currentRoomIdRef.current = currentRoomId;
    if (currentRoomId) {
      localStorage.setItem('ragents_chat_room_id', currentRoomId);
    }
  }, [currentRoomId]);

  useEffect(() => {
    currentDetailRef.current = currentDetail;
  }, [currentDetail]);

  useEffect(() => {
    selectedMentionsRef.current = selectedMentions;
  }, [selectedMentions]);

  useEffect(() => {
    leadAutoPreselectedRef.current = leadAutoPreselected;
  }, [leadAutoPreselected]);

  useEffect(() => {
    principalRef.current = principal;
  }, [principal]);

  useEffect(() => {
    managerSettingsRef.current = managerSettings;
  }, [managerSettings]);

  useEffect(() => {
    inspectorSnapRef.current = inspectorSnap;
  }, [inspectorSnap]);

  useEffect(() => {
    authTokenRef.current = authToken;
  }, [authToken]);

  useEffect(() => {
    inspectedAgentIdRef.current = inspectedAgentId;
  }, [inspectedAgentId]);

  useEffect(() => {
    inspectedSessionIdRef.current = inspectedSessionId;
  }, [inspectedSessionId]);

  useEffect(() => {
    inspectorColumnOpenRef.current = inspectorColumnOpen;
  }, [inspectorColumnOpen]);

  useEffect(() => {
    workbenchOpenRef.current = workbenchOpen;
  }, [workbenchOpen]);

  useEffect(() => {
    workbenchTabRef.current = workbenchTab;
  }, [workbenchTab]);

  const apiFetch = useCallback(
    async (path: string, options: RequestInit = {}) => {
      const method = (options.method || 'GET').toUpperCase();
      const headers: Record<string, string> = {
        'Content-Type': 'application/json',
        ...((options.headers as Record<string, string>) || {}),
      };
      const effectiveToken = authTokenRef.current || authToken;
      if (effectiveToken) {
        headers['Authorization'] = `Bearer ${effectiveToken}`;
      }
      let res: Response;
      try {
        res = await fetch(path, { ...options, headers });
      } catch (netErr: unknown) {
        if (
          (netErr instanceof DOMException && netErr.name === 'AbortError') ||
          options.signal?.aborted
        ) {
          throw netErr;
        }
        const msg = netErr instanceof Error ? netErr.message : String(netErr);
        pushApiError(method, path, 'NETWORK_ERR', msg);
        throw netErr;
      }
      if (res.status === 401) {
        setActiveModal('auth');
        throw new Error('Unauthorized');
      }
      if (!res.ok) {
        const rawText = await res.text().catch(() => '');
        let errMessage = res.statusText || `HTTP ${res.status}`;
        if (rawText) {
          try {
            const parsed = JSON.parse(rawText);
            errMessage = parsed.error || parsed.message || rawText;
          } catch {
            errMessage = rawText;
          }
        }
        pushApiError(method, path, res.status, errMessage);
        throw new Error(errMessage);
      }
      return res.json();
    },
    [authToken, pushApiError]
  );

  const applyModelsFromCatalog = useCallback(
    (
      catalog: ClusterModelsResponse | null | undefined,
      settingsObj?: Partial<ManagerSettings>
    ) => {
      const models = new Set<string>();
      for (const m of catalog?.models || []) {
        if (m?.id) models.add(m.id);
      }
      if (catalog?.default_model) models.add(catalog.default_model);
      if (settingsObj?.default_agent_model) {
        models.add(settingsObj.default_agent_model);
      }
      if (settingsObj?.manager_model) models.add(settingsObj.manager_model);
      const nextModels = Array.from(models);
      setAvailableModels((prev) =>
        JSON.stringify(prev) === JSON.stringify(nextModels) ? prev : nextModels
      );
    },
    []
  );

  const applyManagerSettingsPayload = useCallback(
    (data: any) => {
      if (!data) return;
      const s = data.settings || {};
      setManagerSettings((prev) => {
        const merged = { ...prev, ...s };
        return JSON.stringify(prev) === JSON.stringify(merged) ? prev : merged;
      });
      const nextNodes: ClusterNode[] = data.cluster_nodes || [];
      setClusterNodes((prev) =>
        JSON.stringify(prev) === JSON.stringify(nextNodes) ? prev : nextNodes
      );
      const catalog: ClusterModelsResponse | null = data.cluster_models || null;
      setClusterModels((prev) =>
        JSON.stringify(prev) === JSON.stringify(catalog) ? prev : catalog
      );
      applyModelsFromCatalog(catalog, s);
    },
    [applyModelsFromCatalog]
  );

  const refreshAvailableModels = useCallback(async () => {
    try {
      const data = await apiFetch('/api/v1/settings/manager');
      applyManagerSettingsPayload(data);
      return data;
    } catch (_) {
      return null;
    }
  }, [apiFetch, applyManagerSettingsPayload]);

  const handleForceRefreshModels = useCallback(async () => {
    setRefreshingModels(true);
    try {
      const catalog: ClusterModelsResponse = await apiFetch(
        '/api/v1/models/refresh',
        { method: 'POST' }
      );
      setClusterModels((prev) =>
        JSON.stringify(prev) === JSON.stringify(catalog) ? prev : catalog
      );
      applyModelsFromCatalog(catalog, managerSettingsRef.current);
      await refreshAvailableModels();
    } catch (_) {
      // error is already surfaced by apiFetch
    } finally {
      setRefreshingModels(false);
    }
  }, [apiFetch, applyModelsFromCatalog, refreshAvailableModels]);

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

  const subscribeRoomStream = useCallback(
    (roomId: string) => {
      if (roomEsRef.current) {
        roomEsRef.current.close();
      }
      const es = new EventSource(`/api/v1/rooms/${roomId}/stream`);
      roomEsRef.current = es;

      es.onmessage = (e) => {
        try {
          const ev = JSON.parse(e.data);
          if (ev.type === 'message_posted') {
            setCurrentDetail((prev) => {
              if (!prev || prev.room.room_id !== roomId) return prev;
              if (prev.messages.some((m) => m.msg_seq === ev.message.msg_seq)) {
                return prev;
              }
              return {
                ...prev,
                messages: [...prev.messages, ev.message],
                total_messages: (prev.total_messages ?? prev.messages.length) + 1,
              };
            });
            setRoomsList((prev) =>
              prev.map((item) =>
                item.room.room_id === roomId
                  ? { ...item, last_message: ev.message }
                  : item
              )
            );
            if (inspectorColumnOpenRef.current && inspectedAgentIdRef.current) {
              scheduleInspectorRefresh(
                inspectedAgentIdRef.current,
                inspectedSessionIdRef.current,
                200
              );
            }
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'message_withdrawn') {
            setCurrentDetail((prev) => {
              if (!prev || prev.room.room_id !== roomId) return prev;
              return {
                ...prev,
                messages: prev.messages.filter((m) => m.msg_seq !== ev.msg_seq),
                total_messages: Math.max(
                  0,
                  (prev.total_messages ?? prev.messages.length) - 1
                ),
              };
            });
            if (inspectorColumnOpenRef.current && inspectedAgentIdRef.current) {
              scheduleInspectorRefresh(
                inspectedAgentIdRef.current,
                inspectedSessionIdRef.current,
                200
              );
            }
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'agent_queue_updated') {
            setCurrentDetail((prev) => {
              if (!prev || prev.room.room_id !== roomId) return prev;
              const patchAgent = (a: typeof prev.agents[number]) =>
                a.agent_id === ev.agent_id
                  ? {
                      ...a,
                      realtime_queue_count: ev.realtime_count,
                      pending_queue_count: ev.pending_count,
                    }
                  : a;
              return {
                ...prev,
                manager_agent: prev.manager_agent
                  ? patchAgent(prev.manager_agent)
                  : prev.manager_agent,
                agents: prev.agents.map(patchAgent),
              };
            });
            if (
              inspectorColumnOpenRef.current &&
              inspectedAgentIdRef.current === ev.agent_id
            ) {
              void refreshInspectorQueues(ev.agent_id);
            }
          } else if (ev.type === 'agent_updated') {
            if (ev.agent && isManagerAgent(ev.agent)) {
              setCurrentDetail((prev) =>
                prev ? { ...prev, manager_agent: ev.agent } : prev
              );
            } else if (ev.agent) {
              const prevAgents = currentDetailRef.current?.agents || [];
              if (prevAgents.length === 0) {
                setSelectedMentions(new Set([ev.agent.name]));
                setLeadAutoPreselected(true);
              }
              setCurrentDetail((prev) => {
                if (!prev) return prev;
                const idx = prev.agents.findIndex(
                  (a) => a.agent_id === ev.agent.agent_id
                );
                const nextAgents = [...prev.agents];
                if (idx >= 0) nextAgents[idx] = ev.agent;
                else nextAgents.push(ev.agent);
                return { ...prev, agents: nextAgents };
              });
              setRoomsList((list) =>
                list.map((r) => {
                  if (r.room.room_id !== roomId) return r;
                  const idx = r.agents.findIndex(
                    (a) => a.agent_id === ev.agent.agent_id
                  );
                  const nextAgents = [...r.agents];
                  if (idx >= 0) nextAgents[idx] = ev.agent;
                  else nextAgents.push(ev.agent);
                  return { ...r, agents: nextAgents };
                })
              );
            }
            if (
              ev.agent &&
              inspectedAgentIdRef.current === ev.agent.agent_id
            ) {
              setInspectorSnap((prev) =>
                prev ? { ...prev, agent: ev.agent } : prev
              );
            }
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'agent_removed') {
            const prevAgents = currentDetailRef.current?.agents || [];
            const removedAgent = prevAgents.find(
              (a) => a.agent_id === ev.agent_id
            );
            const nextAgentsPreview = prevAgents.filter(
              (a) => a.agent_id !== ev.agent_id
            );
            if (removedAgent) {
              setSelectedMentions((sel) => {
                if (!sel.has(removedAgent.name)) return sel;
                const nextSel = new Set(sel);
                nextSel.delete(removedAgent.name);
                if (nextSel.size === 0 && nextAgentsPreview.length > 0) {
                  nextSel.add(nextAgentsPreview[0].name);
                  setLeadAutoPreselected(true);
                }
                return nextSel;
              });
            }
            setCurrentDetail((prev) => {
              if (!prev) return prev;
              return {
                ...prev,
                agents: prev.agents.filter((a) => a.agent_id !== ev.agent_id),
              };
            });
            setRoomsList((list) =>
              list.map((r) =>
                r.room.room_id === roomId
                  ? {
                      ...r,
                      agents: r.agents.filter((a) => a.agent_id !== ev.agent_id),
                    }
                  : r
              )
            );
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'room_updated') {
            setCurrentDetail((prev) =>
              prev ? { ...prev, room: ev.room } : prev
            );
            setRoomsList((list) =>
              list.map((r) =>
                r.room.room_id === roomId ? { ...r, room: ev.room } : r
              )
            );
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'peek_round_status') {
            const logEntry = {
              timestamp: new Date().toISOString(),
              status: ev.status,
            };
            setCurrentDetail((prev) => {
              if (!prev) return prev;
              const nextLogs = [...(prev.flow_logs || []), logEntry].slice(-120);
              return { ...prev, flow_logs: nextLogs };
            });
            setPeekStatusBanner(ev.status);
            setTimeout(() => {
              setPeekStatusBanner((cur) => (cur === ev.status ? '' : cur));
            }, 5000);
          } else if (ev.type === 'permission_alert') {
            inspectedAgentIdRef.current = ev.agent_id;
            inspectedSessionIdRef.current = null;
            setInspectedAgentId(ev.agent_id);
            setInspectedSessionId(null);
            setWorkbenchTab('inspector');
            setWorkbenchOpen(true);
            refreshInspectorSnapshot(ev.agent_id, null, false);
          } else if (ev.type === 'agent_activity') {
            setAgentActivities((prev) => {
              const nextActivity = ev.activity || '';
              if ((prev[ev.agent_id] || '') === nextActivity) return prev;
              return {
                ...prev,
                [ev.agent_id]: nextActivity,
              };
            });
          } else if (ev.type === 'agent_schedules_updated') {
            if (inspectedAgentIdRef.current === ev.agent_id) {
              setInspectorSnap((prev) =>
                prev && prev.agent.agent_id === ev.agent_id
                  ? { ...prev, schedules: ev.schedules || [] }
                  : prev
              );
            }
          }
        } catch (err) {
          console.error(err);
        }
      };
    },
    [
      refreshInspectorQueues,
      refreshInspectorSnapshot,
      scheduleInspectorRefresh,
      schedulePendingPoolRefresh,
    ]
  );

  const refreshGlobalAgents = useCallback(async () => {
    try {
      const list: RoomAgent[] = await apiFetch('/api/v1/agents');
      setGlobalAgents(list);
    } catch {
      // ignore transient errors
    }
  }, [apiFetch]);

  const onReconnectResyncRef = useRef<() => void>(() => {});

  const subscribeGlobalStream = useCallback(() => {
    if (globalEsRef.current) {
      globalEsRef.current.close();
    }
    const es = new EventSource('/api/v1/events/stream');
    globalEsRef.current = es;
    let openedOnce = false;
    let sawError = false;
    es.onopen = () => {
      if (openedOnce && sawError) {
        sawError = false;
        onReconnectResyncRef.current();
      }
      openedOnce = true;
      sawError = false;
    };
    es.onerror = () => {
      sawError = true;
    };

    es.onmessage = (e) => {
      try {
        const ev = JSON.parse(e.data);
        if (ev.type === 'global_agent_updated' && ev.agent) {
          const ga: RoomAgent = ev.agent;
          setGlobalAgents((prev) => {
            const idx = prev.findIndex((x) => x.agent_id === ga.agent_id);
            if (idx >= 0) {
              const next = [...prev];
              next[idx] = ga;
              return next;
            }
            return [...prev, ga];
          });

          const joinedIds = new Set(
            (ga.joined_rooms || []).map((jr) => jr.room_id)
          );
          setRoomsList((list) =>
            list.map((r) => {
              const hasMembership = joinedIds.has(r.room.room_id);
              const idx = r.agents.findIndex((a) => a.agent_id === ga.agent_id);
              if (!hasMembership) {
                if (idx >= 0) {
                  return {
                    ...r,
                    agents: r.agents.filter((a) => a.agent_id !== ga.agent_id),
                  };
                }
                return r;
              }
              const scoped = mergeGlobalAgentIntoRoom(r.room.room_id, ga);
              const nextAgents = [...r.agents];
              if (idx >= 0) nextAgents[idx] = scoped;
              else nextAgents.push(scoped);
              return { ...r, agents: nextAgents };
            })
          );

          setCurrentDetail((prev) => {
            if (!prev) return prev;
            const rid = prev.room.room_id;
            const hasMembership = joinedIds.has(rid);
            const idx = prev.agents.findIndex((a) => a.agent_id === ga.agent_id);
            if (!hasMembership) {
              if (idx >= 0) {
                return {
                  ...prev,
                  agents: prev.agents.filter((a) => a.agent_id !== ga.agent_id),
                };
              }
              return prev;
            }
            const scoped = mergeGlobalAgentIntoRoom(rid, ga);
            const nextAgents = [...prev.agents];
            if (idx >= 0) nextAgents[idx] = scoped;
            else nextAgents.push(scoped);
            return { ...prev, agents: nextAgents };
          });

          // Cross-room Inspector follow-on-switch when agent switches active session/room
          if (inspectedAgentIdRef.current === ga.agent_id) {
            const prevSnapSession = inspectorSnapRef.current?.selected_session_id;
            const sessionSwitched =
              Boolean(prevSnapSession) &&
              prevSnapSession !== ga.active_session_id &&
              inspectedSessionIdRef.current === null;
            setInspectorSnap((prev) =>
              prev && prev.agent.agent_id === ga.agent_id
                ? { ...prev, agent: ga }
                : prev
            );
            if (sessionSwitched && inspectorColumnOpenRef.current) {
              void refreshInspectorSnapshot(ga.agent_id, null, false);
            }
          }
        } else if (ev.type === 'global_agent_removed' && ev.agent_id) {
          setGlobalAgents((prev) =>
            prev.filter((a) => a.agent_id !== ev.agent_id)
          );
          setRoomsList((list) =>
            list.map((r) => ({
              ...r,
              agents: r.agents.filter((a) => a.agent_id !== ev.agent_id),
            }))
          );
          setCurrentDetail((prev) =>
            prev
              ? {
                  ...prev,
                  agents: prev.agents.filter((a) => a.agent_id !== ev.agent_id),
                }
              : prev
          );
        } else if (ev.type === 'room_updated' && ev.room) {
          setRoomsList((list) => {
            const exists = list.some((r) => r.room.room_id === ev.room.room_id);
            if (!exists) {
              return [
                {
                  room: ev.room,
                  agents: [],
                  last_message: null,
                },
                ...list,
              ];
            }
            return list.map((r) =>
              r.room.room_id === ev.room.room_id ? { ...r, room: ev.room } : r
            );
          });
        } else if (ev.type === 'message_posted' && ev.message) {
          if (ev.room_id !== currentRoomIdRef.current) {
            setRoomsList((list) =>
              list.map((r) =>
                r.room.room_id === ev.room_id
                  ? { ...r, last_message: ev.message }
                  : r
              )
            );
          }
        }
      } catch {
        // ignore parse errors
      }
    };
  }, [refreshInspectorSnapshot]);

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

  const anyMobileDrawerOpen = !sidebarCollapsed || workbenchOpen;

  return (
    <div
      style={{ height: 'var(--app-height, 100dvh)' }}
      className="relative flex w-full overflow-hidden bg-[var(--bg-main)] text-[var(--text-primary)]"
    >
      {/* Mobile Backdrop Overlay when Sidebar or Right Workbench Sheet is open */}
      {anyMobileDrawerOpen && (
        <div
          onClick={() => {
            setSidebarCollapsed(true);
            setWorkbenchOpen(false);
          }}
          className="fixed inset-0 z-30 bg-black/45 backdrop-blur-[1px] md:hidden"
        />
      )}

      {/* 1. Collapsible Left Sidebar */}
      <Sidebar
        collapsed={sidebarCollapsed}
        onToggleCollapse={() => setSidebarCollapsed(!sidebarCollapsed)}
        rooms={roomsList}
        roomsLoading={roomsLoading}
        onRefreshRooms={() => void refreshRooms()}
        globalAgents={globalAgents}
        clusterNodes={clusterNodes}
        currentRoomId={currentRoomId}
        inspectedAgentId={inspectedAgentId}
        onSelectRoom={(id) => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          handleSelectRoom(id);
        }}
        onSelectGlobalAgent={handleSelectGlobalAgent}
        onReleaseAgentLock={handleReleaseAgentLock}
        onCreatePrivateRoom={handleCreatePrivateRoom}
        creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
        onOpenCreateRoom={async (preset) => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          setCreateRoomPreset(preset || null);
          await refreshAvailableModels();
          setActiveModal('createRoom');
        }}
        onOpenManagerSettings={async () => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          await refreshAvailableModels();
          setActiveModal('managerSettings');
        }}
        onDeleteNode={handleDeleteNode}
        deletingNodeId={deletingNodeId}
        principal={principal}
        authRequired={extManifest?.auth_required}
        footerContributions={(extManifest?.contributions || []).filter(
          (c) => c.slot === 'sidebar.footer'
        )}
        onOpenExtensionModal={(contrib) => {
          if (isMobileViewport()) {
            setSidebarCollapsed(true);
          }
          setActiveExtModal(contrib);
        }}
        onLogout={async () => {
          await fetch('/api/v1/auth/logout', { method: 'POST' }).catch(() => {});
          localStorage.removeItem('ragents_chat_token');
          setAuthToken('');
          setPrincipal(null);
          setActiveModal('auth');
        }}
        theme={theme}
        onToggleTheme={() => setTheme(theme === 'dark' ? 'light' : 'dark')}
      />

      {/* 2. Center Main Workspace (Top Header + Collapsible Config Drawer + Chat Area) */}
      <main className="flex-1 flex flex-col min-w-0 min-h-0 h-full overflow-hidden">
        <TopHeader
          sidebarCollapsed={sidebarCollapsed}
          onToggleSidebar={() => {
            if (isMobileViewport()) {
              setWorkbenchOpen(false);
            }
            setSidebarCollapsed(false);
          }}
          onOpenCreateRoom={async () => {
            setCreateRoomPreset(null);
            await refreshAvailableModels();
            setActiveModal('createRoom');
          }}
          room={currentDetail?.room || null}
          agents={currentDetail?.agents || []}
          clusterNodes={clusterNodes}
          inspectedAgent={
            inspectorSnap?.agent ||
            currentDetail?.agents.find((a) => a.agent_id === inspectedAgentId) ||
            currentDetail?.agents[0] ||
            null
          }
          flowLogCount={currentDetail?.flow_logs?.length || 0}
          peekStatusBanner={peekStatusBanner}
          rightColumnContributions={(extManifest?.contributions || []).filter(
            (c) => c.slot === 'room.right_column'
          )}
          workbenchOpen={workbenchOpen}
          workbenchTab={workbenchTab}
          onToggleWorkbenchTab={handleToggleWorkbenchTab}
          onUpdateRoomControls={handleUpdateRoomControls}
          onMutateRoomPrompts={handleMutateRoomPrompts}
          pendingPool={currentDetail?.pending_pool || null}
          onRefreshPendingPool={() => refreshPendingPool()}
          onWithdrawPendingPoolMessage={handleWithdrawPendingPoolMessage}
          onInspectAgent={handleInspectAgentOpen}
          onResumeRelay={handleResumeRelay}
          onDeleteRoom={async () => {
            if (!currentRoomId) return;
            if (
              !confirm(
                `确定删除聊天室 "${currentDetail?.room.name || ''}" 及其关联 Session 吗？`
              )
            )
              return;
            await apiFetch(`/api/v1/rooms/${currentRoomId}`, {
              method: 'DELETE',
            });
            setCurrentRoomId(null);
            await refreshRooms();
          }}
        />

        {apiErrors.length > 0 && (
          <div className="shrink-0 border-b border-red-500/30 bg-red-500/10 px-4 py-2.5 space-y-2 max-h-48 overflow-y-auto">
            {apiErrors.map((err) => (
              <div
                key={err.id}
                className="flex items-start justify-between gap-3 text-xs text-red-700 dark:text-red-300"
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-2 font-semibold">
                    <span className="px-1.5 py-0.5 rounded bg-red-500/20 text-red-700 dark:text-red-200 font-mono text-[11px]">
                      HTTP {err.status}
                    </span>
                    <span className="font-mono text-[11px] opacity-90">
                      {err.method} {err.path}
                    </span>
                    <span className="text-[10.5px] opacity-60 font-normal">
                      {err.time}
                    </span>
                  </div>
                  <pre className="whitespace-pre-wrap break-words font-mono text-[11.5px] leading-relaxed select-text opacity-95">
                    {err.message}
                  </pre>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    onClick={async () => {
                      setApiErrors([]);
                      await refreshAvailableModels();
                      await refreshRooms();
                    }}
                    className="px-2 py-1 rounded bg-red-500/20 hover:bg-red-500/30 text-red-800 dark:text-red-200 font-medium cursor-pointer"
                  >
                    重试
                  </button>
                  <button
                    onClick={() =>
                      setApiErrors((prev) => prev.filter((x) => x.id !== err.id))
                    }
                    className="px-2 py-1 rounded hover:bg-red-500/20 text-red-700 dark:text-red-300 cursor-pointer"
                  >
                    关闭
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        <ChatArea
          room={currentDetail?.room || null}
          roomLoading={roomDetailLoading}
          managerAgent={currentDetail?.manager_agent || null}
          agents={currentDetail?.agents || []}
          messages={currentDetail?.messages || []}
          hasEarlierMessages={Boolean(currentDetail?.has_earlier_messages)}
          loadingEarlierMessages={loadingEarlierMessages}
          totalMessages={currentDetail?.total_messages || 0}
          onLoadEarlierMessages={handleLoadEarlierMessages}
          selectedMentions={selectedMentions}
          sendShortcutMode={sendShortcutMode}
          onChangeSendShortcutMode={setSendShortcutMode}
          onToggleMention={handleToggleMention}
          onSendMessage={handleSendMessage}
          onUploadTempFile={handleUploadTempFile}
          onRetryAgent={handleRetryAgent}
          onInspectAgent={handleInspectAgentOpen}
          onOpenRecruitModal={handleOpenRecruitModal}
          restoredDraft={restoredDraft}
        />
      </main>

      {/* 3. Unified Right Workbench (透视 / 成员 / 轨迹 / 扩展文件) */}
      <RightInspectorPane
        workbenchOpen={workbenchOpen}
        workbenchTab={workbenchTab}
        onSelectWorkbenchTab={handleSelectWorkbenchTab}
        onCloseWorkbench={handleCloseWorkbench}
        rightColumnContributions={(extManifest?.contributions || []).filter(
          (c) => c.slot === 'room.right_column'
        )}
        theme={theme}
        principal={principal}
        clusterNodes={clusterNodes}
        apiFetch={apiFetch}
        onInsertComposerText={(text) => {
          setRestoredDraft({ text, seq: Date.now() });
          if (isMobileViewport()) {
            setWorkbenchOpen(false);
          }
        }}
        onShowError={(msg) => pushApiError('EXT', 'right_workbench', 'EXT_ERR', msg)}
        flowLogs={currentDetail?.flow_logs || []}
        room={currentDetail?.room || null}
        managerAgent={currentDetail?.manager_agent || null}
        agents={currentDetail?.agents || []}
        managerSettings={managerSettings}
        agentActivities={agentActivities}
        inspector={inspectorSnap}
        availableModels={availableModels}
        onRefreshModels={handleForceRefreshModels}
        refreshingModels={refreshingModels}
        liveStreamStore={liveStreamStore}
        onSelectAgent={handleSelectInspectorAgent}
        onSelectRoom={(id) => {
          void handleSelectRoom(id);
        }}
        onReleaseAgentLock={handleReleaseAgentLock}
        onCreatePrivateRoom={handleCreatePrivateRoom}
        creatingPrivateRoomAgentId={creatingPrivateRoomAgentId}
        onOpenRecruitModal={handleOpenRecruitModal}
        onOpenAddAgentModal={handleOpenAddAgentModal}
        onOpenManagerSettings={handleOpenManagerSettings}
        onRemoveAgent={handleRemoveAgent}
        onUpdateAgentConfig={handleUpdateAgentConfig}
        onResolvePermission={handleResolvePermission}
        onCancelAgent={handleCancelAgent}
        onRetryAgent={handleRetryAgent}
        onRevokePermissionRule={handleRevokePermissionRule}
        onToggleSchedule={handleToggleSchedule}
        onUpdateScheduleDeliveryMode={handleUpdateScheduleDeliveryMode}
        onRunScheduleNow={handleRunScheduleNow}
        onDeleteSchedule={handleDeleteSchedule}
        onWithdrawQueuedMessage={handleWithdrawQueuedMessage}
        onRefreshProcesses={refreshInspectorProcesses}
        onStopBackgroundProcess={handleStopBackgroundProcess}
      />

      {/* 4. Modals */}
      <Modals
        activeModal={activeModal}
        onClose={() => {
          setActiveModal(null);
          setCreateRoomPreset(null);
        }}
        availableModels={availableModels}
        clusterModels={clusterModels}
        refreshingModels={refreshingModels}
        onRefreshModels={handleForceRefreshModels}
        clusterNodes={clusterNodes}
        defaultAgentModel={managerSettings.default_agent_model}
        managerSettings={managerSettings}
        currentRoomName={currentDetail?.room.name || ''}
        roomAgents={currentDetail?.agents || []}
        globalAgents={globalAgents}
        sendShortcutMode={sendShortcutMode}
        onChangeSendShortcutMode={setSendShortcutMode}
        createRoomPreset={createRoomPreset}
        authSubmitting={authSubmitting}
        onSubmitAuth={async (tok) => {
          setAuthSubmitting(true);
          try {
            const res = await fetch('/api/v1/auth/login', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ token: tok }),
            });
            if (!res.ok) {
              alert('访问密钥错误');
              return;
            }
            const loginData = await res.json().catch(() => ({}));
            if (loginData?.principal) {
              setPrincipal(loginData.principal);
            }
            authTokenRef.current = tok;
            setAuthToken(tok);
            localStorage.setItem('ragents_chat_token', tok);
            setActiveModal(null);
            await Promise.all([refreshAvailableModels(), refreshRooms()]);
            subscribeGlobalStream();
          } catch (e: unknown) {
            alert(e instanceof Error ? e.message : String(e));
          } finally {
            setAuthSubmitting(false);
          }
        }}
        onSubmitCreateRoom={async (payload) => {
          setActiveModal(null);
          const created = await apiFetch('/api/v1/rooms', {
            method: 'POST',
            body: JSON.stringify(payload),
          });
          await refreshRooms();
          await handleSelectRoom(created.room.room_id);
        }}
        onSubmitRecruit={async (requirement) => {
          setActiveModal(null);
          if (!currentRoomId) return;
          await apiFetch(`/api/v1/rooms/${currentRoomId}/recruit`, {
            method: 'POST',
            body: JSON.stringify({ requirement }),
          });
        }}
        onSubmitAddAgent={async (payload) => {
          setActiveModal(null);
          if (!currentRoomId) return;
          await apiFetch(`/api/v1/rooms/${currentRoomId}/agents`, {
            method: 'POST',
            body: JSON.stringify(payload),
          });
          await refreshGlobalAgents();
        }}
        onSubmitAttachAgent={async (agentId, initialContextLimit) => {
          setActiveModal(null);
          if (!currentRoomId) return;
          await apiFetch(`/api/v1/rooms/${currentRoomId}/agents/attach`, {
            method: 'POST',
            body: JSON.stringify({
              agent_id: agentId,
              initial_context_limit: initialContextLimit,
            }),
          });
          await refreshGlobalAgents();
        }}
        onSaveManagerSettings={async (updated) => {
          setActiveModal(null);
          const saved = await apiFetch('/api/v1/settings/manager', {
            method: 'PUT',
            body: JSON.stringify(updated),
          });
          setManagerSettings(saved);
        }}
      />

      {/* 5. Pluggable Extension Modal (e.g. 🔑 用户与权限 ACL 管理) */}
      {activeExtModal && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/50 backdrop-blur-xs"
          onClick={() => setActiveExtModal(null)}
        >
          <div
            className="w-full max-w-3xl rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-default)] shadow-2xl overflow-hidden flex flex-col max-h-[88vh]"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="px-5 py-3.5 border-b border-[var(--border-subtle)] flex items-center justify-between">
              <h3 className="text-sm font-semibold text-[var(--text-primary)]">
                {activeExtModal.title}
              </h3>
              <button
                type="button"
                onClick={() => setActiveExtModal(null)}
                className="w-7 h-7 rounded-lg flex items-center justify-center text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="flex-1 overflow-y-auto">
              <ExtensionSlotHost
                contribution={activeExtModal}
                slot={activeExtModal.slot}
                theme={theme}
                principal={principal}
                room={currentDetail?.room || null}
                agents={currentDetail?.agents || []}
                clusterNodes={clusterNodes}
                apiFetch={apiFetch}
                onInsertComposerText={(text) =>
                  setRestoredDraft({ text, seq: Date.now() })
                }
                onAuthSuccess={async () => {}}
                onShowError={(msg) =>
                  pushApiError('EXT', activeExtModal.plugin_id, 'EXT_ERR', msg)
                }
                onClose={() => setActiveExtModal(null)}
              />
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
