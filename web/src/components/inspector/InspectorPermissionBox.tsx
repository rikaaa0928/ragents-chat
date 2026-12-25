import React, { useEffect, useState } from 'react';
import { ChevronDown, ChevronRight, ChevronUp, ShieldAlert } from 'lucide-react';
import { InspectorSnapshot, RoomAgent } from '../../types';

interface InspectorPermissionBoxProps {
  inspector: InspectorSnapshot | null;
  inspectedAgent: RoomAgent;
  onResolvePermission: (
    activationId: string,
    requestId: string,
    decision: string,
    overridePath: string | null,
    message?: string | null
  ) => Promise<void> | void;
}

export const InspectorPermissionBox: React.FC<InspectorPermissionBoxProps> = ({
  inspector,
  inspectedAgent,
  onResolvePermission,
}) => {
  const [permExpanded, setPermExpanded] = useState(true);
  const [customPathOpen, setCustomPathOpen] = useState<Record<string, boolean>>({});
  const [permPaths, setPermPaths] = useState<Record<string, string>>({});
  const [permMessages, setPermMessages] = useState<Record<string, string>>({});
  const [resolvingPermIds, setResolvingPermIds] = useState<Record<string, boolean>>({});

  useEffect(() => {
    if (inspector?.pending_permissions && inspector.pending_permissions.length > 0) {
      setPermExpanded(true);
    }
  }, [inspector?.pending_permissions?.length]);

  if (!inspector?.pending_permissions || inspector.pending_permissions.length === 0) {
    return null;
  }

  return (
                  <div className="mx-3 mt-2.5 rounded-xl border border-amber-500/50 bg-amber-500/10 overflow-hidden shrink-0">
                    <div
                      onClick={() => {
                        if (
                          typeof window !== 'undefined' &&
                          window.getSelection()?.toString()
                        ) {
                          return;
                        }
                        setPermExpanded(!permExpanded);
                      }}
                      className="px-3 py-2 flex items-center justify-between cursor-pointer"
                    >
                      <div className="flex items-center gap-1.5 text-xs font-semibold text-amber-600 dark:text-amber-400">
                        <ShieldAlert className="w-4 h-4 animate-bounce" />
                        <span>
                          5 级沙箱权限审批 ({inspector.pending_permissions.length})
                        </span>
                      </div>
                      {permExpanded ? (
                        <ChevronUp className="w-3.5 h-3.5 text-amber-500" />
                      ) : (
                        <ChevronDown className="w-3.5 h-3.5 text-amber-500" />
                      )}
                    </div>

                    {permExpanded && (
                      <div className="px-3 pb-3 space-y-2 border-t border-amber-500/25 pt-2 text-xs max-h-[300px] overflow-y-auto">
                        {inspector.pending_permissions.map((p) => {
                          const actId =
                            p.activation_id || inspectedAgent.active_activation_id || '';
                          const isPathOpen = Boolean(customPathOpen[p.id]);
                          const isResolving = Boolean(resolvingPermIds[p.id]);
                          const denyNote = permMessages[p.id] || '';
                          const hasDenyNote = denyNote.trim().length > 0;
                          const submitPermissionDecision = async (decision: string) => {
                            if (isResolving) return;
                            setResolvingPermIds((prev) => ({ ...prev, [p.id]: true }));
                            try {
                              await onResolvePermission(
                                actId,
                                p.id,
                                decision,
                                permPaths[p.id]?.trim() || null,
                                decision === 'deny' ? denyNote.trim() || null : null
                              );
                              setPermPaths((prev) => {
                                if (!(p.id in prev)) return prev;
                                const next = { ...prev };
                                delete next[p.id];
                                return next;
                              });
                              setPermMessages((prev) => {
                                if (!(p.id in prev)) return prev;
                                const next = { ...prev };
                                delete next[p.id];
                                return next;
                              });
                            } catch (_) {
                              // Keep user drafts on failure so they can retry without retyping.
                            } finally {
                              setResolvingPermIds((prev) => {
                                if (!(p.id in prev)) return prev;
                                const next = { ...prev };
                                delete next[p.id];
                                return next;
                              });
                            }
                          };
                          return (
                            <div key={p.id} className="space-y-1.5">
                              <div className="font-mono-code text-[11px] bg-[var(--bg-main)] p-2 rounded-lg border border-[var(--border-subtle)] break-all">
                                <span className="text-[var(--text-muted)]">capability: </span>
                                {JSON.stringify(p.capability)}
                                {p.original_path && (
                                  <div className="mt-0.5 text-amber-600 dark:text-amber-400">
                                    path: {p.original_path}
                                  </div>
                                )}
                              </div>

                              {p.reason && (
                                <div className="text-[11.5px] text-[var(--text-secondary)]">
                                  {p.reason}
                                </div>
                              )}

                              <div>
                                <button
                                  type="button"
                                  onClick={() =>
                                    setCustomPathOpen((prev) => ({
                                      ...prev,
                                      [p.id]: !prev[p.id],
                                    }))
                                  }
                                  className="text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)] flex items-center gap-1 cursor-pointer"
                                >
                                  {isPathOpen ? (
                                    <ChevronDown className="w-3 h-3" />
                                  ) : (
                                    <ChevronRight className="w-3 h-3" />
                                  )}
                                  <span>自定义授权路径覆盖 (--path)</span>
                                </button>
                                {isPathOpen && (
                                  <input
                                    type="text"
                                    placeholder="例如: /etc/ragents/*"
                                    value={permPaths[p.id] || ''}
                                    disabled={isResolving}
                                    onChange={(e) =>
                                      setPermPaths((prev) => ({
                                        ...prev,
                                        [p.id]: e.target.value,
                                      }))
                                    }
                                    className="mt-1 w-full px-2.5 py-1 rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-[11.5px] font-mono-code"
                                  />
                                )}
                              </div>

                              <div>
                                <input
                                  type="text"
                                  placeholder="拒绝时可选附带建议或提问（Enter 直接拒绝并发送）"
                                  value={denyNote}
                                  disabled={isResolving}
                                  onChange={(e) =>
                                    setPermMessages((prev) => ({
                                      ...prev,
                                      [p.id]: e.target.value,
                                    }))
                                  }
                                  onKeyDown={(e) => {
                                    if (
                                      e.key === 'Enter' &&
                                      !e.nativeEvent.isComposing &&
                                      e.keyCode !== 229 &&
                                      !isResolving
                                    ) {
                                      e.preventDefault();
                                      void submitPermissionDecision('deny');
                                    }
                                  }}
                                  className="w-full px-2.5 py-1 rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-[11.5px] placeholder:text-[var(--text-muted)] focus:outline-none focus:border-red-400/70"
                                />
                              </div>

                              <div className="flex flex-wrap gap-1.5 pt-0.5">
                                {[
                                  {
                                    key: 'allow_once',
                                    label: '仅单次调用',
                                    tip: '仅放行当前这一次工具调用，后续调用仍需审批',
                                  },
                                  {
                                    key: 'allow_activation',
                                    label: '仅本轮回复',
                                    tip: '仅在 Agent 完成本次消息回复前有效，本轮回复结束后自动释放',
                                  },
                                  {
                                    key: 'allow_session',
                                    label: '本会话持久',
                                    tip: '在当前 Agent 会话内持久有效（跨多轮对话保留）',
                                  },
                                  {
                                    key: 'allow_workspace',
                                    label: '本项目持久',
                                    tip: '在当前项目工作区的所有会话中持久有效',
                                  },
                                  {
                                    key: 'allow_node',
                                    label: '全节点持久',
                                    tip: '在该节点的所有项目中全局持久有效',
                                  },
                                ]
                                  .filter(
                                    (btn) =>
                                      p.extension_id !== 'permissions' ||
                                      btn.key !== 'allow_once'
                                  )
                                  .map((btn) => (
                                    <button
                                      key={btn.key}
                                      title={btn.tip}
                                      disabled={isResolving}
                                      onClick={() => void submitPermissionDecision(btn.key)}
                                      className="px-2 py-1 rounded-md text-[11px] font-medium bg-emerald-600 hover:bg-emerald-500 disabled:opacity-50 text-white cursor-pointer transition-colors"
                                    >
                                      {btn.label}
                                    </button>
                                  ))}
                                <button
                                  disabled={isResolving}
                                  title={
                                    hasDenyNote
                                      ? '拒绝此权限请求，并将输入框中的建议或提问传回给 Agent'
                                      : '拒绝此权限请求（可在上方输入可选的建议或提问）'
                                  }
                                  onClick={() => void submitPermissionDecision('deny')}
                                  className="px-2 py-1 rounded-md text-[11px] font-medium bg-red-600 hover:bg-red-500 disabled:opacity-50 text-white cursor-pointer transition-colors"
                                >
                                  {hasDenyNote ? '拒绝并附言' : '拒绝'}
                                </button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
  );
};
