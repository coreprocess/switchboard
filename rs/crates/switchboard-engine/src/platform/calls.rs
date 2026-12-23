//! An agent's own open tool calls.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::json;
use switchboard_core::{model::ToolSpec, text::clip};
use switchboard_db::calls::CallStatus;

use super::Said;
use crate::{crew::Member, tools::refused};

const SHOWN_INPUT_CHARS: usize = 200;
const WITHDRAWN: &str = "You withdrew the call before it began.";

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        super::spec(
            "list_calls",
            "Shows your tool calls that still run or wait for something.",
            json!({}),
            &[],
        ),
        super::spec(
            "cancel_call",
            "Ends one of your tool calls that still runs or waits. What it did until then stays done.",
            json!({"call": {"type": "string", "description": "The call's ID."}}),
            &["call"],
        ),
    ]
}

#[derive(Deserialize)]
pub(super) struct CancelInput {
    #[serde(alias = "call_id")]
    call: String,
}

impl Member {
    pub(super) async fn list_calls(&self, own_id: &str) -> Said {
        let mut text = String::new();
        for call in self.engine().db.open_calls(&self.id).await? {
            let state = match call.status {
                CallStatus::Done => continue,
                _ if call.id == own_id => continue,
                CallStatus::NeedsApproval => "waits for a person's approval",
                CallStatus::Pending => "has not begun yet",
                CallStatus::Running => "runs",
            };
            let server = call.mcp_server.map(|server| format!("{server}: "));
            let _ = writeln!(
                text,
                "- {} {}{} {state}. Input: {}",
                call.id,
                server.unwrap_or_default(),
                call.name,
                clip(&call.input.to_string(), SHOWN_INPUT_CHARS)
            );
        }
        if text.is_empty() {
            return Ok("Nothing is open.".to_owned());
        }
        Ok(text.trim_end().to_owned())
    }

    pub(super) async fn cancel_call(&self, own_id: &str, input: CancelInput) -> Said {
        let id = input.call.trim();
        let calls = self.engine().db.open_calls(&self.id).await?;
        let is_open = calls
            .iter()
            .any(|call| call.id == id && call.id != own_id && call.status != CallStatus::Done);
        if !is_open {
            return Err(refused(format!("You have no open call {}.", clip(id, 100))));
        }
        if self.crew.calls.cancel(id) {
            return Ok(
                "The call is being ended; what came of it is told as its result.".to_owned(),
            );
        }
        let mut step = self.step().await?;
        let was_open = step.withdraw_call(id, WITHDRAWN).await?;
        step.commit().await?;
        Ok(if was_open {
            "The call was withdrawn.".to_owned()
        } else {
            "The call ended by itself just now; its result comes to you.".to_owned()
        })
    }
}
