import React, { useState, useEffect, useRef, useMemo, useCallback, useSyncExternalStore } from 'react';
import {
  Users,
  Sparkles,
  Plus,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Cpu,
  FileText,
  GitBranch,
  OctagonX,
  ShieldAlert,
  Lock,
  Unlock,
  Save,
  Maximize2,
  Minimize2,
  X,
  Brain,
  Wrench,
  Terminal,
  Inbox,
  Package,
  ChevronsUpDown,
  Settings,
  Trash2,
  Crown,
  SlidersHorizontal,
  Microscope,
  Compass,
  Eye,
  MessageSquareMore,
  MessageSquarePlus,
  Repeat,
  Zap,
  Clock,
  ArrowDown,
  Copy,
  Check,
  RotateCcw,
  RefreshCw,
  Code2,
  FolderOpen,
  Globe,
  Layers,
} from 'lucide-react';
import { MarkdownRenderer } from './MarkdownRenderer';
import { ExtensionSlotHost } from './ExtensionSlotHost';
import { copyTextToClipboard } from '../utils/clipboard';
import { LiveStreamBufferStore } from '../utils/liveStreamStore';
import { useStickyAutoScroll } from '../hooks/useStickyAutoScroll';
import {
  Room,
  RoomAgent,
  InspectorSnapshot,
  ContextItem,
  FlowLogEntry,
  AgentTokenUsage,
  BaseQueuedMessageEntry,
  PermissionRuleEntry,
  ScheduleDeliveryMode,
  ManagedProcessInfo,
  UiContribution,
  ChatPrincipal,
  ClusterNode,
  ManagerSettings,
} from '../types';
import {
  isManagerAgent,
  getAgentDisplayName,
  formatLockCountdown,
} from '../utils/agentDisplay';

function formatCompactTokens(n?: number | null): string {
  const val = Number(n || 0);
  if (val >= 1_000_000) return `${(val / 1_000_000).toFixed(2)}M`;
  if (val >= 10_000) return `${(val / 1_000).toFixed(1)}k`;
  if (val >= 1_000) return `${(val / 1_000).toFixed(2)}k`;
  return String(val);
}

function formatProcessDuration(ms: number): string {
  const safeMs = Math.max(0, Math.floor(ms));
  if (safeMs < 1_000) return `${safeMs}ms`;
  const totalSecs = safeMs / 1_000;
  if (totalSecs < 10) return `${totalSecs.toFixed(1)}s`;
  const wholeSecs = Math.floor(totalSecs);
  if (wholeSecs < 60) return `${wholeSecs}s`;
  const mins = Math.floor(wholeSecs / 60);
  const secs = wholeSecs % 60;
  if (mins < 60) return `${mins}m ${String(secs).padStart(2, '0')}s`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return `${hours}h ${String(remMins).padStart(2, '0')}m ${String(secs).padStart(2, '0')}s`;
}

function extractPartArrayText(val: unknown): string {
  if (!val) return '';
  if (typeof val === 'string') return val;
  if (Array.isArray(val)) {
    return val
      .map((part) => {
        if (typeof part === 'string') return part;
        if (part && typeof part === 'object' && 'text' in part) {
          return String((part as { text?: unknown }).text || '');
        }
        return JSON.stringify(part);
      })
      .filter(Boolean)
      .join('\n');
  }
  if (typeof val === 'object' && 'text' in (val as Record<string, unknown>)) {
    return String((val as { text?: unknown }).text || '');
  }
  return JSON.stringify(val);
}

function formatValueAsYaml(val: unknown, indent = 0): string {
  const pad = '  '.repeat(indent);
  if (val === null || val === undefined) return 'null';
  if (typeof val === 'boolean' || typeof val === 'number') return String(val);
  if (typeof val === 'string') {
    if (val === '') return '""';
    const normalized = val.replace(/\r\n/g, '\n');
    if (normalized.includes('\n')) {
      const childPad = '  '.repeat(indent + 1);
      return (
        '|\n' +
        normalized
          .split('\n')
          .map((line) => `${childPad}${line}`)
          .join('\n')
      );
    }
    return normalized;
  }
  if (Array.isArray(val)) {
    if (val.length === 0) return '[]';
    return val
      .map((entry) => {
        if (
          entry === null ||
          entry === undefined ||
          typeof entry === 'boolean' ||
          typeof entry === 'number'
        ) {
          return `${pad}- ${String(entry)}`;
        }
        if (typeof entry === 'string') {
          const norm = entry.replace(/\r\n/g, '\n');
          if (!norm.includes('\n')) {
            return `${pad}- ${norm === '' ? '""' : norm}`;
          }
          const childPad = '  '.repeat(indent + 1);
          return (
            `${pad}- |\n` +
            norm
              .split('\n')
              .map((l) => `${childPad}${l}`)
              .join('\n')
          );
        }
        const nested = formatValueAsYaml(entry, indent + 1);
        return `${pad}-\n${nested}`;
      })
      .join('\n');
  }
  if (typeof val === 'object') {
    const entries = Object.entries(val as Record<string, unknown>);
    if (entries.length === 0) return '{}';
    return entries
      .map(([k, v]) => {
        if (
          v === null ||
          v === undefined ||
          typeof v === 'boolean' ||
          typeof v === 'number'
        ) {
          return `${pad}${k}: ${String(v)}`;
        }
        if (typeof v === 'string') {
          const norm = v.replace(/\r\n/g, '\n');
          if (!norm.includes('\n')) {
            return `${pad}${k}: ${norm === '' ? '""' : norm}`;
          }
          const childPad = '  '.repeat(indent + 1);
          return (
            `${pad}${k}: |\n` +
            norm
              .split('\n')
              .map((l) => `${childPad}${l}`)
              .join('\n')
          );
        }
        if (Array.isArray(v) && v.length === 0) {
          return `${pad}${k}: []`;
        }
        if (
          typeof v === 'object' &&
          !Array.isArray(v) &&
          Object.keys(v as Record<string, unknown>).length === 0
        ) {
          return `${pad}${k}: {}`;
        }
        return `${pad}${k}:\n${formatValueAsYaml(v, indent + 1)}`;
      })
      .join('\n');
  }
  return String(val);
}

function formatItemTimestamp(iso: string): { short: string; full: string } | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  const short = d.toLocaleTimeString([], {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
  const full = d.toLocaleString([], {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
  return { short, full };
}

interface InspectorContextItemCardProps {
  item: ContextItem;
  blockId: string;
  timestampIso: string;
  collapseMode: 'default' | 'collapsed' | 'expanded';
  manualCollapse: boolean | undefined;
  isRawBlock: boolean;
  isCopied: boolean;
  mentionAgents: RoomAgent[];
  onToggleCollapse: (blockId: string, currentlyCollapsed: boolean) => void;
  onToggleRaw: (blockId: string) => void;
  onCopyBlock: (blockId: string, text: string) => void;
}

const InspectorContextItemCard: React.FC<InspectorContextItemCardProps> = React.memo(
  ({
    item,
    blockId,
    timestampIso,
    collapseMode,
    manualCollapse,
    isRawBlock,
    isCopied,
    mentionAgents,
    onToggleCollapse,
    onToggleRaw,
    onCopyBlock,
  }) => {
    const parsed = useMemo(() => {
      const rawContentText = extractPartArrayText(item.content);
      const rawSummaryText = extractPartArrayText(item.summary);
      const rawText = [rawSummaryText, rawContentText].filter(Boolean).join('\n\n');
      const isCompaction = rawText.startsWith('[Compaction Summary]');

      let kind:
        | 'compaction'
        | 'reasoning'
        | 'function_call'
        | 'function_call_output'
        | 'web_search_call'
        | 'message' = 'message';
      let title = 'Context';
      let preview = rawText.replace(/\s+/g, ' ').slice(0, 68);
      let bodyContent = rawText;
      let rawJsonForCopy: string | null = null;
      let badgeColor = 'text-emerald-600 dark:text-emerald-400';
      let accentBorder = 'border-l-emerald-500/55';
      const isMarkdownCapable =
        isCompaction ||
        item.type === 'reasoning' ||
        (item.type === 'message' && String(item.role || 'user') !== 'user');

      if (isCompaction) {
        kind = 'compaction';
        title = 'Compaction Summary';
        badgeColor = 'text-amber-600 dark:text-amber-400';
        accentBorder = 'border-l-amber-500/65';
      } else if (item.type === 'reasoning') {
        kind = 'reasoning';
        const firstLine =
          rawText
            .split('\n')
            .map((l) => l.replace(/^\*\*|\*\*$/g, '').trim())
            .find(Boolean) || 'Thought / 内部推理链';
        title = `Thought: ${firstLine.slice(0, 42)}`;
        bodyContent = rawText || '(已完成内部推理)';
        preview = bodyContent.replace(/\s+/g, ' ').slice(0, 60);
        badgeColor = 'text-violet-600 dark:text-violet-400';
        accentBorder = 'border-l-violet-500/65';
      } else if (item.type === 'function_call') {
        kind = 'function_call';
        title = `ToolCall: ${String(item.name || 'tool')}${
          item.duration_ms ? ` (${item.duration_ms}ms)` : ''
        }`;
        let parsedArgs: unknown = item.arguments ?? {};
        if (typeof item.arguments === 'string') {
          try {
            parsedArgs = JSON.parse(item.arguments);
          } catch (_) {
            parsedArgs = item.arguments;
          }
        }
        rawJsonForCopy =
          typeof parsedArgs === 'string'
            ? parsedArgs
            : JSON.stringify(parsedArgs, null, 2);
        bodyContent = formatValueAsYaml(parsedArgs);
        preview = bodyContent.replace(/\s+/g, ' ').slice(0, 60);
        badgeColor = 'text-blue-600 dark:text-blue-400';
        accentBorder = 'border-l-blue-500/65';
      } else if (item.type === 'function_call_output') {
        kind = 'function_call_output';
        title = `ToolResult${item.name ? `: ${String(item.name)}` : ''}`;
        let parsedOut: unknown = item.output ?? '';
        if (typeof item.output === 'string') {
          const trimmedOut = item.output.trim();
          if (
            (trimmedOut.startsWith('{') && trimmedOut.endsWith('}')) ||
            (trimmedOut.startsWith('[') && trimmedOut.endsWith(']'))
          ) {
            try {
              parsedOut = JSON.parse(trimmedOut);
            } catch (_) {
              parsedOut = item.output;
            }
          }
        }
        rawJsonForCopy =
          typeof parsedOut === 'string'
            ? JSON.stringify({ output: parsedOut }, null, 2)
            : JSON.stringify(parsedOut, null, 2);
        bodyContent =
          typeof parsedOut === 'string' ? parsedOut : formatValueAsYaml(parsedOut);
        preview = bodyContent.replace(/\s+/g, ' ').slice(0, 60);
        badgeColor = 'text-cyan-600 dark:text-cyan-400';
        accentBorder = 'border-l-cyan-500/65';
      } else if (item.type === 'web_search_call') {
        kind = 'web_search_call';
        const action = item.action || {};
        const query =
          typeof action.query === 'string'
            ? action.query
            : Array.isArray(action.queries)
            ? action.queries.join(' | ')
            : '';
        title = `WebSearch${query ? `: ${query.slice(0, 38)}` : ''}`;
        const wsPayload = {
          status: item.status || 'completed',
          action,
        };
        rawJsonForCopy = JSON.stringify(wsPayload, null, 2);
        bodyContent = formatValueAsYaml(wsPayload);
        preview = query || bodyContent.replace(/\s+/g, ' ').slice(0, 60);
        badgeColor = 'text-sky-600 dark:text-sky-400';
        accentBorder = 'border-l-sky-500/65';
      } else if (item.type === 'message') {
        const role = String(item.role || 'user');
        title =
          role === 'user'
            ? 'Context:user (聊天室上下文载荷)'
            : `Context:${role} (内部草稿)`;
      }

      const lineCount = bodyContent ? bodyContent.split(/\r?\n/).length : 0;
      return {
        kind,
        title,
        preview,
        bodyContent,
        rawJsonForCopy,
        badgeColor,
        accentBorder,
        isMarkdownCapable,
        lineCount,
      };
    }, [item]);

    const icon =
      parsed.kind === 'compaction' ? (
        <Package className="w-3.5 h-3.5 text-amber-500 shrink-0" />
      ) : parsed.kind === 'reasoning' ? (
        <Brain className="w-3.5 h-3.5 text-violet-500 shrink-0" />
      ) : parsed.kind === 'function_call' ? (
        <Wrench className="w-3.5 h-3.5 text-blue-500 shrink-0" />
      ) : parsed.kind === 'function_call_output' ? (
        <Terminal className="w-3.5 h-3.5 text-cyan-500 shrink-0" />
      ) : parsed.kind === 'web_search_call' ? (
        <Compass className="w-3.5 h-3.5 text-sky-500 shrink-0" />
      ) : (
        <Inbox className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
      );

    const defaultCollapsed = parsed.lineCount > 10;
    const isCollapsed =
      manualCollapse !== undefined
        ? manualCollapse
        : collapseMode === 'collapsed'
        ? true
        : collapseMode === 'expanded'
        ? false
        : defaultCollapsed;

    const ts = useMemo(() => formatItemTimestamp(timestampIso), [timestampIso]);

    return (
      <div
        className={`rounded-xl border border-[var(--border-subtle)] border-l-2 ${parsed.accentBorder} bg-[var(--bg-code)] overflow-hidden`}
      >
        <div
          onClick={() => onToggleCollapse(blockId, isCollapsed)}
          className="px-3 py-2 flex items-center justify-between gap-2 cursor-pointer hover:bg-[var(--bg-hover)]"
        >
          <div className="flex items-center gap-1.5 min-w-0 flex-1 overflow-hidden">
            {isCollapsed ? (
              <ChevronRight className="w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
            ) : (
              <ChevronDown className="w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
            )}
            {icon}
            <span
              title={parsed.title}
              className={`font-semibold text-[11.5px] truncate min-w-0 ${
                isCollapsed ? 'max-w-[62%]' : 'flex-1'
              } ${parsed.badgeColor}`}
            >
              {parsed.title}
            </span>
            {isCollapsed && (
              <span className="text-[11px] text-[var(--text-muted)] truncate min-w-0 flex-1">
                {parsed.preview}
              </span>
            )}
          </div>
          <div className="flex items-center gap-1 shrink-0">
            {ts && (
              <span
                title={ts.full}
                className="text-[10px] font-mono-code text-[var(--text-muted)] px-1 py-0.2 rounded bg-[var(--bg-surface)]/70"
              >
                {ts.short}
              </span>
            )}
            {parsed.isMarkdownCapable && (
              <>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onToggleRaw(blockId);
                  }}
                  className="px-1.5 py-0.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] text-[10px] font-mono-code text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1 cursor-pointer transition-colors"
                  title={isRawBlock ? '切换为 Markdown 渲染' : '查看 Markdown 原文'}
                >
                  {isRawBlock ? (
                    <>
                      <Eye className="w-2.5 h-2.5 text-blue-500" />
                      <span>渲染</span>
                    </>
                  ) : (
                    <>
                      <Code2 className="w-2.5 h-2.5" />
                      <span>原文</span>
                    </>
                  )}
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onCopyBlock(blockId, parsed.bodyContent);
                  }}
                  className="px-1.5 py-0.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] text-[10px] font-mono-code text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1 cursor-pointer transition-colors"
                  title="复制全文"
                >
                  {isCopied ? (
                    <Check className="w-2.5 h-2.5 text-emerald-500" />
                  ) : (
                    <Copy className="w-2.5 h-2.5" />
                  )}
                </button>
              </>
            )}
            {parsed.rawJsonForCopy !== null && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onCopyBlock(blockId, parsed.rawJsonForCopy!);
                }}
                className="px-1.5 py-0.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] text-[10px] font-mono-code text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1 cursor-pointer transition-colors"
                title="以标准 JSON 格式复制原始载荷"
              >
                {isCopied ? (
                  <>
                    <Check className="w-2.5 h-2.5 text-emerald-500" />
                    <span className="text-emerald-600 dark:text-emerald-400">
                      JSON
                    </span>
                  </>
                ) : (
                  <>
                    <Copy className="w-2.5 h-2.5" />
                    <span>JSON</span>
                  </>
                )}
              </button>
            )}
            <span className="text-[10px] text-[var(--text-muted)]">
              {parsed.lineCount}行
            </span>
          </div>
        </div>

        {!isCollapsed &&
          (parsed.isMarkdownCapable && !isRawBlock ? (
            <div className="px-3 pb-2.5 pt-2 border-t border-[var(--border-subtle)]">
              <MarkdownRenderer
                content={parsed.bodyContent}
                variant="compact"
                agents={mentionAgents}
              />
            </div>
          ) : (
            <div className="px-3 pb-2.5 pt-1 border-t border-[var(--border-subtle)] text-[11.5px] leading-relaxed text-[var(--text-secondary)] whitespace-pre-wrap break-words">
              {parsed.bodyContent}
            </div>
          ))}
      </div>
    );
  }
);
InspectorContextItemCard.displayName = 'InspectorContextItemCard';

