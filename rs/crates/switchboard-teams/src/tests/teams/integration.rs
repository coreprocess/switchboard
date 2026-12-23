//! What the engine and the API see of Teams.

use serde_json::json;
use switchboard_core::{
    Error,
    service::{ChannelService, Integration, IntegrationCall},
};

use super::bench::{id, teams_bench};
use crate::tests::support::{bench::Sandbox, jane};

#[tokio::test(flavor = "multi_thread")]
async fn agents_have_tools_and_a_place_as_long_as_they_have_a_channel() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let ops = bench.channel("ops").await;
    assert_eq!(bench.teams.tools(&otto).await.expect("tools").len(), 11);
    let place = bench.teams.instructions(&otto).await.expect("read");
    let place = place.expect("a place");
    let line = format!("- \"Dev Agents › ops\" ({}), assigned to you\n", ops.id);
    assert!(place.contains(&line), "{place}");

    let root = bench.message(None, "Import broken");
    bench.deliver(&root).await;
    let thread_id = format!("{}/{}", ops.id, id(&root));
    let call = async || {
        let call = IntegrationCall {
            agent: &otto,
            tool: "teams_register",
            input: &json!({ "thread_id": thread_id }),
            sandbox: &Sandbox::default(),
        };
        bench.teams.call(call).await.expect("no internal error")
    };
    assert!(!call().await.is_error);
    let agent_ids = [otto.id.clone()];
    let registrations = bench.teams.registrations(&agent_ids).await.expect("read");
    assert_eq!(registrations.len(), 1);
    let registration = &registrations[0];
    assert_eq!(registration.agent_id, otto.id);
    assert_eq!(registration.channel_id, ops.id);
    assert_eq!(registration.thread_id, thread_id);
    assert_eq!(registration.title, "Import broken");
    let url = registration.url.as_deref().expect("a link");
    assert!(
        url.starts_with("https://teams.microsoft.com/l/message/"),
        "{url}"
    );

    let withdrawn = bench.teams.assign(&ops.id, None, &jane()).await;
    assert_eq!(withdrawn.expect("withdrawn").agent_id, None);
    assert!(bench.teams.tools(&otto).await.expect("tools").is_empty());
    assert_eq!(bench.teams.instructions(&otto).await.expect("read"), None);
    let registrations = bench.teams.registrations(&agent_ids).await.expect("read");
    assert!(registrations.is_empty());
    assert!(call().await.is_error);
    let unknown = bench.teams.assign("chan_unknown0", None, &jane()).await;
    assert!(matches!(unknown, Err(Error::NotFound(_))), "{unknown:?}");
}
