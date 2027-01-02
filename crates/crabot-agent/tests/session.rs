//! Integration tests for session persistence in `crabot_agent::session`.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use common::TempDir;
use crabot_agent::chat::{ToolResult, TurnBody};
use crabot_agent::model::ModelConfig;
use crabot_agent::prompt::{SystemPromptMode, SystemPromptSpec};
use crabot_agent::session::{
    RENEW_HINT_PROMPT, Session, SessionOptions, SessionRecord, find_session_file,
    list_session_months, list_session_paths, read_session_meta, recent_months,
};
use crabot_agent::tools::FileAccess;
use genai::chat::{
    ChatMessage, ChatRole, ContentPart, MessageContent, Tool as GenaiTool, ToolCall, ToolResponse,
};

/// A temp dir guard plus the `workspace/` subdir a session persists into.
fn temp_workspace() -> (TempDir, PathBuf) {
    let dir = TempDir::new("session").unwrap();
    let ws = dir.mkdir("workspace").unwrap();
    (dir, ws)
}

/// An assistant message carrying a single tool call.
fn tool_call(call_id: &str, fn_name: &str, args: serde_json::Value) -> ChatMessage {
    ChatMessage::new(
        ChatRole::Assistant,
        MessageContent::from_tool_calls(vec![ToolCall {
            call_id: call_id.into(),
            fn_name: fn_name.into(),
            fn_arguments: args,
            thought_signatures: None,
        }]),
    )
}

/// A tool message answering `call_id`.
fn tool_result(call_id: &str) -> ChatMessage {
    tool_result_with(call_id, "ok")
}

/// A tool message answering `call_id` with `content`.
fn tool_result_with(call_id: &str, content: &str) -> ChatMessage {
    ChatMessage::new(ChatRole::Tool, vec![ToolResponse::new(call_id, content)])
}

/// A user prompt carrying a work-mode prefix.
fn user_prompt(mode: &str, text: &str) -> ChatMessage {
    ChatMessage::new(
        ChatRole::User,
        MessageContent::from_parts(vec![format!("work-mode: {mode}").into(), text.into()]),
    )
}

/// An assistant message carrying one `ask` call.
fn ask_call(call_id: &str, question: &str) -> ChatMessage {
    ask_call_with(call_id, question, "", None)
}

/// An assistant message carrying one `ask` call plus its text preamble and reasoning.
fn ask_call_with(
    call_id: &str,
    question: &str,
    text: &str,
    reasoning: Option<&str>,
) -> ChatMessage {
    let mut msg = tool_call(
        call_id,
        "ask",
        serde_json::json!({ "question": question, "options": [] }),
    );
    if let Some(reasoning) = reasoning {
        msg.content
            .prepend(ContentPart::ReasoningContent(reasoning.into()));
    }
    if !text.is_empty() {
        msg.content.prepend(ContentPart::Text(text.into()));
    }
    msg
}

/// Parse a timestamp written in the persisted local-time format.
fn local_time(value: &str) -> chrono::DateTime<chrono::Local> {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .expect("valid timestamp")
        .and_local_timezone(chrono::Local)
        .single()
        .expect("unambiguous local timestamp")
}

/// Format a timestamp at the precision persisted in session files.
fn time_text(time: chrono::DateTime<chrono::Local>) -> String {
    time.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// History roles in order.
fn roles(session: &Session) -> Vec<ChatRole> {
    session.messages().map(|m| m.role.clone()).collect()
}

/// Display timestamps of all turns, including each tool result.
fn turn_times(session: &Session) -> Vec<String> {
    let mut times = Vec::new();
    for turn in session.dialogs.iter().flat_map(|dialog| &dialog.turns) {
        times.push(turn.timestamp.clone());
        if let TurnBody::Tool(tools) = &turn.body {
            times.extend(tools.iter().map(|tool| tool.timestamp.clone()));
        }
    }
    times
}

/// Number of tool/temp turns across all dialogs.
fn tool_turns(session: &Session) -> usize {
    session
        .dialogs
        .iter()
        .flat_map(|d| &d.turns)
        .filter(|t| matches!(&t.body, TurnBody::Tool(_) | TurnBody::Temp(_)))
        .count()
}

/// Reload a saved session from disk.
fn reload(session: &Session) -> Session {
    let path = session.save_path().expect("save path");
    Session::load(&path).expect("reload")
}

/// Assert a compacted assistant message kept its text and reasoning.
fn assert_preamble(msg: &ChatMessage, preamble: &str, reasoning: &str) {
    assert_eq!(msg.content.joined_texts().as_deref(), Some(preamble));
    assert_eq!(
        msg.content.joined_reasoning_content().as_deref(),
        Some(reasoning)
    );
}

/// Assert a compacted user prompt contains every snippet.
fn assert_prompt(msg: &ChatMessage, snippets: &[&str]) {
    let text = msg.content.joined_texts().expect("ask prompt text");
    for &snippet in snippets {
        assert!(text.contains(snippet), "missing {snippet:?} in {text:?}");
    }
}

#[test]
fn jsonl_round_trip_and_save_semantics() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.title = "Initial".into();
    session.model = Some(ModelConfig {
        model_id: "test-model".into(),
        ..Default::default()
    });

    // Meta-only first save.
    session.save().expect("first save");
    let path = session.save_path().unwrap();
    assert!(path.extension().is_some_and(|e| e == "jsonl"));
    let loaded = Session::load(&path).expect("reload");
    assert_eq!(loaded.title, "Initial");
    assert_eq!(loaded.model.as_ref().unwrap().model_id, "test-model");
    assert_eq!(loaded.history_len(), 0);

    // Plain saves append messages but never a Tally.
    session.requests = 5;
    session.push_message(ChatMessage::user("prompt"));
    session.save().expect("message save");
    let loaded = Session::load(&path).expect("reload");
    assert_eq!(loaded.history_len(), 1);
    assert_eq!(loaded.requests, 0);

    // Renaming rewrites Meta; save_with_tally persists counters and updated_at.
    session.title = "Renamed".into();
    session.tokens.prompt = 10;
    let updated_at = local_time("2026-08-05 12:00:00");
    session.updated_at = updated_at;
    session.save_with_tally().expect("tally save");
    let loaded = Session::load(&path).expect("reload");
    assert_eq!(loaded.title, "Renamed");
    assert_eq!(loaded.requests, 5);
    assert_eq!(loaded.tokens.prompt, 10);
    assert_eq!(loaded.updated_at, updated_at);
    assert_eq!(loaded.persisted, loaded.history_len());
}

