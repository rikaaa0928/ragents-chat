import React, { useSyncExternalStore } from 'react';
import { Brain, Terminal } from 'lucide-react';
import { RoomAgent } from '../../types';
import { MarkdownRenderer } from '../MarkdownRenderer';
import { LiveStreamBufferStore } from '../../utils/liveStreamStore';

interface InspectorLiveBuffersProps {
  liveStreamStore: LiveStreamBufferStore;
  mentionAgents: RoomAgent[];
  hasItems: boolean;
  canEditPrompt: boolean;
}

export const InspectorLiveBuffers: React.FC<InspectorLiveBuffersProps> = React.memo(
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

