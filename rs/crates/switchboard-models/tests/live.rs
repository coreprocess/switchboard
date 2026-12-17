//! Tests against real deployments; a run costs well under a dollar. They need `MODEL_RESOURCES` in the environment
//! and a sign-in with the Azure CLI:
//!
//! ```sh
//! set -a; . ./.env; set +a
//! cargo test -p switchboard-models --test live -- --ignored --nocapture
//! ```

use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value, json};
use switchboard_core::{
    agent::Effort,
    content::{Block, ContentBlock, Message, Role, Source},
    model::{ModelError, ModelRequest, ModelResponse, ModelStop, Models, TextSink, ToolSpec},
};
use switchboard_models::{azure, catalog::config::CatalogConfig, models::AzureModels};
use tokio_util::sync::CancellationToken;

const MODELS: [&str; 3] = ["claude-opus-5-5", "gpt-6-sol", "gpt-5.6-luna"];

/// A red square of 64 × 64 pixels.
const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAb0lEQVR4nO3PAQkAAAyEwO9feoshgnABdLep8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3IPanc8OLDQitxAAAAAElFTkSuQmCC";

#[derive(Default)]
struct Deltas {
    text: Mutex<String>,
    count: AtomicUsize,
    /// Cancelled when the first text arrives.
    cancel: Option<CancellationToken>,
}

impl TextSink for Deltas {
    fn text(&self, delta: &str) {
        self.text.lock().expect("no panic").push_str(delta);
        self.count.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }
}

fn models() -> AzureModels {
    let config = CatalogConfig::from_env().expect("MODEL_RESOURCES");
    let tokens = azure::from_env().expect("an Azure identity");
    AzureModels::new(config, tokens).expect("a client")
}

fn request(model: &str, system: &str, messages: Vec<Message>) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        system: system.into(),
        tools: Vec::new(),
        messages,
        effort: Some(Effort::Low),
        max_output_tokens: 8000,
        cache_key: format!("live-{model}"),
    }
}

fn says(text: &str) -> Message {
    Message::user([ContentBlock::text(text)])
}

fn tool(name: &str, description: &str, argument: &str) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({
            "type": "object",
            "properties": {argument: {"type": "string"}},
            "required": [argument],
        }),
    }
}

async fn respond(models: &AzureModels, request: &ModelRequest) -> ModelResponse {
    let cancel = CancellationToken::new();
    let response = models
        .respond(request.clone(), &Deltas::default(), &cancel)
        .await
        .expect("an answer");
    let usage = response.usage;
    println!(
        "{}: {:?}, {} blocks, tokens: {} new, {} read, {} written, {} out; {} micro-dollars",
        request.model,
        response.stop,
        response.content.len(),
        usage.input_tokens,
        usage.cache_read_input_tokens,
        usage.cache_creation_input_tokens,
        usage.output_tokens,
        usage.list_cost_usd.micros()
    );
    response
}

/// Runs the tool calls of an answer and adds both to the conversation.
fn carry_on(
    messages: &mut Vec<Message>,
    response: &ModelResponse,
    run: impl Fn(&str, &Value) -> Vec<ContentBlock>,
) -> usize {
    let results: Vec<Block> = response
        .content
        .iter()
        .filter_map(|block| match block {
            Block::ToolUse { id, name, input } => Some(Block::ToolResult {
                tool_use_id: id.clone(),
                content: run(name, input),
                is_error: false,
            }),
            _ => None,
        })
        .collect();
    let calls = results.len();
    messages.push(Message {
        role: Role::Assistant,
        content: response.content.clone(),
    });
    messages.push(Message {
        role: Role::User,
        content: results,
    });
    calls
}

fn text(response: &ModelResponse) -> String {
    let message = Message {
        role: Role::Assistant,
        content: response.content.clone(),
    };
    message.text()
}

fn has_reasoning(messages: &[Message]) -> bool {
    let mut blocks = messages.iter().flat_map(|message| &message.content);
    blocks.any(|block| matches!(block, Block::Opaque { .. }))
}