#[test]
fn first_run_finalizes_identity() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    let provisional = session.id.clone();
    session.created_at = local_time("2020-01-01 00:00:00");

    session.finalize_identity();
    assert_ne!(session.id, provisional);
    assert!(session.created_at > local_time("2020-01-01 00:00:00"));

    session.push_message(ChatMessage::user("hello"));
    session.save().expect("first save");
    let path = session.save_path().unwrap();
    assert_eq!(
        path.file_stem().unwrap().to_str(),
        Some(session.id.as_str())
    );
    assert_eq!(list_session_paths(&session.workspace, None), vec![path]);

    // Later runs keep the finalized identity.
    let (id, created) = (session.id.clone(), session.created_at);
    session.finalize_identity();
    assert_eq!(session.id, id);
    assert_eq!(session.created_at, created);
}

#[test]
fn save_without_run_keeps_the_provisional_identity() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    let id = session.id.clone();
    session.push_message(ChatMessage::user("draft"));
    session.save().expect("save");
    assert_eq!(session.id, id);
    assert!(session.save_path().unwrap().exists());
}

#[test]
fn loaded_session_keeps_its_identity() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws.clone();
    session.finalize_identity();
    session.push_message(ChatMessage::user("hello"));
    session.save().expect("save");
    let path = session.save_path().unwrap();

    let mut loaded = Session::load(&path).expect("reload");
    let id = loaded.id.clone();
    loaded.finalize_identity();
    assert_eq!(loaded.id, id);

    loaded.push_message(ChatMessage::assistant("reply"));
    loaded.save().expect("append");
    assert_eq!(loaded.save_path().unwrap(), path);
    assert_eq!(list_session_paths(&ws, None).len(), 1);
}

#[test]
fn workspace_switch_writes_full_history() {
    let (_tmp_a, ws_a) = temp_workspace();
    let (_tmp_b, ws_b) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws_a;
    session.push_message(ChatMessage::user("first prompt"));
    session.push_message(ChatMessage::assistant("first reply"));
    session.save().expect("save in A");

    // The same session id continues in a new workspace directory.
    session.workspace = ws_b.clone();
    session.push_message(ChatMessage::user("second prompt"));
    session.save().expect("save in B");

    let loaded = Session::load(&session.save_path().unwrap()).expect("load from B");
    assert_eq!(loaded.history_len(), 3);
    assert_eq!(loaded.id, session.id);
}

#[test]
fn loads_only_jsonl_and_recovers_without_meta() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws.clone();
    session.save().expect("save");
    let path = session.save_path().unwrap();

    // Unsupported sidecars are ignored by the picker and rejected by the loader.
    std::fs::write(path.with_extension("json"), "{}").unwrap();
    std::fs::write(path.with_extension("txt"), "not a session").unwrap();
    let listed = list_session_paths(&ws, None);
    let names: Vec<_> = listed
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec![format!("{}.jsonl", session.id)]);
    assert!(Session::load(&path.with_extension("json")).is_err());

    // A corrupt header falls back to the file stem; valid records still load.
    std::fs::write(
        &path,
        format!(
            "{{not json}}\n{}",
            serde_json::to_string(&SessionRecord::Message {
                message: ChatMessage::user("orphan"),
                timestamp: chrono::Local::now(),
            })
            .unwrap()
        ),
    )
    .unwrap();
    let loaded = Session::load(&path).expect("degraded load");
    assert_eq!(loaded.id, session.id);
    assert_eq!(loaded.history_len(), 1);
}

