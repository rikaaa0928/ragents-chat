import React from 'react';
import {
  ArrowUp,
  AtSign,
  ChevronDown,
  ChevronUp,
  Clock,
  FileText,
  ImagePlus,
  Keyboard,
  Loader2,
  Sparkles,
  X,
  Zap,
} from 'lucide-react';
import { Room, RoomAgent, SendShortcutMode } from '../../types';
import { getAgentDisplayName } from '../../utils/agentDisplay';
import { UploadedTempAttachment } from './attachments';
import { useChatComposer } from './useChatComposer';

interface ChatComposerProps {
  room: Room | null;
  agents: RoomAgent[];
  selectedMentions: Set<string>;
  sendShortcutMode: SendShortcutMode;
  onChangeSendShortcutMode: (mode: SendShortcutMode) => void;
  onToggleMention: (name: string) => void;
  onSendMessage: (content: string, isRealtime: boolean) => void;
  onUploadTempFile?: (file: File) => Promise<UploadedTempAttachment>;
  onOpenRecruitModal: () => void;
  onSendSubmitted: () => void;
  restoredDraft?: { text: string; seq: number } | null;
}

export const ChatComposer: React.FC<ChatComposerProps> = React.memo(
  ({
    room,
    agents,
    selectedMentions,
    sendShortcutMode,
    onChangeSendShortcutMode,
    onToggleMention,
    onSendMessage,
    onUploadTempFile,
    onOpenRecruitModal,
    onSendSubmitted,
    restoredDraft,
  }) => {
    const {
      inputText,
      setInputText,
      isRealtimeMsg,
      setIsRealtimeMsg,
      mentionBarOpen,
      setMentionBarOpen,
      pendingAttachments,
      uploadingAttachments,
      roomDistributingFiles,
      textareaRef,
      fileInputRef,
      retryDistributeOnNode,
      startUploadForPendingItem,
      addFilesToPending,
      removePendingAttachment,
      handlePaste,
      handleSend,
      handleCompositionStart,
      handleCompositionEnd,
      handleKeyUp,
      handleKeyDown,
    } = useChatComposer({
      room,
      sendShortcutMode,
      onSendMessage,
      onUploadTempFile,
      onSendSubmitted,
      restoredDraft,
    });

    return (
      <div className="px-2.5 sm:px-6 pb-[calc(2.25rem+env(safe-area-inset-bottom,0px))] sm:pb-4 pt-1 shrink-0 bg-[var(--bg-main)]">
        <div className="max-w-[780px] mx-auto">
          <div className="rounded-[20px] sm:rounded-[24px] bg-[var(--bg-surface)] border border-[var(--border-default)] shadow-sm focus-within:border-[var(--text-muted)] transition-colors overflow-hidden">
            {/* Collapsible @Mention Selector Bar inside Composer */}
            {room && mentionBarOpen && (
              <div className="px-3.5 pt-2.5 pb-1.5 flex items-center flex-wrap gap-1.5 border-b border-[var(--border-subtle)]">
                <span className="text-[11px] font-medium text-[var(--text-muted)] flex items-center gap-1 mr-1">
                  <AtSign className="w-3 h-3" />
                  点名唤醒:
                </span>

                {agents.map((a, idx) => {
                  const isSel = selectedMentions.has(a.name);
                  const isLead = idx === 0 && agents.length > 1;
                  const lockedElsewhere =
                    Boolean(a.is_locked) && a.active_room_id !== room.room_id;
                  const isFreeElsewhere =
                    a.is_locked === false && a.active_room_id !== room.room_id;
                  const dispName = getAgentDisplayName(a);
                  return (
                    <button
                      key={a.agent_id}
                      type="button"
                      onClick={() => onToggleMention(a.name)}
                      className={`px-2.5 py-0.5 rounded-full text-xs font-medium flex items-center gap-1 transition-colors cursor-pointer ${
                        isSel
                          ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                          : 'bg-[var(--bg-main)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] border border-[var(--border-subtle)]'
                      }`}
                      title={
                        lockedElsewhere
                          ? `@${dispName} 当前锁定于「${a.active_room_name || '其他房间'}」，@点名 将暂存待其 Free 后投递`
                          : isFreeElsewhere
                          ? `@${dispName} 当前处于 Free 状态，@点名 将自动切入本房响应`
                          : isLead
                          ? `@${dispName}（默认主导，点击可取消或切换点名目标）`
                          : `点名唤醒 @${dispName}`
                      }
                    >
                      <span>{a.avatar}</span>
                      <span>@{dispName}</span>
                      {lockedElsewhere && (
                        <span className="text-[10px]" aria-hidden="true">
                          🔒
                        </span>
                      )}
                      {isFreeElsewhere && (
                        <span className="text-[10px]" aria-hidden="true">
                          🕊️
                        </span>
                      )}
                      {isLead && (
                        <span className="text-[10px] opacity-75">主导</span>
                      )}
                    </button>
                  );
                })}

                {/* @Manager Chip */}
                <button
                  type="button"
                  onClick={() => onToggleMention('Manager')}
                  className={`px-2.5 py-0.5 rounded-full text-xs font-medium flex items-center gap-1 transition-colors cursor-pointer ${
                    selectedMentions.has('Manager')
                      ? 'bg-violet-600 text-white'
                      : 'bg-[var(--bg-main)] text-violet-600 dark:text-violet-400 border border-violet-500/25 hover:bg-violet-500/10'
                  }`}
                >
                  <span>🎩</span>
                  <span>@Manager (群管家)</span>
                </button>
              </div>
            )}

            {/* Active Server -> Node File Distribution Banner */}
            {roomDistributingFiles.length > 0 && (
              <div className="px-3.5 py-2 border-b border-[var(--border-subtle)] bg-sky-500/5 flex flex-col gap-1.5">
                <div className="flex items-center justify-between text-[11px] font-semibold text-sky-600 dark:text-sky-400">
                  <span>📡 正在将文件从服务器分发至节点 ({roomDistributingFiles.length})</span>
                  <span className="text-[10px] font-normal text-[var(--text-muted)]">已暂存服务器 · 节点后台拉取</span>
                </div>
                <div className="flex flex-wrap gap-2">
                  {roomDistributingFiles.map((df) => {
                    const pct = Math.min(
                      99,
                      Math.round(((df.distributed_bytes || 0) / (df.total_bytes || 1)) * 100)
                    );
                    const isFailed = df.phase === 'failed';
                    return (
                      <div
                        key={df.dist_id}
                        className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[11px]"
                      >
                        <span className="font-mono-code truncate max-w-[180px] text-[var(--text-primary)]">
                          {df.filename}
                        </span>
                        {isFailed ? (
                          <>
                            <span className="text-rose-500 font-semibold text-[10px]" title={df.error || ''}>
                              ❌ 分发失败
                            </span>
                            <button
                              type="button"
                              onClick={() => retryDistributeOnNode(df.dist_id)}
                              className="px-1.5 py-0.5 rounded bg-rose-500/15 text-rose-600 dark:text-rose-400 hover:bg-rose-500/25 text-[10px] font-semibold cursor-pointer"
                            >
                              重试分发
                            </button>
                          </>
                        ) : (
                          <span className="font-mono-code text-[10px] text-sky-600 dark:text-sky-400 font-semibold">
                            {pct}%
                          </span>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {/* Pending Image / File Attachments Strip */}
            {pendingAttachments.length > 0 && (
              <div className="px-3.5 pt-2.5 pb-1.5 flex items-center flex-wrap gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-main)]/40">
                {pendingAttachments.map((item) => {
                  const pct = Math.min(
                    99,
                    Math.round(
                      ((item.distributedBytes || 0) / (item.totalBytes || item.file.size || 1)) *
                        100
                    )
                  );
                  return (
                    <div
                      key={item.id}
                      className="relative group/pending flex items-center gap-2 p-1.5 pr-6 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] text-xs"
                    >
                      {item.previewUrl ? (
                        <img
                          src={item.previewUrl}
                          alt={item.file.name}
                          className="w-10 h-10 rounded-lg object-cover border border-[var(--border-subtle)] shrink-0"
                        />
                      ) : (
                        <div className="w-10 h-10 rounded-lg bg-[var(--bg-surface)] flex items-center justify-center shrink-0">
                          <FileText className="w-4 h-4 text-blue-500" />
                        </div>
                      )}
                      <div className="min-w-0 max-w-[175px]">
                        <div className="font-medium text-[11px] text-[var(--text-primary)] truncate">
                          {item.file.name}
                        </div>
                        <div className="text-[9.5px] flex items-center gap-1.5">
                          {item.status === 'uploading_server' && (
                            <span className="text-amber-600 dark:text-amber-400 font-medium">
                              📤 正在上传至服务器暂存区...
                            </span>
                          )}
                          {item.status === 'distributing_node' && (
                            <span className="text-sky-600 dark:text-sky-400 font-mono-code font-medium">
                              📡 分发至节点中 {pct}%
                            </span>
                          )}
                          {item.status === 'ready' && (
                            <span className="text-emerald-600 dark:text-emerald-400 font-medium">
                              ✅ 已分发至节点临时区
                            </span>
                          )}
                          {item.status === 'failed' && (
                            <>
                              <span className="text-rose-500 font-medium" title={item.error || ''}>
                                ❌ 分发失败
                              </span>
                              <button
                                type="button"
                                onClick={() =>
                                  item.uploaded?.dist_id
                                    ? retryDistributeOnNode(item.uploaded.dist_id)
                                    : startUploadForPendingItem(item)
                                }
                                className="px-1 py-0.2 rounded bg-rose-500/15 text-rose-600 dark:text-rose-400 hover:bg-rose-500/25 font-semibold cursor-pointer"
                              >
                                重试
                              </button>
                            </>
                          )}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => removePendingAttachment(item.id)}
                        className="absolute top-1 right-1 w-4 h-4 rounded-full bg-[var(--bg-surface)] hover:bg-rose-500 hover:text-white text-[var(--text-muted)] flex items-center justify-center cursor-pointer"
                        title="移除附件"
                      >
                        <X className="w-2.5 h-2.5" />
                      </button>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Textarea */}
            <div className="px-3.5 sm:px-4 pt-2 sm:pt-2.5 pb-1">
              <textarea
                ref={textareaRef}
                rows={2}
                value={inputText}
                onChange={(e) => setInputText(e.target.value)}
                onPaste={handlePaste}
                onCompositionStart={handleCompositionStart}
                onCompositionEnd={handleCompositionEnd}
                onKeyDown={handleKeyDown}
                onKeyUp={handleKeyUp}
                placeholder={
                  room
                    ? typeof window !== 'undefined' &&
                      (window.innerWidth < 768 ||
                        Boolean(window.matchMedia?.('(pointer: coarse)').matches))
                      ? '给聊天室发送消息（点击右下角「发送」按钮发送，回车换行，支持附带图片）...'
                      : sendShortcutMode === 'enter_send'
                      ? '给聊天室发送消息（点击「发送」或按 Enter 发送，Shift+Enter 换行，支持粘贴/选择图片）...'
                      : '给聊天室发送消息（点击「发送」或按 Shift+Enter 发送，Enter 换行，支持粘贴/选择图片）...'
                    : '请先选择或创建聊天室'
                }
                disabled={!room}
                className="w-full bg-transparent border-0 outline-none resize-none text-[16px] sm:text-[14px] leading-relaxed text-[var(--text-primary)] placeholder:text-[var(--text-muted)] max-h-36 sm:max-h-40"
              />
            </div>

            {/* Composer Bottom Toolbar */}
            <div className="px-2.5 sm:px-3 pb-2 sm:pb-2.5 pt-1 flex items-center justify-between gap-1.5 sm:gap-2">
              <div className="flex items-center gap-1 sm:gap-1.5 min-w-0 overflow-x-auto no-scrollbar">
                <input
                  ref={fileInputRef}
                  type="file"
                  multiple
                  accept="image/*,*/*"
                  className="hidden"
                  onChange={(e) => {
                    const files = Array.from(e.target.files || []);
                    addFilesToPending(files);
                    e.target.value = '';
                  }}
                />
                <button
                  type="button"
                  disabled={!room || uploadingAttachments}
                  onClick={() => fileInputRef.current?.click()}
                  className="px-2 py-1 rounded-full text-[11.5px] font-medium flex items-center gap-1 bg-[var(--bg-main)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] border border-[var(--border-subtle)] transition-colors cursor-pointer whitespace-nowrap shrink-0 disabled:opacity-50"
                  title="选择图片或文件（也可在输入框直接 Ctrl+V / Cmd+V 粘贴图片）。消息发出时自动上传到节点临时目录，并在消息中仅附带文件路径供 Agent 调用 view_image 查看"
                >
                  <ImagePlus className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
                  <span className="hidden sm:inline">文件</span>
                </button>

                <button
                  type="button"
                  onClick={() => setMentionBarOpen(!mentionBarOpen)}
                  className={`px-2 py-1 rounded-full text-[11.5px] font-medium flex items-center gap-1 transition-colors cursor-pointer whitespace-nowrap shrink-0 ${
                    mentionBarOpen || selectedMentions.size > 0
                      ? 'bg-[var(--bg-main)] text-[var(--text-primary)] border border-[var(--border-subtle)]'
                      : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                  }`}
                  title="展开/收起 @点名唤醒栏（默认点名主导 Agent，也可取消或改选其他成员）"
                >
                  <AtSign className="w-3.5 h-3.5 shrink-0" />
                  <span className="max-w-[100px] truncate">
                    {selectedMentions.size === 1
                      ? Array.from(selectedMentions)[0]
                      : selectedMentions.size > 1
                      ? `点名 (${selectedMentions.size})`
                      : '点名'}
                  </span>
                  {mentionBarOpen ? (
                    <ChevronUp className="w-3 h-3 text-[var(--text-muted)] shrink-0" />
                  ) : (
                    <ChevronDown className="w-3 h-3 text-[var(--text-muted)] shrink-0" />
                  )}
                </button>

                <button
                  type="button"
                  onClick={() => setIsRealtimeMsg(!isRealtimeMsg)}
                  className={`px-2 py-1 rounded-full text-[11.5px] font-medium flex items-center gap-1 transition-colors cursor-pointer whitespace-nowrap shrink-0 border ${
                    isRealtimeMsg
                      ? 'bg-amber-500/15 text-amber-600 dark:text-amber-400 border-amber-500/35'
                      : 'bg-[var(--bg-main)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] border-[var(--border-subtle)]'
                  }`}
                  title={
                    isRealtimeMsg
                      ? '当前：实时消息（默认，点击切换为非实时消息；仅对本次 @点名 的成员实时注入，对其余未点名成员按非实时排队/窥屏处理）'
                      : '当前：非实时消息（等待 Agent 当前回合结束后按序投递，点击切换为实时消息）'
                  }
                >
                  {isRealtimeMsg ? (
                    <>
                      <Zap className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                      <span>实时</span>
                    </>
                  ) : (
                    <>
                      <Clock className="w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
                      <span>非实时</span>
                    </>
                  )}
                </button>

                <div
                  className="hidden sm:inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[11.5px] text-[var(--text-secondary)] shrink-0"
                  title="设置发送与换行快捷键模式（Enter 发送 / Shift+Enter 换行 或 Shift+Enter 发送 / Enter 换行）"
                >
                  <Keyboard className="w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
                  <select
                    value={sendShortcutMode}
                    onChange={(e) =>
                      onChangeSendShortcutMode(e.target.value as SendShortcutMode)
                    }
                    className="bg-transparent border-0 outline-none text-[11.5px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer pr-0.5"
                  >
                    <option value="enter_send">Enter 发送</option>
                    <option value="shift_enter_send">Shift+Enter 发送</option>
                  </select>
                </div>

                <button
                  type="button"
                  onClick={onOpenRecruitModal}
                  className="px-2 py-1 rounded-full text-[11.5px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-main)] flex items-center gap-1 cursor-pointer transition-colors whitespace-nowrap shrink-0"
                  title="让 @Manager 招募新专家加入聊天室"
                >
                  <Sparkles className="w-3.5 h-3.5 text-violet-500 shrink-0" />
                  <span className="hidden sm:inline">招募</span>
                </button>
              </div>

              <button
                type="button"
                onClick={handleSend}
                disabled={
                  (!inputText.trim() && pendingAttachments.length === 0) ||
                  !room ||
                  uploadingAttachments
                }
                className={`h-9 px-3.5 sm:px-4 rounded-full font-semibold text-xs sm:text-[13px] flex items-center justify-center gap-1.5 transition-all cursor-pointer shrink-0 shadow-xs ${
                  (inputText.trim() || pendingAttachments.length > 0) &&
                  room &&
                  !uploadingAttachments
                    ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] hover:opacity-90 active:scale-95'
                    : 'bg-[var(--bg-surface-2)] text-[var(--text-muted)] cursor-not-allowed opacity-60'
                }`}
                title={
                  uploadingAttachments
                    ? '正在上传图片/附件到临时目录...'
                    : '发送消息'
                }
              >
                {uploadingAttachments ? (
                  <>
                    <Loader2 className="w-3.5 h-3.5 animate-spin shrink-0" />
                    <span>上传中</span>
                  </>
                ) : (
                  <>
                    <ArrowUp className="w-4 h-4 stroke-[2.5] shrink-0" />
                    <span>发送</span>
                  </>
                )}
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  }
);
ChatComposer.displayName = 'ChatComposer';

