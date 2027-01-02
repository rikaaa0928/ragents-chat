import React, { useEffect, useState } from 'react';
import { Eye, EyeOff, Inbox, Info, Pin, X } from 'lucide-react';
import {
  ClusterNode,
  Room,
  RoomAgent,
  RoomPendingPoolResponse,
  RoomPromptMutationPayload,
} from '../../types';
import { GovernanceInfoTab } from './GovernanceInfoTab';
import { GovernancePeekTab } from './GovernancePeekTab';
import { GovernancePromptsTab } from './GovernancePromptsTab';
import { GovernancePoolTab } from './GovernancePoolTab';

export type GovernanceTab = 'info' | 'peek' | 'prompts' | 'pool';

interface GovernanceDrawerProps {
  room: Room;
  agents: RoomAgent[];
  clusterNodes: ClusterNode[];
  govTab: GovernanceTab | null;
  setGovTab: (tab: GovernanceTab | null) => void;
  selectGovernanceTab: (tab: GovernanceTab) => void;
  isFloatingRoom: boolean;
  roomNodeId: string | null;
  roomWorkspacePath: string | null;
  roomTmpDir: string;
  roomNodeDetail: ClusterNode | null;
  isRoomNodeReady: boolean;
  waitingPoolCount: number;
  activePromptCount: number;
  roomPrompts: string[];
  membersPrompt: string;
  announcementPrompts: string[];
  promptVersion: number;
  pendingPool: RoomPendingPoolResponse | null;
  onUpdateRoomControls: (patch: Partial<Room>) => void;
  onMutateRoomPrompts: (payload: RoomPromptMutationPayload) => Promise<Room | null>;
  onRefreshPendingPool?: () => Promise<void> | void;
  onWithdrawPendingPoolMessage?: (msgSeq: number) => Promise<void> | void;
  onInspectAgent?: (agentId: string) => void;
  onDeleteRoom: () => void;
}