#[test]
fn timestamps_persist_across_reloads() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.push_message(ChatMessage::user("hello"));
    session.push_message(tool_call(
        "c1",
        "read",
        serde_json::json!({ "path": "a.rs" }),
    ));
    session.push_message(tool_result_with("c1", "file contents"));
    session.push_message(ChatMessage::assistant("done"));
    session.push_notice("warning".into());
    session.updated_at = local_time("2026-08-05 12:00:00");
    session.rebuild_dialogs();

    let mut expected: Vec<String> = session
        .entries()
        .iter()
        .map(|entry| entry.timestamp.format("%H:%M:%S").to_string())
        .collect();
    expected.push(session.notices[0].timestamp.format("%H:%M:%S").to_string());
    assert_eq!(turn_times(&session), expected);

    session.save_with_tally().expect("save");
    let path = session.save_path().unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    let records: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();

    let created = session.created_at_text();
    assert_eq!(records[0]["created_at"].as_str(), Some(created.as_str()));
    let message = records
        .iter()
        .find(|record| record["type"] == "message")
        .expect("message record");
    let first_timestamp = time_text(session.entries()[0].timestamp);
    assert_eq!(
        message["timestamp"].as_str(),
        Some(first_timestamp.as_str())
    );
    let tally = records
        .iter()
        .find(|record| record["type"] == "tally")
        .expect("tally record");
    assert_eq!(tally["updated_at"].as_str(), Some("2026-08-05 12:00:00"));

    let loaded = Session::load(&path).expect("reload");
    assert_eq!(turn_times(&loaded), expected);
    assert_eq!(
        time_text(loaded.notices[0].timestamp),
        time_text(session.notices[0].timestamp)
    );
    assert_eq!(loaded.updated_at, session.updated_at);
}

#[test]
fn tool_call_counts_track_history() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    assert!(session.tool_call_counts().is_empty());

    session.workspace = ws;
    session.push_message(ChatMessage::system("audit"));
    session.push_message(ChatMessage::user("first"));
    let calls = [("c1", "read"), ("c2", "read"), ("c3", "mcp_fs_search")]
        .into_iter()
        .map(|(call_id, fn_name)| ToolCall {
            call_id: call_id.into(),
            fn_name: fn_name.into(),
            fn_arguments: serde_json::json!({}),
            thought_signatures: None,
        })
        .collect();
    session.push_message(ChatMessage::new(
        ChatRole::Assistant,
        MessageContent::from_tool_calls(calls),
    ));
    session.push_message(tool_result("c1"));
    session.push_message(tool_result_with("c2", "Error: denied"));
    // c3 has no response yet: still counted as a call.
    session.push_message(ChatMessage::user("second"));
    session.push_message(tool_call("c4", "bash", serde_json::json!({})));
    session.push_message(tool_result("c4"));
    session.push_message(ChatMessage::assistant("done"));

    let expected = BTreeMap::from([
        ("bash".to_string(), 1),
        ("mcp_fs_search".to_string(), 1),
        ("read".to_string(), 2),
    ]);
    // Incremental push updates match a full rebuild.
    assert_eq!(session.tool_call_counts(), &expected);
    session.rebuild_dialogs();
    assert_eq!(session.tool_call_counts(), &expected);
    assert_eq!(
        session
            .tool_call_counts()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["bash", "mcp_fs_search", "read"]
    );

    session.save().expect("save");
    assert_eq!(reload(&session).tool_call_counts(), &expected);

    // fork/compact only affect the derived sessions.
    assert_eq!(session.fork().tool_call_counts(), &expected);
    assert!(session.compact().tool_call_counts().is_empty());
    assert_eq!(session.tool_call_counts(), &expected);

    // Deleting the first dialog drops only its owned tool calls.
    assert!(session.delete_dialog(0));
    assert_eq!(
        session.tool_call_counts(),
        &BTreeMap::from([("bash".to_string(), 1)])
    );
}

#[test]
fn rebuild_dialogs_groups_prompts_ask_and_attachments() {
    use crabot_agent::chat::attachment_marker_message;
    use crabot_agent::user::{AttachmentKind, UserAttachment, WorkMode};

    let attachments = vec![
        UserAttachment::new(AttachmentKind::Text, "notes.txt"),
        UserAttachment::new(AttachmentKind::Image, "screen.png"),
    ];
    let mut session = Session::new();
    session.push_message(user_prompt("code", "fix it"));
    session.push_message(attachment_marker_message(&attachments).expect("attachments"));
    session.push_message(tool_call(
        "c1",
        "read",
        serde_json::json!({ "path": "a.rs" }),
    ));
    session.push_message(tool_result("c1"));
    session.push_message(ChatMessage::assistant("which file?"));
    session.push_message(ask_call("c2", "Which file?"));
    session.push_message(tool_result_with("c2", "a.rs"));
    session.push_message(ChatMessage::assistant("fixed"));
    session.rebuild_dialogs();

    assert_eq!(session.dialogs.len(), 2);
    assert_eq!(session.dialogs[0].title, "fix it");
    assert_eq!(session.dialogs[0].mode, Some(WorkMode::from("code")));
    assert_eq!(session.dialogs[0].turns.len(), 4); // prompt, attachment, read, text
    let TurnBody::Attachment(items) = &session.dialogs[0].turns[1].body else {
        panic!("attachment marker should render an attachment turn");
    };
    assert_eq!(items, &attachments);

    assert_eq!(session.dialogs[1].title, "Which file?");
    assert_eq!(session.dialogs[1].mode, Some(WorkMode::from("code")));
    assert_eq!(session.dialogs[1].turns.len(), 2); // ask + final text
    assert!(matches!(
        &session.dialogs[1].turns[0].body,
        TurnBody::Tool(tools) if tools[0].result == Ok("a.rs".into())
    ));

    // An ask with no following turn merges into the preceding dialog.
    session.push_message(ask_call("c3", "Again?"));
    session.push_message(tool_result_with("c3", "no"));
    session.rebuild_dialogs();
    assert_eq!(session.dialogs.len(), 2);
    assert_eq!(session.dialogs[1].turns.len(), 3);
}

