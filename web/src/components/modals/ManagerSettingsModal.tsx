import React, { useEffect, useState } from 'react';
import { ChevronDown, ChevronRight, RefreshCw, Settings, X } from 'lucide-react';
import { ClusterModelsResponse, ClusterNode, ManagerSettings, SendShortcutMode } from '../../types';
import { sanitizeRoomPrefixPreview } from '../../utils/agentDisplay';

interface ManagerSettingsModalProps {
  availableModels: string[];
  clusterModels?: ClusterModelsResponse | null;
  refreshingModels?: boolean;
  onRefreshModels?: () => Promise<void> | void;
  clusterNodes: ClusterNode[];
  managerSettings: ManagerSettings;
  currentRoomName?: string;
  sendShortcutMode: SendShortcutMode;
  onChangeSendShortcutMode: (mode: SendShortcutMode) => void;
  onClose: () => void;
  onSaveManagerSettings: (settings: ManagerSettings) => void;
}

export const ManagerSettingsModal: React.FC<ManagerSettingsModalProps> = ({
  availableModels,
  clusterModels,
  refreshingModels = false,
  onRefreshModels,
  clusterNodes,
  managerSettings,
  currentRoomName = '',
  sendShortcutMode,
  onChangeSendShortcutMode,
  onClose,
  onSaveManagerSettings,
}) => {
  const [mgrDraft, setMgrDraft] = useState<ManagerSettings>(managerSettings);
  const [mgrClusterOpen, setMgrClusterOpen] = useState(false);
  const suggestedPrefix = sanitizeRoomPrefixPreview(currentRoomName || 'Room');

  useEffect(() => {
    setMgrDraft(managerSettings);
  }, [managerSettings]);

  return (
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
  );
};
