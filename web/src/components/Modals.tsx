import React, { useState, useEffect, useRef } from 'react';
import {
  X,
  KeyRound,
  Sparkles,
  Plus,
  Settings,
  ChevronDown,
  ChevronRight,
  MessageSquarePlus,
  RefreshCw,
} from 'lucide-react';
import {
  ManagerSettings,
  ClusterNode,
  ClusterModelsResponse,
  CreateRoomPreset,
  SendShortcutMode,
  RoomAgent,
} from '../types';
import { sanitizeRoomPrefixPreview, getAgentDisplayName } from '../utils/agentDisplay';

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
  // Auth Modal State
  const [authToken, setAuthToken] = useState('');

  // Create Room State + Collapsible Advanced Section
  const [roomName, setRoomName] = useState('');
  const [roomDesc, setRoomDesc] = useState('');
  const [roomAdvancedOpen, setRoomAdvancedOpen] = useState(false);
  const [initAgentName, setInitAgentName] = useState('');
  const [initAgentRole, setInitAgentRole] = useState('全能 AI 研发助手');
  const [initAgentModel, setInitAgentModel] = useState('');
  const [initAgentPersona, setInitAgentPersona] = useState('');
  const [initEffort, setInitEffort] = useState('');
  const [initSummary, setInitSummary] = useState('');
  const [initWebSearch, setInitWebSearch] = useState<'default' | 'on' | 'off'>(
    'default'
  );
  const [initPromptHint, setInitPromptHint] = useState<
    'default' | 'on' | 'off'
  >('default');
  const [initNodeId, setInitNodeId] = useState('');
  const [initWorkdir, setInitWorkdir] = useState('');

  // Recruit Modal State
  const [recruitText, setRecruitText] = useState('');

  // Manual Add Agent State + Invite Existing Global Agent State
  const [addAgentTab, setAddAgentTab] = useState<'create' | 'invite'>('create');
  const [selectedInviteAgentId, setSelectedInviteAgentId] = useState('');
  const [inviteCtxLimit, setInviteCtxLimit] = useState('');
  const [manualName, setManualName] = useState('');
  const [manualRole, setManualRole] = useState('');
  const [manualAvatar, setManualAvatar] = useState('🛠️');
  const [manualModel, setManualModel] = useState('');
  const [manualPrompt, setManualPrompt] = useState('');
  const [manualAdvancedOpen, setManualAdvancedOpen] = useState(false);
  const [manualEffort, setManualEffort] = useState('');
  const [manualSummary, setManualSummary] = useState('');
  const [manualWebSearch, setManualWebSearch] = useState<
    'default' | 'on' | 'off'
  >('default');
  const [manualPromptHint, setManualPromptHint] = useState<
    'default' | 'on' | 'off'
  >('default');
  const [manualLockSecs, setManualLockSecs] = useState('');
  const [manualCtxLimit, setManualCtxLimit] = useState('');

  // Manager Settings State + Collapsible Prompt Section
  const [mgrDraft, setMgrDraft] = useState<ManagerSettings>(managerSettings);
  const [mgrClusterOpen, setMgrClusterOpen] = useState(false);
  const prevActiveModalRef = useRef<ActiveModalType>(null);

  const unjoinedGlobalAgents = globalAgents.filter(
    (ga) => !roomAgents.some((ra) => ra.agent_id === ga.agent_id)
  );
  const suggestedPrefix = sanitizeRoomPrefixPreview(currentRoomName || 'Room');

  useEffect(() => {
    const justOpened = prevActiveModalRef.current !== activeModal;
    prevActiveModalRef.current = activeModal;
    if (!justOpened) return;

    if (activeModal === 'managerSettings') {
      setMgrDraft(managerSettings);
    } else if (activeModal === 'createRoom') {
      if (createRoomPreset) {
        setInitNodeId(createRoomPreset.nodeId);
        setInitWorkdir(createRoomPreset.workspacePath);
      } else {
        setInitNodeId('');
        setInitWorkdir('');
      }
    } else if (activeModal === 'addAgent') {
      setAddAgentTab('create');
      const firstAvail = globalAgents.find(
        (ga) => !roomAgents.some((ra) => ra.agent_id === ga.agent_id)
      );
      setSelectedInviteAgentId(firstAvail?.agent_id || '');
      setInviteCtxLimit('');
      setManualLockSecs('');
      setManualCtxLimit('');
    }
  }, [activeModal, createRoomPreset, managerSettings, globalAgents, roomAgents]);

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

        {/* 2. CREATE ROOM MODAL */}
        {activeModal === 'createRoom' && (
          <div className="p-5 space-y-4 max-h-[85vh] overflow-y-auto">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold flex items-center gap-2">
                <MessageSquarePlus className="w-4 h-4 text-emerald-500" />
                <span>新建协同聊天室</span>
              </h3>
              <button
                onClick={onClose}
                className="p-1 rounded-lg text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-3">
              <div>
                <label className="block text-xs font-medium text-[var(--text-secondary)] mb-1">
                  房间名称
                </label>
                <input
                  type="text"
                  value={roomName}
                  onChange={(e) => setRoomName(e.target.value)}
                  placeholder="例如：架构设计与代码实现群"
                  className="w-full px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-xs"
                />
              </div>

              <div>
                <label className="block text-xs font-medium text-[var(--text-secondary)] mb-1">
                  房间描述（可选）
                </label>
                <input
                  type="text"
                  value={roomDesc}
                  onChange={(e) => setRoomDesc(e.target.value)}
                  placeholder="单聊或群聊协作说明"
                  className="w-full px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-xs"
                />
              </div>

              <div>
                <label className="block text-xs font-medium text-[var(--text-secondary)] mb-1">
                  绑定运行节点（可选）
                </label>
                <select
                  value={initNodeId}
                  onChange={(e) => setInitNodeId(e.target.value)}
                  className="w-full px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-xs"
                >
                  <option value="">
                    跟随全局默认 ({managerSettings.default_node_id ? `绑定: ${managerSettings.default_node_id}` : '不绑定 / Floating'})
                  </option>
                  <option value="__floating__">不绑定节点 (Floating 浮动调度)</option>
                  {clusterNodes.map((n) => (
                    <option key={n.metadata.id} value={n.metadata.id}>
                      {n.metadata.id} ({n.status.os || 'os'}/{n.status.arch || 'arch'} · {n.status.phase})
                    </option>
                  ))}
                </select>
              </div>

              {initNodeId !== '__floating__' && (
                <div>
                  <label className="block text-xs font-medium text-[var(--text-secondary)] mb-1">
                    绑定工作区目录（可选，留空按节点默认分配或 Floating）
                  </label>
                  <input
                    type="text"
                    value={initWorkdir}
                    onChange={(e) => setInitWorkdir(e.target.value)}
                    placeholder="/path/to/workspace"
                    className="w-full px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-xs"
                  />
                  {(() => {
                    const effectiveNodeId =
                      initNodeId || managerSettings.default_node_id || '';
                    const targetNode = clusterNodes.find(
                      (n) => n.metadata.id === effectiveNodeId
                    );
                    const allowedDirs =
                      targetNode?.status.allowed_workspace_dirs || [];
                    if (allowedDirs.length === 0) return null;
                    return (
                      <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
                        <span className="text-[11px] text-[var(--text-muted)]">
                          允许前缀：
                        </span>
                        {allowedDirs.map((dir) => (
                          <button
                            key={dir}
                            type="button"
                            onClick={() =>
                              setInitWorkdir(dir.endsWith('/') ? dir : `${dir}/`)
                            }
                            className="px-2 py-0.5 rounded-md bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] font-mono-code text-[11px] text-[var(--text-secondary)] cursor-pointer"
                          >
                            {dir}
                          </button>
                        ))}
                      </div>
                    );
                  })()}
                </div>
              )}

              {/* Collapsible Initial Agent Configuration */}
              <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-sidebar)] overflow-hidden">
                <button
                  type="button"
                  onClick={() => setRoomAdvancedOpen(!roomAdvancedOpen)}
                  className="w-full px-3.5 py-2.5 flex items-center justify-between text-xs font-medium text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                >
                  <span>高级配置：初始默认 Agent 参数与人设</span>
                  {roomAdvancedOpen ? (
                    <ChevronDown className="w-4 h-4 text-[var(--text-muted)]" />
                  ) : (
                    <ChevronRight className="w-4 h-4 text-[var(--text-muted)]" />
                  )}
                </button>

                {roomAdvancedOpen && (
                  <div className="p-3.5 border-t border-[var(--border-subtle)] space-y-3 text-xs">
                    <div className="grid grid-cols-2 gap-2.5">
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          初始 Agent 昵称（全局唯一）
                        </label>
                        <input
                          type="text"
                          value={initAgentName}
                          onChange={(e) => setInitAgentName(e.target.value)}
                          placeholder={`自动: ${sanitizeRoomPrefixPreview(roomName || '新协同聊天室')}_Assistant`}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        />
                      </div>
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          角色头衔
                        </label>
                        <input
                          type="text"
                          value={initAgentRole}
                          onChange={(e) => setInitAgentRole(e.target.value)}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        />
                      </div>
                    </div>

                    <div>
                      <div className="flex items-center justify-between mb-1">
                        <label className="block text-[11px] text-[var(--text-muted)]">
                          初始 Agent 模型
                        </label>
                        {onRefreshModels && (
                          <button
                            type="button"
                            onClick={() => onRefreshModels()}
                            disabled={refreshingModels}
                            title="从 api-server 刷新最新可用模型列表"
                            className="inline-flex items-center gap-1 text-[10.5px] text-[var(--text-muted)] hover:text-[var(--text-primary)] disabled:opacity-50 cursor-pointer"
                          >
                            <RefreshCw
                              className={`w-3 h-3 ${
                                refreshingModels ? 'animate-spin' : ''
                              }`}
                            />
                            <span>{refreshingModels ? '刷新中...' : '刷新模型'}</span>
                          </button>
                        )}
                      </div>
                      <select
                        value={initAgentModel}
                        onChange={(e) => setInitAgentModel(e.target.value)}
                        className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                      >
                        <option value="">
                          跟随全局默认 {defaultAgentModel ? `(${defaultAgentModel})` : ''}
                        </option>
                        {availableModels.map((m) => (
                          <option key={m} value={m}>
                            {m}
                          </option>
                        ))}
                      </select>
                    </div>

                    <div className="grid grid-cols-2 gap-2.5">
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          思考强度 (Effort)
                        </label>
                        <select
                          value={initEffort}
                          onChange={(e) => setInitEffort(e.target.value)}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="">
                            跟随全局默认 ({managerSettings.default_reasoning_effort || '未设置'})
                          </option>
                          <option value="none">none (关闭)</option>
                          <option value="low">low (轻量)</option>
                          <option value="medium">medium (中等)</option>
                          <option value="high">high (深度)</option>
                          <option value="xhigh">xhigh (极高)</option>
                        </select>
                      </div>
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          思考摘要 (Summary)
                        </label>
                        <select
                          value={initSummary}
                          onChange={(e) => setInitSummary(e.target.value)}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="">
                            跟随全局默认 ({managerSettings.default_reasoning_summary || '未设置'})
                          </option>
                          <option value="auto">auto (自动)</option>
                          <option value="concise">concise (精简)</option>
                          <option value="detailed">detailed (详细)</option>
                        </select>
                      </div>
                    </div>

                    <div className="grid grid-cols-2 gap-2.5">
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          内置联网搜索 (Web Search)
                        </label>
                        <select
                          value={initWebSearch}
                          onChange={(e) =>
                            setInitWebSearch(
                              e.target.value as 'default' | 'on' | 'off'
                            )
                          }
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="default">
                            跟随默认 (
                            {managerSettings.default_web_search
                              ? '开启'
                              : '关闭'}
                            )
                          </option>
                          <option value="on">🌐 开启联网搜索</option>
                          <option value="off">关闭</option>
                        </select>
                      </div>
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          输入发言提示 (适合小模型)
                        </label>
                        <select
                          value={initPromptHint}
                          onChange={(e) =>
                            setInitPromptHint(
                              e.target.value as 'default' | 'on' | 'off'
                            )
                          }
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="default">
                            跟随默认 (
                            {managerSettings.default_prompt_hint
                              ? '开启'
                              : '关闭'}
                            )
                          </option>
                          <option value="on">💡 开启简化提示</option>
                          <option value="off">关闭</option>
                        </select>
                      </div>
                    </div>

                    <div>
                      <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                        初始人设提示词 (System Prompt)
                      </label>
                      <textarea
                        rows={3}
                        value={initAgentPersona}
                        onChange={(e) => setInitAgentPersona(e.target.value)}
                        className="w-full p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code text-[11.5px]"
                      />
                    </div>
                  </div>
                )}
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-2">
              <button
                onClick={onClose}
                className="px-3.5 py-1.5 rounded-xl bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] text-xs font-medium cursor-pointer"
              >
                取消
              </button>
              <button
                onClick={() => {
                  onSubmitCreateRoom({
                    name: roomName.trim() || '新协同聊天室',
                    description: roomDesc.trim(),
                    default_agent_name: initAgentName.trim() || null,
                    default_agent_role: initAgentRole.trim() || '全能 AI 研发助手',
                    default_agent_persona: initAgentPersona.trim() || null,
                    default_agent_model: initAgentModel.trim() || null,
                    reasoning_effort: initEffort || null,
                    reasoning_summary: initSummary || null,
                    web_search:
                      initWebSearch === 'on'
                        ? true
                        : initWebSearch === 'off'
                        ? false
                        : null,
                    prompt_hint:
                      initPromptHint === 'on'
                        ? true
                        : initPromptHint === 'off'
                        ? false
                        : null,
                    node_id: initNodeId || null,
                    workspace_path:
                      initNodeId === '__floating__'
                        ? null
                        : initWorkdir.trim() || null,
                  });
                  setRoomName('');
                  setRoomDesc('');
                  setInitAgentName('');
                  setInitNodeId('');
                  setInitWorkdir('');
                }}
                className="px-4 py-1.5 rounded-xl bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] text-xs font-medium cursor-pointer"
              >
                创建房间
              </button>
            </div>
          </div>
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

        {/* 4. ADD / INVITE AGENT TO ROOM MODAL */}
        {activeModal === 'addAgent' && (
          <div className="p-5 space-y-4 max-h-[85vh] overflow-y-auto">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold flex items-center gap-2">
                <Plus className="w-4 h-4 text-emerald-500" />
                <span>添加房间成员</span>
              </h3>
              <button
                onClick={onClose}
                className="p-1 rounded-lg text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            {/* Dual Mode Switcher: Create New vs Invite Existing Global Agent */}
            <div className="grid grid-cols-2 gap-1 p-0.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-xs">
              <button
                type="button"
                onClick={() => setAddAgentTab('create')}
                className={`py-1.5 rounded-[9px] font-medium cursor-pointer transition-all ${
                  addAgentTab === 'create'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                新建智能体
              </button>
              <button
                type="button"
                onClick={() => setAddAgentTab('invite')}
                className={`py-1.5 rounded-[9px] font-medium cursor-pointer transition-all ${
                  addAgentTab === 'invite'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                邀请已有智能体 ({unjoinedGlobalAgents.length})
              </button>
            </div>

            {addAgentTab === 'invite' ? (
              <div className="space-y-3 text-xs">
                {unjoinedGlobalAgents.length === 0 ? (
                  <div className="py-8 px-3 text-center rounded-xl bg-[var(--bg-surface)] border border-dashed border-[var(--border-subtle)] text-[var(--text-muted)] space-y-1">
                    <div>当前没有可邀请的其他房间智能体</div>
                    <div className="text-[11px]">
                      集群中的所有标准智能体都已在本房间内，请切换「新建智能体」。
                    </div>
                  </div>
                ) : (
                  <>
                    <div className="space-y-1.5 max-h-60 overflow-y-auto pr-0.5">
                      {unjoinedGlobalAgents.map((ga) => {
                        const isSel = selectedInviteAgentId === ga.agent_id;
                        const dispName = getAgentDisplayName(ga);
                        return (
                          <div
                            key={ga.agent_id}
                            onClick={() => setSelectedInviteAgentId(ga.agent_id)}
                            className={`p-2.5 rounded-xl border cursor-pointer transition-all space-y-1 ${
                              isSel
                                ? 'bg-[var(--bg-active)] border-emerald-500/60 shadow-2xs'
                                : 'bg-[var(--bg-surface)] border-[var(--border-subtle)] hover:bg-[var(--bg-hover)]'
                            }`}
                          >
                            <div className="flex items-center justify-between gap-2">
                              <div className="flex items-center gap-1.5 font-semibold text-[var(--text-primary)] min-w-0">
                                <span>{ga.avatar}</span>
                                <span className="truncate">@{dispName}</span>
                              </div>
                              <span
                                className={`px-1.5 py-0.5 rounded text-[10px] font-medium shrink-0 ${
                                  ga.is_locked
                                    ? 'bg-amber-500/12 text-amber-600 dark:text-amber-300'
                                    : 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                                }`}
                              >
                                {ga.is_locked
                                  ? `锁定「${ga.active_room_name || '他房'}」`
                                  : '🕊️ Free'}
                              </span>
                            </div>
                            <div className="flex items-center justify-between gap-2 text-[11px] text-[var(--text-muted)]">
                              <span className="truncate">{ga.role_title || 'AI 专家'}</span>
                              <span className="font-mono-code shrink-0">{ga.model}</span>
                            </div>
                          </div>
                        );
                      })}
                    </div>

                    <div>
                      <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                        首次切入本房携带最近消息条数（默认{' '}
                        {managerSettings.default_agent_join_context_limit ?? 10}）
                      </label>
                      <input
                        type="number"
                        min={1}
                        max={200}
                        value={inviteCtxLimit}
                        onChange={(e) => setInviteCtxLimit(e.target.value)}
                        placeholder={String(
                          managerSettings.default_agent_join_context_limit ?? 10
                        )}
                        className="w-full px-3 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code"
                      />
                    </div>
                  </>
                )}

                <div className="flex justify-end gap-2 pt-2">
                  <button
                    onClick={onClose}
                    className="px-3.5 py-1.5 rounded-xl bg-[var(--bg-surface)] text-[var(--text-secondary)] text-xs font-medium cursor-pointer"
                  >
                    取消
                  </button>
                  <button
                    disabled={!selectedInviteAgentId || unjoinedGlobalAgents.length === 0}
                    onClick={() => {
                      if (!selectedInviteAgentId || !onSubmitAttachAgent) return;
                      const parsedLimit = inviteCtxLimit.trim()
                        ? Math.max(1, Math.min(200, parseInt(inviteCtxLimit.trim(), 10) || 10))
                        : null;
                      onSubmitAttachAgent(selectedInviteAgentId, parsedLimit);
                    }}
                    className="px-4 py-1.5 rounded-xl bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] text-xs font-medium cursor-pointer disabled:opacity-45"
                  >
                    邀请入群
                  </button>
                </div>
              </div>
            ) : (
              <>
            <div className="space-y-3 text-xs">
              <div className="grid grid-cols-4 gap-2.5">
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    图标
                  </label>
                  <input
                    type="text"
                    value={manualAvatar}
                    onChange={(e) => setManualAvatar(e.target.value)}
                    className="w-full px-2.5 py-1.5 text-center rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                  />
                </div>
                <div className="col-span-3">
                  <div className="flex items-center justify-between mb-1">
                    <label className="block text-[11px] text-[var(--text-muted)]">
                      昵称（全局唯一，禁止 Manager / *-Manager）
                    </label>
                    <button
                      type="button"
                      onClick={() => {
                        if (!manualName.startsWith(`${suggestedPrefix}_`)) {
                          setManualName(`${suggestedPrefix}_${manualName.trim()}`);
                        }
                      }}
                      className="text-[10.5px] text-blue-600 dark:text-blue-400 hover:underline cursor-pointer"
                    >
                      + 前缀 {suggestedPrefix}_
                    </button>
                  </div>
                  <input
                    type="text"
                    value={manualName}
                    onChange={(e) => setManualName(e.target.value)}
                    placeholder={`例如：${suggestedPrefix}_Reviewer`}
                    className="w-full px-3 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                  />
                  {/^(manager|.*-manager)$/i.test(manualName.trim()) && (
                    <div className="mt-1 text-[10.5px] text-rose-500">
                      不允许使用 Manager 或 *-Manager 作为普通智能体名称
                    </div>
                  )}
                </div>
              </div>

              <div>
                <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                  角色头衔
                </label>
                <input
                  type="text"
                  value={manualRole}
                  onChange={(e) => setManualRole(e.target.value)}
                  placeholder="例如：代码审查与测试专家"
                  className="w-full px-3 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                />
              </div>

              <div>
                <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                  人设提示词 (System Prompt)
                </label>
                <textarea
                  rows={3}
                  value={manualPrompt}
                  onChange={(e) => setManualPrompt(e.target.value)}
                  placeholder="定义该 Agent 的专业领域与工作职责..."
                  className="w-full p-2.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-[11.5px]"
                />
              </div>

              {/* Collapsible Model & Reasoning Tuning */}
              <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-sidebar)] overflow-hidden">
                <button
                  type="button"
                  onClick={() => setManualAdvancedOpen(!manualAdvancedOpen)}
                  className="w-full px-3 py-2 flex items-center justify-between text-xs font-medium text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                >
                  <span>展开模型与思考强度参数</span>
                  {manualAdvancedOpen ? (
                    <ChevronDown className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                  ) : (
                    <ChevronRight className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                  )}
                </button>
                {manualAdvancedOpen && (
                  <div className="p-3 border-t border-[var(--border-subtle)] space-y-2.5">
                    <div>
                      <div className="flex items-center justify-between mb-1">
                        <label className="block text-[11px] text-[var(--text-muted)]">
                          模型 (Model)
                        </label>
                        {onRefreshModels && (
                          <button
                            type="button"
                            onClick={() => onRefreshModels()}
                            disabled={refreshingModels}
                            title="从 api-server 刷新最新可用模型列表"
                            className="inline-flex items-center gap-1 text-[10.5px] text-[var(--text-muted)] hover:text-[var(--text-primary)] disabled:opacity-50 cursor-pointer"
                          >
                            <RefreshCw
                              className={`w-3 h-3 ${
                                refreshingModels ? 'animate-spin' : ''
                              }`}
                            />
                            <span>{refreshingModels ? '刷新中...' : '刷新模型'}</span>
                          </button>
                        )}
                      </div>
                      <select
                        value={manualModel}
                        onChange={(e) => setManualModel(e.target.value)}
                        className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                      >
                        <option value="">
                          跟随全局默认 {defaultAgentModel ? `(${defaultAgentModel})` : ''}
                        </option>
                        {availableModels.map((m) => (
                          <option key={m} value={m}>
                            {m}
                          </option>
                        ))}
                      </select>
                    </div>
                    <div className="grid grid-cols-2 gap-2">
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          思考强度 (Effort)
                        </label>
                        <select
                          value={manualEffort}
                          onChange={(e) => setManualEffort(e.target.value)}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="">
                            跟随全局默认 ({managerSettings.default_reasoning_effort || '未设置'})
                          </option>
                          <option value="none">none</option>
                          <option value="low">low</option>
                          <option value="medium">medium</option>
                          <option value="high">high</option>
                          <option value="xhigh">xhigh</option>
                        </select>
                      </div>
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          思考摘要 (Summary)
                        </label>
                        <select
                          value={manualSummary}
                          onChange={(e) => setManualSummary(e.target.value)}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="">
                            跟随全局默认 ({managerSettings.default_reasoning_summary || '未设置'})
                          </option>
                          <option value="auto">auto</option>
                          <option value="concise">concise</option>
                          <option value="detailed">detailed</option>
                        </select>
                      </div>
                    </div>

                    <div className="grid grid-cols-2 gap-2.5">
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          内置联网搜索 (Web Search)
                        </label>
                        <select
                          value={manualWebSearch}
                          onChange={(e) =>
                            setManualWebSearch(
                              e.target.value as 'default' | 'on' | 'off'
                            )
                          }
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="default">
                            跟随默认 (
                            {managerSettings.default_web_search
                              ? '开启'
                              : '关闭'}
                            )
                          </option>
                          <option value="on">🌐 开启联网搜索</option>
                          <option value="off">关闭</option>
                        </select>
                      </div>
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          输入发言提示 (适合小模型)
                        </label>
                        <select
                          value={manualPromptHint}
                          onChange={(e) =>
                            setManualPromptHint(
                              e.target.value as 'default' | 'on' | 'off'
                            )
                          }
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)]"
                        >
                          <option value="default">
                            跟随默认 (
                            {managerSettings.default_prompt_hint
                              ? '开启'
                              : '关闭'}
                            )
                          </option>
                          <option value="on">💡 开启简化提示</option>
                          <option value="off">关闭</option>
                        </select>
                      </div>
                    </div>
                    <div className="grid grid-cols-2 gap-2.5">
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          跨房锁定超时 (秒, 留空跟随全局)
                        </label>
                        <input
                          type="number"
                          min={0}
                          value={manualLockSecs}
                          onChange={(e) => setManualLockSecs(e.target.value)}
                          placeholder={String(
                            managerSettings.default_agent_room_lock_secs ?? 3600
                          )}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code"
                        />
                      </div>
                      <div>
                        <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                          入群初始可见消息条数
                        </label>
                        <input
                          type="number"
                          min={1}
                          max={200}
                          value={manualCtxLimit}
                          onChange={(e) => setManualCtxLimit(e.target.value)}
                          placeholder={String(
                            managerSettings.default_agent_join_context_limit ?? 10
                          )}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code"
                        />
                      </div>
                    </div>
                  </div>
                )}
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-2">
              <button
                onClick={onClose}
                className="px-3.5 py-1.5 rounded-xl bg-[var(--bg-surface)] text-[var(--text-secondary)] text-xs font-medium cursor-pointer"
              >
                取消
              </button>
              <button
                disabled={
                  !manualName.trim() ||
                  /^(manager|.*-manager)$/i.test(manualName.trim())
                }
                onClick={() => {
                  const trimmedName = manualName.trim();
                  if (!trimmedName || /^(manager|.*-manager)$/i.test(trimmedName)) {
                    return;
                  }
                  onSubmitAddAgent({
                    name: trimmedName,
                    role_title: manualRole.trim() || 'AI 专家',
                    avatar: manualAvatar.trim() || '🛠️',
                    persona_prompt: manualPrompt.trim(),
                    model: manualModel.trim() || null,
                    reasoning_effort: manualEffort || null,
                    reasoning_summary: manualSummary || null,
                    web_search:
                      manualWebSearch === 'on'
                        ? true
                        : manualWebSearch === 'off'
                        ? false
                        : null,
                    prompt_hint:
                      manualPromptHint === 'on'
                        ? true
                        : manualPromptHint === 'off'
                        ? false
                        : null,
                    room_lock_secs: manualLockSecs.trim()
                      ? Math.max(0, parseInt(manualLockSecs.trim(), 10) || 0)
                      : null,
                    initial_context_limit: manualCtxLimit.trim()
                      ? Math.max(
                          1,
                          Math.min(200, parseInt(manualCtxLimit.trim(), 10) || 10)
                        )
                      : null,
                  });
                  setManualName('');
                  setManualRole('');
                  setManualPrompt('');
                  setManualLockSecs('');
                  setManualCtxLimit('');
                }}
                className="px-4 py-1.5 rounded-xl bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] text-xs font-medium cursor-pointer disabled:opacity-45"
              >
                添加入群
              </button>
            </div>
              </>
            )}
          </div>
        )}

        {/* 5. @MANAGER GLOBAL SETTINGS MODAL */}
        {activeModal === 'managerSettings' && (
          <div className="p-5 space-y-4 max-h-[85vh] overflow-y-auto">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold flex items-center gap-2">
                <Settings className="w-4 h-4 text-violet-500" />
                <span>全局与 @Manager 默认设置</span>
              </h3>
              <div className="flex items-center gap-2">
                {onRefreshModels && (
                  <button
                    type="button"
                    onClick={() => onRefreshModels()}
                    disabled={refreshingModels}
                    title="强制触发 api-server 重新拉取上游 /v1/models 模型列表"
                    className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] disabled:opacity-50 cursor-pointer"
                  >
                    <RefreshCw
                      className={`w-3 h-3 ${
                        refreshingModels ? 'animate-spin' : ''
                      }`}
                    />
                    <span>{refreshingModels ? '刷新中...' : '刷新模型列表'}</span>
                  </button>
                )}
                <button
                  onClick={onClose}
                  className="p-1 rounded-lg text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                >
                  <X className="w-4 h-4" />
                </button>
              </div>
            </div>

            {clusterModels && (
              <div className="px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[11px] flex flex-wrap items-center justify-between gap-2 text-[var(--text-muted)]">
                <span>
                  集群模型目录：{clusterModels.models?.length || 0} 个可用模型
                  {clusterModels.default_model
                    ? ` · 集群默认 ${clusterModels.default_model}`
                    : ''}
                </span>
                <span>
                  {clusterModels.last_refreshed_at
                    ? `上次刷新: ${new Date(
                        clusterModels.last_refreshed_at
                      ).toLocaleTimeString()}`
                    : ''}
                  {clusterModels.last_error
                    ? ` · ⚠ ${clusterModels.last_error}`
                    : ''}
                </span>
              </div>
            )}

            <div className="space-y-3 text-xs">
              <div className="grid grid-cols-2 gap-2.5">
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    Manager 使用模型
                  </label>
                  <select
                    value={mgrDraft.manager_model}
                    onChange={(e) =>
                      setMgrDraft({ ...mgrDraft, manager_model: e.target.value })
                    }
                    className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                  >
                    {Array.from(
                      new Set([...availableModels, mgrDraft.manager_model])
                    ).map((m) => (
                      <option key={m} value={m}>
                        {m}
                      </option>
                    ))}
                  </select>
                </div>

                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    新建 Agent 默认模型
                  </label>
                  <select
                    value={mgrDraft.default_agent_model}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        default_agent_model: e.target.value,
                      })
                    }
                    className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                  >
                    {Array.from(
                      new Set([...availableModels, mgrDraft.default_agent_model])
                    ).map((m) => (
                      <option key={m} value={m}>
                        {m}
                      </option>
                    ))}
                  </select>
                </div>
              </div>

              <div className="grid grid-cols-3 gap-2">
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    默认思考强度
                  </label>
                  <select
                    value={mgrDraft.default_reasoning_effort || ''}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        default_reasoning_effort: e.target.value || null,
                      })
                    }
                    className="w-full px-2 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                  >
                    <option value="">网关默认</option>
                    <option value="none">none</option>
                    <option value="low">low</option>
                    <option value="medium">medium</option>
                    <option value="high">high</option>
                    <option value="xhigh">xhigh</option>
                  </select>
                </div>
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    默认思考摘要
                  </label>
                  <select
                    value={mgrDraft.default_reasoning_summary || ''}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        default_reasoning_summary: e.target.value || null,
                      })
                    }
                    className="w-full px-2 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                  >
                    <option value="">网关默认</option>
                    <option value="auto">auto</option>
                    <option value="concise">concise</option>
                    <option value="detailed">detailed</option>
                  </select>
                </div>
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    默认接力上限(0=∞)
                  </label>
                  <input
                    type="number"
                    min={0}
                    value={mgrDraft.max_agent_relay_depth}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        max_agent_relay_depth: Math.max(
                          0,
                          parseInt(e.target.value || '0', 10)
                        ),
                      })
                    }
                    className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code"
                  />
                </div>
              </div>

              <div className="grid grid-cols-3 gap-2">
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    默认锁定超时(秒)
                  </label>
                  <input
                    type="number"
                    min={0}
                    value={mgrDraft.default_agent_room_lock_secs ?? 3600}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        default_agent_room_lock_secs: Math.max(
                          0,
                          parseInt(e.target.value || '0', 10)
                        ),
                      })
                    }
                    className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code"
                  />
                </div>
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    入群初始消息数
                  </label>
                  <input
                    type="number"
                    min={0}
                    max={200}
                    value={mgrDraft.default_agent_join_context_limit ?? 10}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        default_agent_join_context_limit: Math.max(
                          0,
                          Math.min(200, parseInt(e.target.value || '10', 10))
                        ),
                      })
                    }
                    className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code"
                  />
                </div>
                <div>
                  <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                    房间分页加载条数
                  </label>
                  <input
                    type="number"
                    min={10}
                    max={200}
                    value={mgrDraft.default_room_page_size ?? 50}
                    onChange={(e) =>
                      setMgrDraft({
                        ...mgrDraft,
                        default_room_page_size: Math.max(
                          10,
                          Math.min(200, parseInt(e.target.value || '50', 10))
                        ),
                      })
                    }
                    className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code"
                  />
                </div>
              </div>

              <label className="flex items-center justify-between px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] cursor-pointer select-none">
                <div className="space-y-0.5">
                  <div className="font-medium text-[var(--text-primary)]">
                    🌐 默认开启内置联网搜索 (web_search)
                  </div>
                  <div className="text-[10.5px] text-[var(--text-muted)]">
                    向模型下发 OpenResponses 原生内置搜索工具声明
                  </div>
                </div>
                <input
                  type="checkbox"
                  checked={Boolean(mgrDraft.default_web_search)}
                  onChange={(e) =>
                    setMgrDraft({
                      ...mgrDraft,
                      default_web_search: e.target.checked,
                    })
                  }
                  className="w-4 h-4 accent-emerald-500 cursor-pointer"
                />
              </label>

              <label className="flex items-center justify-between px-3 py-2 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] cursor-pointer select-none">
                <div className="space-y-0.5">
                  <div className="font-medium text-[var(--text-primary)]">
                    💡 默认开启小模型输入发言提示 (prompt_hint)
                  </div>
                  <div className="text-[10.5px] text-[var(--text-muted)]">
                    默认关闭（完整规则已在房间 System Prompt 中）；开启后每次输入末尾附加简化版 chatroom_speak 提示
                  </div>
                </div>
                <input
                  type="checkbox"
                  checked={Boolean(mgrDraft.default_prompt_hint)}
                  onChange={(e) =>
                    setMgrDraft({
                      ...mgrDraft,
                      default_prompt_hint: e.target.checked,
                    })
                  }
                  className="w-4 h-4 accent-emerald-500 cursor-pointer"
                />
              </label>

              <div>
                <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                  发送与换行快捷键配置
                </label>
                <select
                  value={sendShortcutMode}
                  onChange={(e) =>
                    onChangeSendShortcutMode(e.target.value as SendShortcutMode)
                  }
                  className="w-full px-2.5 py-1.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                >
                  <option value="enter_send">
                    Enter 发送，Shift+Enter 换行
                  </option>
                  <option value="shift_enter_send">
                    Shift+Enter 发送，Enter (回车) 换行
                  </option>
                </select>
              </div>

              {/* Collapsible Node / Workspace Binding & Manager System Prompt */}
              <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-sidebar)] overflow-hidden">
                <button
                  type="button"
                  onClick={() => setMgrClusterOpen(!mgrClusterOpen)}
                  className="w-full px-3 py-2 flex items-center justify-between text-xs font-medium text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                >
                  <span>节点绑定与 @Manager 系统提示词</span>
                  {mgrClusterOpen ? (
                    <ChevronDown className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                  ) : (
                    <ChevronRight className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                  )}
                </button>
                {mgrClusterOpen && (
                  <div className="p-3 border-t border-[var(--border-subtle)] space-y-2.5">
                    <div>
                      <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                        默认绑定节点 ID（Pinned 模式可选）
                      </label>
                      <select
                        value={mgrDraft.default_node_id || ''}
                        onChange={(e) =>
                          setMgrDraft({
                            ...mgrDraft,
                            default_node_id: e.target.value || null,
                          })
                        }
                        className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code"
                      >
                        <option value="">不绑定节点 (Floating 浮动调度)</option>
                        {clusterNodes.map((n) => (
                          <option key={n.metadata.id} value={n.metadata.id}>
                            {n.metadata.id} ({n.status.os || 'os'}/{n.status.arch || 'arch'} · {n.status.phase})
                          </option>
                        ))}
                        {mgrDraft.default_node_id &&
                          !clusterNodes.some(
                            (n) => n.metadata.id === mgrDraft.default_node_id
                          ) && (
                            <option value={mgrDraft.default_node_id}>
                              {mgrDraft.default_node_id} (当前离线)
                            </option>
                          )}
                      </select>
                    </div>
                    <div>
                      <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                        默认工作区目录（Pinned 模式可选）
                      </label>
                      <input
                        type="text"
                        value={mgrDraft.default_workspace_root || ''}
                        onChange={(e) =>
                          setMgrDraft({
                            ...mgrDraft,
                            default_workspace_root: e.target.value || null,
                          })
                        }
                        placeholder="/path/to/default/workspace"
                        className="w-full px-2.5 py-1.5 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code"
                      />
                      {(() => {
                        const targetNode = clusterNodes.find(
                          (n) => n.metadata.id === mgrDraft.default_node_id
                        );
                        const allowedDirs =
                          targetNode?.status.allowed_workspace_dirs || [];
                        if (allowedDirs.length === 0) return null;
                        return (
                          <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
                            <span className="text-[10.5px] text-[var(--text-muted)]">
                              允许前缀：
                            </span>
                            {allowedDirs.map((dir) => (
                              <button
                                key={dir}
                                type="button"
                                onClick={() =>
                                  setMgrDraft({
                                    ...mgrDraft,
                                    default_workspace_root: dir.endsWith('/')
                                      ? dir
                                      : `${dir}/`,
                                  })
                                }
                                className="px-2 py-0.5 rounded-md bg-[var(--bg-main)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] font-mono-code text-[10.5px] text-[var(--text-secondary)] cursor-pointer"
                              >
                                {dir}
                              </button>
                            ))}
                          </div>
                        );
                      })()}
                    </div>
                    <div>
                      <label className="block text-[11px] text-[var(--text-muted)] mb-1">
                        Manager 系统提示词
                      </label>
                      <textarea
                        rows={4}
                        value={mgrDraft.manager_system_prompt}
                        onChange={(e) =>
                          setMgrDraft({
                            ...mgrDraft,
                            manager_system_prompt: e.target.value,
                          })
                        }
                        className="w-full p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code text-[11.5px]"
                      />
                    </div>
                  </div>
                )}
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-2">
              <button
                onClick={onClose}
                className="px-3.5 py-1.5 rounded-xl bg-[var(--bg-surface)] text-[var(--text-secondary)] text-xs font-medium cursor-pointer"
              >
                关闭
              </button>
              <button
                onClick={() => onSaveManagerSettings(mgrDraft)}
                className="px-4 py-1.5 rounded-xl bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] text-xs font-medium cursor-pointer"
              >
                保存设置
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
