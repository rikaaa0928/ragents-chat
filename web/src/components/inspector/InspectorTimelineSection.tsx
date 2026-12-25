import React from 'react';
import { ArrowDown, ChevronsUpDown } from 'lucide-react';
import { ContextItem, InspectorSnapshot, RoomAgent } from '../../types';
import { LiveStreamBufferStore } from '../../utils/liveStreamStore';
import { extractPartArrayText } from './formatters';
import { InspectorContextItemCard } from './InspectorContextCard';
import { InspectorLiveBuffers } from './InspectorLiveBuffers';

interface InspectorTimelineSectionProps {
  items: ContextItem[];
  inspector: InspectorSnapshot | null;
  liveStreamStore: LiveStreamBufferStore;
  logFilter: 'all' | 'thought' | 'tool' | 'context';
  setLogFilter: (v: 'all' | 'thought' | 'tool' | 'context') => void;
  collapseMode: 'default' | 'collapsed' | 'expanded';
  manualCollapseOverrides: Record<string, boolean>;
  copiedBlockId: string | null;
  rawBlockIds: Record<string, boolean>;
  logScrollRef: React.RefObject<HTMLDivElement | null>;
  logContentRef: React.RefObject<HTMLDivElement | null>;
  logPinnedToBottom: boolean;
  scrollLogToBottom: (force?: boolean) => void;
  logScrollContainerProps: React.HTMLAttributes<HTMLDivElement>;
  stableMentionAgents: RoomAgent[];
  itemTimestampMap: string[];
  alertsByItemIndex: Map<number, NonNullable<InspectorSnapshot['events']>[number][]>;
  renderInlineAlertCard: (env: NonNullable<InspectorSnapshot['events']>[number], fallbackIdx: number) => React.ReactNode;
  toggleBlockCollapse: (id: string, currentlyCollapsed: boolean) => void;
  handleToggleRawBlock: (id: string) => void;
  handleCopyBlock: (id: string, text: string) => void;
  handleSelectCollapseMode: (mode: 'default' | 'collapsed' | 'expanded') => void;
}

export const InspectorTimelineSection: React.FC<InspectorTimelineSectionProps> = ({
  items, inspector, liveStreamStore, logFilter, setLogFilter, collapseMode,
  manualCollapseOverrides, copiedBlockId, rawBlockIds, logScrollRef, logContentRef,
  logPinnedToBottom, scrollLogToBottom, logScrollContainerProps, stableMentionAgents,
  itemTimestampMap, alertsByItemIndex, renderInlineAlertCard, toggleBlockCollapse,
  handleToggleRawBlock, handleCopyBlock, handleSelectCollapseMode,
}) => (
  <>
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
  </>
);