#[tokio::test]
#[ignore = "calls real models"]
async fn the_catalogue_lists_the_deployments() {
    let listed = models().list().await.expect("a list");
    for model in MODELS {
        let info = listed.iter().find(|info| info.id == model);
        let info = info.expect("a deployment");
        println!(
            "{model}: {:?} {:?} {:?}",
            info.version, info.processing, info.price
        );
        assert!(info.price.is_some());
        assert!(info.context_window >= 1_000_000);
    }
}

#[tokio::test]
#[ignore = "calls real models"]
async fn a_plain_answer_arrives_in_pieces() {
    let models = models();
    for model in MODELS {
        let request = request(model, "", vec![says("Write four lines about a river.")]);
        let sink = Deltas::default();
        let response = models
            .respond(request, &sink, &CancellationToken::new())
            .await
            .expect("an answer");
        assert_eq!(response.stop, ModelStop::EndTurn);
        assert_eq!(text(&response), *sink.text.lock().expect("no panic"));
        let deltas = sink.count.load(Ordering::SeqCst);
        println!("{model}: {deltas} deltas, {:?}", response.usage);
        assert!(deltas > 1);
        assert!(response.usage.list_cost_usd.micros() > 0);
    }
}

/// A chain of records: each names the next ones, so it takes several steps, two of them with parallel calls.
fn record(_tool: &str, input: &Value) -> Vec<ContentBlock> {
    let text = match input["key"].as_str().unwrap_or_default() {
        "start" => "Next keys: red-2 and blue-7.",
        "red-2" => "Value 17. Next key: green-4.",
        "blue-7" => "Value 25. Next key: green-9.",
        "green-4" => "Value 8. No next key.",
        "green-9" => "Value 11. No next key.",
        _ => "No such record.",
    };
    vec![ContentBlock::text(text)]
}

#[tokio::test]
#[ignore = "calls real models"]
async fn a_tool_loop_with_parallel_calls_and_replayed_reasoning() {
    let models = models();
    for model in MODELS {
        let task = "First solve this in your head: a 4 digit code abcd has a+b+c+d=23, a*d=24, b=c+1; which codes \
                    are possible? Then follow the records from the key 'start' to their ends. Look up keys you \
                    already know in parallel. Finally list all values you found, smallest first, \
                    separated by commas.";
        let mut request = request(model, "You follow records.", vec![says(task)]);
        request.tools = vec![tool("record", "Reads the record with a key", "key")];
        request.effort = Some(Effort::High);
        let mut calls_per_step = Vec::new();
        let answer = loop {
            let response = respond(&models, &request).await;
            if response.stop != ModelStop::ToolUse {
                break response;
            }
            calls_per_step.push(carry_on(&mut request.messages, &response, record));
            assert!(calls_per_step.len() < 10, "the model does not finish");
        };
        println!("{model}: calls per step {calls_per_step:?}");
        assert!(calls_per_step.len() >= 3);
        assert!(calls_per_step.iter().any(|calls| *calls > 1));
        assert!(has_reasoning(&request.messages));
        let answer = text(&answer).replace(' ', "");
        assert!(answer.contains("8,11,17,25"), "{answer}");
    }
}

#[tokio::test]
#[ignore = "calls real models"]
async fn an_image_as_a_tool_result() {
    let models = models();
    let image = |_: &str, _: &Value| {
        vec![ContentBlock::Image {
            source: Source::Base64 {
                media_type: "image/png".into(),
                data: RED_PNG.into(),
            },
        }]
    };
    for model in MODELS {
        let task = "Take a photo with the tool and name its colour in one word.";
        let mut request = request(model, "", vec![says(task)]);
        request.tools = vec![tool("photo", "Takes a photo of a subject", "subject")];
        let response = respond(&models, &request).await;
        assert_eq!(carry_on(&mut request.messages, &response, image), 1);
        let answer = text(&respond(&models, &request).await).to_lowercase();
        assert!(answer.contains("red"), "{model}: {answer}");
    }
}

