import React, { useEffect, useState } from 'react';
import { Clock, Cpu, FileText, GitBranch, Lock, RefreshCw, Save, Unlock } from 'lucide-react';
import { InspectorSnapshot, ManagerSettings, PermissionRuleEntry, Room, RoomAgent, ScheduleDeliveryMode } from '../../types';
import { isManagerAgent } from '../../utils/agentDisplay';
import { InspectorConfigPermissionsTab } from './InspectorConfigPermissionsTab';
import { InspectorConfigSchedulesAndLineageTab } from './InspectorConfigSchedulesAndLineageTab';

export type InspectorConfigTab = 'reasoning' | 'prompt' | 'permissions' | 'schedules' | 'lineage';

interface InspectorAgentConfigDrawerProps {
  activeConfigTab: InspectorConfigTab;
  setActiveConfigTab: (tab: InspectorConfigTab) => void;
  onClose: () => void;
  room: Room | null;
  inspector: InspectorSnapshot | null;
  inspectedAgent: RoomAgent;
  managerSettings?: ManagerSettings;
  availableModels: string[];
  onRefreshModels?: () => Promise<void> | void;
  refreshingModels?: boolean;
  onSelectAgent: (agentId: string, sessionId?: string) => void;
  onUpdateAgentConfig: (agentId: string, patch: any) => void;
  onRevokePermissionRule?: (agentId: string, rule: PermissionRuleEntry, sessionId?: string) => void;
  onToggleSchedule?: (agentId: string, scheduleId: string, enabled: boolean) => void;
  onUpdateScheduleDeliveryMode?: (agentId: string, scheduleId: string, deliveryMode: ScheduleDeliveryMode) => void;
  onRunScheduleNow?: (agentId: string, scheduleId: string) => void;
  onDeleteSchedule?: (agentId: string, scheduleId: string) => void;
}

