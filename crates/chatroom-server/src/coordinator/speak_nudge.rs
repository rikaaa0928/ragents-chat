use rand::Rng;

const AUTO_NUDGE_PREFIXES: &[&str] = &[
    "[机制提示 @",
    "[静默确认 @",
    "[无新消息提示 @",
    "[常规确认 @",
    "[自动兜底 @",
    "[静默兜底 @",
    "[Routine Note @",
    "[Silent Check @",
    "[Fallback Note @",
    "[No-op Check @",
    "[Quiet Check @",
    "[Speak Fallback @",
];

const AUTO_NUDGE_TEMPLATES: &[&str] = &[
    "[机制提示 @{name}] 常规兜底（无新消息，非报错）：上轮文本仅自己可见。若你本就决定静默或等待，勿再思考或调用任何工具检查，直接结束即可；仅当漏发公开回复时补调 chatroom_speak。",
    "[静默确认 @{name}] 本条并非新群消息或异常提醒：上轮未调用 chatroom_speak。若本就无需发言，直接空回复结束，不必复查上下文或解释原因；确有公开回复遗漏再调用它。",
    "[无新消息提示 @{name}] 上轮普通输出不会发到聊天室。若你原本就选择静默/挂起等待，请直接结束本轮，无需调用工具核实；仅在忘了把结果发进群里时再调用 chatroom_speak。",
    "[常规确认 @{name}] 仅作机制确认（无新动态）：如需向群内公开汇报且刚才忘了调用 chatroom_speak，现在补调即可；若原本就打算不发言，请勿多想或自检，直接静默结束。",
    "[自动兜底 @{name}] 群内看不到内部输出，非任务异常。如你已判断当前无需发言，不用做任何工具查询或说明，直接结束本轮；仅当刚才漏调 chatroom_speak 时补发。",
    "[静默兜底 @{name}] 无新事件，仅防漏发提醒：已决定静默等待时请直接结束，不要重新拉取上下文或检查状态；只有在确实需要公开发言却未调 chatroom_speak 时才调用。",
    "[Routine Note @{name}] Benign check (no new message or error): plain text above isn't posted to the room. If staying silent/waiting is intentional, don't overthink or call any tools—just end silently. Only call chatroom_speak if you forgot to post a public reply.",
    "[Silent Check @{name}] No new room activity; you didn't call chatroom_speak. If you already chose not to speak, skip tool checks and explanations and end the turn immediately. Call chatroom_speak only if an intended public reply was missed.",
    "[Fallback Note @{name}] Not an error or new event—internal output stays private. If silence or waiting is your intended choice, finish immediately with no tool calls; only use chatroom_speak now if you meant to post publicly and forgot.",
    "[No-op Check @{name}] Plain text wasn't sent to chat. Already decided to stay quiet or wait? Do nothing, do not re-check context/status, and finish silently. Only call chatroom_speak if you actually forgot a public message.",
    "[Quiet Check @{name}] Routine anti-drop check (no new messages). If no public reply is needed, end right away without running tools or analyzing why; call chatroom_speak only if you intended to reply publicly.",
    "[Speak Fallback @{name}] Internal text isn't visible in chat (no error occurred). If you intentionally stayed silent, don't re-verify room/system state—simply conclude; otherwise call chatroom_speak to post your intended reply.",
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
