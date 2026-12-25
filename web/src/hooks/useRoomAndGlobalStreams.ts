import React, { useCallback } from 'react';
import {
  InspectorSnapshot,
  RoomAgent,
  RoomDetailResponse,
  RoomListItem,
} from '../types';
import { LiveStreamBufferStore } from '../utils/liveStreamStore';
import { isManagerAgent } from '../utils/agentDisplay';
import { AppSharedRefs, mergeGlobalAgentIntoRoom } from './appHelpers';

interface UseRoomAndGlobalStreamsArgs {
  refs: AppSharedRefs;
  apiFetch: (path: string, options?: RequestInit) => Promise<any>;
  liveStreamStore: LiveStreamBufferStore;
  onReconnectResyncRef: React.MutableRefObject<() => void>;
  setRoomsList: React.Dispatch<React.SetStateAction<RoomListItem[]>>;
  setGlobalAgents: React.Dispatch<React.SetStateAction<RoomAgent[]>>;
  setCurrentDetail: React.Dispatch<React.SetStateAction<RoomDetailResponse | null>>;
  setSelectedMentions: React.Dispatch<React.SetStateAction<Set<string>>>;
  setLeadAutoPreselected: React.Dispatch<React.SetStateAction<boolean>>;
  setAgentActivities: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  setPeekStatusBanner: React.Dispatch<React.SetStateAction<string>>;
  setWorkbenchTab: React.Dispatch<React.SetStateAction<string>>;
  setWorkbenchOpen: React.Dispatch<React.SetStateAction<boolean>>;
  setInspectedAgentId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectedSessionId: React.Dispatch<React.SetStateAction<string | null>>;
  setInspectorSnap: React.Dispatch<React.SetStateAction<InspectorSnapshot | null>>;
  refreshInspectorProcesses: (agentId: string, sessionId?: string | null) => Promise<void>;
  schedulePendingPoolRefresh: (roomId: string, delayMs?: number) => void;
  scheduleInspectorRefresh: (agentId: string, sessionId?: string | null, delayMs?: number) => void;
  refreshInspectorQueues: (agentId: string) => Promise<void>;
  refreshInspectorSnapshot: (agentId: string, sessionId?: string | null, resetBuffers?: boolean) => Promise<void>;
}

