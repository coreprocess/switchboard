//! A workspace with what agents need, and short ways to work with it.
#![allow(dead_code, reason = "every test file uses a part of it")]

use std::time::Duration;

use serde_json::{Value, json};
use switchboard_core::{
    agent::{Agent, SandboxChoice, Source},
    environment::EnvironmentSpec,
    event::{Event, EventBody},
    id::{Kind, new_id},
    message::{NewMessage, Sender},
    profession::{Profession, ProfessionSpec},
    service::{EventQuery, NewLead},
    setup::Deviations,
    space::Person,
};
use switchboard_db::{
    Db,
    agents::{By, NewSubagent},
    calls::{CallKind, CallStatus, ToolCall},
    run::{After, TurnEnd},
    testing::TestDb,
};

pub const POD: &str = "pod-1";
pub const LEASE: Duration = Duration::from_secs(60);

pub struct World {
    pub test: TestDb,
    pub db: Db,
    pub space_id: String,
    pub environment_id: String,
}

pub fn person(id: &str) -> Person {
    Person {
        id: id.to_owned(),
        name: id.to_uppercase(),
    }
}

pub fn deviations(value: Value) -> Deviations {
    serde_json::from_value(value).expect("deviations")
}

pub fn environment(name: &str) -> EnvironmentSpec {
    serde_json::from_value(json!({"name": name, "networking": {"type": "limited"}}))
        .expect("an environment")
}

pub fn from_person(text: &str) -> NewMessage {
    let from = Sender::Person {
        person: person("ada"),
    };
    NewMessage::text(from, text)
}

impl World {
    pub async fn new() -> Self {
        let test = TestDb::new().await;
        let db = test.db.clone();
        let space_id = test.space().await;
        let environment = db.create_environment(&space_id, &environment("ops")).await;
        Self {
            environment_id: environment.expect("an environment").id,
            test,
            db,
            space_id,
        }
    }

    /// The database as another pod sees it.
    pub async fn other_pod(&self) -> Db {
        Db::connect(&self.test.url, TestDb::cipher())
            .await
            .expect("a second connection")
    }

    pub fn profession_spec(&self, name: &str, extra: Value) -> ProfessionSpec {
        let mut spec = json!({
            "name": name, "environment_id": self.environment_id, "model": {"id": "sol", "effort": "high"},
            "system": format!("You are the {name}."),
        });
        for (key, value) in extra.as_object().expect("an object") {
            spec[key] = value.clone();
        }
        serde_json::from_value(spec).expect("a profession")
    }

    pub async fn profession(&self, name: &str, extra: Value) -> Profession {
        self.db
            .create_profession(
                &self.space_id,
                &self.profession_spec(name, extra),
                &person("ada"),
            )
            .await
            .expect("a profession")
    }

    pub fn lead_of(&self, profession: &Profession) -> NewLead {
        NewLead {
            space_id: self.space_id.clone(),
            name: None,
            source: Source::Profession {
                profession_id: profession.id.clone(),
            },
            deviations: Deviations::default(),
            budget: None,
            started_by: Some(person("ada")),
            message: from_person("Look after the logs"),
        }
    }

    /// The lead of a new crew, from a new profession.
    pub async fn lead(&self) -> Agent {
        let profession = self.profession(&new_id(Kind::Profession), json!({})).await;
        let lead = self.db.start_lead(&self.lead_of(&profession)).await;
        lead.expect("an agent")
    }

    /// The same, run by the first pod, with its message read.
    pub async fn running_lead(&self) -> Agent {
        let lead = self.lead().await;
        self.claim(&lead).await;
        self.read(&lead.id).await;
        lead
    }

    pub async fn claim(&self, agent: &Agent) {
        let claimed = self.db.claim_crew(&agent.crew_id, POD, LEASE).await;
        assert!(claimed.expect("asked"));
    }

    pub async fn read(&self, agent_id: &str) -> Vec<Event> {
        let mut step = self.db.step(agent_id, POD).await.expect("a step");
        let messages = step.take_messages().await.expect("messages");
        step.commit().await.expect("committed");
        messages
    }

    pub async fn agent(&self, id: &str) -> Agent {
        self.db.agent(id).await.expect("read").expect("an agent")
    }

    pub async fn start_below(&self, caller_id: &str, new: &NewSubagent) -> String {
        let started = self.db.start_subagent(caller_id, POD, new).await;
        started.expect("a subagent").0
    }

    /// The bodies of the agent's events, oldest first.
    pub async fn log(&self, agent_id: &str) -> Vec<EventBody> {
        let events = self.db.events(agent_id, &EventQuery::default()).await;
        events
            .expect("events")
            .into_iter()
            .map(|event| event.body)
            .collect()
    }

    pub async fn log_types(&self, agent_id: &str) -> Vec<&'static str> {
        self.log(agent_id)
            .await
            .iter()
            .map(EventBody::type_name)
            .collect()
    }

    pub async fn new_call(&self, agent_id: &str, status: CallStatus) -> String {
        let call = ToolCall {
            id: new_id(Kind::Event),
            agent_id: agent_id.to_owned(),
            provider_call_id: "call_1".to_owned(),
            kind: CallKind::BuiltIn,
            mcp_server: None,
            mcp_server_url: None,
            name: "bash".to_owned(),
            input: json!({"command": "make"}),
            status,
            result: Vec::new(),
            notes: Vec::new(),
            is_error: false,
            answered: false,
        };
        let mut step = self.db.step(agent_id, POD).await.expect("a step");
        step.new_call(&call).await.expect("recorded");
        step.commit().await.expect("committed");
        call.id
    }

    /// The model only gets to know that the call goes on.
    pub async fn put_off(&self, agent_id: &str, call_id: &str) {
        let mut step = self.db.step(agent_id, POD).await.expect("a step");
        step.answer_call(call_id, false).await.expect("answered");
        step.commit().await.expect("committed");
    }

    pub async fn says(&self, agent_id: &str, text: &str) {
        let mut step = self.db.step(agent_id, POD).await.expect("a step");
        let text = text.to_owned();
        let body = EventBody::AgentText { text };
        step.event(&body).await.expect("said");
        step.commit().await.expect("committed");
    }

    /// The agent says something and has nothing more to do.
    pub async fn end_turn(&self, agent_id: &str, text: &str) -> After {
        self.says(agent_id, text).await;
        let ended = self.db.end_turn(agent_id, POD, &TurnEnd::Done).await;
        ended.expect("ended")
    }

    /// The number of the agent's latest event.
    pub async fn last_seq(&self, agent_id: &str) -> i64 {
        let worker = self.db.worker(agent_id).await.expect("read");
        worker.expect("an agent").last_seq
    }

    /// Waits until this many statements wait for a lock.
    pub async fn wait_for_locks(&self, count: i64) {
        for _ in 0..200 {
            let waiting: i64 = sqlx::query_scalar(
                "select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'",
            )
            .fetch_one(self.db.pool())
            .await
            .expect("asked");
            if waiting == count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("not {count} wait for a lock");
    }
}

/// The agent acts, run by the first pod.
pub fn by(id: &str) -> By<'_> {
    By::Agent { id, pod: POD }
}

/// A subagent like its caller.
pub fn helper(caller: &Agent, name: &str, task: &str) -> NewSubagent {
    NewSubagent {
        name: Some(name.to_owned()),
        source: Source::Caller,
        deviations: Deviations::default(),
        sandbox: SandboxChoice::Shared,
        message: NewMessage::text(
            Sender::Agent {
                agent_id: caller.id.clone(),
                name: caller.name.clone(),
            },
            task,
        ),
    }
}
