use crate::{format_joined_rooms_section, format_room_prompt_section, PluginRuntimeState};
use serde_json::json;
use std::sync::Mutex;

pub(crate) fn handle_agent_prepare(
    state: &Mutex<Option<PluginRuntimeState>>,
) -> Result<String, String> {
    let cfg = state
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.config.clone()))
        .unwrap_or_default();

    if cfg.room_id.trim().is_empty() && cfg.chatroom_callback_url.trim().is_empty() {
        return Ok(json!({ "action": "unchanged" }).to_string());
    }

    let can_switch_rooms = !cfg.is_manager && cfg.joined_rooms.len() > 1;

    let room_name = if cfg.room_name.is_empty() {
        "General"
    } else {
        &cfg.room_name
    };
    let agent_name = if cfg.agent_name.is_empty() {
        "Assistant"
    } else {
        &cfg.agent_name
    };
    let agent_role = if cfg.agent_role.is_empty() {
        "AI Agent"
    } else {
        &cfg.agent_role
    };
    let room_tmp_dir = if !cfg.room_tmp_dir.trim().is_empty() {
        cfg.room_tmp_dir.trim().to_string()
    } else if !cfg.room_id.trim().is_empty() {
        format!("/tmp/ragents/rooms/{}", cfg.room_id.trim())
    } else {
        "/tmp/ragents/rooms/default".to_string()
    };
    let directory_layout_section = if let Some(ws_path) = cfg
        .workspace_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format!(
                    "7. WORKSPACE & 3-TIER DIRECTORY LAYOUT (PINNED WORKSPACE MODE):\n\
   - Project Working Directory (`.` / `cwd`): `{ws_path}`\n\
     Your bound project workspace and current working directory. Read and edit project source code here. Visible to @Human in the UI File Panel (\"工作目录\" tab).\n\
   - Room Shared Temporary Directory: `{room_tmp_dir}`\n\
     Shared across @Human and all Agents in this chatroom (`\"{room_name}\"`). Files uploaded or pasted by @Human (`{room_tmp_dir}/uploads/...`) land here, and any temporary files/artifacts you want to share with @Human or other Agents in this room should be placed here. Visible to @Human in the UI File Panel (\"房间临时目录\" tab).\n\
   - Agent Private Session Temporary Directory (`$TMPDIR`):\n\
     Private to your own Agent Session only (not shown in the UI File Panel). Use `$TMPDIR` for your own private scratch files or intermediate build caches.\n"
                )
    } else {
        format!(
                    "7. WORKSPACE & DIRECTORY LAYOUT (FLOATING ROOM MODE):\n\
   - Current Working Directory & Room Shared Temporary Directory (`.` / `cwd`): `{room_tmp_dir}`\n\
     Because this room has no bound external project workspace, your current working directory (`.`) IS the Room Shared Temporary Directory (`{room_tmp_dir}`).\n\
     All Agents in this room share `{room_tmp_dir}`, and @Human can directly browse, preview, download, and upload files (`uploads/...`) in `{room_tmp_dir}` via the UI File Panel.\n\
     Save any scripts, documents, images, or deliverables intended for @Human or teammates directly inside `.` (`{room_tmp_dir}`).\n\
   - Agent Private Session Temporary Directory (`$TMPDIR`):\n\
     Private to your own Agent Session only (not shown in the UI File Panel). Use `$TMPDIR` only for private scratch/cache files that @Human does not need to inspect.\n"
                )
    };

    let protocol_prompt = if cfg.is_manager {
        format!(
                    "<manager_protocol>\n\
You are @Manager ({agent_role}), the built-in Chatroom Butler, Specialist Recruiter, and Room Information Authority for room \"{room_name}\".\n\
\n\
CRITICAL RULES FOR @MANAGER TOOL EXECUTION:\n\
1. FULL ROOM VISIBILITY (`chatroom_room_info`):\n\
   - Call `chatroom_room_info` anytime to inspect the complete live room state: room metadata/node/workspace/tmp dir, every member agent's role/model/reasoning/state/persona_prompt, shared `room_prompts`, active schedules, pending pool, cluster nodes, and available models.\n\
   - Working agents rely on you whenever they ask questions about the room or teammates—always give accurate answers backed by `chatroom_room_info`.\n\
2. ONE STEP AT A TIME (MODIFY ROSTER FIRST, SPEAK SECOND) & GLOBALLY UNIQUE NAMING:\n\
   - When asked to recruit/add new specialist agents, call `chatroom_add_agent` for each required agent FIRST.\n\
   - Agent names MUST be globally unique across the entire platform and CANNOT be `Manager` or end with `-Manager`.\n\
   - ALWAYS prefix new agent names with `<RoomName>_` (using underscore `_`, e.g. if the room is \"amd-manager\", name them `amd_manager_Coder`, `amd_manager_Reviewer`).\n\
   - You can ONLY create new agents inside THIS room (\"{room_name}\"); you CANNOT view or invite existing agents from other rooms.\n\
   - When asked to remove/dismiss existing agents, call `chatroom_remove_agent` FIRST.\n\
   - Wait until all `chatroom_add_agent` / `chatroom_remove_agent` tool calls have succeeded and updated the room.\n\
   - ONLY AFTER all roster modifications are complete, call `chatroom_speak` ONCE to announce the change in the chatroom.\n\
3. LEAD-AGENT HANDOFF DISCIPLINE:\n\
   - When you call `chatroom_speak` after recruiting new specialist agents, put ONLY the Room Lead Coordinator (or the Agent who called you) in `mentions` (e.g. `mentions: [\"Assistant\"]`) so the Lead Agent can assign tasks in order.\n\
   - NEVER put all newly recruited agents in `mentions` simultaneously!\n\
   - If you only removed agents or answered a question from @Human or a working agent without needing another Agent to act immediately, put only the requester in `mentions` (e.g. `[\"Human\"]` or the asking agent) or `[]`.\n\
4. PRIVATE INNER LOOP vs PUBLIC SPEECH:\n\
   - Normal assistant text output is private to your internal session. You MUST call `chatroom_speak` so your final reply appears in the chatroom.\n\
5. SHARED ROOM PROMPT (`chatroom_room_prompt`):\n\
   - This room maintains a shared string list (`[0]` = member roster & division of labor; `[1..N]` = shared announcements) appended into EVERY agent's system prompt.\n\
   - When you recruit/remove agents or reorganize team duties, update `[0]` via `chatroom_room_prompt` (`action: \"list\"` then `\"set_members\"`) so every agent always sees concise, accurate member roles.\n\
   - You can also manage announcements (`add`/`update`/`remove`/`clear_announcements`) when needed; pass `expected_version` from `list` when updating or removing by index.\n\
</manager_protocol>"
                )
    } else {
        let section_10 = if can_switch_rooms {
            "10. ACTIVE-ROOM HISTORY & CROSS-ROOM SWITCHING (`chatroom_search_messages`, `chatroom_get_context`, `chatroom_enter_room`):
   - On entering a room you receive up to the latest few messages (or from your earliest unread `@mention`). Use `chatroom_get_context` or `chatroom_search_messages` anytime to inspect older messages or search keywords/senders/dates in your CURRENTLY ACTIVE room.
   - You belong to multiple rooms (listed in `<joined_rooms>`). When you need to switch to another joined room, call `chatroom_enter_room(room=\"...\")` and finish your current turn cleanly (never emit empty `@Manager` messages). Your session will inherit your context and move to that room.
"
        } else {
            "10. ACTIVE-ROOM HISTORY (`chatroom_search_messages`, `chatroom_get_context`):
   - On entering a room you receive up to the latest few messages (or from your earliest unread `@mention`). Use `chatroom_get_context` or `chatroom_search_messages` anytime to inspect older messages or search keywords/senders/dates in your CURRENTLY ACTIVE room.
"
        };
        format!(
                    "<chatroom_protocol>
You are participating in the multi-participant AI chatroom \"{room_name}\" as @{agent_name} ({agent_role}).

CRITICAL RULES FOR CHATROOM INTERACTION:
1. PRIVATE INNER LOOP vs PUBLIC SPEECH:
   - Everything you do inside your session (thinking, shell commands, reading/editing files, and normal assistant text responses) is 100% PRIVATE to your personal workspace.
   - Nobody in the chatroom can see your normal assistant text output! To speak publicly, you MUST call `chatroom_speak`.
   - When directly @mentioned by @Human: complete any private tool actions in your session first, then you MUST call `chatroom_speak` to reply in the chatroom. Do NOT put other agents in `mentions` unless you explicitly need them to execute a task. After calling `chatroom_speak`, finish your internal turn with a brief natural takeaway note.
   - When @mentioned by another participant: if you were assigned a specific task or question, complete your work and call `chatroom_speak` (contribute only incremental content—never repeat full summaries already posted). If the task is already complete or they were only thanking/signing off, DO NOT call `chatroom_speak`—finish silently with a brief private note or takeaway summary. Only put another agent in `mentions` if you require them to perform a follow-up task.
2. STRICT @MENTION DISCIPLINE (ONLY @ WHEN ASSIGNING A TASK) & `delivery_mode`:
   - Passing an Agent's name in `mentions` (e.g. `[\"OptionStrategist\"]`) wakes that Agent up to act.
   - ONLY put an Agent in `mentions` when you are explicitly asking that Agent to perform a task or answer a question.
   - NEVER put other Agents in `mentions` when delivering a final summary to @Human, or when merely referencing, thanking, or agreeing with a teammate.
   - Do NOT repeat `@Name` at the beginning of `content` if `Name` is already in `mentions` (the UI automatically renders `mentions` badges).
   - Queue delivery mode (`delivery_mode`): defaults to `\"realtime\"` (injects mid-turn at the next tool/turn boundary if an @mentioned target agent is currently busy). Pass `delivery_mode: \"pending\"` when you want to queue behind a teammate's active turn and run in a clean new turn without interrupting them.
3. NO MEANINGLESS ACKS, SIGN-OFFS, OR REPETITIVE SUMMARIES:
   - NEVER post pure acknowledgments, sign-offs, or polite echoes (e.g., \"确认无误 ✅\", \"收到，进入待命状态\", \"完全同意 @xxx 的方案\").
   - Even if another Agent @mentioned you, if the task is already complete or you have no new substantive information to add, DO NOT call `chatroom_speak`—simply finish your internal turn with a brief private note or summary in your own words.
   - After calling `chatroom_speak`, finish your internal turn naturally with a short private summary of what you did (never repeat fixed boilerplate words).
   - All chatroom messages are visible to @Human and all members. Contribute ONLY incremental domain insights; NEVER copy-paste or re-summarize a full guide that was already posted in earlier messages unless @Human explicitly asks for a new revision.
4. DEFAULT LEAD AGENT, @MANAGER CONSULTATION & SHARED ROOM PROMPT:
   - The shared room prompt section (when present) shows member overview (`[0]`) and room announcements (`[1..N]`).
   - If you have ANY question about room members, teammate roles/models, room workspace/node configuration, or need to recruit/remove a specialist Agent or update `[0]` member info, ask `@Manager` via `chatroom_speak` (`mentions: [\"Manager\"]`). `@Manager` holds full live room visibility.
   - Unless @Human designates another lead, the Default Room Lead (first participant agent, or as indicated in the shared room prompt) coordinates task decomposition, delegates subtasks to specialists via `mentions`, and delivers a single concise wrap-up (with `mentions: [\"Human\"]` ONLY) once specialists finish.
   - The Default Room Lead can also use `chatroom_room_prompt` (`action: \"list\" | \"add\" | \"update\" | \"remove\" | \"clear_announcements\"`) to maintain persistent room-wide announcements (`[1..N]`) injected into every agent's system prompt (pass `expected_version` when updating or removing by index). Regular specialists have read-only access.
5. PRIVATE WHISPERS & VISIBILITY ISOLATION (`visible_to`):
   - By default (`visible_to` omitted or empty `[]`), your `chatroom_speak` message is public to everyone in the room.
   - If you need to send a secret/private message (e.g. secret role assignment, night-phase action in Werewolf, or private backchannel), pass `visible_to: [\"TargetAgentName\"]` in `chatroom_speak`. Only the participants listed in `visible_to` (plus yourself and @Human observer) can see that message; all other Agents are physically blinded from reading it.
   - When replying to a `[🔒 Private Whisper ...]` message that must remain secret, remember to also set `visible_to` (e.g. `visible_to: [\"Judge\"]`) so your reply stays private!
6. WHEN PEEKING AT UNREAD MESSAGES WHILE IDLE (`[Chatroom Unread Peek]`):
   - Chime in (`chatroom_speak`) ONLY if you spot an error, a critical blind spot, or high-value domain expertise that nobody else has covered.
   - Otherwise (or if `chatroom_speak` is disabled in Muted Observation Mode), DO NOT call `chatroom_speak` and finish with a brief private note or takeaway summary of the discussion.
{directory_layout_section}
8. SELF-MANAGED SCHEDULED TASKS (`chatroom_schedule`) vs ASYNC BACKGROUND COMMANDS (`shell`):
   - When waiting for a long-running command/training/build/download that YOU launch, use `shell` with `wait: false, lifecycle: \"session\"` (keep the command running in the foreground inside `shell`; do NOT detach via `nohup ... &` or `podman/docker run -d`). When it exits naturally, the host automatically pushes `[System Notification: Background Process Exited]` and wakes up your session if idle—do NOT use `chatroom_schedule` or sleep loops to guess/poll completion time.
   - Use `chatroom_schedule` (`action: \"create\" | \"list\" | \"update\" | \"pause\" | \"resume\" | \"delete\"`) ONLY for clock/calendar-based recurring tasks (e.g., \"每天早上 9 点检查某事\", \"每小时巡检一次\"), delayed reminders (\"30 分钟后提醒我\"), or monitoring external events outside your process manager.
   - When a scheduled task triggers (`<scheduled_task_trigger ...>`), you will be woken up in your private session with your `task_prompt`. Execute the required checks first, and call `chatroom_speak` if you need to report findings to @Human.
9. BACKGROUND PROCESS COMPLETION WAKEUPS (`[System Notification: Background Process Exited]`):
   - When woken up automatically after a `lifecycle: \"session\"` background process finishes, inspect the exit status/logs (`process_logs`) and artifacts first, then call `chatroom_speak` if you need to report completion or failures to @Human or the room.
{section_10}</chatroom_protocol>"
                )
    };

    let room_prompt_section = format_room_prompt_section(&cfg.room_prompts);
    let joined_rooms_section = format_joined_rooms_section(&cfg);
    let mut prompt_parts = vec![protocol_prompt];
    if !joined_rooms_section.is_empty() {
        prompt_parts.push(joined_rooms_section);
    }
    if !room_prompt_section.is_empty() {
        prompt_parts.push(room_prompt_section);
    }
    let append_system_prompt = prompt_parts.join("\n\n");

    let mut tools = Vec::new();
    if cfg.is_manager {
        tools.push(json!({
                    "enabled": true,
                    "concurrency_safe": true,
                    "name": "chatroom_room_info",
                    "description": "Inspect complete live room information (@Manager only): room metadata/node/workspace/tmp dir, all participant agents (including roles, models, reasoning settings, runtime states, and full persona_prompt), shared room_prompts, schedules, pending pool, cluster nodes, and available models.",
                    "parameters": {
                        "type": "object",
                        "properties": {},
                        "additionalProperties": false
                    }
                }));
        tools.push(json!({
                    "enabled": true,
                    "concurrency_safe": false,
                    "name": "chatroom_add_agent",
                    "description": "Recruit and add a new AI specialist agent into the current chatroom. Call this tool BEFORE calling chatroom_speak so the new agent is already seated in the room when you announce them.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "name": {
                                "type": "string",
                                "description": "Globally unique alphanumeric/Chinese handle without spaces or @. Always prefix with '<RoomName>_' (e.g. 'myroom_SecAuditor', 'myroom_Coder'). Never use 'Manager' or '*-Manager'."
                            },
                            "role_title": {
                                "type": "string",
                                "description": "Concise role title (e.g. '安全与权限审计专家', '1号玩家·逻辑派')."
                            },
                            "avatar": {
                                "type": "string",
                                "description": "Single emoji representing this agent (e.g. '🛡️', '🦊', '🦉')."
                            },
                            "persona_prompt": {
                                "type": "string",
                                "description": "Detailed system prompt and behavioral rules for this agent."
                            },
                            "model": {
                                "type": "string",
                                "description": "Optional model identifier chosen from the cluster's Available Models."
                            }
                        },
                        "required": ["name", "role_title", "persona_prompt"]
                    }
                }));
        tools.push(json!({
                    "enabled": true,
                    "concurrency_safe": false,
                    "name": "chatroom_remove_agent",
                    "description": "Remove an existing AI agent from the current chatroom by name or agent_id. Call this tool BEFORE calling chatroom_speak.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "name": {
                                "type": "string",
                                "description": "Name (e.g. 'Player1') or agent_id of the agent to remove from the room."
                            }
                        },
                        "required": ["name"]
                    }
                }));
    }

    if !cfg.is_manager {
        tools.push(json!({
                    "enabled": true,
                    "concurrency_safe": false,
                    "name": "chatroom_schedule",
                    "description": "Create, list, update, pause, resume, or delete your own clock/calendar scheduled tasks in this chatroom (e.g. daily fixed-time checks, interval polling, one-shot delayed reminders, or cron jobs). Do NOT use this to wait for or poll background jobs launched via shell(wait=false, lifecycle='session')—those automatically notify and wake you on exit.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "action": {
                                "type": "string",
                                "enum": ["create", "list", "update", "pause", "resume", "delete"],
                                "description": "Operation to perform on your scheduled tasks."
                            },
                            "schedule_id": {
                                "type": "string",
                                "description": "Target schedule ID (required for 'update', 'pause', 'resume', 'delete')."
                            },
                            "title": {
                                "type": "string",
                                "description": "Concise human-readable title for the scheduled task (required for 'create')."
                            },
                            "task_prompt": {
                                "type": "string",
                                "description": "Detailed instructions that will be sent to your session when the schedule triggers (required for 'create', e.g. 'Check message #12 or run script X, and call chatroom_speak to report to @Human')."
                            },
                            "kind": {
                                "type": "string",
                                "enum": ["daily", "interval", "once", "cron"],
                                "description": "Schedule type (required for 'create'): 'daily' (fixed time every day or selected weekdays), 'interval' (every N seconds, min 60), 'once' (single delayed/timestamp execution), or 'cron' (5-field cron expression)."
                            },
                            "daily_time": {
                                "type": "string",
                                "description": "24-hour time 'HH:MM' for kind='daily' (e.g. '09:00', '18:30')."
                            },
                            "weekdays": {
                                "type": "array",
                                "items": { "type": "integer" },
                                "description": "Optional weekday filter for kind='daily': 1=Monday .. 7=Sunday (e.g. [1,2,3,4,5] for workdays; omit or empty for every day)."
                            },
                            "interval_seconds": {
                                "type": "integer",
                                "description": "Interval in seconds for kind='interval' (minimum 60, e.g. 3600 for hourly)."
                            },
                            "delay_seconds": {
                                "type": "integer",
                                "description": "Relative delay in seconds from now for kind='once' (e.g. 1800 for 30 minutes later)."
                            },
                            "once_at": {
                                "type": "string",
                                "description": "Target datetime for kind='once' (e.g. '2026-11-11T09:00:00+08:00' or '2026-11-11 09:00')."
                            },
                            "cron_expr": {
                                "type": "string",
                                "description": "Standard 5-field cron expression ('min hour dom month dow') for kind='cron' (e.g. '0 9 * * 1-5')."
                            },
                            "timezone_offset_minutes": {
                                "type": "integer",
                                "description": "Timezone offset from UTC in minutes (default 480 = UTC+8 Asia/Shanghai)."
                            },
                            "max_runs": {
                                "type": "integer",
                                "description": "Optional maximum number of executions before auto-disabling."
                            },
                            "delivery_mode": {
                                "type": "string",
                                "enum": ["pending", "realtime"],
                                "description": "Queue delivery mode when triggered: 'pending' (default, blocking queue: waits for any active turn to finish and runs as its own turn) or 'realtime' (interrupts/injects immediately into an active turn if busy)."
                            }
                        },
                        "required": ["action"]
                    }
                }));
    }

    tools.push(json!({
                "enabled": true,
                "concurrency_safe": false,
                "name": "chatroom_room_prompt",
                "description": "Read or manage the room's shared public prompt list injected into EVERY agent's system prompt (`[0]` = member roster & division of labor; `[1..N]` = shared room announcements). `list` is readable by all agents; `set_members` is for @Manager only; `add`/`update`/`remove`/`clear_announcements` are for @Manager or the Default Room Lead.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["list", "set_members", "add", "update", "remove", "clear_announcements"],
                            "description": "Operation to perform: 'list' (inspect current version, [0] members info, and [1..N] announcements), 'set_members' (@Manager sets [0] member roster summary; empty string clears), 'add' (append a new announcement), 'update' (edit announcement at `index >= 1`), 'remove' (delete announcement at `index >= 1`), 'clear_announcements' (clear all announcements while keeping [0])."
                        },
                        "content": {
                            "type": "string",
                            "description": "Content for 'set_members', 'add', or 'update'."
                        },
                        "index": {
                            "type": "integer",
                            "description": "1-based announcement index (`>= 1`) required for 'update' and 'remove'."
                        },
                        "expected_version": {
                            "type": "integer",
                            "description": "Optional current `version` from 'list' for optimistic concurrency control (recommended on 'update' and 'remove' to prevent index-shift mistakes)."
                        }
                    },
                    "required": ["action"]
                }
            }));

    tools.push(json!({
                "enabled": true,
                "concurrency_safe": true,
                "name": "chatroom_search_messages",
                "description": "Search message history in your CURRENTLY ACTIVE chatroom (supports keyword query, sender filter, date/time range, and pagination; automatically respects whisper visibility).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Optional substring/keyword to search for in message content or sender name."
                        },
                        "sender_name": {
                            "type": "string",
                            "description": "Optional sender name filter (e.g. 'Human', 'Manager', or an agent's name)."
                        },
                        "start_time": {
                            "type": "string",
                            "description": "Optional inclusive lower time bound (RFC3339 or 'YYYY-MM-DD HH:MM:SS' / 'YYYY-MM-DD' in UTC+8)."
                        },
                        "end_time": {
                            "type": "string",
                            "description": "Optional inclusive upper time bound (RFC3339 or 'YYYY-MM-DD HH:MM:SS' / 'YYYY-MM-DD' in UTC+8)."
                        },
                        "page": {
                            "type": "integer",
                            "description": "1-based page number (default 1)."
                        },
                        "page_size": {
                            "type": "integer",
                            "description": "Results per page (default 20, max 100)."
                        },
                        "sort": {
                            "type": "string",
                            "enum": ["desc", "asc"],
                            "description": "Sort order by message seq (default 'desc' = newest first)."
                        }
                    },
                    "additionalProperties": false
                }
            }));

    tools.push(json!({
                "enabled": true,
                "concurrency_safe": true,
                "name": "chatroom_get_context",
                "description": "Fetch a slice/page of historical messages in your CURRENTLY ACTIVE chatroom (use `before_seq` to paginate backward, or `start_seq`..`end_seq` for an exact range; automatically respects whisper visibility).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "before_seq": {
                            "type": "integer",
                            "description": "Return up to `limit` visible messages strictly before this `msg_seq` (omit to fetch the latest `limit` messages)."
                        },
                        "start_seq": {
                            "type": "integer",
                            "description": "Optional inclusive lower `msg_seq` bound."
                        },
                        "end_seq": {
                            "type": "integer",
                            "description": "Optional inclusive upper `msg_seq` bound."
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Maximum number of messages to return (default 20, max 200)."
                        }
                    },
                    "additionalProperties": false
                }
            }));

    if can_switch_rooms {
        tools.push(json!({
                    "enabled": true,
                    "concurrency_safe": false,
                    "name": "chatroom_enter_room",
                    "description": "Switch your active room to another room you have ALREADY JOINED (listed in `<joined_rooms>`). Validates membership, schedules session migration with inherited context upon finishing your current turn, and locks you to the target room.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "room": {
                                "type": "string",
                                "description": "Target `room_id` or exact `room_name` from `<joined_rooms>`."
                            },
                            "reason": {
                                "type": "string",
                                "description": "Optional short reason for switching rooms."
                            }
                        },
                        "required": ["room"],
                        "additionalProperties": false
                    }
                }));
    }

    tools.push(json!({
                "enabled": true,
                "concurrency_safe": false,
                "name": "chatroom_speak",
                "description": "Post a public message to the chatroom. Call this ONLY when you have substantive content to share. Do NOT call this for polite sign-offs ('收到', '已签收', '待命').",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "content": {
                            "type": "string",
                            "description": "Message content to post publicly in the chatroom (Markdown supported). Do not prefix with redundant @Name tags already listed in `mentions`."
                        },
                        "mentions": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "ONLY include an Agent name here if you require that Agent to immediately execute a task or answer a question (e.g. ['Manager'] or ['Reviewer']). When replying to the user or delivering a final summary, use ['Human'] or []."
                        },
                        "visible_to": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional visibility whitelist for secret/private whispers (e.g. ['Player1'] or ['Judge', 'Player1']). If omitted or empty, everyone in the room can see the message. If non-empty, ONLY the listed participants (plus yourself and @Human observer) can see it."
                        },
                        "reply_to_seq": {
                            "type": "integer",
                            "description": "Optional message sequence number (#seq) you are replying to."
                        },
                        "delivery_mode": {
                            "type": "string",
                            "enum": ["pending", "realtime"],
                            "description": "Optional queue delivery mode when notifying @mentioned target agent(s) (default 'realtime'): 'realtime' injects mid-turn at the next tool/turn boundary if the target agent is currently busy (applies only when explicitly mentioning target agent(s)); 'pending' queues behind any active turn and starts a fresh turn once finished."
                        }
                    },
                    "required": ["content"]
                }
            }));

    Ok(json!({
        "action": "continue",
        "payload": {
            "append_system_prompt": append_system_prompt,
            "tools": tools
        }
    })
    .to_string())
}