export const GovernanceDrawer: React.FC<GovernanceDrawerProps> = ({
  room,
  agents,
  clusterNodes,
  govTab,
  setGovTab,
  selectGovernanceTab,
  isFloatingRoom,
  roomNodeId,
  roomWorkspacePath,
  roomTmpDir,
  roomNodeDetail,
  isRoomNodeReady,
  waitingPoolCount,
  activePromptCount,
  roomPrompts,
  membersPrompt,
  announcementPrompts,
  promptVersion,
  pendingPool,
  onUpdateRoomControls,
  onMutateRoomPrompts,
  onRefreshPendingPool,
  onWithdrawPendingPoolMessage,
  onInspectAgent,
  onDeleteRoom,
}) => {
  const [withdrawingPoolSeq, setWithdrawingPoolSeq] = useState<number | null>(null);
  const [poolError, setPoolError] = useState<string | null>(null);
  const [editingMembers, setEditingMembers] = useState(false);
  const [membersDraft, setMembersDraft] = useState('');
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [announcementDraft, setAnnouncementDraft] = useState('');
  const [newAnnouncementDraft, setNewAnnouncementDraft] = useState('');
  const [editBaseVersion, setEditBaseVersion] = useState<number | null>(null);
  const [promptBusy, setPromptBusy] = useState(false);
  const [promptError, setPromptError] = useState<string | null>(null);

  useEffect(() => {
    setEditingMembers(false);
    setMembersDraft('');
    setEditingIndex(null);
    setAnnouncementDraft('');
    setNewAnnouncementDraft('');
    setEditBaseVersion(null);
    setPromptError(null);
    setPoolError(null);
  }, [room.room_id]);

  if (govTab === null) return null;

  const hasRemoteVersionDrift =
    editBaseVersion !== null &&
    (editingMembers || editingIndex !== null) &&
    promptVersion !== editBaseVersion;

  const runPromptMutation = async (
    payload: RoomPromptMutationPayload,
    onSuccess?: () => void
  ) => {
    setPromptBusy(true);
    setPromptError(null);
    try {
      await onMutateRoomPrompts(payload);
      onSuccess?.();
    } catch (err: unknown) {
      setPromptError(err instanceof Error ? err.message : String(err));
    } finally {
      setPromptBusy(false);
    }
  };

  return (
        <div className="bg-[var(--bg-sidebar)] border-t border-[var(--border-subtle)] text-xs">
          {/* Sub-Tab Strip */}
          <div className="px-4 py-2 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2">
            <div className="flex items-center gap-1 p-0.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] overflow-x-auto no-scrollbar">
              <button
                type="button"
                onClick={() => selectGovernanceTab('info')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'info'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Info className="w-3.5 h-3.5 text-blue-500" />
                <span>基础信息</span>
              </button>

              <button
                type="button"
                onClick={() => selectGovernanceTab('peek')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'peek'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {room.peek_enabled ? (
                  <Eye className="w-3.5 h-3.5 text-emerald-500" />
                ) : (
                  <EyeOff className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                )}
                <span>窥屏与上文</span>
                <span className="text-[10px] font-mono-code text-[var(--text-muted)]">
                  {room.peek_enabled
                    ? `${room.peek_idle_mode === 'per_agent' ? '单体' : '全局'} ${room.peek_idle_secs}s`
                    : `上文≤${room.non_peek_context_limit}`}
                </span>
              </button>

              <button
                type="button"
                onClick={() => selectGovernanceTab('prompts')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'prompts'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Pin className="w-3.5 h-3.5 text-amber-500" />
                <span>公共 Prompt</span>
                {activePromptCount > 0 && (
                  <span className="px-1.5 py-0 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-400 text-[10px] font-semibold">
                    {activePromptCount}
                  </span>
                )}
              </button>

              <button
                type="button"
                onClick={() => selectGovernanceTab('pool')}
                className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium flex items-center gap-1.5 cursor-pointer whitespace-nowrap transition-colors ${
                  govTab === 'pool'
                    ? 'bg-[var(--bg-main)] text-[var(--text-primary)] shadow-2xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Inbox
                  className={`w-3.5 h-3.5 ${
                    waitingPoolCount > 0 ? 'text-amber-500' : 'text-[var(--text-muted)]'
                  }`}
                />
                <span>暂存池</span>
                <span
                  className={`px-1.5 py-0 rounded-full text-[10px] font-mono-code font-semibold ${
                    waitingPoolCount > 0
                      ? 'bg-amber-500 text-black'
                      : 'bg-[var(--bg-surface-2)] text-[var(--text-secondary)]'
                  }`}
                >
                  {waitingPoolCount}
                </span>
              </button>
            </div>

            <button
              type="button"
              onClick={() => setGovTab(null)}
              className="p-1 rounded-md text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer shrink-0"
              title="收起治理面板"
            >
              <X className="w-4 h-4" />
            </button>
          </div>

          {govTab === 'info' && (
            <GovernanceInfoTab
              room={room}
              agents={agents}
              isFloatingRoom={isFloatingRoom}
              roomNodeId={roomNodeId}
              roomWorkspacePath={roomWorkspacePath}
              roomTmpDir={roomTmpDir}
              roomNodeDetail={roomNodeDetail}
              clusterNodes={clusterNodes}
              isRoomNodeReady={isRoomNodeReady}
              onUpdateRoomControls={onUpdateRoomControls}
              onDeleteRoom={onDeleteRoom}
            />
          )}

          {govTab === 'peek' && (
            <GovernancePeekTab room={room} onUpdateRoomControls={onUpdateRoomControls} />
          )}

          {govTab === 'prompts' && (
            <GovernancePromptsTab
              room={room}
              agents={agents}
              roomPrompts={roomPrompts}
              promptVersion={promptVersion}
              editBaseVersion={editBaseVersion}
              onInspectAgent={onInspectAgent}
              membersPrompt={membersPrompt}
              announcementPrompts={announcementPrompts}
              editingMembers={editingMembers}
              membersDraft={membersDraft}
              editingIndex={editingIndex}
              announcementDraft={announcementDraft}
              newAnnouncementDraft={newAnnouncementDraft}
              hasRemoteVersionDrift={hasRemoteVersionDrift}
              promptBusy={promptBusy}
              promptError={promptError}
              setEditingMembers={setEditingMembers}
              setMembersDraft={setMembersDraft}
              setEditingIndex={setEditingIndex}
              setAnnouncementDraft={setAnnouncementDraft}
              setNewAnnouncementDraft={setNewAnnouncementDraft}
              setEditBaseVersion={setEditBaseVersion}
              setPromptError={setPromptError}
              runPromptMutation={runPromptMutation}
            />
          )}

          {govTab === 'pool' && (
            <GovernancePoolTab
              room={room}
              waitingPoolCount={waitingPoolCount}
              pendingPool={pendingPool}
              withdrawingPoolSeq={withdrawingPoolSeq}
              poolError={poolError}
              setWithdrawingPoolSeq={setWithdrawingPoolSeq}
              setPoolError={setPoolError}
              onInspectAgent={onInspectAgent}
              onRefreshPendingPool={onRefreshPendingPool}
              onWithdrawPendingPoolMessage={onWithdrawPendingPoolMessage}
            />
          )}
        </div>
  );
};