#[test]
fn delete_dialog_rewrites_owned_history() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.push_message(ChatMessage::user("first"));
    session.push_message(ChatMessage::assistant("one"));
    session.push_notice("first warning".into());
    session.push_message(ChatMessage::user("second"));
    session.push_message(ChatMessage::assistant("two"));
    session.push_notice("second warning".into());
    session.rebuild_dialogs();
    session.save().expect("save");

    assert!(session.delete_dialog(0));

    // Only the second dialog and its notice survive; the notice anchor shifts.
    assert_eq!(session.dialogs.len(), 1);
    assert_eq!(session.dialogs[0].title, "second");
    assert_eq!(roles(&session), vec![ChatRole::User, ChatRole::Assistant]);
    assert_eq!(session.notices.len(), 1);
    assert_eq!(session.notices[0].text, "second warning");
    assert_eq!(session.notices[0].at, 2);

    // The rewrite replaces the file rather than appending deleted records.
    let loaded = reload(&session);
    assert_eq!(loaded.history_len(), 2);
    assert_eq!(loaded.notices.len(), 1);
    assert_eq!(loaded.notices[0].at, 2);

    // UI-only dialogs can be removed; out-of-range deletes are rejected.
    session.add_dialog("empty".into(), None);
    assert!(session.delete_dialog(1));
    assert!(!session.delete_dialog(1));
}

#[test]
fn delete_file_removes_only_saved_jsonl() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws.clone();
    session.finalize_identity();

    // A session that was never saved has no file; deleting is a no-op.
    let unsaved_path = session.save_path().unwrap();
    session.delete_file().expect("unsaved delete is ok");
    assert!(!unsaved_path.exists());

    session.push_message(ChatMessage::user("prompt"));
    session.save().expect("save session");
    let path = session.save_path().unwrap();
    assert!(path.is_file());

    let mut other = Session::new();
    other.id = format!("{}0", session.id);
    other.workspace = ws;
    other.save().expect("save other session");
    let other_path = other.save_path().unwrap();
    assert_ne!(path, other_path);

    session.delete_file().expect("delete saved session");
    assert!(!path.exists());
    assert!(other_path.is_file(), "other session file must remain");

    // Deleting an already-removed file is idempotent.
    session.delete_file().expect("repeat delete is ok");
}

#[test]
fn delete_ask_dialog_keeps_exchange() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.push_message(user_prompt("code", "fix it"));
    session.push_message(tool_call(
        "c1",
        "read",
        serde_json::json!({ "path": "a.rs" }),
    ));
    session.push_message(tool_result("c1"));
    session.push_message(ask_call_with("c2", "Which file?", "which file?", None));
    session.push_message(tool_result_with("c2", "a.rs"));
    session.push_message(tool_call(
        "c3",
        "read",
        serde_json::json!({ "path": "b.rs" }),
    ));
    session.push_message(tool_result("c3"));
    session.push_message(ChatMessage::assistant("fixed"));
    session.rebuild_dialogs();
    assert_eq!(session.dialogs.len(), 2);
    assert!(session.dialog_is_ask(1));
    session.save().expect("save");

    assert!(session.delete_dialog(1));

    // The ask exchange stays; the turn after its response is removed.
    assert_eq!(session.history_len(), 5);
    assert_eq!(session.dialogs.len(), 1);
    assert_eq!(session.dialogs[0].turns.len(), 4); // prompt, read, preamble, ask tool
    assert!(matches!(
        &session.dialogs[0].turns[2].body,
        TurnBody::Text(text) if text.content == "which file?"
    ));
    assert!(session.messages().any(|msg| {
        msg.content
            .tool_calls()
            .iter()
            .any(|call| call.call_id == "c2")
    }));
    assert!(session.messages().any(|msg| {
        msg.content
            .tool_responses()
            .iter()
            .any(|response| response.call_id == "c2")
    }));
    assert!(
        !session
            .messages()
            .any(|msg| msg.content.joined_texts().as_deref() == Some("fixed"))
    );

    // Rebuild and reload both keep the ask dialog absent.
    session.rebuild_dialogs();
    let loaded = reload(&session);
    assert_eq!(loaded.history_len(), 5);
    assert_eq!(loaded.dialogs.len(), 1);
}

#[test]
fn compact_keeps_prompts_and_final_replies() {
    let mut session = Session::new();
    session.push_message(ChatMessage::system("audit"));
    // Dialog 1: prompt, tool round, intermediate and final text replies.
    session.push_message(ChatMessage::user("first prompt"));
    session.push_message(tool_call("c1", "bash", serde_json::json!({ "cmd": "ls" })));
    session.push_message(tool_result("c1"));
    session.push_message(ChatMessage::assistant("intermediate"));
    session.push_message(ChatMessage::assistant("final answer"));
    // Dialog 2: a text reply that also carries a tool call is dropped entirely.
    session.push_message(ChatMessage::user("second prompt"));
    session.push_message(ChatMessage::new(
        ChatRole::Assistant,
        MessageContent::from_parts(vec![
            "half-done".into(),
            ContentPart::ToolCall(ToolCall {
                call_id: "c2".into(),
                fn_name: "read".into(),
                fn_arguments: serde_json::json!({ "path": "a.txt" }),
                thought_signatures: None,
            }),
        ]),
    ));

    let compacted = session.compact();

    // The source is untouched; the copy keeps prompts and final replies only.
    assert_eq!(session.history_len(), 8);
    assert_ne!(compacted.id, session.id);
    assert_eq!(
        roles(&compacted),
        vec![ChatRole::User, ChatRole::Assistant, ChatRole::User]
    );
    assert_eq!(
        compacted.entries()[1]
            .message
            .content
            .joined_texts()
            .as_deref(),
        Some("final answer")
    );
    assert_eq!(tool_turns(&compacted), 0);
    assert_eq!(compacted.dialogs.len(), 2);
    assert_eq!(compacted.dialogs[0].turns.len(), 2); // prompt + final answer
    assert_eq!(compacted.dialogs[1].turns.len(), 1); // prompt only
}

