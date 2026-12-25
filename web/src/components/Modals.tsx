import React, { useState } from 'react';
import { KeyRound, Sparkles, X } from 'lucide-react';
import {
  ClusterModelsResponse,
  ClusterNode,
  CreateRoomPreset,
  ManagerSettings,
  RoomAgent,
  SendShortcutMode,
} from '../types';
import { CreateRoomModal } from './modals/CreateRoomModal';
import { AddAgentModal } from './modals/AddAgentModal';
import { ManagerSettingsModal } from './modals/ManagerSettingsModal';

export type ActiveModalType =
  | null
  | 'auth'
  | 'createRoom'
  | 'recruit'
  | 'addAgent'
  | 'managerSettings';

interface ModalsProps {
  activeModal: ActiveModalType;
  onClose: () => void;
  availableModels: string[];
  clusterModels?: ClusterModelsResponse | null;
  refreshingModels?: boolean;
  onRefreshModels?: () => Promise<void> | void;
  clusterNodes: ClusterNode[];
  defaultAgentModel: string;
  managerSettings: ManagerSettings;
  currentRoomName?: string;
  roomAgents?: RoomAgent[];
  globalAgents?: RoomAgent[];
  sendShortcutMode: SendShortcutMode;
  onChangeSendShortcutMode: (mode: SendShortcutMode) => void;
  createRoomPreset?: CreateRoomPreset | null;
  authSubmitting?: boolean;
  onSubmitAuth: (token: string) => void;
  onSubmitCreateRoom: (payload: {
    name: string;
    description: string;
    default_agent_name: string | null;
    default_agent_role: string;
    default_agent_persona: string | null;
    default_agent_model: string | null;
    reasoning_effort: string | null;
    reasoning_summary: string | null;
    web_search: boolean | null;
    prompt_hint: boolean | null;
    node_id: string | null;
    workspace_path: string | null;
  }) => void;
  onSubmitRecruit: (requirement: string) => void;
  onSubmitAddAgent: (payload: {
    name: string;
    role_title: string;
    avatar: string;
    persona_prompt: string;
    model: string | null;
    reasoning_effort: string | null;
    reasoning_summary: string | null;
    web_search: boolean | null;
    prompt_hint: boolean | null;
    room_lock_secs: number | null;
    initial_context_limit: number | null;
  }) => void;
  onSubmitAttachAgent?: (
    agentId: string,
    initialContextLimit: number | null
  ) => void;
  onSaveManagerSettings: (settings: ManagerSettings) => void;
}

