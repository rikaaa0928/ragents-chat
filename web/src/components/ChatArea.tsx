import React, { useState, useRef, useEffect, useLayoutEffect, useMemo, useCallback } from 'react';
import { ArrowDown, AtSign, Bot, ChevronDown, ChevronUp, Globe, Loader2, Lock } from 'lucide-react';
import { Room, RoomAgent, ChatMessage, SendShortcutMode } from '../types';
import { copyTextToClipboard } from '../utils/clipboard';
import { useStickyAutoScroll } from '../hooks/useStickyAutoScroll';
import { getAgentDisplayName } from '../utils/agentDisplay';
import { UploadedTempAttachment } from './chat/attachments';
import { ChatMessageRow } from './chat/ChatMessageRow';
import { ChatComposer } from './chat/ChatComposer';

export type { UploadedTempAttachment };

interface ChatAreaProps {
  room: Room | null;
  roomLoading?: boolean;
  managerAgent?: RoomAgent | null;
  agents: RoomAgent[];
  messages: ChatMessage[];
  hasEarlierMessages?: boolean;
  loadingEarlierMessages?: boolean;
  totalMessages?: number;
  onLoadEarlierMessages?: () => Promise<void> | void;
  selectedMentions: Set<string>;
  sendShortcutMode: SendShortcutMode;
  onChangeSendShortcutMode: (mode: SendShortcutMode) => void;
  onToggleMention: (name: string) => void;
  onSendMessage: (content: string, isRealtime: boolean) => void;
  onUploadTempFile?: (file: File) => Promise<UploadedTempAttachment>;
  onRetryAgent?: (agentId: string, dismissMsgSeq?: number) => void;
  onInspectAgent: (agentId: string) => void;
  onOpenRecruitModal: () => void;
  restoredDraft?: { text: string; seq: number } | null;
}

