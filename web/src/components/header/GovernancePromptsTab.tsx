import React from 'react';
import { Check, Pencil, Pin, Plus, RotateCcw, Trash2 } from 'lucide-react';
import { Room, RoomAgent, RoomPromptMutationPayload } from '../../types';
import { MarkdownRenderer } from '../MarkdownRenderer';

interface GovernancePromptsTabProps {
  room: Room;
  agents: RoomAgent[];
  roomPrompts: string[];
  promptVersion: number;
  membersPrompt: string;
  announcementPrompts: string[];
  editingMembers: boolean;
  membersDraft: string;
  editingIndex: number | null;
  announcementDraft: string;
  newAnnouncementDraft: string;
  hasRemoteVersionDrift: boolean;
  promptBusy: boolean;
  promptError: string | null;
  setEditingMembers: (v: boolean) => void;
  setMembersDraft: (v: string) => void;
  setEditingIndex: (v: number | null) => void;
  setAnnouncementDraft: (v: string) => void;
  setNewAnnouncementDraft: (v: string) => void;
  editBaseVersion: number | null;
  setEditBaseVersion: (v: number | null) => void;
  onInspectAgent?: (agentId: string) => void;
  setPromptError: (v: string | null) => void;
  runPromptMutation: (payload: RoomPromptMutationPayload, onSuccess?: () => void) => Promise<void>;
}

