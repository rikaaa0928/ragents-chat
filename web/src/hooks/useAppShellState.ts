import { useState, useEffect, useRef, useCallback } from 'react';
import {
  RoomAgent,
  RoomListItem,
  RoomDetailResponse,
  InspectorSnapshot,
  ManagerSettings,
  ClusterNode,
  ClusterModelsResponse,
  CreateRoomPreset,
  SendShortcutMode,
  ChatPrincipal,
  ExtensionManifest,
  UiContribution,
} from '../types';
import { ActiveModalType } from '../components/Modals';
import { LiveStreamBufferStore } from '../utils/liveStreamStore';
import { DEFAULT_MANAGER_SETTINGS } from './appHelpers';

export function useAppShellState() {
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

  const sharedRefs = {
    globalEsRef, roomEsRef, inspectorEsRef, inspectorAbortRef, inspectorRefreshTimerRef,
    pendingPoolRefreshTimerRef, currentRoomIdRef, currentDetailRef, selectedMentionsRef,
    leadAutoPreselectedRef, principalRef, managerSettingsRef, inspectorSnapRef, authTokenRef,
    inspectedAgentIdRef, inspectedSessionIdRef, inspectorColumnOpenRef, workbenchOpenRef, workbenchTabRef,
  };

  return {
    theme, setTheme, sendShortcutMode, setSendShortcutMode,
    sidebarCollapsed, setSidebarCollapsed, activeExtModal, setActiveExtModal,
    workbenchOpen, setWorkbenchOpen, workbenchTab, setWorkbenchTab,
    activeModal, setActiveModal, createRoomPreset, setCreateRoomPreset,
    inspectorColumnOpen, authToken, setAuthToken, principal, setPrincipal,
    extManifest, setExtManifest, roomsList, setRoomsList, roomsLoading, setRoomsLoading,
    roomDetailLoading, setRoomDetailLoading, authSubmitting, setAuthSubmitting,
    globalAgents, setGlobalAgents, currentRoomId, setCurrentRoomId,
    currentDetail, setCurrentDetail, loadingEarlierMessages, setLoadingEarlierMessages,
    loadingEarlierRef, selectedMentions, setSelectedMentions,
    leadAutoPreselected, setLeadAutoPreselected, inspectedAgentId, setInspectedAgentId,
    inspectedSessionId, setInspectedSessionId, inspectorSnap, setInspectorSnap,
    agentActivities, setAgentActivities, peekStatusBanner, setPeekStatusBanner,
    liveStreamStore, restoredDraft, setRestoredDraft, availableModels, clusterModels,
    refreshingModels, deletingNodeId, setDeletingNodeId, creatingPrivateRoomAgentId,
    setCreatingPrivateRoomAgentId, clusterNodes, managerSettings, setManagerSettings,
    apiErrors, setApiErrors, pushApiError, authTokenRef, sharedRefs, apiFetch,
    applyManagerSettingsPayload, refreshAvailableModels, handleForceRefreshModels,
  };
}
