//! Plays the pod that runs a crew: tests write what an agent does, step by step.

use std::time::Duration;

use serde_json::{Value, json};
use switchboard_core::{
    agent::{Block, BlockKind, SandboxChoice, Source},
    content::ContentBlock,
    event::EventBody,
    id::{Kind, new_id},
    message::{NewMessage, Sender},
    repeat::Rhythm,
    setup::Deviations,
};
use switchboard_db::{
    Db,
    agents::{By, NewSubagent},
    calls::{CallKind, CallStatus, ToolCall},
    run::{Step, TurnEnd},
};

const POD: &str = "test-pod";

pub struct Pod<'a> {
    db: &'a Db,
    pub agent_id: String,
}

impl<'a> Pod<'a> {
    /// Takes over the agent's crew.
    pub async fn of(db: &'a Db, agent_id: &str) -> Self {
        let agent = db.agent(agent_id).await.expect("read").expect("an agent");
        let lease = Duration::from_secs(60);
        let claimed = db.claim_crew(&agent.crew_id, POD, lease).await;
        assert!(claimed.expect("asked"), "another pod runs the crew");
        Self {
            db,
            agent_id: agent_id.to_owned(),
        }
    }

    async fn step(&self) -> Step {
        self.db.step(&self.agent_id, POD).await.expect("a step")
    }

    /// The agent reads its messages.
    pub async fn read(&self) {
        let mut step = self.step().await;
        step.take_messages().await.expect("messages");
        step.commit().await.expect("committed");
    }

    pub async fn event(&self, body: EventBody) {
        let mut step = self.step().await;
        step.event(&body).await.expect("recorded");
        step.commit().await.expect("committed");
    }

    pub async fn says(&self, text: &str) {
        self.event(EventBody::AgentText {
            text: text.to_owned(),
        })
        .await;
    }

    /// The agent reads, says something and falls asleep.
    pub async fn answers(&self, text: &str) {
        self.read().await;
        self.says(text).await;
        self.sleeps().await;
    }

    pub async fn sleeps(&self) {
        self.ends(TurnEnd::Done).await;
    }

    pub async fn is_blocked(&self, reason: &str) {
        let block = Block {
            kind: BlockKind::ModelFailed,
            reason: reason.to_owned(),
        };
        self.ends(TurnEnd::Blocked { block, seen_seq: 0 }).await;
    }

    async fn ends(&self, end: TurnEnd) {
        let ended = self.db.end_turn(&self.agent_id, POD, &end).await;
        ended.expect("the turn ends");
    }

    /// The agent calls a tool of an MCP server; the model is told that it goes on.
    pub async fn calls(&self, status: CallStatus, input: Value) -> String {
        let id = new_id(Kind::Event);
        let mut step = self.step().await;
        step.new_call(&ToolCall {
            id: id.clone(),
            agent_id: self.agent_id.clone(),
            provider_call_id: id.clone(),
            kind: CallKind::Mcp,
            mcp_server: Some("logs".to_owned()),
            mcp_server_url: Some("https://logs.example.com/mcp".to_owned()),
            name: "query".to_owned(),
            input,
            status,
            result: Vec::new(),
            notes: Vec::new(),
            is_error: false,
            answered: false,
        })
        .await
        .expect("recorded");
        step.answer_call(&id, false).await.expect("answered");
        step.commit().await.expect("committed");
        id
    }

    /// A call's result, which only the agent and its log get.
    pub async fn result(&self, call_id: &str, text: &str) {
        self.event(EventBody::CallFinished {
            call_id: call_id.to_owned(),
            content: vec![ContentBlock::text(text)],
            is_error: false,
        })
        .await;
    }

    pub async fn offers(&self, name: &str, content: &str) -> String {
        let mut step = self.step().await;
        let file = step
            .offer_file(name, "text/html", content.as_bytes())
            .await
            .expect("stored");
        step.commit().await.expect("committed");
        file.id
    }

    pub async fn places_card(&self) -> String {
        let mut step = self.step().await;
        let card = json!({"type": "AdaptiveCard", "body": []});
        let id = step.put_card(&card).await.expect("a card");
        step.commit().await.expect("committed");
        id
    }

    pub async fn changes_card(&self, id: &str) {
        let mut step = self.step().await;
        let card = json!({"type": "AdaptiveCard", "body": [], "version": "1.5"});
        step.update_card(id, &card).await.expect("changed");
        step.commit().await.expect("committed");
    }

    pub async fn repeats(&self, message: &str) -> String {
        let rhythm = Rhythm::Every { minutes: 60 };
        let own = self
            .db
            .create_loop(&self.agent_id, message, &rhythm, By::Outside)
            .await;
        own.expect("a loop").id
    }

    /// Starts a subagent like this agent; it works in the same crew.
    pub async fn starts(&self, name: &str, deviations: Value) -> Pod<'a> {
        let new = NewSubagent {
            name: Some(name.to_owned()),
            source: Source::Caller,
            deviations: serde_json::from_value::<Deviations>(deviations).expect("deviations"),
            sandbox: SandboxChoice::Shared,
            message: NewMessage::text(
                Sender::Agent {
                    agent_id: self.agent_id.clone(),
                    name: "lead".to_owned(),
                },
                "Help me",
            ),
        };
        let started = self.db.start_subagent(&self.agent_id, POD, &new).await;
        let (agent_id, _) = started.expect("a subagent");
        Pod {
            db: self.db,
            agent_id,
        }
    }
}
