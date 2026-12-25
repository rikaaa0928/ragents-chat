import React from 'react';
import { X } from 'lucide-react';
import {
  ChatPrincipal,
  ClusterModelsResponse,
  ClusterNode,
  CreateRoomPreset,
  ManagerSettings,
  RoomAgent,
  RoomDetailResponse,
  SendShortcutMode,
  UiContribution,
} from '../types';
import { ActiveModalType, Modals } from './Modals';
import { ExtensionSlotHost } from './ExtensionSlotHost';

interface AppOverlaysProps {
  activeModal: ActiveModalType;
  setActiveModal: (v: ActiveModalType) => void;
  setCreateRoomPreset: (v: CreateRoomPreset | null) => void;
  availableModels: string[];
  clusterModels: ClusterModelsResponse | null;
  refreshingModels: boolean;
  onRefreshModels: () => Promise<void>;
  clusterNodes: ClusterNode[];
  managerSettings: ManagerSettings;
  setManagerSettings: React.Dispatch<React.SetStateAction<ManagerSettings>>;
  currentDetail: RoomDetailResponse | null;
  currentRoomId: string | null;
  globalAgents: RoomAgent[];
  sendShortcutMode: SendShortcutMode;
  onChangeSendShortcutMode: (mode: SendShortcutMode) => void;
  createRoomPreset: CreateRoomPreset | null;
  authSubmitting: boolean;
  setAuthSubmitting: React.Dispatch<React.SetStateAction<boolean>>;
  setPrincipal: React.Dispatch<React.SetStateAction<ChatPrincipal | null>>;
  authTokenRef: React.MutableRefObject<string>;
  setAuthToken: React.Dispatch<React.SetStateAction<string>>;
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  refreshAvailableModels: () => Promise<any>;
  refreshRooms: () => Promise<void>;
  refreshGlobalAgents: () => Promise<void>;
  handleSelectRoom: (roomId: string) => Promise<void>;
  subscribeGlobalStream: () => void;
  activeExtModal: UiContribution | null;
  setActiveExtModal: (v: UiContribution | null) => void;
  theme: 'light' | 'dark';
  principal: ChatPrincipal | null;
  setRestoredDraft: React.Dispatch<React.SetStateAction<{ text: string; seq: number } | null>>;
  pushApiError: (method: string, path: string, status: number | string, message: string) => void;
}

export const AppOverlays: React.FC<AppOverlaysProps> = ({
  activeModal,
  setActiveModal,
  setCreateRoomPreset,
  availableModels,
  clusterModels,
  refreshingModels,
  onRefreshModels,
  clusterNodes,
  managerSettings,
  setManagerSettings,
  currentDetail,
  currentRoomId,
  globalAgents,
  sendShortcutMode,
  onChangeSendShortcutMode,
  createRoomPreset,
  authSubmitting,
  setAuthSubmitting,
  setPrincipal,
  authTokenRef,
  setAuthToken,
  apiFetch,
  refreshAvailableModels,
  refreshRooms,
  refreshGlobalAgents,
  handleSelectRoom,
  subscribeGlobalStream,
  activeExtModal,
  setActiveExtModal,
  theme,
  principal,
  setRestoredDraft,
  pushApiError,
}) => (
  <>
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
        onRefreshModels={onRefreshModels}
        clusterNodes={clusterNodes}
        defaultAgentModel={managerSettings.default_agent_model}
        managerSettings={managerSettings}
        currentRoomName={currentDetail?.room.name || ''}
        roomAgents={currentDetail?.agents || []}
        globalAgents={globalAgents}
        sendShortcutMode={sendShortcutMode}
        onChangeSendShortcutMode={onChangeSendShortcutMode}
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
  </>
);