export const GovernancePromptsTab: React.FC<GovernancePromptsTabProps> = ({
  room,
  agents,
  roomPrompts,
  promptVersion,
  membersPrompt,
  announcementPrompts,
  editingMembers,
  membersDraft,
  editingIndex,
  announcementDraft,
  newAnnouncementDraft,
  hasRemoteVersionDrift,
  promptBusy,
  promptError,
  setEditingMembers,
  setMembersDraft,
  setEditingIndex,
  setAnnouncementDraft,
  setNewAnnouncementDraft,
  editBaseVersion,
  setEditBaseVersion,
  onInspectAgent,
  setPromptError,
  runPromptMutation,
}) => (
            <div className="px-4 py-3 max-h-[65vh] overflow-y-auto">
              <div className="max-w-5xl mx-auto space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <span className="px-1.5 py-0.5 rounded bg-[var(--bg-surface)] text-[10.5px] font-mono-code text-[var(--text-secondary)]">
                      v{promptVersion}
                    </span>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      {room.room_prompts_updated_by
                        ? `最近由 ${room.room_prompts_updated_by} 于 ${
                            room.room_prompts_updated_at
                              ? new Date(room.room_prompts_updated_at).toLocaleString()
                              : ''
                          } 更新`
                        : '默认为空（仅在非空时拼入全体 Agent System Prompt）'}
                    </span>
                  </div>

                  {announcementPrompts.length > 0 && (
                    <button
                      type="button"
                      disabled={promptBusy}
                      onClick={() => {
                        if (
                          !window.confirm(
                            `确认清空全部 ${announcementPrompts.length} 条房间公告？（[#0] 成员信息将保留）`
                          )
                        ) {
                          return;
                        }
                        void runPromptMutation(
                          {
                            action: 'clear_announcements',
                            expected_version: promptVersion,
                          },
                          () => {
                            setEditingIndex(null);
                            setAnnouncementDraft('');
                            setEditBaseVersion(null);
                          }
                        );
                      }}
                      className="px-2 py-1 rounded-md text-[11px] font-medium text-red-600 dark:text-red-400 hover:bg-red-500/10 disabled:opacity-50 cursor-pointer transition-colors"
                    >
                      清空全部公告
                    </button>
                  )}
                </div>

                {promptError && (
                  <div className="px-3 py-2 rounded-lg bg-red-500/10 border border-red-500/30 text-red-700 dark:text-red-300 flex items-center justify-between gap-2 text-[11.5px]">
                    <span className="break-words">{promptError}</span>
                    <button
                      type="button"
                      onClick={() => setPromptError(null)}
                      className="text-[11px] underline shrink-0 cursor-pointer"
                    >
                      关闭
                    </button>
                  </div>
                )}

                {hasRemoteVersionDrift && (
                  <div className="px-3 py-2 rounded-lg bg-amber-500/12 border border-amber-500/30 text-amber-700 dark:text-amber-300 flex items-center justify-between gap-2 text-[11.5px]">
                    <span>
                      ⚠️ 远端版本已由 {room.room_prompts_updated_by || '其他成员'} 更新至 v
                      {promptVersion}，继续保存将触发版本冲突保护。
                    </span>
                    <button
                      type="button"
                      onClick={() => {
                        if (editingMembers) {
                          setMembersDraft(roomPrompts[0] || '');
                        }
                        if (editingIndex !== null) {
                          setAnnouncementDraft(roomPrompts[editingIndex] || '');
                        }
                        setEditBaseVersion(promptVersion);
                        setPromptError(null);
                      }}
                      className="px-2 py-0.5 rounded bg-amber-500/20 hover:bg-amber-500/30 font-medium flex items-center gap-1 shrink-0 cursor-pointer"
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span>载入最新</span>
                    </button>
                  </div>
                )}

                {/* Slot [#0]: Fixed Member Roster & Division of Labor */}
                <div className="p-3 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="px-1.5 py-0.5 rounded bg-blue-500/12 text-blue-600 dark:text-blue-400 font-mono-code text-[10.5px] font-semibold">
                        #0 · 成员信息
                      </span>
                      <span className="text-[11px] text-[var(--text-muted)] truncate">
                        固定首项 · 由 @Manager 人员迭代或手动维护
                      </span>
                    </div>

                    {!editingMembers && (
                      <div className="flex items-center gap-1.5 shrink-0">
                        <button
                          type="button"
                          disabled={promptBusy}
                          onClick={() => {
                            setEditingMembers(true);
                            setMembersDraft(roomPrompts[0] || '');
                            setEditingIndex(null);
                            setEditBaseVersion(promptVersion);
                            setPromptError(null);
                          }}
                          className="px-2 py-1 rounded-md text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] flex items-center gap-1 cursor-pointer"
                        >
                          <Pencil className="w-3 h-3" />
                          <span>{membersPrompt ? '编辑' : '添加'}</span>
                        </button>
                        {membersPrompt && (
                          <button
                            type="button"
                            disabled={promptBusy}
                            onClick={() =>
                              void runPromptMutation({
                                action: 'set_members',
                                content: '',
                                expected_version: promptVersion,
                              })
                            }
                            className="px-2 py-1 rounded-md text-[11px] font-medium text-red-600 dark:text-red-400 hover:bg-red-500/10 flex items-center gap-1 cursor-pointer"
                          >
                            <Trash2 className="w-3 h-3" />
                            <span>清空</span>
                          </button>
                        )}
                      </div>
                    )}
                  </div>

                  {editingMembers ? (
                    <div className="space-y-2">
                      <textarea
                        rows={4}
                        value={membersDraft}
                        onChange={(e) => setMembersDraft(e.target.value)}
                        placeholder="填写团队成员构成、职责分工与协作边界（支持 Markdown，留空即清除）..."
                        className="w-full px-2.5 py-2 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-default)] text-xs font-mono-code text-[var(--text-primary)] focus:outline-none focus:border-blue-500 resize-y"
                      />
                      <div className="flex items-center justify-end gap-2">
                        <button
                          type="button"
                          disabled={promptBusy}
                          onClick={() => {
                            setEditingMembers(false);
                            setEditBaseVersion(null);
                            setPromptError(null);
                          }}
                          className="px-2.5 py-1 rounded-md text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          disabled={promptBusy}
                          onClick={() =>
                            void runPromptMutation(
                              {
                                action: 'set_members',
                                content: membersDraft,
                                expected_version: editBaseVersion ?? promptVersion,
                              },
                              () => {
                                setEditingMembers(false);
                                setEditBaseVersion(null);
                              }
                            )
                          }
                          className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 disabled:opacity-50 cursor-pointer"
                        >
                          <Check className="w-3 h-3" />
                          <span>保存 #0</span>
                        </button>
                      </div>
                    </div>
                  ) : membersPrompt ? (
                    <div className="text-[12px] text-[var(--text-primary)] leading-relaxed">
                      <MarkdownRenderer
                        content={membersPrompt}
                        variant="compact"
                        agents={agents}
                        onInspectAgent={onInspectAgent}
                      />
                    </div>
                  ) : (
                    <div className="text-[11px] text-[var(--text-muted)] italic">
                      暂无成员信息（默认为空，不会注入额外提示词）。
                    </div>
                  )}
                </div>

                {/* Slots [#1..#N]: Individual Announcements List */}
                <div className="space-y-2">
                  <div className="flex items-center justify-between px-0.5">
                    <span className="font-semibold text-[var(--text-primary)]">
                      房间公告列表 ({announcementPrompts.length})
                    </span>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      由主导 Agent / @Manager / 用户按条增删改 · 每次改完下轮 Activation 生效
                    </span>
                  </div>

                  {announcementPrompts.length === 0 ? (
                    <div className="px-3 py-2.5 rounded-xl bg-[var(--bg-main)] border border-dashed border-[var(--border-subtle)] text-[11px] text-[var(--text-muted)]">
                      暂无房间公告，可在下方直接追加一条新公告。
                    </div>
                  ) : (
                    <div className="space-y-2">
                      {announcementPrompts.map((item, idx) => {
                        const annIndex = idx + 1;
                        const isEditing = editingIndex === annIndex;
                        return (
                          <div
                            key={`${annIndex}-${item.slice(0, 24)}`}
                            className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2"
                          >
                            <div className="flex items-center justify-between gap-2">
                              <span className="px-1.5 py-0.5 rounded bg-amber-500/12 text-amber-600 dark:text-amber-400 font-mono-code text-[10.5px] font-semibold">
                                #{annIndex} · 公告
                              </span>

                              {!isEditing && (
                                <div className="flex items-center gap-1 shrink-0">
                                  <button
                                    type="button"
                                    disabled={promptBusy}
                                    onClick={() => {
                                      setEditingIndex(annIndex);
                                      setAnnouncementDraft(item);
                                      setEditingMembers(false);
                                      setEditBaseVersion(promptVersion);
                                      setPromptError(null);
                                    }}
                                    className="px-2 py-0.5 rounded text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] flex items-center gap-1 cursor-pointer"
                                  >
                                    <Pencil className="w-3 h-3" />
                                    <span>编辑</span>
                                  </button>
                                  <button
                                    type="button"
                                    disabled={promptBusy}
                                    onClick={() =>
                                      void runPromptMutation({
                                        action: 'remove',
                                        index: annIndex,
                                        expected_version: promptVersion,
                                      })
                                    }
                                    className="px-2 py-0.5 rounded text-[11px] text-red-600 dark:text-red-400 hover:bg-red-500/10 flex items-center gap-1 cursor-pointer"
                                  >
                                    <Trash2 className="w-3 h-3" />
                                    <span>删除</span>
                                  </button>
                                </div>
                              )}
                            </div>

                            {isEditing ? (
                              <div className="space-y-2">
                                <textarea
                                  rows={3}
                                  value={announcementDraft}
                                  onChange={(e) => setAnnouncementDraft(e.target.value)}
                                  className="w-full px-2.5 py-2 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-default)] text-xs font-mono-code text-[var(--text-primary)] focus:outline-none focus:border-amber-500 resize-y"
                                />
                                <div className="flex items-center justify-end gap-2">
                                  <button
                                    type="button"
                                    disabled={promptBusy}
                                    onClick={() => {
                                      setEditingIndex(null);
                                      setEditBaseVersion(null);
                                      setPromptError(null);
                                    }}
                                    className="px-2.5 py-1 rounded-md text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                                  >
                                    取消
                                  </button>
                                  <button
                                    type="button"
                                    disabled={promptBusy || !announcementDraft.trim()}
                                    onClick={() =>
                                      void runPromptMutation(
                                        {
                                          action: 'update',
                                          index: annIndex,
                                          content: announcementDraft,
                                          expected_version: editBaseVersion ?? promptVersion,
                                        },
                                        () => {
                                          setEditingIndex(null);
                                          setEditBaseVersion(null);
                                        }
                                      )
                                    }
                                    className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 disabled:opacity-50 cursor-pointer"
                                  >
                                    <Check className="w-3 h-3" />
                                    <span>保存 #{annIndex}</span>
                                  </button>
                                </div>
                              </div>
                            ) : (
                              <div className="text-[12px] text-[var(--text-primary)] leading-relaxed">
                                <MarkdownRenderer
                                  content={item}
                                  variant="compact"
                                  agents={agents}
                                  onInspectAgent={onInspectAgent}
                                />
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}

                  {/* Add New Announcement */}
                  <div className="flex items-start gap-2 pt-1">
                    <textarea
                      rows={2}
                      value={newAnnouncementDraft}
                      onChange={(e) => setNewAnnouncementDraft(e.target.value)}
                      placeholder="输入要追加的新房间公告（支持 Markdown），保存后同步到本房间全体 Agent..."
                      className="flex-1 px-2.5 py-2 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] text-xs font-mono-code text-[var(--text-primary)] focus:outline-none focus:border-amber-500 resize-y"
                    />
                    <button
                      type="button"
                      disabled={promptBusy || !newAnnouncementDraft.trim()}
                      onClick={() =>
                        void runPromptMutation(
                          {
                            action: 'add',
                            content: newAnnouncementDraft,
                          },
                          () => setNewAnnouncementDraft('')
                        )
                      }
                      className="h-9 px-3 rounded-xl text-xs font-medium bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] flex items-center gap-1 shrink-0 disabled:opacity-40 cursor-pointer"
                    >
                      <Plus className="w-3.5 h-3.5" />
                      <span>追加公告</span>
                    </button>
                  </div>
                </div>
              </div>
            </div>
);