export const ChatArea: React.FC<ChatAreaProps> = React.memo(
  ({
    room,
    roomLoading = false,
    managerAgent,
    agents,
    messages,
    hasEarlierMessages = false,
    loadingEarlierMessages = false,
    totalMessages = 0,
    onLoadEarlierMessages,
    selectedMentions,
    sendShortcutMode,
    onChangeSendShortcutMode,
    onToggleMention,
    onSendMessage,
    onUploadTempFile,
    onRetryAgent,
    onInspectAgent,
    onOpenRecruitModal,
    restoredDraft,
  }) => {
    const [expandedMetaSeqs, setExpandedMetaSeqs] = useState<Set<number>>(new Set());
    const [rawMessageSeqs, setRawMessageSeqs] = useState<Set<number>>(new Set());
    const [copiedMessageSeq, setCopiedMessageSeq] = useState<number | null>(null);
    const [hasUnreadBelow, setHasUnreadBelow] = useState(false);
    const [dismissedSystemKeys, setDismissedSystemKeys] = useState<Set<string>>(() => {
      try {
        const raw = localStorage.getItem('ragents_dismissed_system_msgs');
        if (raw) {
          const arr = JSON.parse(raw);
          if (Array.isArray(arr)) return new Set(arr.map(String));
        }
      } catch (_) {}
      return new Set();
    });

    const dismissSystemMessage = useCallback((sysKey: string) => {
      setDismissedSystemKeys((prev) => {
        const next = new Set(prev);
        next.add(sysKey);
        try {
          localStorage.setItem(
            'ragents_dismissed_system_msgs',
            JSON.stringify(Array.from(next).slice(-500))
          );
        } catch (_) {}
        return next;
      });
    }, []);

    const {
      containerRef: scrollRef,
      contentRef: timelineContentRef,
      pinnedRef: pinnedToBottomRef,
      isPinned,
      scrollToBottom,
      scrollContainerProps,
    } = useStickyAutoScroll({
      repinThresholdPx: 12,
      resetKey: room?.room_id ?? null,
    });

    const lastMsgSeq = messages[messages.length - 1]?.msg_seq ?? 0;
    const firstMsgSeq = messages[0]?.msg_seq ?? 0;
    const prevLastMsgSeqRef = useRef(lastMsgSeq);
    const prevRoomIdRef = useRef(room?.room_id ?? null);
    const anchorStateRef = useRef<{
      roomId: string | null;
      anchorSeq: number;
      anchorTop: number;
    } | null>(null);
    const prevFirstSeqRef = useRef<{
      roomId: string | null;
      firstSeq: number;
    }>({ roomId: room?.room_id ?? null, firstSeq: firstMsgSeq });
    const entryGraceUntilRef = useRef<number>(performance.now() + 300);

    useEffect(() => {
      if (prevRoomIdRef.current !== (room?.room_id ?? null)) {
        prevRoomIdRef.current = room?.room_id ?? null;
        prevLastMsgSeqRef.current = lastMsgSeq;
        anchorStateRef.current = null;
        entryGraceUntilRef.current = performance.now() + 300;
        setHasUnreadBelow(false);
        return;
      }
      if (lastMsgSeq > prevLastMsgSeqRef.current) {
        prevLastMsgSeqRef.current = lastMsgSeq;
        if (pinnedToBottomRef.current) {
          scrollToBottom();
        } else {
          setHasUnreadBelow(true);
        }
      } else {
        prevLastMsgSeqRef.current = lastMsgSeq;
      }
    }, [room?.room_id, lastMsgSeq, pinnedToBottomRef, scrollToBottom]);

    // Preserve exact viewport scroll anchor when older messages are prepended
    useLayoutEffect(() => {
      const curRoomId = room?.room_id ?? null;
      const prev = prevFirstSeqRef.current;
      prevFirstSeqRef.current = { roomId: curRoomId, firstSeq: firstMsgSeq };

      const pending = anchorStateRef.current;
      if (
        pending &&
        pending.roomId === curRoomId &&
        prev.roomId === curRoomId &&
        firstMsgSeq > 0 &&
        firstMsgSeq < prev.firstSeq
      ) {
        anchorStateRef.current = null;
        const el = scrollRef.current;
        if (el) {
          const anchorEl = el.querySelector(
            `[data-msg-seq="${pending.anchorSeq}"]`
          ) as HTMLElement | null;
          if (anchorEl) {
            const newTopPos =
              anchorEl.getBoundingClientRect().top -
              el.getBoundingClientRect().top +
              el.scrollTop;
            const delta = newTopPos - pending.anchorTop;
            if (Math.abs(delta) > 0.5) {
              el.scrollTop += delta;
            }
          }
        }
      }
    }, [room?.room_id, firstMsgSeq, messages, scrollRef]);

    const triggerLoadEarlier = useCallback(() => {
      if (
        !room?.room_id ||
        !hasEarlierMessages ||
        loadingEarlierMessages ||
        !onLoadEarlierMessages
      ) {
        return;
      }
      const el = scrollRef.current;
      const firstMsg = messages[0];
      if (el && firstMsg) {
        const anchorEl = el.querySelector(
          `[data-msg-seq="${firstMsg.msg_seq}"]`
        ) as HTMLElement | null;
        if (anchorEl) {
          const topPos =
            anchorEl.getBoundingClientRect().top -
            el.getBoundingClientRect().top +
            el.scrollTop;
          anchorStateRef.current = {
            roomId: room.room_id,
            anchorSeq: firstMsg.msg_seq,
            anchorTop: topPos,
          };
        }
      }
      void onLoadEarlierMessages();
    }, [
      room?.room_id,
      hasEarlierMessages,
      loadingEarlierMessages,
      onLoadEarlierMessages,
      messages,
      scrollRef,
    ]);

    const handleTimelineScroll = useCallback(
      (e: React.UIEvent<HTMLDivElement>) => {
        scrollContainerProps.onScroll();
        const el = e.currentTarget;
        if (
          performance.now() > entryGraceUntilRef.current &&
          hasEarlierMessages &&
          !loadingEarlierMessages &&
          el.scrollHeight > el.clientHeight &&
          el.scrollTop <= 80
        ) {
          triggerLoadEarlier();
        }
      },
      [
        scrollContainerProps,
        hasEarlierMessages,
        loadingEarlierMessages,
        triggerLoadEarlier,
      ]
    );

    useEffect(() => {
      if (isPinned) {
        setHasUnreadBelow(false);
      }
    }, [isPinned]);

    const handleSendSubmitted = useCallback(() => {
      scrollToBottom(true);
    }, [scrollToBottom]);

    const toggleMsgMeta = useCallback((seq: number) => {
      setExpandedMetaSeqs((prev) => {
        const next = new Set(prev);
        if (next.has(seq)) next.delete(seq);
        else next.add(seq);
        return next;
      });
    }, []);

    const toggleRawMessage = useCallback((seq: number) => {
      setRawMessageSeqs((prev) => {
        const next = new Set(prev);
        if (next.has(seq)) next.delete(seq);
        else next.add(seq);
        return next;
      });
    }, []);

    const copyMessageContent = useCallback((seq: number, text: string) => {
      copyTextToClipboard(text).then((ok) => {
        if (!ok) return;
        setCopiedMessageSeq(seq);
        window.setTimeout(() => {
          setCopiedMessageSeq((cur) => (cur === seq ? null : cur));
        }, 1500);
      });
    }, []);

    // Stabilize agent metadata for message rows so runtime_state / token_usage
    // updates do NOT re-render the entire chat message history.
    const mentionSignature = agents
      .map((a) => `${a.agent_id}\0${a.name}\0${a.avatar}\0${a.role_title}\0${a.model}`)
      .join('\n');

    // eslint-disable-next-line react-hooks/exhaustive-deps
    const stableMentionAgents = useMemo(() => agents, [mentionSignature]);

    const agentLookup = useMemo(() => {
      const map = new Map<string, RoomAgent>();
      stableMentionAgents.forEach((a) => {
        map.set(a.agent_id, a);
        map.set(a.name.toLowerCase(), a);
      });
      return map;
    }, [stableMentionAgents]);

    return (
      <div className="flex-1 flex flex-col min-w-0 min-h-0 overflow-hidden bg-[var(--bg-main)] relative">
        {/* Scrollable Conversation Timeline */}
        <div
          ref={scrollRef}
          {...scrollContainerProps}
          onScroll={handleTimelineScroll}
          className="flex-1 min-h-0 overflow-y-auto px-4 sm:px-6 py-6"
        >
          <div ref={timelineContentRef} className="max-w-[780px] mx-auto space-y-6">
            {messages.length > 0 && hasEarlierMessages && (
              <div className="flex justify-center pb-1">
                <button
                  type="button"
                  disabled={loadingEarlierMessages}
                  onClick={triggerLoadEarlier}
                  className="px-3.5 py-1 rounded-full bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] text-[11.5px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] inline-flex items-center gap-1.5 cursor-pointer disabled:opacity-60 transition-colors"
                >
                  {loadingEarlierMessages ? (
                    <>
                      <Loader2 className="w-3 h-3 animate-spin" />
                      <span>正在加载更早消息...</span>
                    </>
                  ) : (
                    <>
                      <ChevronUp className="w-3.5 h-3.5" />
                      <span>
                        向上加载更早消息（当前 {messages.length}
                        {totalMessages > 0 ? ` / 共 ${totalMessages}` : ''} 条）
                      </span>
                    </>
                  )}
                </button>
              </div>
            )}

            {messages.length > 0 && !hasEarlierMessages && totalMessages > 0 && (
              <div className="text-center text-[11px] text-[var(--text-muted)] pb-1">
                已加载全部历史消息（共 {totalMessages} 条）
              </div>
            )}

            {messages.length === 0 ? (
              roomLoading ? (
                <div className="py-24 text-center space-y-3">
                  <div className="w-11 h-11 rounded-2xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] flex items-center justify-center mx-auto text-[var(--text-primary)]">
                    <Loader2 className="w-5 h-5 animate-spin" />
                  </div>
                  <h3 className="text-base font-semibold text-[var(--text-primary)]">
                    正在加载聊天室与消息...
                  </h3>
                  <p className="text-xs text-[var(--text-muted)] max-w-md mx-auto leading-relaxed">
                    正在同步房间成员与近期对话记录，请稍候。
                  </p>
                </div>
              ) : (
                <div className="py-24 text-center space-y-3">
                  <div className="w-11 h-11 rounded-2xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] flex items-center justify-center mx-auto text-[var(--text-primary)]">
                    <Bot className="w-5 h-5" />
                  </div>
                  <h3 className="text-base font-semibold text-[var(--text-primary)]">
                    开始多智能体协同对话
                  </h3>
                  <p className="text-xs text-[var(--text-muted)] max-w-md mx-auto leading-relaxed">
                    直接发送消息与当前 Agent 协作，或点名{' '}
                    <code className="px-1 py-0.5 rounded bg-[var(--bg-surface)]">
                      @Manager
                    </code>{' '}
                    动态招募更多领域的专家智能体入群。
                  </p>
                </div>
              )
            ) : (
              messages.map((m) => (
                <div key={m.msg_seq} data-msg-seq={m.msg_seq}>
                  <ChatMessageRow
                    message={m}
                    roomId={room?.room_id}
                    managerStoredName={managerAgent?.name}
                    agents={stableMentionAgents}
                    agentLookup={agentLookup}
                    isMetaExpanded={expandedMetaSeqs.has(m.msg_seq)}
                    isRawMode={rawMessageSeqs.has(m.msg_seq)}
                    isCopied={copiedMessageSeq === m.msg_seq}
                    isDismissedSystem={
                      m.sender_kind === 'system' &&
                      dismissedSystemKeys.has(`${room?.room_id || ''}:${m.msg_seq}`)
                    }
                    onToggleMeta={toggleMsgMeta}
                    onToggleRaw={toggleRawMessage}
                    onCopyMessage={copyMessageContent}
                    onDismissSystem={dismissSystemMessage}
                    onRetryAgent={onRetryAgent}
                    onInspectAgent={onInspectAgent}
                  />
                </div>
              ))
            )}
          </div>
        </div>

        {/* Floating Jump-to-Bottom Pill */}
        {hasUnreadBelow && !isPinned && (
          <div className="absolute bottom-36 sm:bottom-32 left-1/2 -translate-x-1/2 z-10">
            <button
              onClick={() => scrollToBottom(true)}
              className="px-3.5 py-1.5 rounded-full bg-[var(--bg-elevated)] text-[var(--text-primary)] border border-[var(--border-default)] shadow-md text-xs font-medium flex items-center gap-1.5 cursor-pointer hover:bg-[var(--bg-surface)]"
            >
              <ArrowDown className="w-3.5 h-3.5" />
              <span>有新消息 · 回到最新</span>
            </button>
          </div>
        )}

        {/* Bottom Floating Codex Composer */}
        <ChatComposer
          room={room}
          agents={agents}
          selectedMentions={selectedMentions}
          sendShortcutMode={sendShortcutMode}
          onChangeSendShortcutMode={onChangeSendShortcutMode}
          onToggleMention={onToggleMention}
          onSendMessage={onSendMessage}
          onUploadTempFile={onUploadTempFile}
          onOpenRecruitModal={onOpenRecruitModal}
          onSendSubmitted={handleSendSubmitted}
          restoredDraft={restoredDraft}
        />
      </div>
    );
  }
);
ChatArea.displayName = 'ChatArea';
