import React, { useEffect, useState } from 'react';
import { ChevronDown, ChevronRight, MessageSquarePlus, RefreshCw, X } from 'lucide-react';
import { ClusterNode, CreateRoomPreset, ManagerSettings } from '../../types';
import { sanitizeRoomPrefixPreview } from '../../utils/agentDisplay';

export interface CreateRoomPayload {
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
}

interface CreateRoomModalProps {
  availableModels: string[];
  clusterNodes: ClusterNode[];
  defaultAgentModel: string;
  managerSettings: ManagerSettings;
  refreshingModels?: boolean;
  onRefreshModels?: () => Promise<void> | void;
  createRoomPreset?: CreateRoomPreset | null;
  onClose: () => void;
  onSubmitCreateRoom: (payload: CreateRoomPayload) => void;
}

export const CreateRoomModal: React.FC<CreateRoomModalProps> = ({
  availableModels,
  clusterNodes,
  defaultAgentModel,
  managerSettings,
  refreshingModels = false,
  onRefreshModels,
  createRoomPreset,
  onClose,
  onSubmitCreateRoom,
}) => {
  const [roomName, setRoomName] = useState('');
  const [roomDesc, setRoomDesc] = useState('');
  const [roomAdvancedOpen, setRoomAdvancedOpen] = useState(false);
  const [initAgentName, setInitAgentName] = useState('');
  const [initAgentRole, setInitAgentRole] = useState('全能 AI 研发助手');
  const [initAgentModel, setInitAgentModel] = useState('');
  const [initAgentPersona, setInitAgentPersona] = useState('');
  const [initEffort, setInitEffort] = useState('');
  const [initSummary, setInitSummary] = useState('');
  const [initWebSearch, setInitWebSearch] = useState<'default' | 'on' | 'off'>('default');
  const [initPromptHint, setInitPromptHint] = useState<'default' | 'on' | 'off'>('default');
  const [initNodeId, setInitNodeId] = useState(createRoomPreset?.nodeId || '');
  const [initWorkdir, setInitWorkdir] = useState(createRoomPreset?.workspacePath || '');

  useEffect(() => {
    if (createRoomPreset) {
      setInitNodeId(createRoomPreset.nodeId);
      setInitWorkdir(createRoomPreset.workspacePath);
    }
  }, [createRoomPreset]);

  return (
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
  );
};
