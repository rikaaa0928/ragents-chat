import React, { useMemo } from 'react';
import { Brain, Check, ChevronDown, ChevronRight, Code2, Compass, Copy, Eye, Inbox, Package, Terminal, Wrench } from 'lucide-react';
import { ContextItem, RoomAgent } from '../../types';
import { MarkdownRenderer } from '../MarkdownRenderer';
import { extractPartArrayText, formatItemTimestamp, formatValueAsYaml } from './formatters';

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

export const InspectorContextItemCard: React.FC<InspectorContextItemCardProps> = React.memo(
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