export const Modals: React.FC<ModalsProps> = ({
  activeModal,
  onClose,
  availableModels,
  clusterModels,
  refreshingModels = false,
  onRefreshModels,
  clusterNodes,
  defaultAgentModel,
  managerSettings,
  currentRoomName = '',
  roomAgents = [],
  globalAgents = [],
  sendShortcutMode,
  onChangeSendShortcutMode,
  createRoomPreset,
  authSubmitting = false,
  onSubmitAuth,
  onSubmitCreateRoom,
  onSubmitRecruit,
  onSubmitAddAgent,
  onSubmitAttachAgent,
  onSaveManagerSettings,
}) => {
  const [authToken, setAuthToken] = useState('');
  const [recruitText, setRecruitText] = useState('');

  if (!activeModal) return null;

  return (
    <div
      onClick={onClose}
      className="fixed inset-0 z-50 bg-black/55 backdrop-blur-[2px] flex items-center justify-center p-4"
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-[500px] rounded-2xl bg-[var(--bg-main)] border border-[var(--border-default)] shadow-2xl overflow-hidden text-sm"
      >
        {/* 1. AUTH MODAL */}
        {activeModal === 'auth' && (
          <div className="p-5 space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold flex items-center gap-2">
                <KeyRound className="w-4 h-4 text-emerald-500" />
                <span>输入聊天室访问密钥</span>
              </h3>
              <button
                onClick={onClose}
                className="p-1 rounded-lg text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="space-y-1.5">
              <label className="block text-xs text-[var(--text-secondary)]">
                Access Token / 密码
              </label>
              <input
                type="password"
                value={authToken}
                disabled={authSubmitting}
                onChange={(e) => setAuthToken(e.target.value)}
                onKeyDown={(e) => {
                  if (
                    e.key === 'Enter' &&
                    !e.nativeEvent.isComposing &&
                    e.keyCode !== 229 &&
                    !authSubmitting
                  ) {
                    const tok = authToken.trim();
                    if (tok) onSubmitAuth(tok);
                  }
                }}
                placeholder="请输入服务端配置的访问密钥"
                className="w-full px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-default)] text-sm disabled:opacity-60"
              />
            </div>
            <div className="flex justify-end gap-2 pt-2">
              <button
                disabled={authSubmitting || !authToken.trim()}
                onClick={() => onSubmitAuth(authToken.trim())}
                className="px-4 py-2 rounded-xl bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] font-medium text-xs cursor-pointer disabled:opacity-60 disabled:cursor-not-allowed"
              >
                {authSubmitting ? '解锁验证中...' : '解锁进入'}
              </button>
            </div>
          </div>
        )}

        {activeModal === 'createRoom' && (
          <CreateRoomModal
            availableModels={availableModels}
            clusterNodes={clusterNodes}
            defaultAgentModel={defaultAgentModel}
            managerSettings={managerSettings}
            refreshingModels={refreshingModels}
            onRefreshModels={onRefreshModels}
            createRoomPreset={createRoomPreset}
            onClose={onClose}
            onSubmitCreateRoom={onSubmitCreateRoom}
          />
        )}

        {/* 3. RECRUIT VIA @MANAGER MODAL */}
        {activeModal === 'recruit' && (
          <div className="p-5 space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold flex items-center gap-2">
                <Sparkles className="w-4 h-4 text-violet-500" />
                <span>让管家 (@Manager) 招募新专家</span>
              </h3>
              <button
                onClick={onClose}
                className="p-1 rounded-lg text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-1.5">
              <label className="block text-xs text-[var(--text-secondary)]">
                用自然语言描述你需要的专家角色、专长或协作分工：
              </label>
              <textarea
                rows={4}
                value={recruitText}
                onChange={(e) => setRecruitText(e.target.value)}
                placeholder="例如：请帮我招一个专门负责代码安全审查与边界测试的 Reviewer，以及一个负责数据库 SQL 调优的 DBAExpert"
                className="w-full p-3 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-xs leading-relaxed"
              />
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <button
                onClick={onClose}
                className="px-3.5 py-1.5 rounded-xl bg-[var(--bg-surface)] text-[var(--text-secondary)] text-xs font-medium cursor-pointer"
              >
                取消
              </button>
              <button
                onClick={() => {
                  if (!recruitText.trim()) return;
                  onSubmitRecruit(recruitText.trim());
                  setRecruitText('');
                }}
                className="px-4 py-1.5 rounded-xl bg-violet-600 hover:bg-violet-500 text-white text-xs font-medium cursor-pointer"
              >
                立即招募
              </button>
            </div>
          </div>
        )}

        {activeModal === 'addAgent' && (
          <AddAgentModal
            availableModels={availableModels}
            defaultAgentModel={defaultAgentModel}
            managerSettings={managerSettings}
            currentRoomName={currentRoomName}
            refreshingModels={refreshingModels}
            onRefreshModels={onRefreshModels}
            roomAgents={roomAgents}
            globalAgents={globalAgents}
            onClose={onClose}
            onSubmitAddAgent={onSubmitAddAgent}
            onSubmitAttachAgent={onSubmitAttachAgent}
          />
        )}

        {activeModal === 'managerSettings' && (
          <ManagerSettingsModal
            availableModels={availableModels}
            clusterModels={clusterModels}
            refreshingModels={refreshingModels}
            onRefreshModels={onRefreshModels}
            clusterNodes={clusterNodes}
            managerSettings={managerSettings}
            currentRoomName={currentRoomName}
            sendShortcutMode={sendShortcutMode}
            onChangeSendShortcutMode={onChangeSendShortcutMode}
            onClose={onClose}
            onSaveManagerSettings={onSaveManagerSettings}
          />
        )}
      </div>
    </div>
  );
};
