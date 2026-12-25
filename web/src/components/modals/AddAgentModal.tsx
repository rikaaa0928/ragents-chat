import React, { useEffect, useState } from 'react';
import { ChevronDown, ChevronRight, Plus, RefreshCw, X } from 'lucide-react';
import { ManagerSettings, RoomAgent } from '../../types';
import { getAgentDisplayName, sanitizeRoomPrefixPreview } from '../../utils/agentDisplay';

export interface AddAgentPayload {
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
}

interface AddAgentModalProps {
  availableModels: string[];
  defaultAgentModel: string;
  managerSettings: ManagerSettings;
  currentRoomName?: string;
  refreshingModels?: boolean;
  onRefreshModels?: () => Promise<void> | void;
  roomAgents: RoomAgent[];
  globalAgents: RoomAgent[];
  onClose: () => void;
  onSubmitAddAgent: (payload: AddAgentPayload) => void;
  onSubmitAttachAgent?: (agentId: string, initialContextLimit: number | null) => void;
}

export const AddAgentModal: React.FC<AddAgentModalProps> = ({
  availableModels,
  defaultAgentModel,
  managerSettings,
  currentRoomName = '',
  refreshingModels = false,
  onRefreshModels,
  roomAgents,
  globalAgents,
  onClose,
  onSubmitAddAgent,
  onSubmitAttachAgent,
}) => {
  const suggestedPrefix = sanitizeRoomPrefixPreview(currentRoomName || 'Room');
  const unjoinedGlobalAgents = globalAgents.filter(
    (ga) => !roomAgents.some((ra) => ra.agent_id === ga.agent_id)
  );
  const [addAgentTab, setAddAgentTab] = useState<'create' | 'invite'>('create');
  const [selectedInviteAgentId, setSelectedInviteAgentId] = useState(unjoinedGlobalAgents[0]?.agent_id || '');
  const [inviteCtxLimit, setInviteCtxLimit] = useState('');
  const [manualName, setManualName] = useState('');
  const [manualRole, setManualRole] = useState('');
  const [manualAvatar, setManualAvatar] = useState('🛠️');
  const [manualModel, setManualModel] = useState('');
  const [manualPrompt, setManualPrompt] = useState('');
  const [manualAdvancedOpen, setManualAdvancedOpen] = useState(false);
  const [manualEffort, setManualEffort] = useState('');
  const [manualSummary, setManualSummary] = useState('');
  const [manualWebSearch, setManualWebSearch] = useState<'default' | 'on' | 'off'>('default');
  const [manualPromptHint, setManualPromptHint] = useState<'default' | 'on' | 'off'>('default');
  const [manualLockSecs, setManualLockSecs] = useState('');
  const [manualCtxLimit, setManualCtxLimit] = useState('');

  useEffect(() => {
    if (!selectedInviteAgentId && unjoinedGlobalAgents[0]) {
      setSelectedInviteAgentId(unjoinedGlobalAgents[0].agent_id);
    }
  }, [selectedInviteAgentId, unjoinedGlobalAgents]);

  return (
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
  );
};
