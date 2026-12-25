import React from 'react';
import {
  Bot,
  Check,
  ChevronDown,
  ChevronUp,
  Code2,
  Clock,
  Copy,
  CornerDownRight,
  Eye,
  Globe,
  Lock,
  Microscope,
  RotateCcw,
  X,
  Zap,
} from 'lucide-react';
import { ChatMessage, RoomAgent } from '../../types';
import { MarkdownRenderer } from '../MarkdownRenderer';
import { getAgentDisplayName } from '../../utils/agentDisplay';
import { MessageAttachmentsGrid, extractAttachmentsFromText } from './attachments';

function stripLeadingRedundantMentions(content: string, mentions: string[]): string {
  let rest = String(content || '').trimStart();
  if (!mentions || mentions.length === 0) return rest;
  const sortedMentions = [...mentions]
    .map((n) => String(n).trim())
    .filter(Boolean)
    .sort((a, b) => b.length - a.length);
  while (rest.startsWith('@')) {
    const exactMatch = sortedMentions.find((name) => {
      if (!rest.slice(1).toLowerCase().startsWith(name.toLowerCase())) return false;
      const nextChar = rest.slice(1 + name.length, 2 + name.length);
      return !nextChar || /[\s,，:：]/.test(nextChar);
    });
    if (exactMatch) {
      rest = rest.slice(1 + exactMatch.length).replace(/^[\s,，:：]+/, '');
      continue;
    }
    const match = rest.match(/^@([^\s,，:：;；!?！？()（）\[\]{}<>]+)([\s,，:：]*)/u);
    if (!match) break;
    const tag = match[1].toLowerCase();
    if (sortedMentions.some((m) => m.toLowerCase() === tag)) {
      rest = rest.slice(match[0].length);
    } else {
      break;
    }
  }
  return rest || String(content || '');
}

function findMentionedAgent(
  text: string,
  agents: RoomAgent[],
  agentLookup: Map<string, RoomAgent>
): RoomAgent | null {
  const sortedAgents = [...agents].sort((a, b) => b.name.length - a.name.length);
  const lowerText = text.toLowerCase();
  for (const agent of sortedAgents) {
    const needle = `@${agent.name.toLowerCase()}`;
    const idx = lowerText.indexOf(needle);
    if (idx !== -1) {
      const nextChar = text.slice(idx + needle.length, idx + needle.length + 1);
      if (!nextChar || /[\s,，:：;；!?！？()（）\[\]{}<>]/.test(nextChar)) {
        return agent;
      }
    }
  }
  const mentionedMatch = text.match(/@([^\s,，:：;；!?！？()（）\[\]{}<>]+)/u);
  if (mentionedMatch) {
    return agentLookup.get(mentionedMatch[1].toLowerCase()) || null;
  }
  return null;
}

interface ChatMessageRowProps {
  message: ChatMessage;
  roomId?: string | null;
  managerStoredName?: string | null;
  agents: RoomAgent[];
  agentLookup: Map<string, RoomAgent>;
  isMetaExpanded: boolean;
  isRawMode: boolean;
  isCopied: boolean;
  isDismissedSystem: boolean;
  onToggleMeta: (seq: number) => void;
  onToggleRaw: (seq: number) => void;
  onCopyMessage: (seq: number, text: string) => void;
  onDismissSystem: (sysKey: string) => void;
  onRetryAgent?: (agentId: string, dismissMsgSeq?: number) => void;
  onInspectAgent: (agentId: string) => void;
}