#[test]
fn compact_preserves_ask_exchanges() {
    use crabot_agent::tools::ask::TIMEOUT_REASON;

    let mut session = Session::new();
    session.push_message(user_prompt("code", "fix it"));
    // Auto-injected renew hints are not user prompts.
    session.push_message(user_prompt("code", RENEW_HINT_PROMPT));
    session.push_message(ask_call_with(
        "c1",
        "Which file?",
        "Let me check.",
        Some("Path unclear."),
    ));
    session.push_message(tool_result_with("c1", "a.rs"));
    session.push_message(ask_call_with(
        "c2",
        "Continue?",
        "Proceeding.",
        Some("No answer needed."),
    ));
    session.push_message(tool_result_with("c2", TIMEOUT_REASON));
    session.push_message(ask_call("c3", "Overwrite?"));
    session.push_message(tool_result_with("c3", "Error: Session cancelled by user."));
    session.push_message(ChatMessage::assistant("fixed a.rs"));

    let compacted = session.compact();

    // Answers and timeouts become prompts with their preambles; failures are dropped.
    assert_eq!(
        roles(&compacted),
        vec![
            ChatRole::User,
            ChatRole::Assistant,
            ChatRole::User,
            ChatRole::Assistant,
            ChatRole::User,
            ChatRole::Assistant
        ]
    );
    assert_preamble(
        &compacted.entries()[1].message,
        "Let me check.",
        "Path unclear.",
    );
    assert_prompt(
        &compacted.entries()[2].message,
        &["Which file?", "Answer: a.rs"],
    );
    assert_preamble(
        &compacted.entries()[3].message,
        "Proceeding.",
        "No answer needed.",
    );
    assert_prompt(
        &compacted.entries()[4].message,
        &["Continue?", TIMEOUT_REASON],
    );
    assert_eq!(
        compacted
            .dialogs
            .iter()
            .map(|dialog| dialog.title.as_str())
            .collect::<Vec<_>>(),
        ["fix it", "Which file?", "Continue?"]
    );
    assert_eq!(tool_turns(&compacted), 0);
}

#[test]
fn fork_drops_system_records_and_resets_persistence() {
    let mut session = Session::new();
    session.persisted = 42;
    session.push_message(ChatMessage::system("audit 1"));
    session.push_message(ChatMessage::user("first prompt"));
    session.push_message(ChatMessage::assistant("first reply"));
    session.push_message(ChatMessage::system("audit 2"));
    session.push_message(ChatMessage::user("second prompt"));
    session.push_message(ChatMessage::assistant("second reply"));
    session.rebuild_dialogs();

    let forked = session.fork();

    assert_ne!(forked.id, session.id);
    assert_eq!(forked.persisted, 0);
    assert_eq!(forked.history_len(), 4);
    assert_eq!(
        roles(&forked),
        vec![
            ChatRole::User,
            ChatRole::Assistant,
            ChatRole::User,
            ChatRole::Assistant
        ]
    );
    assert_eq!(
        forked.entries()[0]
            .message
            .content
            .joined_texts()
            .as_deref(),
        Some("first prompt")
    );
    assert_eq!(forked.dialogs.len(), 2);
    assert_eq!(session.history_len(), 6); // source untouched
}

#[test]
fn system_prompt_records_dedupe_and_stay_out_of_dialogs() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;

    assert!(session.record_system_prompt("preamble"));
    assert!(!session.record_system_prompt("preamble"));
    assert!(session.record_system_prompt("preamble v2"));
    assert!(!session.record_system_prompt("   "));
    assert_eq!(session.history_len(), 2);

    session.push_message(ChatMessage::user("hello"));
    session.save().expect("save");
    let mut loaded = Session::load(&session.save_path().unwrap()).expect("reload");
    assert_eq!(loaded.history_len(), 3);
    assert_eq!(loaded.dialogs.len(), 1);
    assert_eq!(loaded.dialogs[0].turns.len(), 1);
    assert_eq!(loaded.dialogs[0].turns[0].role, ChatRole::User);
    assert!(!loaded.record_system_prompt("preamble v2"));
}

/// One tool declaration for the `tools` record tests.
fn tool_decl(name: &str, description: &str) -> GenaiTool {
    GenaiTool::new(name)
        .with_description(description)
        .with_schema(serde_json::json!({ "type": "object", "properties": {} }))
}

/// Parsed `tools` records written for a session.
fn tools_records(session: &Session) -> Vec<serde_json::Value> {
    let path = session.save_path().expect("save path");
    std::fs::read_to_string(path)
        .expect("read session")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|record| record["type"] == "tools")
        .collect()
}