#[tokio::test]
#[ignore = "calls real models"]
async fn the_second_request_reads_the_cache() {
    let models = models();
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let run = now.expect("a clock after 1970").as_millis();
    let rules: String = (1..=300)
        .map(|number| format!("Rule {number}: shelf {number} holds box {}.\n", number * 7))
        .collect();
    for model in MODELS {
        let system = format!("Run {run}.\n{rules}");
        let mut request = request(model, &system, vec![says("Which box is on shelf 12?")]);
        request.cache_key = format!("{run}-{model}");
        let first = respond(&models, &request).await;
        assert_eq!(first.usage.cache_read_input_tokens, 0);
        request.messages.push(Message {
            role: Role::Assistant,
            content: first.content,
        });
        request.messages.push(says("And on shelf 13?"));
        // OpenAI's cache is ready only a moment after the answer.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let second = respond(&models, &request).await;
        assert!(second.usage.cache_read_input_tokens > 2000, "{model}");
        assert!(text(&second).contains("91"));
    }
}

#[tokio::test]
#[ignore = "calls real models"]
async fn cancelling_in_the_middle_of_an_answer() {
    let models = models();
    for model in MODELS {
        let cancel = CancellationToken::new();
        let sink = Deltas {
            cancel: Some(cancel.clone()),
            ..Deltas::default()
        };
        let request = request(model, "", vec![says("Write 40 lines about the sea.")]);
        let answering = models.respond(request, &sink, &cancel);
        let cancelling = async {
            cancel.cancelled().await;
            Instant::now()
        };
        let (response, cancelled_at) = tokio::join!(answering, cancelling);
        println!("{model}: ended after {:?}", cancelled_at.elapsed());
        assert_eq!(response, Err(ModelError::Cancelled));
        assert!(cancelled_at.elapsed() < Duration::from_secs(1));
    }
}

#[tokio::test]
#[ignore = "calls real models"]
async fn refused_reasoning_is_recognised() {
    let models = models();
    let task = "Find all 4 digit codes abcd with a+b+c+d=23, a*d=24, b=c+1 by careful thought, then check each \
                with the tool.";
    for model in MODELS {
        let mut request = request(model, "You solve puzzles.", vec![says(task)]);
        request.tools = vec![tool("check", "Checks a code", "code")];
        request.effort = Some(Effort::High);
        let response = respond(&models, &request).await;
        carry_on(&mut request.messages, &response, |_, _| {
            vec![ContentBlock::text("wrong")]
        });
        assert!(has_reasoning(&request.messages), "{model}");
        for block in request
            .messages
            .iter_mut()
            .flat_map(|message| &mut message.content)
        {
            if let Block::Opaque { data, .. } = block {
                for key in ["signature", "encrypted_content"] {
                    if let Some(Value::String(proof)) = data.get_mut(key) {
                        proof.replace_range(100..104, "AAAA");
                    }
                }
            }
        }
        let cancel = CancellationToken::new();
        let refused = models
            .respond(request.clone(), &Deltas::default(), &cancel)
            .await;
        println!("{model}: {refused:?}");
        assert!(matches!(refused, Err(ModelError::StaleReasoning(_))));
        for message in &mut request.messages {
            message
                .content
                .retain(|block| !matches!(block, Block::Opaque { .. }));
        }
        respond(&models, &request).await;
    }
}

/// Only with Claude: the development quota of the OpenAI models is smaller than their context window, so a request
/// that is too long hits the rate limit first.
#[tokio::test]
#[ignore = "calls real models"]
async fn too_long_a_conversation() {
    let long = "lorem ipsum dolor sit amet ".repeat(100_000);
    let request = request("claude-opus-5-5", "", vec![says(&long)]);
    let response = models()
        .respond(request, &Deltas::default(), &CancellationToken::new())
        .await;
    assert_eq!(response, Err(ModelError::ContextTooLong));
}