export function useRoomAndGlobalStreams({
  refs,
  apiFetch,
  liveStreamStore,
  onReconnectResyncRef,
  setRoomsList,
  setGlobalAgents,
  setCurrentDetail,
  setSelectedMentions,
  setLeadAutoPreselected,
  setAgentActivities,
  setPeekStatusBanner,
  setWorkbenchTab,
  setWorkbenchOpen,
  setInspectedAgentId,
  setInspectedSessionId,
  setInspectorSnap,
  refreshInspectorProcesses,
  schedulePendingPoolRefresh,
  scheduleInspectorRefresh,
  refreshInspectorQueues,
  refreshInspectorSnapshot,
}: UseRoomAndGlobalStreamsArgs) {
  const {
    globalEsRef,
    roomEsRef,
    inspectorEsRef,
    currentRoomIdRef,
    currentDetailRef,
    selectedMentionsRef,
    leadAutoPreselectedRef,
    principalRef,
    inspectorSnapRef,
    inspectedAgentIdRef,
    inspectedSessionIdRef,
    inspectorColumnOpenRef,
  } = refs;

  const subscribeRoomStream = useCallback(
    (roomId: string) => {
      if (roomEsRef.current) {
        roomEsRef.current.close();
      }
      const es = new EventSource(`/api/v1/rooms/${roomId}/stream`);
      roomEsRef.current = es;

      es.onmessage = (e) => {
        try {
          const ev = JSON.parse(e.data);
          if (ev.type === 'message_posted') {
            setCurrentDetail((prev) => {
              if (!prev || prev.room.room_id !== roomId) return prev;
              if (prev.messages.some((m) => m.msg_seq === ev.message.msg_seq)) {
                return prev;
              }
              return {
                ...prev,
                messages: [...prev.messages, ev.message],
                total_messages: (prev.total_messages ?? prev.messages.length) + 1,
              };
            });
            setRoomsList((prev) =>
              prev.map((item) =>
                item.room.room_id === roomId
                  ? { ...item, last_message: ev.message }
                  : item
              )
            );
            if (inspectorColumnOpenRef.current && inspectedAgentIdRef.current) {
              scheduleInspectorRefresh(
                inspectedAgentIdRef.current,
                inspectedSessionIdRef.current,
                200
              );
            }
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'message_withdrawn') {
            setCurrentDetail((prev) => {
              if (!prev || prev.room.room_id !== roomId) return prev;
              return {
                ...prev,
                messages: prev.messages.filter((m) => m.msg_seq !== ev.msg_seq),
                total_messages: Math.max(
                  0,
                  (prev.total_messages ?? prev.messages.length) - 1
                ),
              };
            });
            if (inspectorColumnOpenRef.current && inspectedAgentIdRef.current) {
              scheduleInspectorRefresh(
                inspectedAgentIdRef.current,
                inspectedSessionIdRef.current,
                200
              );
            }
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'agent_queue_updated') {
            setCurrentDetail((prev) => {
              if (!prev || prev.room.room_id !== roomId) return prev;
              const patchAgent = (a: typeof prev.agents[number]) =>
                a.agent_id === ev.agent_id
                  ? {
                      ...a,
                      realtime_queue_count: ev.realtime_count,
                      pending_queue_count: ev.pending_count,
                    }
                  : a;
              return {
                ...prev,
                manager_agent: prev.manager_agent
                  ? patchAgent(prev.manager_agent)
                  : prev.manager_agent,
                agents: prev.agents.map(patchAgent),
              };
            });
            if (
              inspectorColumnOpenRef.current &&
              inspectedAgentIdRef.current === ev.agent_id
            ) {
              void refreshInspectorQueues(ev.agent_id);
            }
          } else if (ev.type === 'agent_updated') {
            if (ev.agent && isManagerAgent(ev.agent)) {
              setCurrentDetail((prev) =>
                prev ? { ...prev, manager_agent: ev.agent } : prev
              );
            } else if (ev.agent) {
              const prevAgents = currentDetailRef.current?.agents || [];
              if (prevAgents.length === 0) {
                setSelectedMentions(new Set([ev.agent.name]));
                setLeadAutoPreselected(true);
              }
              setCurrentDetail((prev) => {
                if (!prev) return prev;
                const idx = prev.agents.findIndex(
                  (a) => a.agent_id === ev.agent.agent_id
                );
                const nextAgents = [...prev.agents];
                if (idx >= 0) nextAgents[idx] = ev.agent;
                else nextAgents.push(ev.agent);
                return { ...prev, agents: nextAgents };
              });
              setRoomsList((list) =>
                list.map((r) => {
                  if (r.room.room_id !== roomId) return r;
                  const idx = r.agents.findIndex(
                    (a) => a.agent_id === ev.agent.agent_id
                  );
                  const nextAgents = [...r.agents];
                  if (idx >= 0) nextAgents[idx] = ev.agent;
                  else nextAgents.push(ev.agent);
                  return { ...r, agents: nextAgents };
                })
              );
            }
            if (
              ev.agent &&
              inspectedAgentIdRef.current === ev.agent.agent_id
            ) {
              setInspectorSnap((prev) =>
                prev ? { ...prev, agent: ev.agent } : prev
              );
            }
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'agent_removed') {
            const prevAgents = currentDetailRef.current?.agents || [];
            const removedAgent = prevAgents.find(
              (a) => a.agent_id === ev.agent_id
            );
            const nextAgentsPreview = prevAgents.filter(
              (a) => a.agent_id !== ev.agent_id
            );
            if (removedAgent) {
              setSelectedMentions((sel) => {
                if (!sel.has(removedAgent.name)) return sel;
                const nextSel = new Set(sel);
                nextSel.delete(removedAgent.name);
                if (nextSel.size === 0 && nextAgentsPreview.length > 0) {
                  nextSel.add(nextAgentsPreview[0].name);
                  setLeadAutoPreselected(true);
                }
                return nextSel;
              });
            }
            setCurrentDetail((prev) => {
              if (!prev) return prev;
              return {
                ...prev,
                agents: prev.agents.filter((a) => a.agent_id !== ev.agent_id),
              };
            });
            setRoomsList((list) =>
              list.map((r) =>
                r.room.room_id === roomId
                  ? {
                      ...r,
                      agents: r.agents.filter((a) => a.agent_id !== ev.agent_id),
                    }
                  : r
              )
            );
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'room_updated') {
            setCurrentDetail((prev) =>
              prev ? { ...prev, room: ev.room } : prev
            );
            setRoomsList((list) =>
              list.map((r) =>
                r.room.room_id === roomId ? { ...r, room: ev.room } : r
              )
            );
            schedulePendingPoolRefresh(roomId, 120);
          } else if (ev.type === 'peek_round_status') {
            const logEntry = {
              timestamp: new Date().toISOString(),
              status: ev.status,
            };
            setCurrentDetail((prev) => {
              if (!prev) return prev;
              const nextLogs = [...(prev.flow_logs || []), logEntry].slice(-120);
              return { ...prev, flow_logs: nextLogs };
            });
            setPeekStatusBanner(ev.status);
            setTimeout(() => {
              setPeekStatusBanner((cur) => (cur === ev.status ? '' : cur));
            }, 5000);
          } else if (ev.type === 'permission_alert') {
            inspectedAgentIdRef.current = ev.agent_id;
            inspectedSessionIdRef.current = null;
            setInspectedAgentId(ev.agent_id);
            setInspectedSessionId(null);
            setWorkbenchTab('inspector');
            setWorkbenchOpen(true);
            refreshInspectorSnapshot(ev.agent_id, null, false);
          } else if (ev.type === 'agent_activity') {
            setAgentActivities((prev) => {
              const nextActivity = ev.activity || '';
              if ((prev[ev.agent_id] || '') === nextActivity) return prev;
              return {
                ...prev,
                [ev.agent_id]: nextActivity,
              };
            });
          } else if (ev.type === 'agent_schedules_updated') {
            if (inspectedAgentIdRef.current === ev.agent_id) {
              setInspectorSnap((prev) =>
                prev && prev.agent.agent_id === ev.agent_id
                  ? { ...prev, schedules: ev.schedules || [] }
                  : prev
              );
            }
          }
        } catch (err) {
          console.error(err);
        }
      };
    },
    [
      refreshInspectorQueues,
      refreshInspectorSnapshot,
      scheduleInspectorRefresh,
      schedulePendingPoolRefresh,
    ]
  );

  const refreshGlobalAgents = useCallback(async () => {
    try {
      const list: RoomAgent[] = await apiFetch('/api/v1/agents');
      setGlobalAgents(list);
    } catch {
      // ignore transient errors
    }
  }, [apiFetch]);


  const subscribeGlobalStream = useCallback(() => {
    if (globalEsRef.current) {
      globalEsRef.current.close();
    }
    const es = new EventSource('/api/v1/events/stream');
    globalEsRef.current = es;
    let openedOnce = false;
    let sawError = false;
    es.onopen = () => {
      if (openedOnce && sawError) {
        sawError = false;
        onReconnectResyncRef.current();
      }
      openedOnce = true;
      sawError = false;
    };
    es.onerror = () => {
      sawError = true;
    };

    es.onmessage = (e) => {
      try {
        const ev = JSON.parse(e.data);
        if (ev.type === 'global_agent_updated' && ev.agent) {
          const ga: RoomAgent = ev.agent;
          setGlobalAgents((prev) => {
            const idx = prev.findIndex((x) => x.agent_id === ga.agent_id);
            if (idx >= 0) {
              const next = [...prev];
              next[idx] = ga;
              return next;
            }
            return [...prev, ga];
          });

          const joinedIds = new Set(
            (ga.joined_rooms || []).map((jr) => jr.room_id)
          );
          setRoomsList((list) =>
            list.map((r) => {
              const hasMembership = joinedIds.has(r.room.room_id);
              const idx = r.agents.findIndex((a) => a.agent_id === ga.agent_id);
              if (!hasMembership) {
                if (idx >= 0) {
                  return {
                    ...r,
                    agents: r.agents.filter((a) => a.agent_id !== ga.agent_id),
                  };
                }
                return r;
              }
              const scoped = mergeGlobalAgentIntoRoom(r.room.room_id, ga);
              const nextAgents = [...r.agents];
              if (idx >= 0) nextAgents[idx] = scoped;
              else nextAgents.push(scoped);
              return { ...r, agents: nextAgents };
            })
          );

          setCurrentDetail((prev) => {
            if (!prev) return prev;
            const rid = prev.room.room_id;
            const hasMembership = joinedIds.has(rid);
            const idx = prev.agents.findIndex((a) => a.agent_id === ga.agent_id);
            if (!hasMembership) {
              if (idx >= 0) {
                return {
                  ...prev,
                  agents: prev.agents.filter((a) => a.agent_id !== ga.agent_id),
                };
              }
              return prev;
            }
            const scoped = mergeGlobalAgentIntoRoom(rid, ga);
            const nextAgents = [...prev.agents];
            if (idx >= 0) nextAgents[idx] = scoped;
            else nextAgents.push(scoped);
            return { ...prev, agents: nextAgents };
          });

          // Cross-room Inspector follow-on-switch when agent switches active session/room
          if (inspectedAgentIdRef.current === ga.agent_id) {
            const prevSnapSession = inspectorSnapRef.current?.selected_session_id;
            const sessionSwitched =
              Boolean(prevSnapSession) &&
              prevSnapSession !== ga.active_session_id &&
              inspectedSessionIdRef.current === null;
            setInspectorSnap((prev) =>
              prev && prev.agent.agent_id === ga.agent_id
                ? { ...prev, agent: ga }
                : prev
            );
            if (sessionSwitched && inspectorColumnOpenRef.current) {
              void refreshInspectorSnapshot(ga.agent_id, null, false);
            }
          }
        } else if (ev.type === 'global_agent_removed' && ev.agent_id) {
          setGlobalAgents((prev) =>
            prev.filter((a) => a.agent_id !== ev.agent_id)
          );
          setRoomsList((list) =>
            list.map((r) => ({
              ...r,
              agents: r.agents.filter((a) => a.agent_id !== ev.agent_id),
            }))
          );
          setCurrentDetail((prev) =>
            prev
              ? {
                  ...prev,
                  agents: prev.agents.filter((a) => a.agent_id !== ev.agent_id),
                }
              : prev
          );
        } else if (ev.type === 'room_updated' && ev.room) {
          setRoomsList((list) => {
            const exists = list.some((r) => r.room.room_id === ev.room.room_id);
            if (!exists) {
              return [
                {
                  room: ev.room,
                  agents: [],
                  last_message: null,
                },
                ...list,
              ];
            }
            return list.map((r) =>
              r.room.room_id === ev.room.room_id ? { ...r, room: ev.room } : r
            );
          });
        } else if (ev.type === 'message_posted' && ev.message) {
          if (ev.room_id !== currentRoomIdRef.current) {
            setRoomsList((list) =>
              list.map((r) =>
                r.room.room_id === ev.room_id
                  ? { ...r, last_message: ev.message }
                  : r
              )
            );
          }
        }
      } catch {
        // ignore parse errors
      }
    };
  }, [refreshInspectorSnapshot]);

  return { subscribeRoomStream, refreshGlobalAgents, subscribeGlobalStream };
}
