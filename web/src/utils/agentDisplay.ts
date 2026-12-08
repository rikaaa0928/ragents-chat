import { RoomAgent } from '../types';

export function isManagerAgent(agent?: Pick<RoomAgent, 'agent_kind' | 'display_name' | 'name'> | null): boolean {
  if (!agent) return false;
  return (
    agent.agent_kind === 'room_manager' ||
    agent.display_name === 'Manager' ||
    String(agent.name).toLowerCase() === 'manager'
  );
}

export function getAgentDisplayName(agent?: Pick<RoomAgent, 'agent_kind' | 'display_name' | 'name'> | null): string {
  if (!agent) return '';
  if (isManagerAgent(agent)) return 'Manager';
  return agent.display_name || agent.name;
}

export function formatLockCountdown(
  roomLockedUntil?: string | null,
  nowMs: number = Date.now()
): string | null {
  if (!roomLockedUntil) return null;
  const target = Date.parse(roomLockedUntil);
  if (Number.isNaN(target)) return null;
  const diffSecs = Math.max(0, Math.floor((target - nowMs) / 1000));
  if (diffSecs <= 0) return '0s';
  const hours = Math.floor(diffSecs / 3600);
  const mins = Math.floor((diffSecs % 3600) / 60);
  const secs = diffSecs % 60;
  if (hours > 0) {
    return `${hours}h${String(mins).padStart(2, '0')}m`;
  }
  if (mins > 0) {
    return `${mins}m${String(secs).padStart(2, '0')}s`;
  }
  return `${secs}s`;
}

export function sanitizeRoomPrefixPreview(roomName: string): string {
  const cleaned = roomName
    .trim()
    .replace(/[^a-zA-Z0-9_\-\u4e00-\u9fa5]/g, '_')
    .replace(/_+/g, '_')
    .replace(/^_+|_+$/g, '');
  return cleaned || 'Room';
}