#[test]
fn tool_declarations_record_once_per_change() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    let read = [tool_decl("read", "Read a file")];
    assert!(session.tool_names().is_none());
    assert_eq!(session.tools_revision(), None);

    // A pending record keeps reporting until it reaches the file, then dedupes.
    assert!(session.record_tools(&read));
    assert!(session.tool_names().unwrap().contains("read"));
    assert_eq!(session.tools_revision(), Some(1));
    assert!(session.record_tools(&read));
    session.save().expect("save");
    assert!(!session.record_tools(&read));
    session.save().expect("save");

    let records = tools_records(&session);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["tools"][0]["name"].as_str(), Some("read"));
    assert_eq!(
        records[0]["tools"][0]["description"].as_str(),
        Some("Read a file")
    );
    assert!(records[0]["timestamp"].is_string());

    // A changed declaration appends one new record.
    let changed = [
        tool_decl("read", "Read a file with pagination"),
        tool_decl("edit", "Edit a file"),
    ];
    assert!(session.record_tools(&changed));
    session.save().expect("save");
    let records = tools_records(&session);
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[1]["tools"][0]["description"].as_str(),
        Some("Read a file with pagination")
    );
    assert!(session.tool_names().unwrap().contains("edit"));
    assert_eq!(session.tools_revision(), Some(2));
    assert!(!session.record_tools(&changed));
    assert_eq!(session.tools_revision(), Some(2));
}

#[test]
fn tool_declarations_dedupe_across_reloads_and_forks() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    let read = [tool_decl("read", "Read a file")];
    assert!(session.record_tools(&read));
    session.save().expect("save");

    let mut loaded = reload(&session);
    assert_eq!(loaded.history_len(), 0);
    assert!(loaded.dialogs.is_empty());
    assert!(loaded.tool_names().unwrap().contains("read"));
    assert_eq!(loaded.tools_revision(), Some(1));
    assert!(!loaded.record_tools(&read));

    // Emptied tools are recorded, then deduped.
    assert!(loaded.record_tools(&[]));
    assert!(loaded.tool_names().unwrap().is_empty());
    assert_eq!(loaded.tools_revision(), Some(2));
    loaded.save().expect("save");
    let records = tools_records(&loaded);
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["tools"], serde_json::json!([]));
    assert!(!loaded.record_tools(&[]));

    // A fork is a new file and gets the latest record.
    let forked = loaded.fork();
    assert!(forked.tool_names().unwrap().is_empty());
    assert_eq!(forked.tools_revision(), Some(2));
    let fork_records = tools_records(&forked);
    assert_eq!(fork_records.len(), 1);
    assert_eq!(fork_records[0]["tools"], serde_json::json!([]));
}

#[test]
fn tool_record_survives_dialog_rewrite() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.push_message(ChatMessage::user("first"));
    session.push_message(ChatMessage::assistant("one"));
    session.rebuild_dialogs();
    let read = [tool_decl("read", "Read a file")];
    assert!(session.record_tools(&read));
    session.save().expect("save");

    assert!(session.delete_dialog(0));
    let records = tools_records(&session);
    assert_eq!(records.len(), 1, "rewrite keeps the latest record once");

    let mut loaded = reload(&session);
    assert!(loaded.tool_names().unwrap().contains("read"));
    assert!(!loaded.record_tools(&read));
}

/// Count the `type: meta` lines in a session file.
fn meta_records(session: &Session) -> usize {
    std::fs::read_to_string(session.save_path().expect("save path"))
        .expect("read session file")
        .lines()
        .filter(|line| line.contains(r#""type":"meta""#))
        .count()
}

#[test]
fn prompt_options_round_trip_in_meta() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    let options = SessionOptions {
        model: "Kimi".into(),
        thinking_level: "high".into(),
        strict_mode: true,
        selected_preamble: "crabot".into(),
        preamble_enabled: true,
        skills_enabled: true,
        selected_skills: vec!["rust".into(), "web".into()],
        workspace_enabled: true,
        agents_md_enabled: false,
        date_enabled: true,
        files_enabled: false,
        workmode: "Review".into(),
        workmode_enabled: true,
        enabled_tools: BTreeSet::from(["read".to_string(), "search".to_string()]),
    };
    session.options = Some(options.clone());
    session.save().expect("save");
    let loaded = reload(&session);
    assert_eq!(loaded.options.as_ref(), Some(&options));

    // A changed option appends a new Meta; the last one wins on reload.
    let changed = SessionOptions {
        model: "Flash".into(),
        files_enabled: true,
        ..options
    };
    session.options = Some(changed.clone());
    session.save().expect("resave");
    let loaded = reload(&session);
    assert_eq!(loaded.options, Some(changed));
    assert_eq!(meta_records(&session), 2, "option change appends one Meta");

    // Saving again with unchanged options keeps the file as-is.
    session.save().expect("no-op save");
    assert_eq!(meta_records(&session), 2);
}

#[test]
fn prompt_options_survive_fork_and_legacy_meta() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.options = Some(SessionOptions {
        model: "Kimi".into(),
        enabled_tools: BTreeSet::from(["read".to_string()]),
        ..Default::default()
    });
    session.push_message(ChatMessage::user("hi"));
    session.push_message(ChatMessage::assistant("hello"));
    session.rebuild_dialogs();
    session.save().expect("save");

    let forked = session.fork();
    assert_eq!(forked.options, session.options);
    let loaded = Session::load(&forked.save_path().unwrap()).expect("load fork");
    assert_eq!(loaded.options, session.options);

    // Older files without an `options` field still parse.
    let legacy: SessionRecord = serde_json::from_str(
        r#"{"type":"meta","id":"legacy","parent":"","model":null,"title":"t","workspace":"/tmp","created_at":"2026-01-01 00:00:00"}"#,
    )
    .expect("legacy meta parses");
    assert!(matches!(legacy, SessionRecord::Meta { options: None, .. }));

    // Options written before thinking/strict existed read as their defaults.
    let old_meta: SessionRecord = serde_json::from_str(
        r#"{"type":"meta","id":"old","parent":"","model":null,"title":"t","workspace":"/tmp","options":{"model":"Kimi"},"created_at":"2026-01-01 00:00:00"}"#,
    )
    .expect("old options parse");
    let SessionRecord::Meta {
        options: Some(options),
        ..
    } = old_meta
    else {
        panic!("expected meta with options");
    };
    assert_eq!(options.thinking_level, "");
    assert!(!options.strict_mode);
}

