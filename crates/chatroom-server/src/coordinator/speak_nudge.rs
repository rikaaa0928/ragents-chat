use rand::Rng;

const AUTO_NUDGE_PREFIXES: &[&str] = &[
    "[系统提醒 @",
    "[发言确认 @",
    "[按需提醒 @",
    "[互动收尾提示 @",
    "[轻量提示 @",
    "[状态同步提醒 @",
    "[Reminder @",
    "[Speak Check @",
    "[Optional Reply @",
    "[Wrap-up Check @",
    "[Quick Nudge @",
    "[Sync Check @",
];

const AUTO_NUDGE_TEMPLATES: &[&str] = &[
    "[系统提醒 @{name}] 本轮有群聊互动但未调用 chatroom_speak（内部输出他人不可见）。如需汇报总结或回复请调用它；若确实无需公开回复，不调用直接结束即可。",
    "[发言确认 @{name}] 你刚处理完点名或实时消息，尚未在聊天室发言。需要同步进展、结论或答复时请调用 chatroom_speak；无需发言则保持静默结束。",
    "[按需提醒 @{name}] 群内无法看到你的内部思考。若有要反馈给用户或队友的内容，请调用 chatroom_speak；若认为无需补充，无需勉强调用，直接结束。",
    "[互动收尾提示 @{name}] 检测到本轮存在对话互动但未公开发言。需给出总结、答复或继续派活时请调 chatroom_speak；若任务已闭环无需发言，直接跳过。",
    "[轻量提示 @{name}] 你的内部输出不会发送到聊天室。请按需判断：需要回复用户或队友就调 chatroom_speak；不需要发言的话不用调用，直接结束本轮。",
    "[状态同步提醒 @{name}] 本轮尚未调用 chatroom_speak。如任务结果需要向提问方或用户反馈，请补充发言；确认无需公开消息时可静默结束。",
    "[Reminder @{name}] This turn had chat interaction without chatroom_speak (internal output is private). Call it if you need to reply or report back; otherwise finish silently.",
    "[Speak Check @{name}] You handled a mention or live message with no public post. Use chatroom_speak if an update, summary, or reply is needed; skip it if unnecessary.",
    "[Optional Reply @{name}] Room members cannot see internal output. Call chatroom_speak only if you have results or a reply to share; otherwise end the turn without calling it.",
    "[Wrap-up Check @{name}] Chat interaction occurred, but chatroom_speak wasn't called. Post via chatroom_speak if you owe the user or teammates feedback; if not needed, stay silent.",
    "[Quick Nudge @{name}] Call chatroom_speak on demand if you should report outcomes or respond to the room. If no reply is necessary, take no action and simply finish.",
    "[Sync Check @{name}] No chatroom_speak call was made after this interaction. Share a brief reply or summary if helpful to the user or team; otherwise feel free to conclude silently.",
];

pub fn is_auto_nudge_text(text: &str) -> bool {
    AUTO_NUDGE_PREFIXES.iter().any(|p| text.contains(p))
}

pub(super) fn pick_auto_nudge_text(agent_name: &str, last_idx: &mut Option<usize>) -> String {
    let len = AUTO_NUDGE_TEMPLATES.len();
    let mut rng = rand::thread_rng();
    let idx = if len <= 1 {
        0
    } else if let Some(prev) = *last_idx {
        let pick = rng.gen_range(0..(len - 1));
        if pick >= prev {
            pick + 1
        } else {
            pick
        }
    } else {
        rng.gen_range(0..len)
    };
    *last_idx = Some(idx);
    AUTO_NUDGE_TEMPLATES[idx].replace("{name}", agent_name)
}