interface InspectorLiveBuffersProps {
  liveStreamStore: LiveStreamBufferStore;
  mentionAgents: RoomAgent[];
  hasItems: boolean;
  canEditPrompt: boolean;
}

const InspectorLiveBuffers: React.FC<InspectorLiveBuffersProps> = React.memo(
  ({ liveStreamStore, mentionAgents, hasItems, canEditPrompt }) => {
    const live = useSyncExternalStore(
      liveStreamStore.subscribe,
      liveStreamStore.getSnapshot,
      liveStreamStore.getSnapshot
    );

    if (!hasItems && !live.reasoning && !live.text) {
      return (
        <div className="py-16 text-center text-[var(--text-muted)] font-sans text-xs space-y-1">
          <div>该 Session 尚未产生思考或工具调用记录</div>
          {canEditPrompt && (
            <div className="text-[11px] text-emerald-500">
              提示：点击上方「透视配置 ➔ System Prompt」可在首次运行前修改该 Agent 的人设提示词
            </div>
          )}
        </div>
      );
    }

    return (
      <>
        {live.reasoning && (
          <div className="rounded-xl border border-violet-500/40 bg-violet-500/[0.06] p-3 space-y-1.5">
            <div className="flex items-center gap-1.5 text-[11.5px] font-semibold text-violet-500">
              <Brain className="w-3.5 h-3.5 animate-spin" />
              <span>💭 实时思考流 (Reasoning Delta)</span>
              <span className="inline-block w-1.5 h-3 bg-violet-500 animate-pulse rounded-xs" />
            </div>
            <MarkdownRenderer
              content={live.reasoning}
              variant="compact"
              streaming
              agents={mentionAgents}
            />
          </div>
        )}

        {live.text && (
          <div className="rounded-xl border border-emerald-500/40 bg-emerald-500/[0.06] p-3 space-y-1.5">
            <div className="flex items-center gap-1.5 text-[11.5px] font-semibold text-emerald-500">
              <Terminal className="w-3.5 h-3.5" />
              <span>✍️ 实时输出流 (Output Delta)</span>
              <span className="inline-block w-1.5 h-3 bg-emerald-500 animate-pulse rounded-xs" />
            </div>
            <MarkdownRenderer
              content={live.text}
              variant="compact"
              streaming
              agents={mentionAgents}
            />
          </div>
        )}
      </>
    );
  }
);
InspectorLiveBuffers.displayName = 'InspectorLiveBuffers';

interface RightInspectorPaneProps {
  workbenchOpen: boolean;
  workbenchTab: string;
  onSelectWorkbenchTab: (tabId: string) => void;
  onCloseWorkbench: () => void;
  rightColumnContributions?: UiContribution[];
  theme: 'light' | 'dark';
  principal: ChatPrincipal | null;
  clusterNodes: ClusterNode[];
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  onInsertComposerText: (text: string) => void;
  onShowError: (msg: string) => void;
  flowLogs: FlowLogEntry[];
  room: Room | null;
  managerAgent: RoomAgent | null;
  agents: RoomAgent[];
  managerSettings?: ManagerSettings;
  agentActivities: Record<string, string>;
  inspector: InspectorSnapshot | null;
  availableModels: string[];
  onRefreshModels?: () => Promise<void> | void;
  refreshingModels?: boolean;
  liveStreamStore: LiveStreamBufferStore;
  onSelectAgent: (agentId: string, sessionId?: string) => void;
  onSelectRoom?: (roomId: string) => void;
  onReleaseAgentLock?: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  creatingPrivateRoomAgentId?: string | null;
  onOpenRecruitModal: () => void;
  onOpenAddAgentModal: () => void;
  onOpenManagerSettings: () => void;
  onRemoveAgent: (agentId: string) => void;
  onUpdateAgentConfig: (
    agentId: string,
    patch: {
      model?: string | null;
      reasoning_effort?: string | null;
      reasoning_summary?: string | null;
      web_search?: boolean;
      prompt_hint?: boolean;
      role_title?: string | null;
      persona_prompt?: string | null;
      room_lock_secs?: number | null;
    }
  ) => void;
  onResolvePermission: (
    activationId: string,
    requestId: string,
    decision: string,
    overridePath: string | null,
    message?: string | null
  ) => Promise<void> | void;
  onCancelAgent: (agentId: string) => void;
  onRetryAgent?: (agentId: string) => void;
  onRevokePermissionRule?: (
    agentId: string,
    rule: PermissionRuleEntry,
    sessionId?: string
  ) => void;
  onToggleSchedule?: (
    agentId: string,
    scheduleId: string,
    enabled: boolean
  ) => void;
  onUpdateScheduleDeliveryMode?: (
    agentId: string,
    scheduleId: string,
    deliveryMode: ScheduleDeliveryMode
  ) => void;
  onRunScheduleNow?: (agentId: string, scheduleId: string) => void;
  onDeleteSchedule?: (agentId: string, scheduleId: string) => void;
  onWithdrawQueuedMessage: (agentId: string, queueId: number) => void;
  onRefreshProcesses?: (agentId: string, sessionId?: string | null) => Promise<void> | void;
  onStopBackgroundProcess?: (
    agentId: string,
    processId: string,
    sessionId?: string | null
  ) => Promise<void> | void;
}