export const ChatMessageRow: React.FC<ChatMessageRowProps> = React.memo(
  ({
    message: m,
    roomId,
    managerStoredName,
    agents,
    agentLookup,
    isMetaExpanded,
    isRawMode,
    isCopied,
    isDismissedSystem,
    onToggleMeta,
    onToggleRaw,
    onCopyMessage,
    onDismissSystem,
    onRetryAgent,
    onInspectAgent,
  }) => {
    const isHuman = m.sender_kind === 'human';
    const isManager = m.sender_kind === 'manager';
    const isSystem = m.sender_kind === 'system';
    const mentions = m.mentions || [];
    const visibleTo = m.visible_to || [];
    const isWhisper = visibleTo.length > 0;
    const cleanedBody = stripLeadingRedundantMentions(m.content, mentions);
    const senderDisplayName = isManager ? 'Manager' : m.sender_name;
    const mapMentionDisplay = (tag: string) =>
      managerStoredName && tag.toLowerCase() === managerStoredName.toLowerCase()
        ? 'Manager'
        : tag;
    const timeStr = new Date(m.created_at).toLocaleTimeString([], {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
    const matchedAgent =
      agentLookup.get(m.sender_id) ||
      agentLookup.get(String(m.sender_name).toLowerCase());
    const avatarIcon = isManager
      ? '🎩'
      : matchedAgent?.avatar || (isHuman ? '👤' : '🤖');

    if (isSystem) {
      if (isDismissedSystem) {
        return null;
      }
      const sysKey = `${roomId || ''}:${m.msg_seq}`;
      const retryTargetAgent =
        findMentionedAgent(cleanedBody, agents, agentLookup) ||
        (m.mentions || [])
          .map((name) => agentLookup.get(String(name).toLowerCase()))
          .find((a): a is RoomAgent => Boolean(a)) ||
        (agents.length === 1 ? agents[0] : null);
      const lowerBody = cleanedBody.toLowerCase();
      const canRetry =
        Boolean(onRetryAgent && retryTargetAgent) &&
        (cleanedBody.includes('报错') ||
          cleanedBody.includes('中断') ||
          lowerBody.includes('interrupted') ||
          lowerBody.includes('error') ||
          lowerBody.includes('failed'));

      return (
        <div className="flex justify-center">
          <div className="pl-3.5 pr-2 py-1.5 rounded-2xl bg-amber-500/10 border border-amber-500/25 text-amber-600 dark:text-amber-300 text-xs flex items-center gap-2 max-w-[94%]">
            <span className="break-words flex-1 min-w-0">
              #{m.msg_seq} · {cleanedBody}
            </span>
            {canRetry && retryTargetAgent && (
              <button
                type="button"
                onClick={() => {
                  onDismissSystem(sysKey);
                  onRetryAgent?.(retryTargetAgent.agent_id, m.msg_seq);
                }}
                title={`直接让 @${retryTargetAgent.name} 重试中断/失败的回合（无需重新输入）`}
                className="px-2.5 py-1 rounded-full bg-amber-500 hover:bg-amber-400 text-black font-semibold text-[11px] inline-flex items-center gap-1 shrink-0 cursor-pointer transition-colors shadow-xs"
              >
                <RotateCcw className="w-3 h-3 stroke-[2.5]" />
                <span>直接重试</span>
              </button>
            )}
            <button
              type="button"
              onClick={() => onDismissSystem(sysKey)}
              title="关闭并不再展示此系统通知"
              className="w-5 h-5 rounded-full flex items-center justify-center hover:bg-amber-500/20 text-amber-600 dark:text-amber-300 shrink-0 cursor-pointer transition-colors"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      );
    }

    const { bodyText, attachments } = extractAttachmentsFromText(cleanedBody, roomId);

    /* Human Message: ChatGPT / Codex Right-Aligned Pill Bubble */
    if (isHuman) {
      return (
        <div className="group/human flex flex-col items-end gap-1.5">
          <div className="flex flex-wrap items-center justify-end gap-2 text-[11px] text-[var(--text-muted)] px-1">
            <div className="inline-flex items-center gap-1 opacity-75 md:opacity-0 md:group-hover/human:opacity-100 focus-within:opacity-100 transition-opacity">
              <button
                type="button"
                onClick={() => onCopyMessage(m.msg_seq, cleanedBody)}
                className="px-1.5 py-0.5 rounded hover:bg-[var(--bg-hover)] text-[var(--text-muted)] hover:text-[var(--text-primary)] inline-flex items-center gap-0.5 cursor-pointer"
                title="复制消息原文"
              >
                {isCopied ? (
                  <Check className="w-3 h-3 text-emerald-500" />
                ) : (
                  <Copy className="w-3 h-3" />
                )}
              </button>
              <button
                type="button"
                onClick={() => onToggleRaw(m.msg_seq)}
                className="px-1.5 py-0.5 rounded hover:bg-[var(--bg-hover)] text-[var(--text-muted)] hover:text-[var(--text-primary)] inline-flex items-center gap-0.5 cursor-pointer"
                title={isRawMode ? '切换为 Markdown 渲染' : '查看 Markdown 原文'}
              >
                {isRawMode ? (
                  <Eye className="w-3 h-3" />
                ) : (
                  <Code2 className="w-3 h-3" />
                )}
              </button>
            </div>
            {m.sender_name && m.sender_name !== 'Human' && (
              <span className="font-semibold text-[var(--text-secondary)]">
                @{m.sender_name}
              </span>
            )}
            <span className="font-mono-code">#{m.msg_seq}</span>
            {m.is_realtime && mentions.some((tag) => String(tag).toLowerCase() !== 'human') ? (
              <span
                className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-400 font-medium text-[10.5px]"
                title="实时消息：仅对本次 @点名 的成员实时注入，未点名成员按非实时处理"
              >
                <Zap className="w-2.5 h-2.5" />
                <span>实时</span>
              </span>
            ) : (
              <span
                className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full bg-[var(--bg-surface)] text-[var(--text-muted)] font-medium text-[10.5px]"
                title="非实时消息：作为独立回合排队投递"
              >
                <Clock className="w-2.5 h-2.5" />
                <span>非实时</span>
              </span>
            )}
            {mentions.length > 0 && (
              <div className="flex items-center gap-1">
                {mentions.map((tag) => (
                  <span
                    key={tag}
                    className="px-1.5 py-0.2 rounded-full bg-[var(--bg-surface)] text-[var(--text-primary)] font-medium text-[10.5px]"
                  >
                    @{tag}
                  </span>
                ))}
              </div>
            )}
            <span>{timeStr}</span>
          </div>

          <div className="max-w-[85%] sm:max-w-[78%] rounded-[22px] rounded-br-md bg-[var(--bg-human)] px-4 py-2.5 text-[var(--text-primary)] space-y-2">
            {bodyText &&
              (isRawMode ? (
                <div className="text-[14px] leading-relaxed whitespace-pre-wrap break-words font-mono-code">
                  {bodyText}
                </div>
              ) : (
                <MarkdownRenderer
                  content={bodyText}
                  variant="bubble"
                  agents={agents}
                  onInspectAgent={onInspectAgent}
                />
              ))}
            <MessageAttachmentsGrid attachments={attachments} />
          </div>
        </div>
      );
    }

    /* Agent or @Manager Message: Clean Codex Left-Aligned Response Block */
    return (
      <div
        className={`group flex items-start gap-3.5 ${
          isWhisper
            ? 'p-3.5 rounded-2xl border border-dashed border-violet-500/40 bg-violet-500/[0.04]'
            : ''
        }`}
      >
        {/* Avatar Circle */}
        <div
          onClick={() => m.sender_id && onInspectAgent(m.sender_id)}
          className={`w-7 h-7 rounded-full flex items-center justify-center text-sm shrink-0 mt-0.5 cursor-pointer border transition-transform hover:scale-105 ${
            isManager
              ? 'bg-violet-500/15 border-violet-500/30'
              : 'bg-[var(--bg-surface)] border-[var(--border-subtle)]'
          }`}
          title="点击在右侧透视该 Agent 的内部 Session"
        >
          {avatarIcon}
        </div>

        {/* Message Content Column */}
        <div className="flex-1 min-w-0 space-y-1.5">
          {/* Header Meta Line */}
          <div className="flex flex-wrap items-center gap-1.5 text-xs">
            <span className="font-semibold text-[13.5px] text-[var(--text-primary)]">
              @{senderDisplayName}
            </span>

            {matchedAgent?.role_title && (
              <span className="text-[11px] text-[var(--text-muted)] hidden sm:inline">
                · {matchedAgent.role_title}
              </span>
            )}

            <span className="font-mono-code text-[11px] text-[var(--text-muted)]">
              #{m.msg_seq}
            </span>

            {/* Mention Pills */}
            {mentions.map((tag) => (
              <span
                key={tag}
                className="px-1.5 py-0.2 rounded-md bg-blue-500/10 text-blue-600 dark:text-blue-400 font-medium text-[11px]"
              >
                ➔ @{mapMentionDisplay(tag)}
              </span>
            ))}

            {/* Agent-to-Agent Delivery Mode Badge (Realtime vs Blocking/Pending) */}
            {mentions.some((tag) => String(tag).toLowerCase() !== 'human') &&
              (m.is_realtime ? (
                <span
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-400 font-medium text-[10.5px]"
                  title="实时投递 (Realtime)：在目标 Agent 运行间隙即时插入"
                >
                  <Zap className="w-2.5 h-2.5" />
                  <span>实时</span>
                </span>
              ) : (
                <span
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full bg-[var(--bg-surface)] text-[var(--text-muted)] font-medium text-[10.5px]"
                  title="阻塞排队 (Pending)：等待目标 Agent 当前回合结束后作为独立回合执行"
                >
                  <Clock className="w-2.5 h-2.5" />
                  <span>阻塞</span>
                </span>
              ))}

            {/* Whisper Badge */}
            {isWhisper && (
              <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-violet-500/15 text-violet-600 dark:text-violet-300 text-[11px] font-medium">
                <Lock className="w-3 h-3" />
                暗语 (仅{' '}
                {[
                  senderDisplayName,
                  ...visibleTo
                    .map(mapMentionDisplay)
                    .filter(
                      (v) => v.toLowerCase() !== senderDisplayName.toLowerCase()
                    ),
                ]
                  .map((v) => '@' + v)
                  .join(', ')}{' '}
                可见)
              </span>
            )}

            {/* Reply Badge */}
            {m.reply_to_seq && (
              <span className="inline-flex items-center gap-0.5 text-[11px] text-[var(--text-muted)]">
                <CornerDownRight className="w-3 h-3" />#{m.reply_to_seq}
              </span>
            )}

            <span className="text-[11px] text-[var(--text-muted)] ml-auto">
              {timeStr}
            </span>
          </div>

          {/* Message Body */}
          <div className="space-y-2">
            {bodyText &&
              (isRawMode ? (
                <div className="text-[13.5px] leading-[1.65] text-[var(--text-primary)] whitespace-pre-wrap break-words font-mono-code">
                  {bodyText}
                </div>
              ) : (
                <MarkdownRenderer
                  content={bodyText}
                  variant="default"
                  agents={agents}
                  onInspectAgent={onInspectAgent}
                />
              ))}
            <MessageAttachmentsGrid attachments={attachments} />
          </div>

          {/* Quiet Action & Collapsible Envelope Details Bar (revealed cleanly on hover/focus or when active) */}
          <div
            className={`pt-0.5 flex flex-wrap items-center gap-1 transition-opacity ${
              isMetaExpanded || isRawMode || isCopied
                ? 'opacity-100'
                : 'opacity-75 md:opacity-0 md:group-hover:opacity-100 focus-within:opacity-100'
            }`}
          >
            {m.sender_id && (
              <button
                onClick={() => onInspectAgent(m.sender_id)}
                className="px-2 py-0.5 rounded-md text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] inline-flex items-center gap-1 cursor-pointer transition-colors"
                title="在右侧工作台透视该 Agent 的内部 Session"
              >
                <Microscope className="w-3 h-3 text-emerald-500" />
                <span>透视</span>
              </button>
            )}

            <button
              type="button"
              onClick={() => onCopyMessage(m.msg_seq, cleanedBody)}
              className="px-2 py-0.5 rounded-md text-[11px] text-[var(--text-muted)] hover:text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] inline-flex items-center gap-1 cursor-pointer transition-colors"
              title="复制 Markdown 原文"
            >
              {isCopied ? (
                <>
                  <Check className="w-3 h-3 text-emerald-500" />
                  <span className="text-emerald-600 dark:text-emerald-400">
                    已复制
                  </span>
                </>
              ) : (
                <>
                  <Copy className="w-3 h-3" />
                  <span>复制</span>
                </>
              )}
            </button>

            <button
              type="button"
              onClick={() => onToggleRaw(m.msg_seq)}
              className="px-2 py-0.5 rounded-md text-[11px] text-[var(--text-muted)] hover:text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] inline-flex items-center gap-1 cursor-pointer transition-colors"
              title={isRawMode ? '切换回 Markdown 渲染' : '查看 Markdown 原文'}
            >
              {isRawMode ? (
                <>
                  <Eye className="w-3 h-3 text-blue-500" />
                  <span>渲染</span>
                </>
              ) : (
                <>
                  <Code2 className="w-3 h-3" />
                  <span>原文</span>
                </>
              )}
            </button>

            <button
              onClick={() => onToggleMeta(m.msg_seq)}
              className="px-2 py-0.5 rounded-md text-[11px] text-[var(--text-muted)] hover:text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] inline-flex items-center gap-1 cursor-pointer transition-colors"
              title="查看投递元数据"
            >
              {isWhisper ? (
                <Lock className="w-3 h-3 text-violet-500" />
              ) : (
                <Globe className="w-3 h-3" />
              )}
              <span>元数据</span>
              {isMetaExpanded ? (
                <ChevronUp className="w-3 h-3" />
              ) : (
                <ChevronDown className="w-3 h-3" />
              )}
            </button>
          </div>

          {/* Expanded Message Delivery Metadata */}
          {isMetaExpanded && (
            <div className="mt-1 p-2.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[11.5px] text-[var(--text-secondary)] font-mono-code space-y-1">
              <div>
                sender_id: <span className="text-[var(--text-primary)]">{m.sender_id}</span> · kind: {m.sender_kind}
              </div>
              <div>
                mentions: {mentions.length > 0 ? mentions.map((x) => '@' + x).join(', ') : '(无显式点名)'}
              </div>
              <div>
                visibility:{' '}
                {isWhisper
                  ? `暗语隔离 [${visibleTo.join(', ')}]`
                  : '全员可见 (Public Broadcast via chatroom_speak)'}
              </div>
            </div>
          )}
        </div>
      </div>
    );
  }
);
ChatMessageRow.displayName = 'ChatMessageRow';