export const InspectorAgentConfigDrawer: React.FC<InspectorAgentConfigDrawerProps> = ({
  activeConfigTab,
  setActiveConfigTab,
  onClose,
  room,
  inspector,
  inspectedAgent,
  managerSettings,
  availableModels,
  onRefreshModels,
  refreshingModels = false,
  onSelectAgent,
  onUpdateAgentConfig,
  onRevokePermissionRule,
  onToggleSchedule,
  onUpdateScheduleDeliveryMode,
  onRunScheduleNow,
  onDeleteSchedule,
}) => {
  const [roleDraft, setRoleDraft] = useState(inspectedAgent.role_title || '');
  const [promptDraft, setPromptDraft] = useState(inspectedAgent.persona_prompt || '');
  const [lockSecsDraft, setLockSecsDraft] = useState(
    inspectedAgent.room_lock_secs !== null && inspectedAgent.room_lock_secs !== undefined
      ? String(inspectedAgent.room_lock_secs)
      : ''
  );

  useEffect(() => {
    setRoleDraft(inspectedAgent.role_title || '');
    setPromptDraft(inspectedAgent.persona_prompt || '');
    setLockSecsDraft(
      inspectedAgent.room_lock_secs !== null && inspectedAgent.room_lock_secs !== undefined
        ? String(inspectedAgent.room_lock_secs)
        : ''
    );
  }, [inspectedAgent.agent_id, inspectedAgent.role_title, inspectedAgent.persona_prompt, inspectedAgent.room_lock_secs]);

  return (
                <div className="p-3 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] space-y-2.5 shrink-0 text-xs max-h-[50%] overflow-y-auto">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-1 p-0.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] overflow-x-auto no-scrollbar">
                      <button
                        onClick={() => setActiveConfigTab('reasoning')}
                        className={`px-2 py-1 rounded-md text-[11px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-colors ${
                          activeConfigTab === 'reasoning'
                            ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                            : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <Cpu className="w-3 h-3 text-blue-500" />
                        <span>模型与思考</span>
                      </button>

                      <button
                        onClick={() => setActiveConfigTab('prompt')}
                        className={`px-2 py-1 rounded-md text-[11px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-colors ${
                          activeConfigTab === 'prompt'
                            ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                            : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <FileText className="w-3 h-3 text-emerald-500" />
                        <span>Prompt</span>
                        <Unlock className="w-2.5 h-2.5 text-emerald-500" />
                      </button>

                      <button
                        onClick={() => setActiveConfigTab('permissions')}
                        className={`px-2 py-1 rounded-md text-[11px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-colors ${
                          activeConfigTab === 'permissions'
                            ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                            : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <Lock className="w-3 h-3 text-amber-500" />
                        <span>权限</span>
                        {(() => {
                          const nonDefaultCount = (
                            inspector?.permission_summary?.rules || []
                          ).filter(
                            (r) => r.scope !== 'builtin' && r.scope !== 'node_base'
                          ).length;
                          return nonDefaultCount > 0 ? (
                            <span className="px-1 py-0 rounded bg-amber-500/20 text-amber-600 dark:text-amber-300 text-[9.5px] font-mono-code">
                              +{nonDefaultCount}
                            </span>
                          ) : null;
                        })()}
                      </button>

                      <button
                        onClick={() => setActiveConfigTab('schedules')}
                        className={`px-2 py-1 rounded-md text-[11px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-colors ${
                          activeConfigTab === 'schedules'
                            ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                            : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <Clock className="w-3 h-3 text-cyan-500" />
                        <span>定时</span>
                        {(inspector?.schedules || []).length > 0 && (
                          <span className="px-1 py-0 rounded bg-cyan-500/20 text-cyan-600 dark:text-cyan-300 text-[9.5px] font-mono-code">
                            {(inspector?.schedules || []).length}
                          </span>
                        )}
                      </button>

                      <button
                        onClick={() => setActiveConfigTab('lineage')}
                        className={`px-2 py-1 rounded-md text-[11px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-colors ${
                          activeConfigTab === 'lineage'
                            ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                            : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <GitBranch className="w-3 h-3 text-violet-500" />
                        <span>血缘 ({inspectedAgent.session_chain?.length || 1})</span>
                      </button>
                    </div>

                    <button
                      onClick={onClose}
                      className="text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)] px-1.5 py-0.5 rounded hover:bg-[var(--bg-hover)] cursor-pointer shrink-0"
                    >
                      收起 ▲
                    </button>
                  </div>

                  {/* Config Tab 1: Model & Reasoning */}
                  {activeConfigTab === 'reasoning' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                      <div className="grid grid-cols-3 gap-2">
                        <div>
                          <div className="flex items-center justify-between mb-1">
                            <label className="block text-[10.5px] text-[var(--text-muted)]">
                              模型 (Model)
                            </label>
                            {onRefreshModels && (
                              <button
                                type="button"
                                onClick={() => onRefreshModels()}
                                disabled={refreshingModels}
                                title="刷新集群可用模型列表"
                                className="inline-flex items-center gap-0.5 text-[10px] text-[var(--text-muted)] hover:text-[var(--text-primary)] disabled:opacity-50 cursor-pointer"
                              >
                                <RefreshCw
                                  className={`w-2.5 h-2.5 ${
                                    refreshingModels ? 'animate-spin' : ''
                                  }`}
                                />
                                <span>刷新</span>
                              </button>
                            )}
                          </div>
                          <select
                            value={inspectedAgent.model || ''}
                            onChange={(e) =>
                              onUpdateAgentConfig(inspectedAgent.agent_id, {
                                model: e.target.value || null,
                              })
                            }
                            className="w-full px-2 py-1 rounded-md bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[11.5px]"
                          >
                            {Array.from(
                              new Set([...availableModels, inspectedAgent.model])
                            ).map((m) => (
                              <option key={m} value={m}>
                                {m}
                              </option>
                            ))}
                          </select>
                        </div>

                        <div>
                          <label className="block text-[10.5px] text-[var(--text-muted)] mb-1">
                            思考强度 (Effort)
                          </label>
                          <select
                            value={inspectedAgent.reasoning_effort || ''}
                            onChange={(e) =>
                              onUpdateAgentConfig(inspectedAgent.agent_id, {
                                reasoning_effort: e.target.value || null,
                              })
                            }
                            className="w-full px-2 py-1 rounded-md bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[11.5px]"
                          >
                            <option value="">默认</option>
                            <option value="none">none (关闭)</option>
                            <option value="low">low (轻量)</option>
                            <option value="medium">medium (中等)</option>
                            <option value="high">high (深度)</option>
                            <option value="xhigh">xhigh (极高)</option>
                          </select>
                        </div>

                        <div>
                          <label className="block text-[10.5px] text-[var(--text-muted)] mb-1">
                            思考摘要 (Summary)
                          </label>
                          <select
                            value={inspectedAgent.reasoning_summary || ''}
                            onChange={(e) =>
                              onUpdateAgentConfig(inspectedAgent.agent_id, {
                                reasoning_summary: e.target.value || null,
                              })
                            }
                            className="w-full px-2 py-1 rounded-md bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[11.5px]"
                          >
                            <option value="">默认</option>
                            <option value="auto">auto (自动)</option>
                            <option value="concise">concise (精简)</option>
                            <option value="detailed">detailed (详细)</option>
                          </select>
                        </div>
                      </div>

                      <label className="flex items-center justify-between px-2.5 py-1.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] cursor-pointer select-none">
                        <span className="text-[11px] font-medium text-[var(--text-primary)]">
                          🌐 内置联网搜索 (web_search)
                        </span>
                        <input
                          type="checkbox"
                          checked={Boolean(inspectedAgent.web_search)}
                          onChange={(e) =>
                            onUpdateAgentConfig(inspectedAgent.agent_id, {
                              web_search: e.target.checked,
                            })
                          }
                          className="w-3.5 h-3.5 accent-emerald-500 cursor-pointer"
                        />
                      </label>

                      <label
                        className="flex items-center justify-between px-2.5 py-1.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] cursor-pointer select-none"
                        title="默认关闭（完整规则已在房间 System Prompt 中）；开启后每次输入末尾附加简化版 chatroom_speak 提示，适合小模型"
                      >
                        <span className="text-[11px] font-medium text-[var(--text-primary)]">
                          💡 输入附加发言提示 (适合小模型)
                        </span>
                        <input
                          type="checkbox"
                          checked={Boolean(inspectedAgent.prompt_hint)}
                          onChange={(e) =>
                            onUpdateAgentConfig(inspectedAgent.agent_id, {
                              prompt_hint: e.target.checked,
                            })
                          }
                          className="w-3.5 h-3.5 accent-emerald-500 cursor-pointer"
                        />
                      </label>

                      {!isManagerAgent(inspectedAgent) && (
                        <div className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)]">
                          <div className="min-w-0">
                            <div className="text-[11px] font-medium text-[var(--text-primary)]">
                              ⏱️ 跨房锁定超时 (秒)
                            </div>
                            <div className="text-[10px] text-[var(--text-muted)] truncate">
                              留空跟随全局 ({managerSettings?.default_agent_room_lock_secs ?? 3600}s)；填 0 不锁定
                            </div>
                          </div>
                          <div className="flex items-center gap-1 shrink-0">
                            <input
                              type="number"
                              min={0}
                              placeholder={String(
                                managerSettings?.default_agent_room_lock_secs ?? 3600
                              )}
                              value={lockSecsDraft}
                              onChange={(e) => setLockSecsDraft(e.target.value)}
                              className="w-20 px-2 py-1 rounded-md bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code text-[11px]"
                            />
                            <button
                              type="button"
                              onClick={() => {
                                const trimmed = lockSecsDraft.trim();
                                const parsed = trimmed === '' ? null : Math.max(0, parseInt(trimmed, 10) || 0);
                                onUpdateAgentConfig(inspectedAgent.agent_id, {
                                  room_lock_secs: parsed,
                                });
                              }}
                              className="px-2 py-1 rounded-md bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] text-[10.5px] font-medium cursor-pointer"
                            >
                              应用
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  )}

                  {/* Config Tab 2: 4-Segment System Prompt & Role Editor */}
                  {activeConfigTab === 'prompt' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2.5">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-semibold text-[11.5px] text-[var(--text-primary)]">
                          [3. Client Prompt] 角色头衔与人设提示词
                        </span>
                        <span className="px-2 py-0.5 rounded-full text-[10px] font-medium bg-emerald-500/12 text-emerald-600 dark:text-emerald-400">
                          🟢 随时可修改 (下轮生效)
                        </span>
                      </div>

                      <div className="flex items-center gap-2">
                        <span className="text-[11px] text-[var(--text-muted)] shrink-0">
                          头衔:
                        </span>
                        <input
                          type="text"
                          value={roleDraft}
                          onChange={(e) => setRoleDraft(e.target.value)}
                          className="flex-1 px-2 py-1 rounded-md bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-xs"
                        />
                      </div>

                      <textarea
                        rows={3}
                        value={promptDraft}
                        onChange={(e) => setPromptDraft(e.target.value)}
                        className="w-full p-2 rounded-md bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-[11.5px] leading-relaxed resize-y"
                      />

                      <div className="flex justify-end">
                        <button
                          onClick={() =>
                            onUpdateAgentConfig(inspectedAgent.agent_id, {
                              role_title: roleDraft.trim() || null,
                              persona_prompt: promptDraft.trim(),
                            })
                          }
                          className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 cursor-pointer"
                        >
                          <Save className="w-3 h-3" />
                          <span>保存 Client Prompt 修改</span>
                        </button>
                      </div>

                      {(() => {
                        const parts = inspector?.session?.status?.latest_prompt_parts;
                        const sysPrompt = parts?.system_prompt?.trim() || '';
                        const nodePrompt = parts?.node_prompt?.trim() || '';
                        const clientPrompt =
                          parts?.client_prompt?.trim() ||
                          inspectedAgent.persona_prompt?.trim() ||
                          '';
                        const extEntries = Object.entries(parts?.extension_prompts || {});
                        const assembledSections = [
                          sysPrompt,
                          nodePrompt,
                          clientPrompt,
                          ...extEntries.map(([, v]) => v?.trim() || '').filter(Boolean),
                        ].filter(Boolean);
                        const assembledFull = assembledSections.join('\n\n');
                        const roomPrompts = room?.room_prompts || [''];
                        const roomMembersSet = Boolean((roomPrompts[0] || '').trim());
                        const roomAnnCount = roomPrompts
                          .slice(1)
                          .filter((s) => s.trim().length > 0).length;
                        const hasRoomPrompts = roomMembersSet || roomAnnCount > 0;
                        const chatroomExtPrompt = parts?.extension_prompts?.chatroom || '';
                        const hasRoomPromptInPrepared =
                          chatroomExtPrompt.includes('<room_prompt>');

                        return (
                          <div className="pt-2 border-t border-[var(--border-subtle)] space-y-1.5 text-[11px]">
                            <div className="flex items-center justify-between">
                              <span className="font-semibold text-[var(--text-secondary)]">
                                四段式 System Prompt 各段配置查看 (SSOT)
                              </span>
                              <span className="text-[10px] text-[var(--text-muted)] font-mono-code">
                                共 {assembledFull.length.toLocaleString()} 字符
                              </span>
                            </div>

                            {hasRoomPrompts && (
                              <details className="rounded-lg bg-amber-500/8 border border-amber-500/25 p-2">
                                <summary className="cursor-pointer font-medium text-amber-700 dark:text-amber-300 flex items-center justify-between gap-2">
                                  <span>
                                    📌 房间公共 Prompt (v{room?.room_prompts_version || 0} ·{' '}
                                    {roomMembersSet ? '含成员信息' : '无成员信息'} · 公告{' '}
                                    {roomAnnCount} 条)
                                  </span>
                                  <span className="text-[10px] font-mono-code opacity-80">
                                    {hasRoomPromptInPrepared
                                      ? '已拼入 extension_prompts.chatroom'
                                      : '下轮 Activation 生效'}
                                  </span>
                                </summary>
                                <div className="mt-1.5 space-y-1.5 text-[10.5px] font-mono-code text-[var(--text-secondary)]">
                                  {roomMembersSet && (
                                    <div className="whitespace-pre-wrap break-words">
                                      <span className="text-blue-600 dark:text-blue-400 font-semibold">
                                        [#0 成员信息]
                                      </span>
                                      {'\n'}
                                      {roomPrompts[0]}
                                    </div>
                                  )}
                                  {roomPrompts.slice(1).map((ann, idx) =>
                                    ann.trim() ? (
                                      <div key={idx} className="whitespace-pre-wrap break-words">
                                        <span className="text-amber-600 dark:text-amber-400 font-semibold">
                                          [#{idx + 1} 公告]
                                        </span>
                                        {'\n'}
                                        {ann}
                                      </div>
                                    ) : null
                                  )}
                                </div>
                              </details>
                            )}

                            <details className="rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] p-2">
                              <summary className="cursor-pointer font-medium text-[var(--text-primary)] flex items-center justify-between gap-2">
                                <span>[1. system_prompt] 集群全局级指令</span>
                                <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                                  {sysPrompt ? `${sysPrompt.length} chars` : '未配置 (空)'}
                                </span>
                              </summary>
                              <pre className="mt-1.5 max-h-40 overflow-y-auto whitespace-pre-wrap break-words font-mono-code text-[10.5px] text-[var(--text-secondary)]">
                                {sysPrompt || '(当前集群未配置全局 system_prompt)'}
                              </pre>
                            </details>

                            <details
                              open={Boolean(nodePrompt)}
                              className="rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] p-2"
                            >
                              <summary className="cursor-pointer font-medium text-[var(--text-primary)] flex items-center justify-between gap-2">
                                <span>[2. node_prompt] 节点环境级指令</span>
                                <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                                  {nodePrompt ? `${nodePrompt.length} chars` : '未配置 (空)'}
                                </span>
                              </summary>
                              <pre className="mt-1.5 max-h-40 overflow-y-auto whitespace-pre-wrap break-words font-mono-code text-[10.5px] text-[var(--text-secondary)]">
                                {nodePrompt || '(当前绑定节点未配置 node_prompt)'}
                              </pre>
                            </details>

                            <details className="rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] p-2">
                              <summary className="cursor-pointer font-medium text-[var(--text-primary)] flex items-center justify-between gap-2">
                                <span>[3. client_prompt] 会话/角色人设指令</span>
                                <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                                  {clientPrompt ? `${clientPrompt.length} chars` : '未配置 (空)'}
                                </span>
                              </summary>
                              <pre className="mt-1.5 max-h-40 overflow-y-auto whitespace-pre-wrap break-words font-mono-code text-[10.5px] text-[var(--text-secondary)]">
                                {clientPrompt || '(未设置角色人设 client_prompt)'}
                              </pre>
                            </details>

                            {extEntries.length > 0 ? (
                              extEntries.map(([extId, extPrompt]) => (
                                <details
                                  key={extId}
                                  className="rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] p-2"
                                >
                                  <summary className="cursor-pointer font-medium text-[var(--text-primary)] flex items-center justify-between gap-2">
                                    <span>[4. extension_prompts.{extId}] 扩展指令</span>
                                    <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                                      {(extPrompt || '').length} chars
                                    </span>
                                  </summary>
                                  <pre className="mt-1.5 max-h-44 overflow-y-auto whitespace-pre-wrap break-words font-mono-code text-[10.5px] text-[var(--text-secondary)]">
                                    {extPrompt}
                                  </pre>
                                </details>
                              ))
                            ) : (
                              <details className="rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] p-2">
                                <summary className="cursor-pointer font-medium text-[var(--text-primary)] flex items-center justify-between gap-2">
                                  <span>[4. extension_prompts] 扩展插件追加指令</span>
                                  <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                                    待首次运行生成
                                  </span>
                                </summary>
                                <pre className="mt-1.5 whitespace-pre-wrap break-words font-mono-code text-[10px] text-[var(--text-muted)]">
                                  (尚未触发首次 Activation 执行 agent.prepare，运行一轮后将自动回写 agents_md / skills / chatroom 等扩展指令)
                                </pre>
                              </details>
                            )}

                            <details className="rounded-lg bg-[var(--bg-surface)] border border-emerald-500/30 p-2">
                              <summary className="cursor-pointer font-medium text-emerald-600 dark:text-emerald-400 flex items-center justify-between gap-2">
                                <span>[完整拼接预览] 最终发往模型的 Instructions</span>
                                <span className="text-[10px] font-mono-code">
                                  {assembledFull.length} chars
                                </span>
                              </summary>
                              <pre className="mt-1.5 max-h-52 overflow-y-auto whitespace-pre-wrap break-words font-mono-code text-[10.5px] text-[var(--text-secondary)]">
                                {assembledFull || '(空)'}
                              </pre>
                            </details>

                            {inspector?.session?.status?.effective_tools &&
                              inspector.session.status.effective_tools.length > 0 && (
                                <div className="text-[10.5px] text-[var(--text-muted)] pt-0.5">
                                  当前生效工具 ({inspector.session.status.effective_tools.length}):{' '}
                                  <span className="font-mono-code text-[var(--text-secondary)]">
                                    {inspector.session.status.effective_tools.join(', ')}
                                  </span>
                                </div>
                              )}
                          </div>
                        );
                      })()}
                    </div>
                  )}

                  {activeConfigTab === 'permissions' && (
                    <InspectorConfigPermissionsTab
                      inspector={inspector}
                      inspectedAgent={inspectedAgent}
                      onRevokePermissionRule={onRevokePermissionRule}
                    />
                  )}
                  {(activeConfigTab === 'schedules' || activeConfigTab === 'lineage') && (
                    <InspectorConfigSchedulesAndLineageTab
                      activeConfigTab={activeConfigTab}
                      inspector={inspector}
                      inspectedAgent={inspectedAgent}
                      onSelectAgent={onSelectAgent}
                      onToggleSchedule={onToggleSchedule}
                      onUpdateScheduleDeliveryMode={onUpdateScheduleDeliveryMode}
                      onRunScheduleNow={onRunScheduleNow}
                      onDeleteSchedule={onDeleteSchedule}
                    />
                  )}
                </div>
  );
};