#[test]
fn system_prompt_spec_survives_save_load_and_fork() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.system_prompt = Some(SystemPromptSpec {
        mode: SystemPromptMode::Override,
        content: "client rules".into(),
    });
    session.push_message(ChatMessage::user("hi"));
    session.save().expect("save");

    let loaded = Session::load(&session.save_path().unwrap()).expect("load");
    assert_eq!(loaded.system_prompt, session.system_prompt);

    let forked = session.fork();
    assert_eq!(forked.system_prompt, session.system_prompt);

    // Older files without a `system_prompt` field read as `None`.
    let legacy: SessionRecord = serde_json::from_str(
        r#"{"type":"meta","id":"legacy","parent":"","model":null,"title":"t","workspace":"/tmp","created_at":"2026-01-01 00:00:00"}"#,
    )
    .expect("legacy meta parses");
    assert!(matches!(
        legacy,
        SessionRecord::Meta {
            system_prompt: None,
            ..
        }
    ));
}

#[test]
fn read_session_meta_reads_latest_meta_without_history() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws.clone();
    session.model = Some(ModelConfig {
        provider_id: "p".into(),
        model_id: "m".into(),
        ..Default::default()
    });
    session.options = Some(SessionOptions {
        model: "Kimi".into(),
        ..Default::default()
    });
    session.push_message(ChatMessage::user("hi"));
    session.save().expect("save");

    let changed = SessionOptions {
        model: "Flash".into(),
        ..Default::default()
    };
    session.options = Some(changed.clone());
    session.save().expect("resave");

    let path = session.save_path().unwrap();
    let meta = read_session_meta(&path).expect("meta");
    assert_eq!(meta.id, session.id);
    assert_eq!(meta.model, session.model);
    assert_eq!(meta.options, Some(changed));
    assert_eq!(meta.workspace, ws);
}

#[test]
fn find_session_file_locates_saved_sessions_and_rejects_bad_ids() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws.clone();
    session.push_message(ChatMessage::user("hi"));
    session.save().expect("save");
    let id = session.id.clone();
    let path = session.save_path().unwrap();

    let workspaces = vec![ws];
    assert_eq!(find_session_file(&workspaces, &id), Some(path));
    assert_eq!(find_session_file(&workspaces, "missing-id"), None);
    assert_eq!(find_session_file(&workspaces, "../escape"), None);
    assert_eq!(find_session_file(&workspaces, ""), None);
}

#[test]
fn bash_file_access_survives_reload() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws;
    session.push_message(tool_call(
        "c1",
        "bash",
        serde_json::json!({ "command": "cat a.txt; printf x > b.txt" }),
    ));
    session.track_tool_result(&ToolResult {
        name: "bash".into(),
        call_id: Some("c1".into()),
        args: serde_json::json!({ "command": "cat a.txt; printf x > b.txt" }),
        result: Ok("hello".into()),
        files: FileAccess {
            read: vec!["a.txt".into()],
            modified: vec!["b.txt".into()],
        },
        timestamp: "12:00:00".into(),
        streaming: false,
    });
    session.push_message(tool_result("c1"));
    session.save().expect("save");

    let loaded = reload(&session);
    assert_eq!(loaded.accessed.files, ["a.txt"]);
    assert_eq!(loaded.modified.files, ["b.txt"]);
}

/// A file touched by `write` with an absolute path and by `bash` with a
/// workspace-relative path is one row, not two.
#[test]
fn tracked_files_use_one_workspace_key_per_file() {
    let (_tmp, ws) = temp_workspace();
    let mut session = Session::new();
    session.workspace = ws.clone();
    let absolute = ws.join("src").join("a.rs");
    let report = |name: &str, args: serde_json::Value, files: FileAccess| ToolResult {
        name: name.into(),
        call_id: Some(format!("{name}-1")),
        args,
        result: Ok(String::new()),
        files,
        timestamp: "12:00:00".into(),
        streaming: false,
    };

    session.track_tool_result(&report(
        "write",
        serde_json::json!({ "path": absolute.to_string_lossy() }),
        FileAccess::default(),
    ));
    session.track_tool_result(&report(
        "bash",
        serde_json::json!({ "command": "cat src/a.rs" }),
        FileAccess {
            read: vec!["src/a.rs".into()],
            modified: vec!["src/a.rs".into()],
        },
    ));

    assert_eq!(session.modified.files, ["src/a.rs"]);
    assert_eq!(session.accessed.files, ["src/a.rs"]);
}

