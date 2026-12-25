import React from 'react';
import {
  ChatPrincipal,
  InspectorSnapshot,
  ManagerSettings,
  RoomAgent,
  RoomDetailResponse,
} from '../types';

export const isMobileViewport = () =>
  typeof window !== 'undefined' && window.innerWidth < 768;

export interface AppSharedRefs {
  globalEsRef: React.MutableRefObject<EventSource | null>;
  roomEsRef: React.MutableRefObject<EventSource | null>;
  inspectorEsRef: React.MutableRefObject<EventSource | null>;
  inspectorAbortRef: React.MutableRefObject<AbortController | null>;
  inspectorRefreshTimerRef: React.MutableRefObject<number | null>;
  pendingPoolRefreshTimerRef: React.MutableRefObject<number | null>;
  currentRoomIdRef: React.MutableRefObject<string | null>;
  currentDetailRef: React.MutableRefObject<RoomDetailResponse | null>;
  selectedMentionsRef: React.MutableRefObject<Set<string>>;
  leadAutoPreselectedRef: React.MutableRefObject<boolean>;
  principalRef: React.MutableRefObject<ChatPrincipal | null>;
  managerSettingsRef: React.MutableRefObject<ManagerSettings>;
  inspectorSnapRef: React.MutableRefObject<InspectorSnapshot | null>;
  authTokenRef: React.MutableRefObject<string>;
  inspectedAgentIdRef: React.MutableRefObject<string | null>;
  inspectedSessionIdRef: React.MutableRefObject<string | null>;
  inspectorColumnOpenRef: React.MutableRefObject<boolean>;
  workbenchOpenRef: React.MutableRefObject<boolean>;
  workbenchTabRef: React.MutableRefObject<string>;
}

export function mergeGlobalAgentIntoRoom(
  roomId: string,
  globalAg: RoomAgent
): RoomAgent {
  const badge = (globalAg.joined_rooms || []).find((jr) => jr.room_id === roomId);
  return {
    ...globalAg,
    room_id: roomId,
    last_delivered_seq: badge ? badge.last_delivered_seq : globalAg.last_delivered_seq,
    waiting_here_count: badge ? badge.waiting_mention_count : globalAg.waiting_here_count,
    is_locked_here: Boolean(globalAg.is_locked && globalAg.active_room_id === roomId),
  };
}

function reuseUnchangedArrayElements<T>(prev: T[], next: T[]): T[] {
  if (prev.length === next.length && JSON.stringify(prev) === JSON.stringify(next)) {
    return prev;
  }
  return next.map((item, idx) => {
    const prevItem = prev[idx];
    if (prevItem !== undefined && JSON.stringify(prevItem) === JSON.stringify(item)) {
      return prevItem;
    }
    return item;
  });
}

export function mergeInspectorSnapshot(
  prev: InspectorSnapshot | null,
  next: InspectorSnapshot
): InspectorSnapshot {
  if (!prev || prev.selected_session_id !== next.selected_session_id) {
    return next;
  }
  const prevItems = prev.context?.effective_items || [];
  const nextItems = next.context?.effective_items || [];
  const mergedItems = reuseUnchangedArrayElements(prevItems, nextItems);

  const prevTimestamps = prev.item_timestamps || [];
  const nextTimestamps = next.item_timestamps || [];
  const mergedTimestamps = reuseUnchangedArrayElements(prevTimestamps, nextTimestamps);

  const prevEvents = prev.events || [];
  const nextEvents = next.events || [];
  const mergedEvents = reuseUnchangedArrayElements(prevEvents, nextEvents);

  const sameAgent = JSON.stringify(prev.agent) === JSON.stringify(next.agent);
  const sameQueues =
    JSON.stringify(prev.message_queues) === JSON.stringify(next.message_queues);
  const samePerms =
    JSON.stringify(prev.pending_permissions) === JSON.stringify(next.pending_permissions);
  const samePermSummary =
    JSON.stringify(prev.permission_summary) === JSON.stringify(next.permission_summary);
  const sameSchedules =
    JSON.stringify(prev.schedules) === JSON.stringify(next.schedules);
  const sameSession =
    JSON.stringify(prev.session) === JSON.stringify(next.session);
  const sameBatches =
    JSON.stringify(prev.context?.local_batches) ===
    JSON.stringify(next.context?.local_batches);
  const sameBgProcesses =
    JSON.stringify(prev.background_processes) ===
    JSON.stringify(next.background_processes);

  return {
    ...next,
    agent: sameAgent ? prev.agent : next.agent,
    session: sameSession ? prev.session : next.session,
    pending_permissions: samePerms ? prev.pending_permissions : next.pending_permissions,
    context: {
      effective_items: mergedItems,
      local_batches: sameBatches
        ? prev.context?.local_batches
        : next.context?.local_batches,
    },
    item_timestamps: mergedTimestamps,
    events: mergedEvents,
    message_queues: sameQueues ? prev.message_queues : next.message_queues,
    permission_summary: samePermSummary
      ? prev.permission_summary
      : next.permission_summary,
    schedules: sameSchedules ? prev.schedules : next.schedules,
    background_processes: sameBgProcesses
      ? prev.background_processes
      : next.background_processes,
  };
}

export const DEFAULT_MANAGER_SETTINGS: ManagerSettings = {
  manager_model: '',
  default_agent_model: '',
  default_reasoning_effort: null,
  default_reasoning_summary: null,
  default_node_id: null,
  default_workspace_root: null,
  max_agent_relay_depth: 0,
  default_agent_room_lock_secs: 3600,
  default_agent_join_context_limit: 10,
  default_room_page_size: 50,
  manager_system_prompt: '',
};

