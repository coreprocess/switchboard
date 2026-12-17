//! The scripted agent of the in-memory sessions: what it does in one turn.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use serde_json::Value;
use switchboard_core::{
    content::{ContentBlock, text_of},
    event::{Confirmation, EventBody, StopReason},
};

use super::{bench::Bench, eventually, sessions::FakeSessions};

/// One turn of a session, as the agent sees it.
#[derive(Clone)]
pub struct Turn {
    pub sessions: Arc<FakeSessions>,
    pub session_id: String,
    /// The messages that started the turn.
    pub content: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub is_error: bool,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).expect("a JSON result")
    }
}

impl Turn {
    pub fn text(&self) -> String {
        text_of(&self.content)
    }

    /// What the last message says, without its header.
    pub fn last_line(&self) -> String {
        self.text().lines().last().unwrap_or_default().to_owned()
    }

    pub fn say(&self, text: impl Into<String>) {
        self.sessions.emit(
            &self.session_id,
            EventBody::AgentMessage {
                content: vec![ContentBlock::text(text)],
            },
        );
    }

    /// Calls one of the caller's tools and waits for the result; the session is paused meanwhile.
    pub async fn call(&self, name: &str, input: Value) -> Answer {
        let call = EventBody::AgentCustomToolUse {
            name: name.to_owned(),
            input,
        };
        match self.sessions.paused_for(&self.session_id, call).await {
            EventBody::UserCustomToolResult {
                content, is_error, ..
            } => Answer {
                text: text_of(&content),
                is_error,
            },
            other => panic!("a tool call was answered with {}", other.type_name()),
        }
    }

    /// Uses a built-in tool that is set to "always ask".
    pub async fn confirm(&self, name: &str, input: Value) -> Confirmation {
        let call = EventBody::AgentToolUse {
            name: name.to_owned(),
            input,
            requires_confirmation: true,
        };
        match self.sessions.paused_for(&self.session_id, call).await {
            EventBody::UserToolConfirmation { result, .. } => result,
            other => panic!("a confirmation was answered with {}", other.type_name()),
        }
    }

    /// Ends the turn with another reason than its regular end; the script returns afterwards.
    pub fn stop(&self, reason: StopReason) {
        self.sessions.stop_turn(&self.session_id, reason);
    }
}

/// A gate a scripted turn waits at until the test opens it.
#[derive(Clone, Default)]
pub struct Gate(Arc<tokio::sync::Notify>);

impl Gate {
    pub fn open(&self) {
        self.0.notify_one();
    }

    pub async fn pass(&self) {
        self.0.notified().await;
    }
}

/// Lets tests call tools: an agent told "call <tool> <input>" does so and keeps the answer here.
#[derive(Clone, Default)]
pub struct Caller(Arc<Mutex<HashMap<String, Answer>>>);

impl Caller {
    /// The agent of the sessions becomes this one.
    pub fn install(&self, sessions: &FakeSessions) {
        let this = self.clone();
        sessions.script(move |turn: Turn| {
            let this = this.clone();
            async move { this.run(turn).await }
        });
    }

    pub async fn run(&self, turn: Turn) {
        let last = turn.last_line();
        let Some((name, input)) = last
            .strip_prefix("call ")
            .and_then(|call| call.split_once(' '))
        else {
            return turn.say(format!("Echo: {last}"));
        };
        let input = serde_json::from_str(input).expect("JSON");
        let answer = turn.call(name, input).await;
        let key = turn.session_id.clone();
        self.0.lock().expect("no poison").insert(key, answer);
        turn.say("Called.");
    }

    /// A person makes the agent of a new thread call the tool; returns the thread and the answer.
    pub async fn call(&self, bench: &Bench, name: &str, input: Value) -> (String, Answer) {
        let root = bench.say(&format!("call {name} {input}")).await;
        let answer = self.answer_in(bench, &root).await;
        (root, answer)
    }

    pub async fn call_in(&self, bench: &Bench, root: &str, name: &str, input: Value) -> Answer {
        bench.reply(root, &format!("call {name} {input}")).await;
        self.answer_in(bench, root).await
    }

    async fn answer_in(&self, bench: &Bench, root: &str) -> Answer {
        eventually("the tool's answer", async || {
            let owner = bench.owner(root).await;
            self.0.lock().expect("no poison").contains_key(&owner)
        })
        .await;
        bench.shows(root, "Called.").await;
        let owner = bench.owner(root).await;
        let answer = self.0.lock().expect("no poison").remove(&owner);
        answer.expect("just seen")
    }
}