export const RightInspectorPane: React.FC<RightInspectorPaneProps> = React.memo(({
  workbenchOpen,
  workbenchTab,
  onSelectWorkbenchTab,
  onCloseWorkbench,
  rightColumnContributions = [],
  theme,
  principal,
  clusterNodes,
  apiFetch,
  onInsertComposerText,
  onShowError,
  flowLogs,
  room,
  managerAgent,
  agents,
  managerSettings,
  agentActivities,
  inspector,
  availableModels,
  onRefreshModels,
  refreshingModels = false,
  liveStreamStore,
  onSelectAgent,
  onSelectRoom,
  onReleaseAgentLock,
  onCreatePrivateRoom,
  creatingPrivateRoomAgentId = null,
  onOpenRecruitModal,
  onOpenAddAgentModal,
  onOpenManagerSettings,
  onRemoveAgent,
  onUpdateAgentConfig,
  onResolvePermission,
  onCancelAgent,
  onRetryAgent,
  onRevokePermissionRule,
  onToggleSchedule,
  onUpdateScheduleDeliveryMode,
  onRunScheduleNow,
  onDeleteSchedule,
  onWithdrawQueuedMessage,
  onRefreshProcesses,
  onStopBackgroundProcess,
}) => {
  const inspectorColumnOpen = workbenchOpen && workbenchTab === 'inspector';
  const flowColumnOpen = workbenchOpen && workbenchTab === 'flow';

  // Workbench Width Mode: standard (440px) or wide (620px)
  const [wideMode, setWideMode] = useState(false);

  // Master Collapsible Toggle for Inspector Configuration Section
  const [configDrawerOpen, setConfigDrawerOpen] = useState(false);
  const [activeConfigTab, setActiveConfigTab] = useState<
    'reasoning' | 'prompt' | 'permissions' | 'schedules' | 'lineage'
  >('reasoning');

  // Permission Box Collapsible State
  const [permExpanded, setPermExpanded] = useState(true);
  const [customPathOpen, setCustomPathOpen] = useState<Record<string, boolean>>({});
  const [permPaths, setPermPaths] = useState<Record<string, string>>({});
  const [permMessages, setPermMessages] = useState<Record<string, string>>({});
  const [resolvingPermIds, setResolvingPermIds] = useState<Record<string, boolean>>({});

  // Compact Telemetry Strip inside Inspector (null = collapsed for maximum log height!)
  const [telemetrySection, setTelemetrySection] = useState<
    null | 'tokens' | 'queues' | 'processes'
  >(null);
  const [queueTab, setQueueTab] = useState<'all' | 'realtime' | 'pending'>('all');
  const [refreshingBgProcesses, setRefreshingBgProcesses] = useState(false);
  const [stoppingProcessIds, setStoppingProcessIds] = useState<Record<string, boolean>>({});
  const [bgSnapshotAtMs, setBgSnapshotAtMs] = useState<number>(() => Date.now());
  const [bgTickNowMs, setBgTickNowMs] = useState<number>(() => Date.now());

  // 3-State Collapsible Session Log Blocks
  const [collapseMode, setCollapseMode] = useState<'default' | 'collapsed' | 'expanded'>(
    'default'
  );
  const [manualCollapseOverrides, setManualCollapseOverrides] = useState<
    Record<string, boolean>
  >({});
  const [logFilter, setLogFilter] = useState<'all' | 'thought' | 'tool' | 'context'>(
    'all'
  );

  // Prompt & Lock Editor Local Form State
  const [roleDraft, setRoleDraft] = useState('');
  const [promptDraft, setPromptDraft] = useState('');
  const [lockSecsDraft, setLockSecsDraft] = useState('');
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [copiedBlockId, setCopiedBlockId] = useState<string | null>(null);
  const [rawBlockIds, setRawBlockIds] = useState<Record<string, boolean>>({});
  const [dismissedAlertIds, setDismissedAlertIds] = useState<Set<string>>(() => {
    try {
      const raw = localStorage.getItem('ragents_dismissed_inspector_alerts');
      if (raw) {
        const arr = JSON.parse(raw);
        if (Array.isArray(arr)) return new Set(arr.map(String));
      }
    } catch (_) {}
    return new Set();
  });

  const dismissInspectorAlert = (alertKey: string) => {
    setDismissedAlertIds((prev) => {
      const next = new Set(prev);
      next.add(alertKey);
      try {
        localStorage.setItem(
          'ragents_dismissed_inspector_alerts',
          JSON.stringify(Array.from(next).slice(-500))
        );
      } catch (_) {}
      return next;
    });
  };

  const flowScrollRef = useRef<HTMLDivElement | null>(null);
  const prevFlowOpenRef = useRef(false);

  const inspectedAgent = inspector?.agent || null;
  const items = inspector?.context?.effective_items || [];
  const serverTimestamps = inspector?.item_timestamps || [];
  const localBatches = inspector?.context?.local_batches || [];
  const realtimeQueue: BaseQueuedMessageEntry[] =
    inspector?.message_queues?.realtime_messages || [];
  const pendingQueue: BaseQueuedMessageEntry[] =
    inspector?.message_queues?.pending_messages || [];
  const rtQueuedCount = realtimeQueue.length;
  const pdQueuedCount = pendingQueue.length;

  const bgProcessInfo = inspector?.background_processes || null;
  const runningBgProcesses: ManagedProcessInfo[] = useMemo(() => {
    const list = bgProcessInfo?.processes || [];
    return list
      .filter((p) => p.phase === 'running')
      .sort((a, b) =>
        String(b.started_at || '').localeCompare(String(a.started_at || ''))
      );
  }, [bgProcessInfo]);
  const runningBgCount = runningBgProcesses.length;

  useEffect(() => {
    const now = Date.now();
    setBgSnapshotAtMs(now);
    setBgTickNowMs(now);
  }, [bgProcessInfo]);

  useEffect(() => {
    if (!inspectorColumnOpen || runningBgCount === 0) return;
    const timer = window.setInterval(() => {
      setBgTickNowMs(Date.now());
    }, 1000);
    return () => window.clearInterval(timer);
  }, [inspectorColumnOpen, runningBgCount]);

  const inspectorResetKey = `${inspectedAgent?.agent_id || ''}:${inspector?.selected_session_id || ''}`;
  const {
    containerRef: logScrollRef,
    contentRef: logContentRef,
    pinnedRef: logPinnedToBottomRef,
    isPinned: logPinnedToBottom,
    scrollToBottom: scrollLogToBottom,
    scrollContainerProps: logScrollContainerProps,
  } = useStickyAutoScroll({
    repinThresholdPx: 12,
    resetKey: inspectorResetKey,
    enabled: inspectorColumnOpen && Boolean(inspectedAgent),
  });

  const mentionSignature = agents
    .map((a) => `${a.agent_id}\0${a.name}\0${a.role_title}\0${a.model}`)
    .join('\n');
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const stableMentionAgents = useMemo(() => agents, [mentionSignature]);

  const itemTimestampMap = useMemo(() => {
    const byId = new Map<string, string>();
    const byCallKey = new Map<string, string>();
    const positionalTimes: string[] = [];

    for (const b of localBatches) {
      const ts = b.created_at || '';
      for (const bItem of b.items || []) {
        positionalTimes.push(ts);
        if (bItem.id && ts && !byId.has(bItem.id)) {
          byId.set(bItem.id, ts);
        }
        if (bItem.call_id && ts) {
          const prefix =
            bItem.type === 'function_call_output' ? 'fco:' : 'fc:';
          const key = `${prefix}${bItem.call_id}`;
          if (!byCallKey.has(key)) {
            byCallKey.set(key, ts);
          }
        }
      }
    }

    for (const env of inspector?.events || []) {
      const ts = env.created_at || env.timestamp || '';
      if (!ts) continue;
      for (const evItem of env.event?.items || []) {
        if (evItem.id && !byId.has(evItem.id)) {
          byId.set(evItem.id, ts);
        }
        if (evItem.call_id) {
          const prefix =
            evItem.type === 'function_call_output' ? 'fco:' : 'fc:';
          const key = `${prefix}${evItem.call_id}`;
          if (!byCallKey.has(key)) {
            byCallKey.set(key, ts);
          }
        }
      }
    }

    const sessionChainEntry = (inspectedAgent?.session_chain || []).find(
      (c) => c.working_session_id === inspector?.selected_session_id
    );
    const sessionCreatedAt = sessionChainEntry?.created_at || '';
    const offset = Math.max(0, items.length - positionalTimes.length);

    return items.map((it, idx) => {
      if (it.created_at) return it.created_at;
      if (serverTimestamps[idx]) return serverTimestamps[idx];
      if (it.id && byId.has(it.id)) return byId.get(it.id)!;
      if (it.call_id) {
        const prefix = it.type === 'function_call_output' ? 'fco:' : 'fc:';
        const key = `${prefix}${it.call_id}`;
        if (byCallKey.has(key)) return byCallKey.get(key)!;
      }
      if (idx >= offset && positionalTimes[idx - offset]) {
        return positionalTimes[idx - offset];
      }
      if (idx === 0 && sessionCreatedAt) {
        return sessionCreatedAt;
      }
      return '';
    });
  }, [
    items,
    serverTimestamps,
    localBatches,
    inspector?.events,
    inspectedAgent?.session_chain,
    inspector?.selected_session_id,
  ]);

  const getAlertKey = (env: {
    event_id?: string;
    event_seq?: number;
    created_at?: string;
  }) =>
    String(
      env.event_id ||
        `${inspector?.selected_session_id || 'sess'}-${env.event_seq ?? ''}-${env.created_at ?? ''}`
    );

  const alertsByItemIndex = useMemo(() => {
    const map = new Map<
      number,
      NonNullable<InspectorSnapshot['events']>[number][]
    >();
    const allEvents = inspector?.events || [];
    if (allEvents.length === 0) return map;

    let totalEventItems = 0;
    for (const env of allEvents) {
      const evItems = env.event?.items;
      if (Array.isArray(evItems)) {
        totalEventItems += evItems.length;
      }
    }
    const baseOffset = Math.max(0, items.length - totalEventItems);

    let seenEventItems = 0;
    let lastAnchorId: string | null = null;
    let lastAnchorCallId: string | null = null;

    for (const env of allEvents) {
      const ev = env.event;
      if (!ev) continue;
      const evType = ev.type || ev.kind;

      if (typeof ev.call_id === 'string' && ev.call_id) {
        lastAnchorCallId = ev.call_id;
      }

      if (Array.isArray(ev.items)) {
        for (const rawIt of ev.items) {
          seenEventItems += 1;
          if (rawIt && typeof rawIt === 'object') {
            const it = rawIt as { id?: unknown; call_id?: unknown };
            if (typeof it.id === 'string' && it.id) {
              lastAnchorId = it.id;
            }
            if (typeof it.call_id === 'string' && it.call_id) {
              lastAnchorCallId = it.call_id;
            }
          }
        }
      }

      if (evType === 'activation_interrupted' || evType === 'activation_failed') {
        const alertKey = getAlertKey(env);
        if (dismissedAlertIds.has(alertKey)) {
          continue;
        }

        let targetIdx = -1;
        if (lastAnchorCallId) {
          for (let i = items.length - 1; i >= 0; i--) {
            if (items[i].call_id === lastAnchorCallId) {
              targetIdx = i;
              break;
            }
          }
        }
        if (targetIdx === -1 && lastAnchorId) {
          for (let i = items.length - 1; i >= 0; i--) {
            if (items[i].id === lastAnchorId) {
              targetIdx = i;
              break;
            }
          }
        }
        if (targetIdx === -1 && items.length > 0) {
          targetIdx =
            seenEventItems > 0
              ? Math.min(items.length - 1, Math.max(0, baseOffset + seenEventItems - 1))
              : items.length - 1;
        }

        const list = map.get(targetIdx) || [];
        list.push(env);
        map.set(targetIdx, list);
      }
    }

    return map;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [items, inspector?.events, inspector?.selected_session_id, dismissedAlertIds]);

  const latestFailedOrInterruptedEvent = (() => {
    const allEvents = inspector?.events || [];
    for (let i = allEvents.length - 1; i >= 0; i--) {
      const env = allEvents[i];
      const evType = env.event?.type || env.event?.kind;
      if (
        evType === 'activation_failed' ||
        evType === 'activation_interrupted'
      ) {
        return env;
      }
      if (
        evType === 'activation_completed' ||
        evType === 'activation_started' ||
        evType === 'activation_cancelled'
      ) {
        return null;
      }
    }
    return null;
  })();

  const renderInlineAlertCard = (
    env: NonNullable<InspectorSnapshot['events']>[number],
    fallbackIdx: number
  ) => {
    const t = env.event?.type || env.event?.kind;
    const isInt = t === 'activation_interrupted';
    const detail = String(
      (isInt ? env.event?.reason : env.event?.error) || ''
    );
    const timeStr = env.created_at
      ? new Date(env.created_at).toLocaleString()
      : '';
    const alertKey = getAlertKey(env);

    return (
      <div
        key={`inline-alert-${alertKey}-${fallbackIdx}`}
        className={`rounded-xl border p-2.5 space-y-1 text-[11px] ${
          isInt
            ? 'border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300'
            : 'border-rose-500/40 bg-rose-500/10 text-rose-700 dark:text-rose-300'
        }`}
      >
        <div className="flex items-center justify-between gap-2 font-semibold">
          <span className="flex items-center gap-1.5 min-w-0">
            <ShieldAlert className="w-3.5 h-3.5 shrink-0" />
            <span className="truncate">
              {isInt
                ? '⚠️ 任务中断 (Activation Interrupted)'
                : '❌ 任务报错 (Activation Failed)'}
            </span>
          </span>
          <div className="flex items-center gap-1.5 shrink-0">
            <span className="text-[10px] font-mono-code opacity-80">
              {timeStr}
            </span>
            {onRetryAgent && inspectedAgent && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  dismissInspectorAlert(alertKey);
                  onRetryAgent(inspectedAgent.agent_id);
                }}
                title="直接重试该中断/失败的回合（无需重新输入）"
                className="px-2 py-0.5 rounded-md bg-amber-500 hover:bg-amber-400 text-black font-semibold text-[10px] inline-flex items-center gap-1 cursor-pointer transition-colors"
              >
                <RotateCcw className="w-2.5 h-2.5 stroke-[2.5]" />
                <span>重试</span>
              </button>
            )}
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                dismissInspectorAlert(alertKey);
              }}
              title="关闭并不再展示此通知"
              className="w-5 h-5 rounded-md flex items-center justify-center hover:bg-black/10 dark:hover:bg-white/10 cursor-pointer transition-colors"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
        <div className="font-mono-code text-[10.5px] break-words">
          {detail}
        </div>
      </div>
    );
  };

  useEffect(() => {
    setManualCollapseOverrides({});
  }, [inspectedAgent?.agent_id, inspector?.selected_session_id]);

  useEffect(() => {
    if (logPinnedToBottomRef.current) {
      scrollLogToBottom();
    }
  }, [items.length, inspectorColumnOpen, logPinnedToBottomRef, scrollLogToBottom]);

  useEffect(() => {
    if (rtQueuedCount + pdQueuedCount > 0) {
      setTelemetrySection('queues');
    }
  }, [rtQueuedCount, pdQueuedCount]);

  useEffect(() => {
    const justOpened = flowColumnOpen && !prevFlowOpenRef.current;
    prevFlowOpenRef.current = flowColumnOpen;
    const el = flowScrollRef.current;
    if (!flowColumnOpen || !el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (justOpened || distanceFromBottom <= 40) {
      el.scrollTop = el.scrollHeight;
    }
  }, [flowLogs.length, flowColumnOpen]);

  useEffect(() => {
    if (inspectedAgent) {
      setRoleDraft(inspectedAgent.role_title || '');
      setPromptDraft(inspectedAgent.persona_prompt || '');
      setLockSecsDraft(
        inspectedAgent.room_lock_secs !== null &&
          inspectedAgent.room_lock_secs !== undefined
          ? String(inspectedAgent.room_lock_secs)
          : ''
      );
    }
  }, [
    inspectedAgent?.agent_id,
    inspectedAgent?.role_title,
    inspectedAgent?.persona_prompt,
    inspectedAgent?.room_lock_secs,
  ]);

  const anyCountdownActive =
    workbenchOpen &&
    (workbenchTab === 'inspector' || workbenchTab === 'roster') &&
    (Boolean(inspectedAgent?.is_locked && inspectedAgent?.room_locked_until) ||
      agents.some((a) => Boolean(a.is_locked && a.room_locked_until)));

  useEffect(() => {
    if (!anyCountdownActive) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [anyCountdownActive]);

  useEffect(() => {
    if (inspector?.pending_permissions && inspector.pending_permissions.length > 0) {
      setPermExpanded(true);
    }
  }, [inspector?.pending_permissions?.length]);

  const toggleBlockCollapse = useCallback((id: string, currentlyCollapsed: boolean) => {
    if (typeof window !== 'undefined' && window.getSelection()?.toString()) {
      return;
    }
    setManualCollapseOverrides((prev) => ({
      ...prev,
      [id]: !currentlyCollapsed,
    }));
  }, []);

  const handleToggleRawBlock = useCallback((id: string) => {
    setRawBlockIds((prev) => ({
      ...prev,
      [id]: !prev[id],
    }));
  }, []);

  const handleCopyBlock = useCallback((id: string, text: string) => {
    copyTextToClipboard(text).then((ok) => {
      if (!ok) return;
      setCopiedBlockId(id);
      window.setTimeout(() => {
        setCopiedBlockId((cur) => (cur === id ? null : cur));
      }, 1500);
    });
  }, []);

  const handleSelectCollapseMode = (mode: 'default' | 'collapsed' | 'expanded') => {
    setCollapseMode(mode);
    setManualCollapseOverrides({});
  };

  const renderRosterTokenSummary = (usage?: AgentTokenUsage) => {
    const u = usage || {
      current_context_tokens: 0,
      last_usage: null,
      total_usage: {
        input_tokens: 0,
        output_tokens: 0,
        total_tokens: 0,
        cached_tokens: 0,
        reasoning_tokens: 0,
      },
      turn_count: 0,
    };
    const last = u.last_usage;
    const tot = u.total_usage;
    const tip = last
      ? `最近: 请求 ${last.input_tokens.toLocaleString()} (缓存 ${last.cached_tokens.toLocaleString()}) · 响应 ${last.output_tokens.toLocaleString()} (思考 ${last.reasoning_tokens.toLocaleString()})\n总计: 请求 ${tot.input_tokens.toLocaleString()} (缓存 ${tot.cached_tokens.toLocaleString()}) · 响应 ${tot.output_tokens.toLocaleString()} (思考 ${tot.reasoning_tokens.toLocaleString()})`
      : `总计: ${tot.total_tokens.toLocaleString()}`;
    return (
      <div
        title={tip}
        className="px-2 py-1 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-[10px] text-[var(--text-secondary)] flex items-center justify-between gap-2"
      >
        <span>
          Ctx <strong className="text-[var(--text-primary)]">{formatCompactTokens(u.current_context_tokens)}</strong>
        </span>
        <span className="text-[var(--text-muted)]">·</span>
        <span>
          Tot <strong className="text-[var(--text-primary)]">{formatCompactTokens(tot.total_tokens)}</strong>
        </span>
        <span className="ml-auto text-[var(--text-muted)]">{u.turn_count}轮</span>
      </div>
    );
  };

  const renderStatusDot = (state: RoomAgent['runtime_state'], bgCount = 0) => {
    if (state === 'thinking') {
      return <span className="w-2 h-2 rounded-full bg-blue-500 animate-ping inline-block shrink-0" />;
    }
    if (state === 'waiting_permission') {
      return <span className="w-2 h-2 rounded-full bg-amber-500 animate-pulse inline-block shrink-0" />;
    }
    if (bgCount > 0) {
      return (
        <span
          className="w-2 h-2 rounded-full bg-cyan-500 animate-pulse inline-block shrink-0"
          title={`有 ${bgCount} 个后台进程运行中`}
        />
      );
    }
    return <span className="w-2 h-2 rounded-full bg-emerald-500 inline-block shrink-0" />;
  };

  const roomLastSeq = room?.last_msg_seq || 0;
  const latestFlow = flowLogs.length > 0 ? flowLogs[flowLogs.length - 1] : null;
  const pendingPermCount = agents.filter(
    (a) => a.runtime_state === 'waiting_permission'
  ).length;
  const thinkingCount = agents.filter((a) => a.runtime_state === 'thinking').length;
  const activeExtContrib = workbenchTab.startsWith('ext:')
    ? rightColumnContributions.find((c) => `ext:${c.id}` === workbenchTab) || null
    : null;

  const switcherAgents: RoomAgent[] = useMemo(() => {
    const list: RoomAgent[] = [];
    if (managerAgent) list.push(managerAgent);
    list.push(...agents);
    return list;
  }, [managerAgent, agents]);

  return (
    <aside
      className={`flex flex-col h-full shrink-0 border-l border-[var(--border-subtle)] bg-[var(--bg-main)] transition-all duration-200 ease-out overflow-hidden fixed inset-y-0 right-0 z-40 md:relative md:inset-auto md:z-auto pb-[calc(2rem+env(safe-area-inset-bottom,0px))] md:pb-0 select-text ${
        !workbenchOpen
          ? 'w-0 translate-x-full md:translate-x-0 border-l-0 opacity-0 pointer-events-none'
          : wideMode
          ? 'w-full md:w-[620px] md:max-w-[85vw] translate-x-0 opacity-100 shadow-2xl md:shadow-none'
          : 'w-full sm:w-[440px] md:max-w-[82vw] translate-x-0 opacity-100 shadow-2xl md:shadow-none'
      }`}
    >
      {/* Unified Workbench Header (52px) */}
      <div className="h-[52px] px-2.5 sm:px-3 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2 shrink-0 bg-[var(--bg-main)]">
        <div className="flex items-center gap-0.5 p-0.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)] min-w-0 overflow-x-auto no-scrollbar">
          <button
            type="button"
            onClick={() => onSelectWorkbenchTab('inspector')}
            className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
              workbenchTab === 'inspector'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            {pendingPermCount > 0 ? (
              <span className="px-1 py-0 rounded-full bg-amber-500 text-black text-[9.5px] font-bold animate-pulse">
                ⚠️ {pendingPermCount}
              </span>
            ) : thinkingCount > 0 ? (
              <span className="w-1.5 h-1.5 rounded-full bg-blue-500 animate-ping shrink-0" />
            ) : (
              <Microscope className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
            )}
            <span>透视</span>
          </button>

          <button
            type="button"
            onClick={() => onSelectWorkbenchTab('roster')}
            className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
              workbenchTab === 'roster'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            <Users className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
            <span>成员</span>
            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
              {agents.length}
            </span>
          </button>

          <button
            type="button"
            onClick={() => onSelectWorkbenchTab('flow')}
            className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
              workbenchTab === 'flow'
                ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
            }`}
          >
            <Compass className="w-3.5 h-3.5 text-violet-500 shrink-0" />
            <span>轨迹</span>
            <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
              {flowLogs.length}
            </span>
          </button>

          {rightColumnContributions.map((contrib) => {
            const tabId = `ext:${contrib.id}`;
            return (
              <button
                key={contrib.id}
                type="button"
                onClick={() => onSelectWorkbenchTab(tabId)}
                className={`px-2.5 py-1 rounded-[9px] text-[11.5px] font-medium flex items-center gap-1 cursor-pointer whitespace-nowrap transition-all ${
                  workbenchTab === tabId
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {contrib.icon === 'Globe' ? (
                  <Globe className="w-3.5 h-3.5 text-sky-500 shrink-0" />
                ) : (
                  <FolderOpen className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                )}
                <span>{contrib.title}</span>
              </button>
            );
          })}
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <button
            type="button"
            onClick={() => setWideMode(!wideMode)}
            className="hidden md:flex w-7 h-7 rounded-lg items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
            title={wideMode ? '切换标准工作台宽度' : '加宽右侧工作台'}
          >
            {wideMode ? (
              <Minimize2 className="w-3.5 h-3.5" />
            ) : (
              <Maximize2 className="w-3.5 h-3.5" />
            )}
          </button>
          <button
            type="button"
            onClick={onCloseWorkbench}
            className="w-7 h-7 rounded-lg flex items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
            title="收起右侧工作台"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* =====================================================================
          TAB 1: 透视 (Agent Session Inspector)
          ===================================================================== */}
      {workbenchTab === 'inspector' && (
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden">
          {/* Inline Agent Switcher Strip */}
          {switcherAgents.length > 0 && (
            <div className="px-3 py-1.5 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] flex items-center gap-1.5 overflow-x-auto no-scrollbar shrink-0">
              {switcherAgents.map((ag) => {
                const isActive = inspectedAgent?.agent_id === ag.agent_id;
                const isMgr = isManagerAgent(ag);
                const dispName = getAgentDisplayName(ag);
                return (
                  <button
                    key={ag.agent_id}
                    type="button"
                    onClick={() => onSelectAgent(ag.agent_id)}
                    className={`px-2 py-1 rounded-lg text-[11px] font-medium flex items-center gap-1.5 shrink-0 cursor-pointer border transition-colors ${
                      isActive
                        ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                        : 'bg-transparent border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    {renderStatusDot(ag.runtime_state, ag.running_background_process_count || 0)}
                    <span>{isMgr ? '🎩' : ag.avatar}</span>
                    <span>@{dispName}</span>
                    {ag.runtime_state === 'waiting_permission' && (
                      <span className="w-1.5 h-1.5 rounded-full bg-amber-500 animate-pulse" />
                    )}
                  </button>
                );
              })}
            </div>
          )}

          {!inspectedAgent ? (
            <div className="flex-1 flex items-center justify-center p-6 text-center text-xs text-[var(--text-muted)]">
              请在上方切换成员，或在「成员」标签页 / 聊天消息中选择 Agent 查看其底层 Session
            </div>
          ) : (
            <div className="flex-1 flex flex-col min-h-0 overflow-hidden">
              {/* Active Agent Sub-Header & Quick Actions */}
              <div className="px-3.5 py-2 border-b border-[var(--border-subtle)] bg-[var(--bg-main)] flex items-center justify-between gap-2 shrink-0">
                <div className="flex items-center gap-1.5 min-w-0 overflow-hidden">
                  {renderStatusDot(
                    inspectedAgent.runtime_state,
                    inspectedAgent.running_background_process_count || 0
                  )}
                  <span className="text-sm shrink-0">
                    {isManagerAgent(inspectedAgent) ? '🎩' : inspectedAgent.avatar}
                  </span>
                  <span className="font-semibold text-[13px] text-[var(--text-primary)] shrink-0">
                    @{getAgentDisplayName(inspectedAgent)}
                  </span>
                  <span
                    className="text-[10.5px] text-[var(--text-muted)] font-mono-code truncate min-w-0"
                    title={inspector?.selected_session_id || ''}
                  >
                    {inspector?.selected_session_id}
                  </span>
                </div>

                <div className="flex items-center gap-1 shrink-0">
                  {inspectedAgent.active_activation_id && (
                    <button
                      onClick={() => onCancelAgent(inspectedAgent.agent_id)}
                      className="px-2 py-1 rounded-lg text-[11px] font-medium bg-red-500/15 text-red-600 dark:text-red-400 hover:bg-red-500 hover:text-white flex items-center gap-1 cursor-pointer transition-colors"
                      title="紧急中止当前 Agent 执行回合"
                    >
                      <OctagonX className="w-3 h-3" />
                      <span>中止</span>
                    </button>
                  )}
                  {!inspectedAgent.active_activation_id &&
                    onRetryAgent &&
                    latestFailedOrInterruptedEvent && (
                      <button
                        type="button"
                        onClick={() => {
                          dismissInspectorAlert(getAlertKey(latestFailedOrInterruptedEvent));
                          onRetryAgent(inspectedAgent.agent_id);
                        }}
                        className="px-2 py-1 rounded-lg text-[11px] font-semibold bg-amber-500 hover:bg-amber-400 text-black flex items-center gap-1 cursor-pointer transition-colors"
                        title="直接重试最近中断或报错的执行回合"
                      >
                        <RotateCcw className="w-3 h-3 stroke-[2.5]" />
                        <span>继续重试</span>
                      </button>
                    )}

                  <button
                    onClick={() => setConfigDrawerOpen(!configDrawerOpen)}
                    className={`h-7 px-2.5 rounded-lg text-[11px] font-medium flex items-center gap-1 border cursor-pointer transition-colors ${
                      configDrawerOpen
                        ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)] border-transparent'
                        : 'bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] border-[var(--border-subtle)]'
                    }`}
                    title="展开/折叠 Agent 模型配置、System Prompt、权限与血缘"
                  >
                    <SlidersHorizontal className="w-3 h-3" />
                    <span>透视配置</span>
                    {configDrawerOpen ? (
                      <ChevronUp className="w-3 h-3" />
                    ) : (
                      <ChevronDown className="w-3 h-3" />
                    )}
                  </button>
                </div>
              </div>

              {/* Active Room / Lock Status & Multi-Room Strip (Standard Agents) */}
              {!isManagerAgent(inspectedAgent) && (() => {
                const activeBgCount = inspectedAgent.running_background_process_count || 0;
                const hasActiveActivation =
                  inspectedAgent.runtime_state !== 'idle' ||
                  Boolean(inspectedAgent.active_activation_id);
                const hasActiveWork = hasActiveActivation || activeBgCount > 0;
                const lockCountdown = !hasActiveWork
                  ? formatLockCountdown(inspectedAgent.room_locked_until, nowMs)
                  : null;
                return (
                <div className="px-3.5 py-1.5 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)]/70 flex flex-wrap items-center justify-between gap-1.5 text-[10.5px] shrink-0">
                  <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                    {inspectedAgent.is_locked ? (
                      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-amber-500/12 border border-amber-500/30 text-amber-700 dark:text-amber-300 font-medium">
                        <Lock className="w-3 h-3 shrink-0" />
                        <span className="truncate max-w-[180px]">
                          锁定「{inspectedAgent.active_room_name || inspectedAgent.active_room_id}」
                        </span>
                        {hasActiveActivation && (
                          <span className="font-mono-code">· 执行中</span>
                        )}
                        {activeBgCount > 0 && (
                          <span className="font-mono-code">· 后台({activeBgCount})</span>
                        )}
                        {lockCountdown && (
                          <span className="font-mono-code">
                            · {lockCountdown}
                          </span>
                        )}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-emerald-500/12 border border-emerald-500/30 text-emerald-700 dark:text-emerald-300 font-medium">
                        <span>🕊️ Free</span>
                        {inspectedAgent.active_room_name && (
                          <span className="text-[var(--text-muted)] font-normal">
                            · 当前位于「{inspectedAgent.active_room_name}」
                          </span>
                        )}
                      </span>
                    )}

                    {inspectedAgent.active_room_id &&
                      inspectedAgent.active_room_id !== room?.room_id &&
                      onSelectRoom && (
                        <button
                          type="button"
                          onClick={() => onSelectRoom(inspectedAgent.active_room_id!)}
                          className="px-2 py-0.5 rounded-md bg-blue-500/12 hover:bg-blue-500/20 text-blue-600 dark:text-blue-300 font-medium cursor-pointer"
                          title="在左侧主聊天区切换到该智能体当前所在房间"
                        >
                          跳转当前房间 →
                        </button>
                      )}
                  </div>

                  {inspectedAgent.is_locked && !hasActiveWork && onReleaseAgentLock ? (
                    <button
                      type="button"
                      onClick={() => onReleaseAgentLock(inspectedAgent.agent_id)}
                      className="px-2 py-0.5 rounded-md bg-amber-500/15 hover:bg-amber-500/25 border border-amber-500/35 text-amber-700 dark:text-amber-300 font-medium inline-flex items-center gap-1 cursor-pointer shrink-0"
                      title="手动解除房间锁定，立即转为 Free 状态按优先级接取待办"
                    >
                      <Unlock className="w-3 h-3" />
                      <span>释放锁定</span>
                    </button>
                  ) : inspectedAgent.is_locked && hasActiveWork ? (
                    <span
                      className="px-2 py-0.5 rounded-md bg-blue-500/12 border border-blue-500/25 text-blue-600 dark:text-blue-300 font-medium shrink-0"
                      title="当前仍有活跃回合或后台进程，全部完成后才开始计算空闲锁定时间"
                    >
                      {activeBgCount > 0 && !hasActiveActivation
                        ? `⚙️ 后台任务 (${activeBgCount})`
                        : '⚡ 任务执行中'}
                    </span>
                  ) : (
                    !inspectedAgent.is_locked &&
                    onCreatePrivateRoom && (
                      <button
                        type="button"
                        disabled={
                          hasActiveWork ||
                          creatingPrivateRoomAgentId === inspectedAgent.agent_id
                        }
                        onClick={() => onCreatePrivateRoom(inspectedAgent.agent_id)}
                        className="px-2 py-0.5 rounded-md bg-violet-500/12 hover:bg-violet-500/22 border border-violet-500/30 text-violet-700 dark:text-violet-300 font-medium inline-flex items-center gap-1 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed shrink-0 transition-colors"
                        title={
                          hasActiveWork
                            ? '该智能体当前仍有运行中任务或后台进程，请等待空闲后再建私聊房'
                            : '一键创建只有你和该 Free 智能体的 1v1 私聊房间'
                        }
                      >
                        <MessageSquarePlus className="w-3 h-3" />
                        <span>
                          {creatingPrivateRoomAgentId === inspectedAgent.agent_id
                            ? '创建私聊中...'
                            : '私聊建房'}
                        </span>
                      </button>
                    )
                  )}
                </div>
                );
              })()}

              {/* Collapsible Config Drawer */}
              {configDrawerOpen && (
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
                      onClick={() => setConfigDrawerOpen(false)}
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

                  {/* Config Tab 3: Permissions */}
                  {activeConfigTab === 'permissions' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2.5">
                      {(() => {
                        const summary = inspector?.permission_summary;
                        const allRules = summary?.rules || [];
                        const defaults = summary?.defaults || {};
                        const categories = [
                          { key: 'file_read', label: '📖 文件读取 (file_read)' },
                          { key: 'file_write', label: '✏️ 文件写入 (file_write · 自动含读)' },
                          {
                            key: 'command_work_dir',
                            label: '💻 命令目录与可执行程序 (command_work_dir)',
                          },
                          { key: 'http_hosts', label: '🌐 网络访问域名 (http_hosts)' },
                        ];

                        const getScopeBadgeClass = (scope: string) => {
                          switch (scope) {
                            case 'session_grant':
                              return 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-300 border-emerald-500/30';
                            case 'workspace_grant':
                              return 'bg-blue-500/15 text-blue-600 dark:text-blue-300 border-blue-500/30';
                            case 'node_grant':
                              return 'bg-amber-500/15 text-amber-600 dark:text-amber-300 border-amber-500/30';
                            case 'activation_grant':
                              return 'bg-cyan-500/15 text-cyan-600 dark:text-cyan-300 border-cyan-500/30';
                            case 'activation_expired':
                              return 'bg-amber-500/10 text-amber-600 dark:text-amber-400 border-amber-500/25';
                            case 'node_base':
                              return 'bg-violet-500/15 text-violet-600 dark:text-violet-300 border-violet-500/30';
                            default:
                              return 'bg-[var(--bg-surface)] text-[var(--text-muted)] border-[var(--border-subtle)]';
                          }
                        };

                        return (
                          <>
                            <div className="flex flex-wrap items-center justify-between gap-1.5 text-[10.5px] text-[var(--text-secondary)] pb-1 border-b border-[var(--border-subtle)]">
                              <span className="truncate">
                                节点:{' '}
                                <code className="font-mono-code text-[var(--text-primary)]">
                                  {summary?.node_id || 'Floating'}
                                </code>
                                {summary?.workspace_path ? (
                                  <>
                                    {' · '}工作区:{' '}
                                    <code className="font-mono-code text-[var(--text-primary)]">
                                      {summary.workspace_path}
                                    </code>
                                  </>
                                ) : null}
                              </span>
                              <span className="text-[10px] text-[var(--text-muted)]">
                                非默认动态授权可点击右侧 × 实时移除
                              </span>
                            </div>

                            <div className="space-y-2 max-h-56 overflow-y-auto pr-0.5">
                              {categories.map((cat) => {
                                const catRules = allRules.filter(
                                  (r) => r.category === cat.key
                                );
                                const defDecision = defaults[cat.key] || 'ask';
                                return (
                                  <div
                                    key={cat.key}
                                    className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-sidebar)] p-2 space-y-1.5"
                                  >
                                    <div className="flex items-center justify-between gap-2">
                                      <span className="text-[11px] font-semibold text-[var(--text-primary)]">
                                        {cat.label}
                                      </span>
                                      <span className="px-1.5 py-0.5 rounded bg-[var(--bg-surface)] border border-[var(--border-subtle)] text-[9.5px] font-mono-code text-[var(--text-muted)]">
                                        默认策略: {defDecision}
                                      </span>
                                    </div>

                                    {catRules.length === 0 ? (
                                      <div className="text-[10.5px] text-[var(--text-muted)] italic py-0.5">
                                        暂无额外白名单规则（访问时按默认策略 {defDecision} 处理）
                                      </div>
                                    ) : (
                                      <div className="space-y-1">
                                        {catRules.map((r, rIdx) => (
                                          <div
                                            key={`${r.category}-${r.scope}-${r.list_kind}-${r.rule}-${rIdx}`}
                                            className="flex flex-wrap items-center justify-between gap-1.5 px-2 py-1 rounded-md bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[10.5px]"
                                          >
                                            <div className="flex items-center gap-1.5 min-w-0 flex-1">
                                              <span
                                                className={`px-1 py-0 rounded text-[9.5px] font-mono-code shrink-0 ${
                                                  r.list_kind === 'deny'
                                                    ? 'bg-rose-500/15 text-rose-500'
                                                    : 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                                                }`}
                                              >
                                                {r.list_kind === 'deny'
                                                  ? 'DENY'
                                                  : 'ALLOW'}
                                              </span>
                                              <code
                                                className="font-mono-code text-[var(--text-primary)] truncate"
                                                title={r.rule}
                                              >
                                                {r.rule}
                                              </code>
                                            </div>

                                            <div className="flex items-center gap-1 shrink-0">
                                              <span
                                                className={`px-1.5 py-0.5 rounded border text-[9.5px] ${getScopeBadgeClass(
                                                  r.scope
                                                )}`}
                                              >
                                                {r.scope_label}
                                              </span>
                                              {r.can_delete && onRevokePermissionRule ? (
                                                <button
                                                  type="button"
                                                  onClick={() =>
                                                    onRevokePermissionRule(
                                                      inspectedAgent.agent_id,
                                                      r,
                                                      inspector?.selected_session_id
                                                    )
                                                  }
                                                  title={`实时删除此非默认权限: ${r.rule}`}
                                                  className="w-5 h-5 rounded flex items-center justify-center text-rose-500 hover:bg-rose-500/15 cursor-pointer transition-colors"
                                                >
                                                  <X className="w-3.5 h-3.5" />
                                                </button>
                                              ) : (
                                                <span
                                                  title="系统内置、daemon.toml 基础配置或当前运行中的单轮临时权限"
                                                  className="w-5 h-5 flex items-center justify-center text-[var(--text-muted)] opacity-50"
                                                >
                                                  <Lock className="w-3 h-3" />
                                                </span>
                                              )}
                                            </div>
                                          </div>
                                        ))}
                                      </div>
                                    )}
                                  </div>
                                );
                              })}
                            </div>
                          </>
                        );
                      })()}
                    </div>
                  )}

                  {/* Config Tab 4: Scheduled Tasks */}
                  {activeConfigTab === 'schedules' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-semibold text-[11.5px] text-[var(--text-primary)]">
                          ⏰ @{inspectedAgent.name} 的自治定时任务
                        </span>
                        <span className="text-[10px] text-[var(--text-muted)]">
                          可直接在对话中让 Agent 调用 chatroom_schedule 创建/修改
                        </span>
                      </div>

                      {(inspector?.schedules || []).length === 0 ? (
                        <div className="py-4 px-3 text-center rounded-lg border border-dashed border-[var(--border-subtle)] text-[11px] text-[var(--text-muted)]">
                          当前 Agent 暂无定时任务。你可以在群聊中对 @{inspectedAgent.name}{' '}
                          说「每天早上 9 点帮我查看某条消息」让其自动创建。
                        </div>
                      ) : (
                        <div className="space-y-1.5 max-h-60 overflow-y-auto pr-0.5">
                          {(inspector?.schedules || []).map((sched) => (
                            <div
                              key={sched.schedule_id}
                              className={`rounded-lg border p-2 space-y-1.5 text-[11px] ${
                                sched.enabled
                                  ? 'border-[var(--border-subtle)] bg-[var(--bg-sidebar)]'
                                  : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] opacity-70'
                              }`}
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0">
                                  <span
                                    className={`px-1.5 py-0.5 rounded text-[9.5px] font-medium shrink-0 ${
                                      sched.enabled
                                        ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                                        : 'bg-zinc-500/15 text-zinc-500'
                                    }`}
                                  >
                                    {sched.enabled ? '启用中' : '已暂停'}
                                  </span>
                                  <span className="font-semibold text-[var(--text-primary)] truncate">
                                    {sched.title}
                                  </span>
                                </div>
                                <div className="flex items-center gap-1 shrink-0">
                                  {onRunScheduleNow && (
                                    <button
                                      type="button"
                                      onClick={() =>
                                        onRunScheduleNow(
                                          inspectedAgent.agent_id,
                                          sched.schedule_id
                                        )
                                      }
                                      className="px-1.5 py-0.5 rounded bg-blue-500/15 hover:bg-blue-500/25 text-blue-600 dark:text-blue-300 text-[10px] font-medium cursor-pointer"
                                      title="立即唤醒 Agent 执行一次该定时任务"
                                    >
                                      ▶ 立即执行
                                    </button>
                                  )}
                                  {onToggleSchedule && (
                                    <button
                                      type="button"
                                      onClick={() =>
                                        onToggleSchedule(
                                          inspectedAgent.agent_id,
                                          sched.schedule_id,
                                          !sched.enabled
                                        )
                                      }
                                      className="px-1.5 py-0.5 rounded bg-[var(--bg-main)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] text-[10px] cursor-pointer"
                                    >
                                      {sched.enabled ? '暂停' : '恢复'}
                                    </button>
                                  )}
                                  {onDeleteSchedule && (
                                    <button
                                      type="button"
                                      onClick={() =>
                                        onDeleteSchedule(
                                          inspectedAgent.agent_id,
                                          sched.schedule_id
                                        )
                                      }
                                      className="px-1.5 py-0.5 rounded text-rose-500 hover:bg-rose-500/15 text-[10px] cursor-pointer"
                                      title="删除该定时任务"
                                    >
                                      删除
                                    </button>
                                  )}
                                </div>
                              </div>

                              <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[10px] font-mono-code text-[var(--text-muted)]">
                                <span>规则: {sched.schedule_summary}</span>
                                {onUpdateScheduleDeliveryMode ? (
                                  <button
                                    type="button"
                                    onClick={() =>
                                      onUpdateScheduleDeliveryMode(
                                        inspectedAgent.agent_id,
                                        sched.schedule_id,
                                        sched.delivery_mode === 'realtime'
                                          ? 'pending'
                                          : 'realtime'
                                      )
                                    }
                                    title="点击切换触发时的队列投递策略：阻塞排队 (pending) / 实时插队 (realtime)"
                                    className={`px-1.5 py-0 rounded border text-[9.5px] font-sans cursor-pointer transition-colors ${
                                      sched.delivery_mode === 'realtime'
                                        ? 'bg-amber-500/15 text-amber-600 dark:text-amber-300 border-amber-500/35 hover:bg-amber-500/25'
                                        : 'bg-blue-500/12 text-blue-600 dark:text-blue-300 border-blue-500/30 hover:bg-blue-500/20'
                                    }`}
                                  >
                                    {sched.delivery_mode === 'realtime'
                                      ? '⚡ 实时插队'
                                      : '⏳ 阻塞排队'}
                                  </button>
                                ) : (
                                  <span>
                                    投递:{' '}
                                    {sched.delivery_mode === 'realtime'
                                      ? '⚡ 实时插队'
                                      : '⏳ 阻塞排队'}
                                  </span>
                                )}
                                <span>已执行: {sched.run_count}次</span>
                                {sched.next_run_at && sched.enabled && (
                                  <span className="text-cyan-600 dark:text-cyan-400">
                                    下次: {new Date(sched.next_run_at).toLocaleString()}
                                  </span>
                                )}
                                {sched.last_run_at && (
                                  <span>
                                    上次: {new Date(sched.last_run_at).toLocaleString()}
                                  </span>
                                )}
                              </div>

                              <div className="px-2 py-1 rounded bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[10.5px] text-[var(--text-secondary)] whitespace-pre-wrap break-words font-mono-code">
                                {sched.task_prompt}
                              </div>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}

                  {/* Config Tab 5: Session Compaction Lineage */}
                  {activeConfigTab === 'lineage' && (
                    <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-2">
                      <div className="flex items-center gap-1.5 overflow-x-auto pb-0.5">
                        {(inspectedAgent.session_chain || []).map((entry, idx) => {
                          const isCompactSel =
                            inspector?.selected_session_id === entry.compaction_session_id;
                          const isWorkSel =
                            inspector?.selected_session_id === entry.working_session_id;
                          const isLatest =
                            entry.working_session_id === inspectedAgent.active_session_id;

                          return (
                            <React.Fragment key={entry.generation}>
                              {idx > 0 && (
                                <span className="text-[10px] text-[var(--text-muted)]">
                                  ➔
                                </span>
                              )}
                              {entry.compaction_session_id && (
                                <>
                                  <button
                                    onClick={() =>
                                      onSelectAgent(
                                        inspectedAgent.agent_id,
                                        entry.compaction_session_id!
                                      )
                                    }
                                    className={`px-2 py-0.5 rounded-md text-[11px] font-medium shrink-0 cursor-pointer ${
                                      isCompactSel
                                        ? 'bg-amber-500 text-black'
                                        : 'bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                                    }`}
                                  >
                                    📦 Compact #{entry.generation}
                                  </button>
                                  <span className="text-[10px] text-[var(--text-muted)]">
                                    ➔
                                  </span>
                                </>
                              )}
                              <button
                                onClick={() =>
                                  onSelectAgent(
                                    inspectedAgent.agent_id,
                                    entry.working_session_id
                                  )
                                }
                                title={
                                  entry.room_name
                                    ? `房间: ${entry.room_name} (${entry.transition_reason || 'init'})`
                                    : undefined
                                }
                                className={`px-2 py-0.5 rounded-md text-[11px] font-medium shrink-0 cursor-pointer ${
                                  isWorkSel
                                    ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                                    : 'bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                                }`}
                              >
                                Gen {entry.generation}
                                {entry.room_name ? ` · ${entry.room_name}` : ''}
                                {isLatest ? ' (当前)' : ''}
                              </button>
                            </React.Fragment>
                          );
                        })}
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)] flex items-center gap-1">
                        <Lock className="w-3 h-3 shrink-0" />
                        <span>只读透视模式：禁止在此处私聊，一切对话请在左侧聊天室进行。</span>
                      </div>
                    </div>
                  )}
                </div>
              )}

              {/* High-Priority 5-Level Permission Approval Box */}
              {inspector?.pending_permissions &&
                inspector.pending_permissions.length > 0 && (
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
                )}

              {/* Compact Interactive Telemetry Strip (Token / Queues / Background Processes) */}
              {(() => {
                const u = inspectedAgent.token_usage || {
                  current_context_tokens: 0,
                  last_usage: null,
                  total_usage: {
                    input_tokens: 0,
                    output_tokens: 0,
                    total_tokens: 0,
                    cached_tokens: 0,
                    reasoning_tokens: 0,
                  },
                  turn_count: 0,
                };
                const last = u.last_usage;
                const tot = u.total_usage;
                const filteredQueueEntries =
                  queueTab === 'realtime'
                    ? realtimeQueue
                    : queueTab === 'pending'
                    ? pendingQueue
                    : [...realtimeQueue, ...pendingQueue].sort(
                        (a, b) => a.id - b.id
                      );
                const totalQueued = rtQueuedCount + pdQueuedCount;

                return (
                  <div className="border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] shrink-0 text-[11px]">
                    {/* 1-Line Collapsible Summary Chips */}
                    <div className="px-3 py-1.5 flex items-center flex-wrap gap-1.5">
                      <button
                        type="button"
                        onClick={() =>
                          setTelemetrySection((prev) =>
                            prev === 'tokens' ? null : 'tokens'
                          )
                        }
                        className={`px-2 py-1 rounded-lg border text-[10.5px] font-mono-code flex items-center gap-1 shrink-0 cursor-pointer transition-colors ${
                          telemetrySection === 'tokens'
                            ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                            : 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                        title={`当前上下文 ${formatCompactTokens(u.current_context_tokens)} · ${u.turn_count}轮 · 累计总计 ${formatCompactTokens(tot.total_tokens)}（点击展开 Token 明细）`}
                      >
                        <Layers className="w-3 h-3 text-emerald-500 shrink-0" />
                        <span>
                          Ctx{' '}
                          <strong className="text-emerald-600 dark:text-emerald-400">
                            {formatCompactTokens(u.current_context_tokens)}
                          </strong>
                          {' · '}
                          {u.turn_count}轮
                        </span>
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          setTelemetrySection((prev) =>
                            prev === 'queues' ? null : 'queues'
                          )
                        }
                        className={`px-2 py-1 rounded-lg border text-[10.5px] flex items-center gap-1 shrink-0 cursor-pointer transition-colors ${
                          telemetrySection === 'queues'
                            ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                            : totalQueued > 0
                            ? 'bg-amber-500/12 border-amber-500/40 text-amber-700 dark:text-amber-300 animate-pulse'
                            : 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                        title={`实时排队 ${rtQueuedCount} · 阻塞排队 ${pdQueuedCount}（点击展开底层 ragent-base 队列）`}
                      >
                        {rtQueuedCount > 0 ? (
                          <Zap className="w-3 h-3 text-amber-500 shrink-0" />
                        ) : (
                          <Clock className="w-3 h-3 text-blue-500 shrink-0" />
                        )}
                        <span>
                          {totalQueued > 0
                            ? `队列 ${totalQueued} (实${rtQueuedCount}·阻${pdQueuedCount})`
                            : '队列 0'}
                        </span>
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          setTelemetrySection((prev) =>
                            prev === 'processes' ? null : 'processes'
                          )
                        }
                        className={`px-2 py-1 rounded-lg border text-[10.5px] flex items-center gap-1 shrink-0 cursor-pointer transition-colors ${
                          telemetrySection === 'processes'
                            ? 'bg-[var(--bg-main)] border-[var(--border-default)] text-[var(--text-primary)] shadow-2xs'
                            : runningBgCount > 0
                            ? 'bg-emerald-500/12 border-emerald-500/40 text-emerald-700 dark:text-emerald-300'
                            : 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                        title="点击展开/收起当前会话后台进程列表 (ProcessManager)"
                      >
                        <Terminal
                          className={`w-3 h-3 shrink-0 ${
                            runningBgCount > 0
                              ? 'text-emerald-500 animate-pulse'
                              : 'text-[var(--text-muted)]'
                          }`}
                        />
                        <span>
                          {runningBgCount > 0 ? `进程 ${runningBgCount} 运行` : '进程 0'}
                        </span>
                      </button>
                    </div>

                    {/* Expanded Telemetry Detail: Tokens */}
                    {telemetrySection === 'tokens' && (
                      <div className="px-3 pb-2.5">
                        <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] font-mono-code space-y-1 text-[10.5px]">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <span className="text-[var(--text-secondary)]">
                              当前上下文 Token:{' '}
                              <strong className="text-emerald-600 dark:text-emerald-400 text-[11.5px]">
                                {(u.current_context_tokens || 0).toLocaleString()}
                              </strong>
                            </span>
                            <span className="text-[var(--text-muted)]">
                              已完成调用:{' '}
                              <strong className="text-[var(--text-primary)]">
                                {u.turn_count}
                              </strong>{' '}
                              轮 · 累计总计:{' '}
                              <strong className="text-[var(--text-primary)]">
                                {(tot.total_tokens || 0).toLocaleString()}
                              </strong>
                            </span>
                          </div>

                          <div className="grid grid-cols-1 gap-0.5 pt-1 border-t border-[var(--border-subtle)] text-[10px]">
                            <div className="flex flex-wrap items-center justify-between gap-1">
                              <span className="text-[var(--text-muted)]">最近单次:</span>
                              {last ? (
                                <span className="text-[var(--text-secondary)]">
                                  请求{' '}
                                  <strong className="text-[var(--text-primary)]">
                                    {last.input_tokens.toLocaleString()}
                                  </strong>
                                  <span className="text-cyan-600 dark:text-cyan-400">
                                    {' '}
                                    (缓存 {last.cached_tokens.toLocaleString()})
                                  </span>
                                  {' · '}响应{' '}
                                  <strong className="text-[var(--text-primary)]">
                                    {last.output_tokens.toLocaleString()}
                                  </strong>
                                  <span className="text-violet-600 dark:text-violet-400">
                                    {' '}
                                    (思考 {last.reasoning_tokens.toLocaleString()})
                                  </span>
                                  {' · '}合{' '}
                                  <strong className="text-[var(--text-primary)]">
                                    {last.total_tokens.toLocaleString()}
                                  </strong>
                                </span>
                              ) : (
                                <span className="text-[var(--text-muted)]">暂无记录</span>
                              )}
                            </div>

                            <div className="flex flex-wrap items-center justify-between gap-1">
                              <span className="text-[var(--text-muted)]">累计总计:</span>
                              <span className="text-[var(--text-secondary)]">
                                请求{' '}
                                <strong className="text-[var(--text-primary)]">
                                  {tot.input_tokens.toLocaleString()}
                                </strong>
                                <span className="text-cyan-600 dark:text-cyan-400">
                                  {' '}
                                  (缓存 {tot.cached_tokens.toLocaleString()})
                                </span>
                                {' · '}响应{' '}
                                <strong className="text-[var(--text-primary)]">
                                  {tot.output_tokens.toLocaleString()}
                                </strong>
                                <span className="text-violet-600 dark:text-violet-400">
                                  {' '}
                                  (思考 {tot.reasoning_tokens.toLocaleString()})
                                </span>
                                {' · '}总{' '}
                                <strong className="text-[var(--text-primary)]">
                                  {tot.total_tokens.toLocaleString()}
                                </strong>
                              </span>
                            </div>
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Expanded Telemetry Detail: ragent-base Queues */}
                    {telemetrySection === 'queues' && (
                      <div className="px-3 pb-2.5">
                        <div className="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] overflow-hidden">
                          <div className="px-2.5 py-1.5 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2">
                            <span className="font-semibold text-[var(--text-primary)] text-[11px]">
                              底层会话队列 (ragent-base)
                            </span>
                            <div className="flex items-center gap-1">
                              {(
                                [
                                  { key: 'all', label: `全部 (${totalQueued})` },
                                  { key: 'realtime', label: `实时 (${rtQueuedCount})` },
                                  { key: 'pending', label: `阻塞 (${pdQueuedCount})` },
                                ] as const
                              ).map((t) => (
                                <button
                                  key={t.key}
                                  type="button"
                                  onClick={() => setQueueTab(t.key)}
                                  className={`px-1.5 py-0.5 rounded text-[10px] cursor-pointer ${
                                    queueTab === t.key
                                      ? 'bg-[var(--bg-active)] text-[var(--text-primary)] font-semibold'
                                      : 'text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                                  }`}
                                >
                                  {t.label}
                                </button>
                              ))}
                            </div>
                          </div>

                          <div className="px-2.5 py-2 max-h-[160px] overflow-y-auto space-y-1">
                            {filteredQueueEntries.length === 0 ? (
                              <div className="py-2 text-center text-[10.5px] text-[var(--text-muted)]">
                                当前底层
                                {queueTab === 'realtime'
                                  ? '实时'
                                  : queueTab === 'pending'
                                  ? '阻塞'
                                  : ''}
                                队列为空
                              </div>
                            ) : (
                              filteredQueueEntries.map((entry) => {
                                const disabledSpeak =
                                  entry.tool_policy?.disabled_tools?.includes(
                                    'chatroom_speak'
                                  );
                                const enabledSpeak =
                                  entry.tool_policy?.enabled_tools?.includes(
                                    'chatroom_speak'
                                  );
                                const tsShort = entry.created_at
                                  ? new Date(entry.created_at).toLocaleTimeString([], {
                                      hour12: false,
                                      hour: '2-digit',
                                      minute: '2-digit',
                                      second: '2-digit',
                                    })
                                  : '';
                                return (
                                  <div
                                    key={`${entry.queue_kind}-${entry.id}`}
                                    className={`p-1.5 rounded-lg border text-[10.5px] space-y-0.5 ${
                                      entry.queue_kind === 'realtime'
                                        ? 'bg-amber-500/10 border-amber-500/40'
                                        : 'bg-blue-500/8 border-blue-500/35'
                                    }`}
                                  >
                                    <div className="flex items-center justify-between gap-1.5">
                                      <div className="flex items-center gap-1 min-w-0 flex-wrap">
                                        <span className="font-mono-code font-semibold text-[var(--text-muted)] text-[9.5px]">
                                          Q#{entry.id}
                                        </span>
                                        {entry.msg_seqs.length > 0 && (
                                          <span className="font-mono-code font-semibold text-[var(--text-primary)]">
                                            {entry.msg_seqs.map((s) => `#${s}`).join(',')}
                                          </span>
                                        )}
                                        <span className="font-medium text-[var(--text-secondary)] truncate">
                                          {entry.sender_label}
                                        </span>
                                        {entry.queue_kind === 'realtime' ? (
                                          <span className="inline-flex items-center gap-0.5 px-1 py-0.1 rounded bg-amber-500/15 text-amber-600 dark:text-amber-400 text-[9.5px] font-medium">
                                            <Zap className="w-2.5 h-2.5" />
                                            实时
                                          </span>
                                        ) : (
                                          <span className="inline-flex items-center gap-0.5 px-1 py-0.1 rounded bg-blue-500/15 text-blue-600 dark:text-blue-300 text-[9.5px] font-medium">
                                            <Clock className="w-2.5 h-2.5" />
                                            阻塞
                                          </span>
                                        )}
                                        {disabledSpeak && (
                                          <span className="px-1 py-0 rounded bg-zinc-500/15 text-zinc-600 dark:text-zinc-300 text-[9.5px]">
                                            🔇 禁言只读
                                          </span>
                                        )}
                                        {enabledSpeak && !disabledSpeak && (
                                          <span className="px-1 py-0 rounded bg-emerald-500/15 text-emerald-600 dark:text-emerald-300 text-[9.5px]">
                                            🔊 允许发言
                                          </span>
                                        )}
                                        {tsShort && (
                                          <span className="font-mono-code text-[9.5px] text-[var(--text-muted)]">
                                            {tsShort}
                                          </span>
                                        )}
                                      </div>

                                      <div className="flex items-center gap-1 shrink-0">
                                        <span
                                          className={`inline-flex items-center gap-1 px-1.5 py-0.2 rounded-full text-[9.5px] font-semibold ${
                                            entry.queue_kind === 'realtime'
                                              ? 'bg-amber-500 text-black'
                                              : 'bg-blue-600 text-white'
                                          }`}
                                        >
                                          <span className="w-1.5 h-1.5 rounded-full bg-current animate-ping" />
                                          <span>{entry.status_label}</span>
                                        </span>
                                        <button
                                          type="button"
                                          onClick={(e) => {
                                            e.stopPropagation();
                                            onWithdrawQueuedMessage(
                                              inspectedAgent.agent_id,
                                              entry.id
                                            );
                                          }}
                                          title="从底层会话队列中撤回此未消费条目"
                                          className="px-1.5 py-0.2 rounded text-[9.5px] font-semibold bg-red-600/90 hover:bg-red-500 text-white cursor-pointer transition-colors"
                                        >
                                          撤回
                                        </button>
                                      </div>
                                    </div>

                                    <div className="text-[11px] text-[var(--text-primary)] break-words line-clamp-2 font-sans">
                                      {entry.preview}
                                    </div>
                                  </div>
                                );
                              })
                            )}
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Expanded Telemetry Detail: Background Processes */}
                    {telemetrySection === 'processes' && (
                      <div className="px-3 pb-2.5">
                        <div className="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] overflow-hidden">
                          <div className="px-2.5 py-1.5 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2">
                            <div className="flex items-center gap-1.5 min-w-0">
                              <span className="font-semibold text-[var(--text-primary)] text-[11px]">
                                运行中后台进程 ({runningBgCount})
                              </span>
                              {bgProcessInfo && !bgProcessInfo.node_online && (
                                <span className="px-1.5 py-0 rounded-full text-[9.5px] font-medium bg-amber-500/15 text-amber-600 dark:text-amber-400 border border-amber-500/35">
                                  节点离线
                                </span>
                              )}
                            </div>
                            {onRefreshProcesses && (
                              <button
                                type="button"
                                disabled={refreshingBgProcesses}
                                onClick={async () => {
                                  setRefreshingBgProcesses(true);
                                  try {
                                    await onRefreshProcesses(
                                      inspectedAgent.agent_id,
                                      inspector?.selected_session_id || null
                                    );
                                  } finally {
                                    setRefreshingBgProcesses(false);
                                  }
                                }}
                                className="p-1 rounded text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer disabled:opacity-50"
                                title="刷新后台进程状态"
                              >
                                <RefreshCw
                                  className={`w-3 h-3 ${
                                    refreshingBgProcesses ? 'animate-spin' : ''
                                  }`}
                                />
                              </button>
                            )}
                          </div>

                          <div className="px-2.5 py-2 max-h-[220px] overflow-y-auto space-y-1.5">
                            {bgProcessInfo?.error && (
                              <div className="px-2 py-1 rounded bg-red-500/10 border border-red-500/30 text-[10.5px] text-red-600 dark:text-red-400">
                                {bgProcessInfo.error}
                              </div>
                            )}
                            {runningBgProcesses.length === 0 ? (
                              <div className="py-2 text-center text-[10.5px] text-[var(--text-muted)]">
                                {bgProcessInfo && !bgProcessInfo.node_online
                                  ? '节点离线，无法获取实时后台进程列表'
                                  : '当前会话暂无运行中的后台进程'}
                              </div>
                            ) : (
                              runningBgProcesses.map((proc) => {
                                const isStopping = Boolean(
                                  stoppingProcessIds[proc.process_id]
                                );
                                const displayDurationMs = Math.max(
                                  0,
                                  (proc.duration_ms || 0) +
                                    Math.max(0, bgTickNowMs - bgSnapshotAtMs)
                                );
                                const startedShort = proc.started_at
                                  ? new Date(proc.started_at).toLocaleTimeString([], {
                                      hour12: false,
                                      hour: '2-digit',
                                      minute: '2-digit',
                                      second: '2-digit',
                                    })
                                  : '';
                                const copyKey = `bgproc:${proc.process_id}`;

                                return (
                                  <div
                                    key={proc.process_id}
                                    className="p-2 rounded-lg border text-[10.5px] space-y-1 bg-emerald-500/8 border-emerald-500/35"
                                  >
                                    <div className="flex items-center justify-between gap-1.5">
                                      <div className="flex items-center gap-1 flex-wrap min-w-0">
                                        <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded-full text-[9.5px] font-semibold border bg-emerald-500/15 text-emerald-600 dark:text-emerald-400 border-emerald-500/35">
                                          <span className="w-1.5 h-1.5 rounded-full bg-emerald-500 animate-ping" />
                                          <span>运行中</span>
                                        </span>
                                        <span
                                          className={`px-1.5 py-0.2 rounded text-[9.5px] font-medium ${
                                            proc.lifecycle === 'session'
                                              ? 'bg-blue-500/15 text-blue-600 dark:text-blue-400'
                                              : 'bg-amber-500/15 text-amber-600 dark:text-amber-400'
                                          }`}
                                          title={
                                            proc.lifecycle === 'session'
                                              ? 'Session 生命周期：跨回合持续运行'
                                              : 'Activation 生命周期：本轮结束后自动清理'
                                          }
                                        >
                                          {proc.lifecycle === 'session'
                                            ? 'Session'
                                            : 'Activation'}
                                        </span>
                                        {proc.pid != null && (
                                          <span className="font-mono-code text-[10px] text-[var(--text-muted)]">
                                            PID {proc.pid}
                                          </span>
                                        )}
                                        {startedShort && (
                                          <span className="font-mono-code text-[10px] text-[var(--text-muted)]">
                                            {startedShort}
                                          </span>
                                        )}
                                      </div>

                                      <div className="flex items-center gap-1.5 shrink-0">
                                        <span
                                          className="font-mono-code tabular-nums text-[10.5px] font-semibold text-[var(--text-primary)]"
                                          title={`ID: ${proc.process_id}`}
                                        >
                                          ⏱ {formatProcessDuration(displayDurationMs)}
                                        </span>
                                        {onStopBackgroundProcess && (
                                          <button
                                            type="button"
                                            disabled={isStopping}
                                            onClick={async (e) => {
                                              e.stopPropagation();
                                              setStoppingProcessIds((prev) => ({
                                                ...prev,
                                                [proc.process_id]: true,
                                              }));
                                              try {
                                                await onStopBackgroundProcess(
                                                  inspectedAgent.agent_id,
                                                  proc.process_id,
                                                  inspector?.selected_session_id || null
                                                );
                                              } finally {
                                                setStoppingProcessIds((prev) => {
                                                  const next = { ...prev };
                                                  delete next[proc.process_id];
                                                  return next;
                                                });
                                              }
                                            }}
                                            title={`手动停止后台进程 ${proc.process_id}`}
                                            className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-red-600/90 hover:bg-red-500 text-white cursor-pointer disabled:opacity-50 transition-colors"
                                          >
                                            <OctagonX className="w-2.5 h-2.5" />
                                            <span>{isStopping ? '停止中...' : '停止'}</span>
                                          </button>
                                        )}
                                      </div>
                                    </div>

                                    <div className="flex items-start justify-between gap-1.5 bg-[var(--bg-main)]/80 border border-[var(--border-subtle)] rounded px-1.5 py-1">
                                      <code className="font-mono-code text-[10.5px] text-[var(--text-primary)] break-all leading-snug flex-1">
                                        {proc.command}
                                      </code>
                                      <button
                                        type="button"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          void copyTextToClipboard(proc.command).then(
                                            () => {
                                              setCopiedBlockId(copyKey);
                                              window.setTimeout(() => {
                                                setCopiedBlockId((cur) =>
                                                  cur === copyKey ? null : cur
                                                );
                                              }, 1500);
                                            }
                                          );
                                        }}
                                        className="p-0.5 rounded text-[var(--text-muted)] hover:text-[var(--text-primary)] cursor-pointer shrink-0"
                                        title={`复制命令 (${proc.process_id})`}
                                      >
                                        {copiedBlockId === copyKey ? (
                                          <Check className="w-3 h-3 text-emerald-500" />
                                        ) : (
                                          <Copy className="w-3 h-3" />
                                        )}
                                      </button>
                                    </div>
                                  </div>
                                );
                              })
                            )}
                          </div>
                        </div>
                      </div>
                    )}
                  </div>
                );
              })()}

              {/* Stream Filter Bar + 3-State Collapse Control */}
              <div className="px-3 py-1.5 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2 text-[11px] shrink-0 bg-[var(--bg-sidebar)]">
                <div className="flex items-center gap-1 overflow-x-auto no-scrollbar">
                  {[
                    { key: 'all', label: `全部 (${items.length})` },
                    { key: 'thought', label: '💭 思考' },
                    { key: 'tool', label: '🔧 工具' },
                    { key: 'context', label: '📥 上下文' },
                  ].map((tab) => (
                    <button
                      key={tab.key}
                      onClick={() => setLogFilter(tab.key as typeof logFilter)}
                      className={`px-2 py-0.5 rounded-md font-medium cursor-pointer transition-colors whitespace-nowrap ${
                        logFilter === tab.key
                          ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                          : 'text-[var(--text-muted)] hover:text-[var(--text-secondary)]'
                      }`}
                    >
                      {tab.label}
                    </button>
                  ))}
                </div>

                <div
                  className="flex items-center gap-0.5 p-0.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] shrink-0"
                  title="折叠模式：默认（内容超过10行折叠，≤10行展开） / 全部折叠 / 全部展开"
                >
                  <ChevronsUpDown className="w-3 h-3 text-[var(--text-muted)] ml-1 shrink-0" />
                  {[
                    { key: 'default', label: '默认', tip: '超过 10 行折叠，≤10 行展开' },
                    { key: 'collapsed', label: '全折', tip: '全部折叠' },
                    { key: 'expanded', label: '全展', tip: '全部展开' },
                  ].map((m) => (
                    <button
                      key={m.key}
                      onClick={() =>
                        handleSelectCollapseMode(
                          m.key as 'default' | 'collapsed' | 'expanded'
                        )
                      }
                      title={m.tip}
                      className={`px-1.5 py-0.5 rounded text-[10.5px] font-medium cursor-pointer transition-colors whitespace-nowrap ${
                        collapseMode === m.key &&
                        Object.keys(manualCollapseOverrides).length === 0
                          ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                          : 'text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                      }`}
                    >
                      {m.label}
                    </button>
                  ))}
                </div>
              </div>

              {/* Scrollable Session Content Timeline */}
              <div className="flex-1 min-h-0 relative flex flex-col overflow-hidden">
                <div
                  ref={logScrollRef}
                  {...logScrollContainerProps}
                  className="flex-1 min-h-0 overflow-y-auto p-3 font-mono-code text-xs"
                >
                  <div ref={logContentRef} className="space-y-2">
                    {(alertsByItemIndex.get(-1) || []).map((env, aIdx) =>
                      renderInlineAlertCard(env, aIdx)
                    )}

                    {items.map((item: ContextItem, idx: number) => {
                      const blockId = item.id || `item-${idx}`;
                      const trailingAlerts = alertsByItemIndex.get(idx) || [];
                      const rawContentText = extractPartArrayText(item.content);
                      const rawSummaryText = extractPartArrayText(item.summary);
                      const rawText = [rawSummaryText, rawContentText]
                        .filter(Boolean)
                        .join('\n\n');
                      const isCompaction = rawText.startsWith('[Compaction Summary]');

                      const passesFilter =
                        logFilter === 'all' ||
                        (logFilter === 'thought' && item.type === 'reasoning') ||
                        (logFilter === 'tool' &&
                          (item.type === 'function_call' ||
                            item.type === 'function_call_output' ||
                            item.type === 'web_search_call')) ||
                        (logFilter === 'context' &&
                          item.type === 'message' &&
                          !isCompaction);

                      if (!passesFilter) {
                        return trailingAlerts.length > 0 ? (
                          <React.Fragment key={blockId}>
                            {trailingAlerts.map((env, aIdx) =>
                              renderInlineAlertCard(env, aIdx)
                            )}
                          </React.Fragment>
                        ) : null;
                      }

                      return (
                        <React.Fragment key={blockId}>
                          <InspectorContextItemCard
                            item={item}
                            blockId={blockId}
                            timestampIso={itemTimestampMap[idx] || ''}
                            collapseMode={collapseMode}
                            manualCollapse={manualCollapseOverrides[blockId]}
                            isRawBlock={Boolean(rawBlockIds[blockId])}
                            isCopied={copiedBlockId === blockId}
                            mentionAgents={stableMentionAgents}
                            onToggleCollapse={toggleBlockCollapse}
                            onToggleRaw={handleToggleRawBlock}
                            onCopyBlock={handleCopyBlock}
                          />
                          {trailingAlerts.map((env, aIdx) =>
                            renderInlineAlertCard(env, aIdx)
                          )}
                        </React.Fragment>
                      );
                    })}

                    <InspectorLiveBuffers
                      liveStreamStore={liveStreamStore}
                      mentionAgents={stableMentionAgents}
                      hasItems={items.length > 0}
                      canEditPrompt={Boolean(inspector?.can_edit_prompt)}
                    />
                  </div>
                </div>

                {!logPinnedToBottom && (
                  <div className="absolute bottom-3 left-1/2 -translate-x-1/2 z-10">
                    <button
                      onClick={() => scrollLogToBottom(true)}
                      className="px-3 py-1 rounded-full bg-[var(--bg-elevated)] text-[var(--text-primary)] border border-[var(--border-default)] shadow-md text-[11px] font-medium flex items-center gap-1 cursor-pointer hover:bg-[var(--bg-surface)]"
                    >
                      <ArrowDown className="w-3 h-3" />
                      <span>回到最新底部</span>
                    </button>
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      )}

      {/* =====================================================================
          TAB 2: 成员 (Agent Roster)
          ===================================================================== */}
      {workbenchTab === 'roster' && (
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-[var(--bg-sidebar)]">
          <div className="px-3.5 py-2.5 border-b border-[var(--border-subtle)] bg-[var(--bg-main)] flex items-center justify-between gap-2 shrink-0">
            <span className="font-semibold text-[12.5px] text-[var(--text-primary)]">
              房间成员 ({agents.length}
              {managerAgent ? ' + 管家' : ''})
            </span>
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                onClick={onOpenRecruitModal}
                className="px-2.5 py-1 rounded-lg text-[11px] font-medium bg-violet-500/12 text-violet-600 dark:text-violet-300 hover:bg-violet-500/20 flex items-center gap-1 cursor-pointer transition-colors"
                title="让 @Manager 招募新专家"
              >
                <Sparkles className="w-3 h-3" />
                <span>招募</span>
              </button>
              <button
                onClick={onOpenAddAgentModal}
                className="px-2.5 py-1 rounded-lg text-[11px] font-medium bg-[var(--bg-surface)] text-[var(--text-primary)] hover:bg-[var(--bg-surface-2)] border border-[var(--border-subtle)] flex items-center gap-0.5 cursor-pointer transition-colors"
                title="手动添加 Agent"
              >
                <Plus className="w-3 h-3" />
                <span>添加</span>
              </button>
            </div>
          </div>

          <div className="flex-1 min-h-0 overflow-y-auto p-3 space-y-2.5">
            {managerAgent && (
              <div
                onClick={() => {
                  onSelectAgent(managerAgent.agent_id);
                  onSelectWorkbenchTab('inspector');
                }}
                className={`p-2.5 rounded-xl border border-dashed cursor-pointer transition-all space-y-2 ${
                  inspectedAgent?.agent_id === managerAgent.agent_id
                    ? 'border-violet-500 bg-violet-500/10 shadow-xs'
                    : 'border-violet-500/35 bg-violet-500/[0.04] hover:bg-violet-500/[0.08]'
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 text-xs font-semibold text-violet-600 dark:text-violet-300 min-w-0">
                    {renderStatusDot(managerAgent.runtime_state)}
                    <span className="truncate">🎩 @Manager</span>
                  </div>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      onOpenManagerSettings();
                    }}
                    className="px-2 py-0.5 rounded-md text-[10.5px] bg-[var(--bg-main)] hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] border border-[var(--border-subtle)] flex items-center gap-1 shrink-0 cursor-pointer"
                  >
                    <Settings className="w-3 h-3" />
                    <span>设置</span>
                  </button>
                </div>
                <div className="text-[11px] text-[var(--text-muted)] font-mono-code flex items-center justify-between gap-2">
                  <span className="truncate">{managerAgent.model}</span>
                  <span className="shrink-0">
                    #{managerAgent.last_delivered_seq}/#{roomLastSeq}
                  </span>
                </div>
                {renderRosterTokenSummary(managerAgent.token_usage)}
              </div>
            )}

            {agents.map((a, idx) => {
              const isSelected = inspectedAgent?.agent_id === a.agent_id;
              const unread = Math.max(0, roomLastSeq - (a.last_delivered_seq || 0));
              const activity = agentActivities[a.agent_id] || '';
              const dispName = getAgentDisplayName(a);
              const activeBgCount = a.running_background_process_count || 0;
              const hasActiveActivation =
                a.runtime_state !== 'idle' || Boolean(a.active_activation_id);
              const hasActiveWork = hasActiveActivation || activeBgCount > 0;
              const lockedElsewhere =
                Boolean(a.is_locked) && a.active_room_id !== room?.room_id;
              const lockedHere =
                Boolean(a.is_locked) && a.active_room_id === room?.room_id;
              const countdown =
                a.is_locked && !hasActiveWork
                  ? formatLockCountdown(a.room_locked_until, nowMs)
                  : null;
              const joinedCount = a.joined_rooms?.length || 1;
              return (
                <div
                  key={a.agent_id}
                  onClick={() => {
                    onSelectAgent(a.agent_id);
                    onSelectWorkbenchTab('inspector');
                  }}
                  className={`p-2.5 rounded-xl border cursor-pointer transition-all space-y-2 ${
                    isSelected
                      ? 'bg-[var(--bg-main)] border-[var(--border-default)] shadow-xs'
                      : lockedElsewhere
                      ? 'bg-[var(--bg-main)]/70 border-[var(--border-subtle)] opacity-85 hover:opacity-100 hover:bg-[var(--bg-hover)]'
                      : 'bg-[var(--bg-main)] border-[var(--border-subtle)] hover:bg-[var(--bg-hover)]'
                  }`}
                >
                  <div className="flex items-center justify-between gap-1.5">
                    <div className="flex items-center gap-1.5 text-xs font-semibold text-[var(--text-primary)] min-w-0 flex-wrap">
                      {renderStatusDot(a.runtime_state, activeBgCount)}
                      <span className="truncate">
                        {a.avatar} @{dispName}
                      </span>
                      {idx === 0 && agents.length > 1 && (
                        <span className="px-1.5 py-0.2 rounded bg-blue-500/12 text-blue-600 dark:text-blue-400 text-[9.5px] font-medium inline-flex items-center gap-0.5 shrink-0">
                          <Crown className="w-2.5 h-2.5" />
                          主导
                        </span>
                      )}
                      {joinedCount > 1 && (
                        <span
                          className="px-1.5 py-0.2 rounded bg-violet-500/12 text-violet-600 dark:text-violet-300 text-[9.5px] font-medium shrink-0"
                          title={`该智能体共加入了 ${joinedCount} 个房间`}
                        >
                          跨{joinedCount}房
                        </span>
                      )}
                      {(a.active_schedule_count || 0) > 0 && (
                        <span
                          className="px-1.5 py-0.2 rounded bg-emerald-500/12 text-emerald-600 dark:text-emerald-400 text-[9.5px] font-mono-code inline-flex items-center gap-0.5 shrink-0"
                          title={`该 Agent 拥有 ${a.active_schedule_count} 个启用中的定时任务`}
                        >
                          ⏰{a.active_schedule_count}
                        </span>
                      )}
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      <span className="text-[10px] text-[var(--text-muted)]">
                        透视 →
                      </span>
                      <button
                        onClick={(e) => {
                          e.stopPropagation();
                          onRemoveAgent(a.agent_id);
                        }}
                        className="p-1 rounded-md text-[var(--text-muted)] hover:text-red-500 hover:bg-red-500/10 cursor-pointer transition-colors"
                        title={
                          joinedCount > 1
                            ? '从本房间移出（该智能体仍保留在其他已加入房间）'
                            : '从本房间移除（最后一个房间，将销毁该智能体及会话）'
                        }
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  </div>

                  {/* Lock / Free status bar */}
                  <div className="flex items-center justify-between gap-1.5 text-[10px]">
                    {lockedElsewhere ? (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-amber-500/12 text-amber-700 dark:text-amber-300 truncate">
                        <Lock className="w-2.5 h-2.5 shrink-0" />
                        <span className="truncate">
                          锁定于「{a.active_room_name || '其他房间'}」
                        </span>
                        {hasActiveActivation && <span className="font-mono-code">·执行中</span>}
                        {activeBgCount > 0 && (
                          <span className="font-mono-code">·后台{activeBgCount}</span>
                        )}
                        {countdown && <span className="font-mono-code">{countdown}</span>}
                      </span>
                    ) : lockedHere ? (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-blue-500/10 text-blue-600 dark:text-blue-300">
                        <Lock className="w-2.5 h-2.5 shrink-0" />
                        <span>本房锁定中</span>
                        {hasActiveActivation && <span className="font-mono-code">·执行中</span>}
                        {activeBgCount > 0 && (
                          <span className="font-mono-code">·后台{activeBgCount}</span>
                        )}
                        {countdown && <span className="font-mono-code">{countdown}</span>}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-emerald-500/12 text-emerald-600 dark:text-emerald-400">
                        <span>🕊️ Free</span>
                        {a.active_room_id && a.active_room_id !== room?.room_id && (
                          <span className="text-[var(--text-muted)]">
                            (位于「{a.active_room_name || '他房'}」)
                          </span>
                        )}
                      </span>
                    )}

                    <div className="flex items-center gap-1 shrink-0">
                      {(a.waiting_here_count || 0) > 0 && (
                        <span className="px-1.5 py-0.5 rounded bg-amber-500 text-black font-mono-code font-bold text-[9.5px]">
                          @{a.waiting_here_count}
                        </span>
                      )}
                      {a.is_locked && !hasActiveWork && onReleaseAgentLock ? (
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            onReleaseAgentLock(a.agent_id);
                          }}
                          title="手动释放锁定，进入 Free 状态"
                          className="px-1.5 py-0.5 rounded bg-amber-500/15 hover:bg-amber-500/25 text-amber-700 dark:text-amber-300 font-medium inline-flex items-center gap-0.5 cursor-pointer"
                        >
                          <Unlock className="w-2.5 h-2.5" />
                          <span>释放</span>
                        </button>
                      ) : (
                        !a.is_locked &&
                        onCreatePrivateRoom && (
                          <button
                            type="button"
                            disabled={
                              hasActiveWork ||
                              creatingPrivateRoomAgentId === a.agent_id
                            }
                            onClick={(e) => {
                              e.stopPropagation();
                              onCreatePrivateRoom(a.agent_id);
                            }}
                            title={
                              hasActiveWork
                                ? '该智能体当前仍有运行中任务或后台进程，请等待空闲后再建私聊房'
                                : '一键创建只有你和该 Free 智能体的 1v1 私聊房间'
                            }
                            className="px-1.5 py-0.5 rounded bg-violet-500/12 hover:bg-violet-500/22 border border-violet-500/30 text-violet-700 dark:text-violet-300 font-medium inline-flex items-center gap-0.5 cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed transition-colors"
                          >
                            <MessageSquarePlus className="w-2.5 h-2.5" />
                            <span>
                              {creatingPrivateRoomAgentId === a.agent_id
                                ? '建房中'
                                : '私聊'}
                            </span>
                          </button>
                        )
                      )}
                    </div>
                  </div>

                  {a.role_title && (
                    <div className="text-[11px] text-[var(--text-secondary)] truncate">
                      {a.role_title}
                    </div>
                  )}

                  <div className="flex items-center justify-between gap-1.5 text-[10.5px] text-[var(--text-muted)]">
                    <span className="truncate font-mono-code text-[var(--text-secondary)]">
                      {a.model}
                    </span>
                    <span className="shrink-0 font-mono-code">
                      {a.runtime_state === 'thinking'
                        ? '🔵思考'
                        : a.runtime_state === 'waiting_permission'
                        ? '🟠待批'
                        : activeBgCount > 0
                        ? `⚙️后台(${activeBgCount})`
                        : '🟢空闲'}{' '}
                      · #{a.last_delivered_seq}/#{roomLastSeq}
                      {unread > 0 ? `(+${unread})` : ''}
                    </span>
                  </div>

                  {renderRosterTokenSummary(a.token_usage)}

                  {activity && (
                    <div className="text-[10.5px] text-blue-500 font-medium truncate">
                      {activity}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}

      {/* =====================================================================
          TAB 3: 轨迹 (Room Flow Trace)
          ===================================================================== */}
      {workbenchTab === 'flow' && (
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-[var(--bg-sidebar)]">
          {room && (
            <div className="p-3 border-b border-[var(--border-subtle)] space-y-2 text-[11px] shrink-0">
              <div className="grid grid-cols-2 gap-1.5">
                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <Eye className="w-3 h-3 text-emerald-500" />
                    <span>空闲窥屏</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    {room.peek_enabled
                      ? `${room.peek_idle_mode === 'per_agent' ? '单体' : '全局'} ${room.peek_idle_secs}s · ≥${room.peek_msg_interval}条`
                      : '已关闭'}
                  </div>
                </div>

                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <MessageSquareMore className="w-3 h-3 text-violet-500" />
                    <span>主动插话</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    {room.peek_enabled && room.interject_enabled
                      ? `插话率 ${100 - room.mute_probability}%`
                      : '仅只读窥屏'}
                  </div>
                </div>

                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <Repeat className="w-3 h-3 text-blue-500" />
                    <span>连续接力</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    {room.consecutive_agent_msgs} /{' '}
                    {room.max_agent_relay_depth > 0 ? room.max_agent_relay_depth : '∞'}{' '}
                    轮
                  </div>
                </div>

                <div className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                  <div className="text-[10px] text-[var(--text-muted)] flex items-center gap-1">
                    <Users className="w-3 h-3 text-[var(--text-muted)]" />
                    <span>房间消息</span>
                  </div>
                  <div className="font-semibold text-[var(--text-primary)]">
                    #{room.last_msg_seq}
                  </div>
                </div>
              </div>

              {latestFlow && (
                <div className="p-2 rounded-lg bg-violet-500/10 border border-violet-500/25 text-violet-600 dark:text-violet-300 font-medium leading-snug">
                  最新: {latestFlow.status}
                </div>
              )}
            </div>
          )}

          <div
            ref={flowScrollRef}
            className="flex-1 min-h-0 overflow-y-auto p-3 font-mono-code text-[11px] leading-relaxed space-y-2"
          >
            {flowLogs.length === 0 ? (
              <div className="py-12 text-center text-[var(--text-muted)] font-sans text-xs">
                暂无调度/窥屏轨迹记录
              </div>
            ) : (
              flowLogs.map((entry, idx) => {
                const timeStr = entry.timestamp
                  ? new Date(entry.timestamp).toLocaleTimeString([], {
                      hour: '2-digit',
                      minute: '2-digit',
                      second: '2-digit',
                    })
                  : '';
                return (
                  <div
                    key={idx}
                    className="p-2 rounded-lg bg-[var(--bg-main)] border border-[var(--border-subtle)] text-[var(--text-secondary)] break-words"
                  >
                    <div className="text-[10px] text-[var(--text-muted)] mb-0.5">
                      [{timeStr}]
                    </div>
                    <div>{entry.status}</div>
                  </div>
                );
              })
            )}
          </div>
        </div>
      )}

      {/* =====================================================================
          TAB 4+: Pluggable Extension Right Column (e.g. 📁 文件穿透)
          ===================================================================== */}
      {activeExtContrib && (
        <div className="flex-1 min-h-0 flex flex-col overflow-hidden bg-[var(--bg-sidebar)]">
          <ExtensionSlotHost
            contribution={activeExtContrib}
            slot="room.right_column"
            embedded
            theme={theme}
            principal={principal}
            room={room}
            agents={agents}
            clusterNodes={clusterNodes}
            apiFetch={apiFetch}
            onInsertComposerText={onInsertComposerText}
            onAuthSuccess={async () => {}}
            onShowError={onShowError}
            onClose={onCloseWorkbench}
          />
        </div>
      )}
    </aside>
  );
});
RightInspectorPane.displayName = 'RightInspectorPane';
