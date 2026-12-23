//! Giving channels to agents.

use serde_json::json;
use switchboard_core::Error as CoreError;

use super::support::{
    OTHER_CHANNEL,
    bench::{Bench, unknown_agent},
    jane, settle,
};
use crate::{error::Error, store::threads::ThreadKey, threads::Delivered};

#[tokio::test(flavor = "multi_thread")]
async fn both_agents_are_told_and_registrations_end() {
    let bench = Bench::new(1).await;
    let otto = bench.lead("Otto").await;
    bench.assign(Some(&otto)).await;
    let told = bench.told(&otto, 1).await;
    let channel = bench.channel().await;
    assert!(
        told.header.starts_with(&format!(
            "[teams] channel=\"Dev Agents › ops\" channel_id=\"{}\" event=\"channel-assigned\" by=\"Jane Doe\"",
            channel.id
        )),
        "{}",
        told.header
    );
    let ada = bench.helper(&otto, "Ada").await;
    let mine = bench.write(None, "One").await;
    let reply = json!({ "thread_id": mine.to_string(), "text": "Hi" });
    bench.call(&ada, "teams_reply", reply).await;
    let open = bench.write(None, "Two").await;

    // registrations in other channels stay
    let other = bench.channel_named(OTHER_CHANNEL).await;
    let (sb, by) = (bench.sb(), jane());
    let assigned = sb.assign_channel(&other.id, Some(&otto.id), &by).await;
    assigned.expect("assigned");
    bench.told(&otto, 4).await;
    let elsewhere = json!({ "channel_id": other.id, "text": "News" });
    bench.call(&ada, "teams_open_thread", elsewhere).await;

    let eve = bench.lead("Eve").await;
    bench.assign(Some(&eve)).await;
    let told = bench.told(&eve, 1).await;
    assert!(
        told.text
            .contains("Threads in which people wait for an answer: 1"),
        "{told:?}"
    );
    let told = bench.told(&otto, 5).await;
    assert!(
        told.header.contains("event=\"channel-withdrawn\""),
        "{told:?}"
    );
    assert!(
        told.text.contains(&eve.id) && told.text.contains("(1)"),
        "{told:?}"
    );
    assert_eq!(bench.registered(&mine).await, None);
    assert!(bench.is_waiting(&open).await);
    let kept = bench
        .store()
        .registered_threads(std::slice::from_ref(&ada.id))
        .await;
    let kept = kept.expect("read");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].channel_id, other.id);

    bench.write(Some(&mine.root_id), "Who is there?").await;
    assert_eq!(bench.told(&eve, 2).await.text, "Who is there?");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_crew_is_registered_for_stays_with_the_crew() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "One").await;
    let register = json!({ "thread_id": thread.to_string() });
    bench.call(&otto, "teams_register", register).await;
    let before = bench.received(&otto.id).await.len();
    bench.assign(Some(&ada)).await;
    let told = bench.told(&otto, before + 1).await;
    assert!(
        told.text.contains("so do your registrations"),
        "{}",
        told.text
    );
    assert_eq!(bench.registered(&thread).await, Some(otto.id.clone()));
    let followed = bench.store().followed(&otto.id).await.expect("read");
    assert_eq!(followed.len(), 1, "people still see it work");

    // to nobody: they end
    bench.assign(None).await;
    assert_eq!(bench.registered(&thread).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assignment_names_what_exists_and_changes_something() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let channel = bench.channel().await;
    bench.assign(Some(&otto)).await;
    settle().await;
    assert_eq!(bench.received(&otto.id).await.len(), 1, "nothing changed");
    let unknown = unknown_agent();
    for (channel_id, agent_id) in [
        (channel.id.as_str(), unknown.as_str()),
        ("chan_unknown0", otto.id.as_str()),
    ] {
        let refused = bench
            .sb()
            .assign_channel(channel_id, Some(agent_id), &jane())
            .await;
        assert!(
            matches!(refused, Err(Error::Core(CoreError::NotFound(_)))),
            "{refused:?}"
        );
    }
    bench.assign(None).await;
    assert_eq!(bench.channel().await.agent_id, None);
    assert!(
        bench
            .told(&otto, 2)
            .await
            .text
            .contains("Nobody has it now")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_without_an_agent_remembers_who_waits() {
    let bench = Bench::new(1).await;
    let (thread, delivered) = bench.write_with(None, "Hello?", Vec::new()).await;
    assert_eq!(delivered, Delivered::ToNobody);
    assert!(bench.is_waiting(&thread).await);
    let otto = bench.lead("Otto").await;
    bench.assign(Some(&otto)).await;
    let list = bench
        .call(&otto, "teams_list_threads", json!({ "waiting": true }))
        .await;
    assert!(
        list.contains(&thread.to_string()) && list.contains("Hello?"),
        "{list}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_pods_assign_one_after_the_other() {
    let bench = Bench::new(2).await;
    let (otto, eve) = (bench.lead("Otto").await, bench.lead("Eve").await);
    let channel = bench.channel().await;
    for _ in 0..5 {
        bench.assign(None).await;
        let by = jane();
        let (first, second) = tokio::join!(
            bench.pods[0]
                .sb
                .assign_channel(&channel.id, Some(&otto.id), &by),
            bench.pods[1]
                .sb
                .assign_channel(&channel.id, Some(&eve.id), &by),
        );
        first.expect("assigned");
        second.expect("assigned");
        let holder = bench.channel().await.agent_id.expect("someone has it");
        assert!(holder == otto.id || holder == eve.id);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_registers_for_a_channel_that_is_taken_away() {
    let bench = Bench::new(2).await;
    let (otto, eve) = (bench.lead("Otto").await, bench.lead("Eve").await);
    let channel = bench.channel().await;
    let by = jane();
    for number in 0..10 {
        bench.assign(Some(&otto)).await;
        let thread = ThreadKey::new(&channel.id, (1_000 + number).to_string());
        let (taken, assigned) = tokio::join!(
            bench.pods[0].sb.store.register(&thread, &otto.id),
            bench.pods[1]
                .sb
                .assign_channel(&channel.id, Some(&eve.id), &by),
        );
        taken.expect("asked");
        assigned.expect("assigned");
        assert_eq!(bench.registered(&thread).await, None, "round {number}");
    }
}
