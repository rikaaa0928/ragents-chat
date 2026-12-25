import React from 'react';
import { FolderGit2, FolderOpen, Globe, Pin, Server, Trash2 } from 'lucide-react';
import { ClusterNode, Room, RoomAgent } from '../../types';
import { getAgentDisplayName } from '../../utils/agentDisplay';

interface GovernanceInfoTabProps {
  room: Room;
  agents: RoomAgent[];
  isFloatingRoom: boolean;
  roomNodeId: string | null;
  roomWorkspacePath: string | null;
  roomTmpDir: string;
  roomNodeDetail: ClusterNode | null;
  clusterNodes: ClusterNode[];
  isRoomNodeReady: boolean;
  onUpdateRoomControls: (patch: Partial<Room>) => void;
  onDeleteRoom: () => void;
}

export const GovernanceInfoTab: React.FC<GovernanceInfoTabProps> = ({
  room,
  agents,
  isFloatingRoom,
  roomNodeId,
  roomWorkspacePath,
  roomTmpDir,
  roomNodeDetail,
  clusterNodes,
  isRoomNodeReady,
  onUpdateRoomControls,
  onDeleteRoom,
}) => (
            <div className="px-4 py-3 space-y-2.5 max-w-6xl mx-auto">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-2.5 text-[var(--text-secondary)] min-w-0">
                  <span className="text-[11px] font-mono-code px-2 py-0.5 rounded-md bg-[var(--bg-surface)] text-[var(--text-muted)]">
                    ID: {room.room_id}
                  </span>
                  <span className="text-[11px] text-[var(--text-muted)]">
                    消息 #{room.last_msg_seq}
                  </span>
                  {room.created_at && (
                    <span className="text-[11px] text-[var(--text-muted)]">
                      创建于 {new Date(room.created_at).toLocaleString()}
                    </span>
                  )}
                </div>

                <button
                  onClick={onDeleteRoom}
                  className="px-2.5 py-1 rounded-md text-xs font-medium text-red-600 dark:text-red-400 hover:bg-red-500/10 flex items-center gap-1 cursor-pointer transition-colors"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  <span>删除房间</span>
                </button>
              </div>

              <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
                <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-1.5">
                  <div className="text-[11px] text-[var(--text-muted)] flex items-center gap-1">
                    {isFloatingRoom ? (
                      <Globe className="w-3 h-3 text-emerald-500" />
                    ) : (
                      <Server className="w-3 h-3 text-blue-500" />
                    )}
                    <span>
                      {isFloatingRoom ? 'Floating 驻留节点 (可漂移)' : '固定节点 (Pinned Node)'}
                    </span>
                  </div>
                  {isFloatingRoom ? (
                    <div className="space-y-1.5">
                      <div className="flex items-center gap-2">
                        <select
                          value={roomNodeId || ''}
                          onChange={(e) => {
                            if (e.target.value) {
                              onUpdateRoomControls({ node_id: e.target.value });
                            }
                          }}
                          className="flex-1 px-2 py-1 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] font-mono-code text-xs text-[var(--text-primary)] cursor-pointer"
                        >
                          {!roomNodeId && <option value="">待首次调度自动固化节点</option>}
                          {clusterNodes.map((n) => (
                            <option key={n.metadata.id} value={n.metadata.id}>
                              {n.metadata.id} ({n.status.os}/{n.status.arch} · {n.status.phase})
                            </option>
                          ))}
                        </select>
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)] leading-snug">
                        节点离线时自动故障漂移，也可手动切换节点（在新节点创建全新同名临时目录，旧文件不迁移）。
                      </div>
                    </div>
                  ) : roomNodeId ? (
                    <div className="flex items-center flex-wrap gap-1.5">
                      <span className="font-mono-code font-semibold text-[var(--text-primary)]">
                        {roomNodeId}
                      </span>
                      {roomNodeDetail && (
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 font-mono-code">
                          {roomNodeDetail.status.os}/{roomNodeDetail.status.arch} ·{' '}
                          {roomNodeDetail.status.phase}
                        </span>
                      )}
                    </div>
                  ) : (
                    <div className="font-mono-code text-[var(--text-secondary)]">
                      Floating (待首次调度固化)
                    </div>
                  )}
                </div>

                <div className="p-2.5 rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-1 md:col-span-2">
                  <div className="text-[11px] text-[var(--text-muted)] flex items-center gap-1">
                    <FolderGit2 className="w-3 h-3 text-emerald-500" />
                    <span>
                      {isFloatingRoom
                        ? '工作目录 & 房间共享临时目录 (Floating Mode)'
                        : '工作目录 & 房间共享临时目录 (Pinned Mode)'}
                    </span>
                  </div>
                  {isFloatingRoom ? (
                    <div className="space-y-0.5">
                      <div className="font-mono-code text-[var(--text-primary)] break-all">
                        {roomTmpDir}
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)]">
                        未绑定外部项目目录，直接将该房间共享临时目录作为所有 Agent 的当前工作目录 (.)
                      </div>
                    </div>
                  ) : (
                    <div className="space-y-1">
                      <div className="font-mono-code text-[var(--text-primary)] break-all">
                        <span className="text-[10.5px] text-[var(--text-muted)] mr-1.5">
                          项目工作目录 (.):
                        </span>
                        {roomWorkspacePath}
                      </div>
                      <div className="font-mono-code text-[11px] text-[var(--text-secondary)] break-all">
                        <span className="text-[10.5px] text-[var(--text-muted)] mr-1.5">
                          房间共享临时目录:
                        </span>
                        {roomTmpDir}
                      </div>
                    </div>
                  )}
                </div>
              </div>

              {room.description && (
                <div className="text-[11.5px] text-[var(--text-secondary)] px-1">
                  描述：{room.description}
                </div>
              )}
            </div>
);
