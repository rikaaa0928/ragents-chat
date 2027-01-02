import React from 'react';
import { Room } from '../../types';

interface GovernancePeekTabProps {
  room: Room;
  onUpdateRoomControls: (patch: Partial<Room>) => void;
}

export const GovernancePeekTab: React.FC<GovernancePeekTabProps> = ({
  room,
  onUpdateRoomControls,
}) => (
            <div className="px-4 py-3 max-w-6xl mx-auto">
              <div className="flex flex-wrap items-center gap-x-5 gap-y-2.5">
                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={room.peek_enabled}
                    onChange={(e) =>
                      onUpdateRoomControls({ peek_enabled: e.target.checked })
                    }
                    className="w-3.5 h-3.5 accent-emerald-600 rounded cursor-pointer"
                  />
                  <span className="font-medium text-[var(--text-primary)]">
                    开启空闲窥屏
                  </span>
                </label>

                <div
                  className="flex items-center gap-1.5 text-[var(--text-secondary)]"
                  title="全局静默：等待房间所有成员均空闲且静默后触发；单体静默：单个成员空闲静默后独立触发窥屏，及时消化消息并触发上下文压缩"
                >
                  <span>触发模式</span>
                  <div className="inline-flex rounded-md border border-[var(--border-default)] bg-[var(--bg-main)] p-0.5">
                    <button
                      type="button"
                      onClick={() => onUpdateRoomControls({ peek_idle_mode: 'global' })}
                      className={`px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer transition-colors ${
                        room.peek_idle_mode !== 'per_agent'
                          ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                          : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                      }`}
                      title="房间全员均空闲且静默后触发"
                    >
                      全局静默
                    </button>
                    <button
                      type="button"
                      onClick={() => onUpdateRoomControls({ peek_idle_mode: 'per_agent' })}
                      className={`px-2 py-0.5 rounded text-[11px] font-medium cursor-pointer transition-colors ${
                        room.peek_idle_mode === 'per_agent'
                          ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-text)]'
                          : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                      }`}
                      title="单 Agent 空闲静默后独立窥屏，避免堆积过多消息导致上下文溢出"
                    >
                      单体静默
                    </button>
                  </div>
                </div>

                <label className="flex items-center gap-1.5 text-[var(--text-secondary)]">
                  <span>静默触发</span>
                  <input
                    type="number"
                    min={1}
                    max={300}
                    value={room.peek_idle_secs}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        peek_idle_secs: Math.max(1, parseInt(e.target.value || '2', 10)),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>秒</span>
                </label>

                <label className="flex items-center gap-1.5 text-[var(--text-secondary)]">
                  <span>轮次间隔</span>
                  <input
                    type="number"
                    min={1}
                    max={50}
                    value={room.peek_msg_interval}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        peek_msg_interval: Math.max(1, parseInt(e.target.value || '1', 10)),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>条</span>
                </label>

                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={room.interject_enabled}
                    onChange={(e) =>
                      onUpdateRoomControls({ interject_enabled: e.target.checked })
                    }
                    className="w-3.5 h-3.5 accent-emerald-600 rounded cursor-pointer"
                  />
                  <span className="font-medium text-[var(--text-primary)]">
                    允许主动插话
                  </span>
                </label>

                <label
                  className="flex items-center gap-2 text-[var(--text-secondary)]"
                  title="每次窥屏为各空闲 Agent 生成 0~100 随机数，低于禁言概率的本轮只读禁言，高于的从高到低依次唤醒"
                >
                  <span>禁言率</span>
                  <input
                    type="range"
                    min={0}
                    max={100}
                    value={room.mute_probability}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        mute_probability: parseInt(e.target.value || '40', 10),
                      })
                    }
                    className="w-20 accent-violet-500 cursor-pointer"
                  />
                  <span className="font-mono-code font-semibold text-[var(--text-primary)] w-9">
                    {room.mute_probability}%
                  </span>
                </label>

                <label
                  className="flex items-center gap-1.5 text-[var(--text-secondary)]"
                  title="非窥屏状态（以及切回/首次入房）时 Chatroom Unread Context 最多携带的最近上文条数，超出部分自动省略并在开头提醒；未被投递的更早 @自己 会完整保留"
                >
                  <span>非窥屏上文上限</span>
                  <input
                    type="number"
                    min={0}
                    max={200}
                    value={room.non_peek_context_limit}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        non_peek_context_limit: Math.max(
                          0,
                          Math.min(200, parseInt(e.target.value || '0', 10))
                        ),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>条</span>
                </label>

                <label
                  className="flex items-center gap-1.5 text-[var(--text-secondary)]"
                  title="Agent 连续发言接力上限轮数，设为 0 表示不限制"
                >
                  <span>接力上限</span>
                  <input
                    type="number"
                    min={0}
                    max={9999}
                    value={room.max_agent_relay_depth}
                    onChange={(e) =>
                      onUpdateRoomControls({
                        max_agent_relay_depth: Math.max(
                          0,
                          parseInt(e.target.value || '0', 10)
                        ),
                      })
                    }
                    className="w-14 px-2 py-1 text-center rounded-md bg-[var(--bg-main)] border border-[var(--border-default)] text-xs font-mono-code"
                  />
                  <span>轮 (0=∞)</span>
                </label>
              </div>
            </div>
);
