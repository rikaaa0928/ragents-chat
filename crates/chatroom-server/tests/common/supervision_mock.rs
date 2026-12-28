use async_trait::async_trait;
use openresponses_rust::{
    CreateResponseBody, FunctionCallStatus, Input, Item, MessageContent, MessageRole,
    ResponseResource,
};
use ragents_core::{make_openresponses_resource, CoreError, ModelBackend, ModelEndpointConfig};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

pub struct SupervisionModelBackend {
    pub nudges_seen: Arc<Mutex<Vec<(String, String)>>>,
    pub worker_silent_once: AtomicUsize,
    pub lead_summary_silent_once: AtomicUsize,
    pub hold_after_initial_speak: AtomicUsize,
    pub blocked_schedule_entered: Arc<tokio::sync::Notify>,
    pub blocked_schedule_release: Arc<tokio::sync::Notify>,
    pub spoke_then_blocked_entered: Arc<tokio::sync::Notify>,
    pub spoke_then_blocked_release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ModelBackend for SupervisionModelBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut all_user_texts = Vec::new();
        let mut last_item_is_tool_output = false;

        if let Some(Input::Items(ref items)) = request.input {
            for item in items {
                match item {
                    Item::Message { role, content, .. } if *role == MessageRole::User => {
                        let mut txt = String::new();
                        for part in content {
                            match part {
                                MessageContent::InputText { text }
                                | MessageContent::OutputText { text, .. }
                                | MessageContent::PlainText { text } => txt.push_str(text),
                                _ => {}
                            }
                        }
                        all_user_texts.push(txt);
                        last_item_is_tool_output = false;
                    }
                    Item::FunctionCallOutput { .. } => {
                        last_item_is_tool_output = true;
                    }
                    _ => {}
                }
            }
        }

        if last_item_is_tool_output {
            if self.hold_after_initial_speak.swap(0, Ordering::SeqCst) == 1 {
                self.spoke_then_blocked_entered.notify_waiters();
                self.spoke_then_blocked_release.notified().await;
            }
            return Ok(make_openresponses_resource(
                "resp_tool_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Done.")],
                None,
            ));
        }

        let latest_user = all_user_texts.last().cloned().unwrap_or_default();
        let prev_non_nudge_user = all_user_texts
            .iter()
            .rev()
            .find(|t| !chatroom_server::coordinator::is_auto_nudge_text(t))
            .cloned()
            .unwrap_or_default();

        if chatroom_server::coordinator::is_auto_nudge_text(&latest_user) {
            let target = if latest_user.contains("@Lead") {
                "Lead"
            } else {
                "Worker"
            };
            self.nudges_seen
                .lock()
                .unwrap()
                .push((target.to_string(), latest_user.clone()));

            if prev_non_nudge_user.contains("OPTIONAL_SILENT_ACK") {
                return Ok(make_openresponses_resource(
                    "resp_nudge_skip",
                    "gpt-4.1-mini",
                    vec![Item::assistant_message(
                        "Understood, no public reply needed.",
                    )],
                    None,
                ));
            }

            let (content, mentions) = if target == "Worker"
                && prev_non_nudge_user.contains("REALTIME_INTERJECT_DURING_SCHEDULE")
            {
                (
                    "UPGRADED_SCHEDULE_REPLY_AFTER_NUDGE: 已吸收日程期间的实时插话并补发回复。",
                    vec!["Human"],
                )
            } else if target == "Worker"
                && prev_non_nudge_user.contains("SECOND_REALTIME_AFTER_SPEAK")
            {
                (
                    "RECOVERED_AFTER_RESET_SPOKE_NUDGE: 已补充回应中途的新插话。",
                    vec!["Human"],
                )
            } else if target == "Worker" {
                ("WORKER_RESULT_FOR_LEAD: 子任务已完成。", vec!["Lead"])
            } else {
                (
                    "LEAD_FINAL_SUMMARY_FOR_USER: 已汇总 Worker 结果汇报给您。",
                    vec!["Human"],
                )
            };

            return Ok(make_openresponses_resource(
                "resp_nudge_reply",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_nudge_reply".into()),
                    call_id: format!("call_nudge_{}", uuid::Uuid::now_v7()),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": content,
                        "mentions": mentions,
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if latest_user.contains("Chatroom Direct Mention (@Lead)")
            && latest_user.contains("DELEGATE_TASK")
        {
            return Ok(make_openresponses_resource(
                "resp_lead_delegate",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_delegate".into()),
                    call_id: format!("call_del_{}", uuid::Uuid::now_v7()),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": "SUBTASK_FOR_WORKER: 请执行子任务并在完成后汇报给我。",
                        "mentions": ["Worker"],
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if latest_user.contains("Chatroom Direct Mention (@Worker)")
            && latest_user.contains("SUBTASK_FOR_WORKER")
            && self.worker_silent_once.fetch_add(1, Ordering::SeqCst) == 0
        {
            return Ok(make_openresponses_resource(
                "resp_worker_forgot",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Finished subtask privately, forgot to call chatroom_speak.",
                )],
                None,
            ));
        }

        if latest_user.contains("Chatroom Direct Mention (@Lead)")
            && latest_user.contains("WORKER_RESULT_FOR_LEAD")
            && self.lead_summary_silent_once.fetch_add(1, Ordering::SeqCst) == 0
        {
            return Ok(make_openresponses_resource(
                "resp_lead_forgot_summary",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Read Worker report privately, forgot to summarize for user.",
                )],
                None,
            ));
        }

        if latest_user.contains("OPTIONAL_SILENT_ACK") {
            return Ok(make_openresponses_resource(
                "resp_worker_opt_silent",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Internal ack only.")],
                None,
            ));
        }

        if latest_user.contains("[Chatroom Unread Peek") {
            return Ok(make_openresponses_resource(
                "resp_peek_silent",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Observed quietly.")],
                None,
            ));
        }

        if latest_user.contains("SILENT_SCHEDULE_CHECK") {
            return Ok(make_openresponses_resource(
                "resp_sched_silent",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Schedule check OK, no post needed.",
                )],
                None,
            ));
        }

        if latest_user.contains("BLOCKED_SCHEDULE_FOR_REALTIME_UPGRADE") {
            self.blocked_schedule_entered.notify_waiters();
            self.blocked_schedule_release.notified().await;
            return Ok(make_openresponses_resource(
                "resp_sched_wait_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Schedule finished turn 1.")],
                None,
            ));
        }

        if latest_user.contains("REALTIME_INTERJECT_DURING_SCHEDULE") {
            return Ok(make_openresponses_resource(
                "resp_rt_forgot",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Saw realtime interjection during schedule, forgot chatroom_speak.",
                )],
                None,
            ));
        }

        if latest_user.contains("SPOKE_BEFORE_REALTIME_INTERJECT") {
            self.hold_after_initial_speak.store(1, Ordering::SeqCst);
            return Ok(make_openresponses_resource(
                "resp_initial_spoke",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_init_spoke".into()),
                    call_id: format!("call_init_{}", uuid::Uuid::now_v7()),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": "INITIAL_SPEAK_BEFORE_INTERJECT",
                        "mentions": [],
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if latest_user.contains("SECOND_REALTIME_AFTER_SPEAK") {
            return Ok(make_openresponses_resource(
                "resp_second_rt_forgot",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Read second realtime interjection, forgot to speak again.",
                )],
                None,
            ));
        }

        Ok(make_openresponses_resource(
            "resp_default_silent",
            "gpt-4.1-mini",
            vec![Item::assistant_message("OK.")],
            None,
        ))
    }
}