#[test]
fn search_finds_dialog_and_turn_headers() {
    use crabot_agent::chat::{ToolCall, Turn};
    use crabot_agent::session::SearchHitKind;
    use crabot_agent::user::WorkMode;

    let mut session = Session::new();
    session.add_dialog("Fix the script".into(), Some(WorkMode::from("code")));
    session.push_turn(Turn::user("hello there"));
    session.push_turn(Turn::assistant("script edit done", None));
    session.push_turn(Turn::from_tool_calls(vec![ToolCall {
        name: "bash".into(),
        call_id: None,
        args: serde_json::json!({ "cmd": "ls" }),
    }]));
    session.push_turn(Turn::from_tool_results(vec![ToolResult {
        name: "edit".into(),
        call_id: Some("c1".into()),
        args: serde_json::json!({ "path": "src/main.rs" }),
        result: Ok("modified 3 lines".into()),
        files: FileAccess::default(),
        timestamp: "15:00:00".into(),
        streaming: false,
    }]));
    session.dialogs[0].turns[0].timestamp = "12:34:56".into();
    session.dialogs[0].turns[1].timestamp = "13:45:00".into();
    session.dialogs[0].turns[2].timestamp = "14:00:00".into();
    session.add_dialog("Empty dialog".into(), None);
    session.add_dialog("user request".into(), None);
    session.push_turn(Turn::user("user data"));

    let dialog_hits = |query: &str| -> Vec<usize> {
        session
            .search(query)
            .iter()
            .filter(|hit| hit.kind == SearchHitKind::DialogHeader)
            .map(|hit| hit.flat_idx)
            .collect()
    };
    let turn_hits = |query: &str| -> Vec<usize> {
        session
            .search(query)
            .iter()
            .filter(|hit| hit.kind == SearchHitKind::Turn)
            .map(|hit| hit.flat_idx)
            .collect()
    };

    // Dialog titles and work-mode badges are searchable; the header jump comes first.
    assert_eq!(dialog_hits("script"), vec![0]);
    assert_eq!(dialog_hits("CODE"), vec![0]);
    let hits = session.search("script");
    assert_eq!(hits[0].kind, SearchHitKind::DialogHeader);
    assert_eq!(hits[1].kind, SearchHitKind::Turn);
    assert_eq!(hits[1].flat_idx, 1);

    // Turn timestamps and tool badges/args/results are searchable.
    assert_eq!(turn_hits("12:34"), vec![0]);
    assert_eq!(turn_hits("bash"), vec![2]);
    assert_eq!(turn_hits("ls"), vec![2]);
    assert_eq!(turn_hits("Tool - edit"), vec![3]);
    assert_eq!(turn_hits("edit"), vec![1, 3]);
    assert_eq!(turn_hits("modified"), vec![3]);
    assert_eq!(turn_hits("main.rs"), vec![3]);

    // Blank queries and header-only dialogs produce no hits.
    assert!(session.search("  ").is_empty());
    assert!(session.search("empty dialog").is_empty());

    // Header and first turn share a jump target: only the turn hit remains.
    let hits = session.search("user");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, SearchHitKind::Turn);
    assert_eq!(hits[0].flat_idx, 4);
}

#[test]
fn pop_last_turn_drops_empty_dialogs() {
    use crabot_agent::chat::Turn;

    let mut session = Session::new();
    session.add_dialog("test".into(), None);
    session.push_turn(Turn::user("hello"));
    session.push_turn(Turn::assistant("hi", None));

    assert!(session.pop_last_turn().is_some());
    assert!(session.pop_last_turn().is_some());
    assert!(session.pop_last_turn().is_none());
    assert!(session.is_empty());
}

#[test]
fn session_list_scans_month_dirs_not_root() {
    let (_tmp, ws) = temp_workspace();
    let months = recent_months(3);
    assert_eq!(months.len(), 3);
    assert!(months.windows(2).all(|pair| pair[0] > pair[1]));
    let current = months[0].clone();

    // A saved session lands in its YYYY-MM directory.
    let mut session = Session::new();
    session.workspace = ws.clone();
    session.id = format!("{}15-120000", current.replace('-', ""));
    session.push_message(ChatMessage::user("hello"));
    session.save().expect("save");
    let month_file = session.save_path().unwrap();
    assert_eq!(list_session_paths(&ws, None), vec![month_file.clone()]);

    // Loose JSONL files directly under .agent/sessions are ignored.
    let root = ws.join(".agent").join("sessions");
    let loose = root.join("20200101-000000.jsonl");
    std::fs::write(&loose, "{}").unwrap();
    assert_eq!(list_session_paths(&ws, None), vec![month_file.clone()]);

    // Older month directories are discoverable, newest first, ignoring non-month names.
    let old_dir = root.join("2020-01");
    std::fs::create_dir_all(&old_dir).unwrap();
    let old_file = old_dir.join("old.jsonl");
    std::fs::write(&old_file, "{}").unwrap();
    assert_eq!(list_session_paths(&ws, Some("2020-01")), vec![old_file]);
    std::fs::create_dir_all(root.join("2019-12")).unwrap();
    std::fs::create_dir_all(root.join("not-a-month")).unwrap();
    std::fs::create_dir_all(root.join("2020-13")).unwrap();
    assert_eq!(
        list_session_months(&ws),
        vec![current, "2020-01".to_string(), "2019-12".to_string()]
    );
}
