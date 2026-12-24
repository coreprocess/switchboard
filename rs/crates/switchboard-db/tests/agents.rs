//! Agents against a real PostgreSQL: what they inherit, whom they start, and what goes when something is deleted.

mod common;

use std::time::Duration;

use common::{POD, World, by, deviations, from_person, helper, person};
use serde_json::json;
use switchboard_core::{
    Error,
    agent::{AgentStatus, SandboxChoice, Source},
    crew::{Budget, BudgetOverride},
    event::EventBody,
    id::{Kind, new_id},
    message::{NewMessage, Sender},
    money::Usd,
    profession::Affected,
    setup::Effort,
    skill::SkillFile,
};
use switchboard_db::{
    agents::{By, Deleted, NewSubagent, Visible},
    calls::CallStatus,
    crews::CrewFilter,
    setups::Used,
};

fn skill(name: &str) -> Vec<SkillFile> {
    vec![SkillFile {
        path: "SKILL.md".into(),
        content: format!("---\nname: {name}\ndescription: Helps.\n---\n").into(),
    }]
}

#[tokio::test]
async fn a_change_of_the_profession_reaches_the_last_subagent() {
    let world = World::new().await;
    let db = &world.db;
    let profession = world.profession("engineer", json!({})).await;
    let mut new = world.lead_of(&profession);
    new.deviations = deviations(json!({"system": {"type": "extend", "text": "Report at noon."}}));
    let lead = db.start_lead(&new).await.expect("an agent");
    assert_eq!(lead.name, "engineer");
    assert_eq!(lead.task, "Look after the logs");
    world.claim(&lead).await;
    let mut first = helper(&lead, "first", "Count errors");
    first.deviations = deviations(json!({"effort": "low"}));
    let first_id = world.start_below(&lead.id, &first).await;
    let first = world.agent(&first_id).await;
    let second_id = world
        .start_below(&first_id, &helper(&first, "second", "Count warnings"))
        .await;

    let changed = world.profession_spec(
        "engineer",
        json!({"model": {"id": "astra", "effort": "max"}, "system": "Watch closely."}),
    );
    db.update_profession(&profession.id, 1, &changed, &person("ada"))
        .await
        .expect("saved");
    let setup = db.setup(&second_id).await.expect("a setup");
    assert_eq!(setup.model.id, "astra");
    assert_eq!(setup.model.effort, Some(Effort::Low));
    assert_eq!(
        setup.system.as_deref(),
        Some("Watch closely.\n\nReport at noon.")
    );
    let setups = db.crew_setups(std::slice::from_ref(&lead.crew_id)).await;
    let setups = setups.expect("setups");
    assert_eq!((setups.len(), &setups[&second_id]), (3, &setup));

    let used = Used::Profession(&profession.id);
    let affected = db.affected(&world.space_id, used).await.expect("counted");
    assert_eq!(affected.agents, 3);
}

#[tokio::test]
async fn an_agent_can_be_compared_with_its_source() {
    let world = World::new().await;
    let db = &world.db;
    let profession = world.profession("engineer", json!({})).await;
    let mut new = world.lead_of(&profession);
    new.deviations = deviations(json!({"model": "astra"}));
    let lead = db.start_lead(&new).await.expect("an agent");
    let of_lead = db.agent_with_setup(&lead.id).await.expect("setups");
    assert_eq!(of_lead.agent, world.agent(&lead.id).await);
    let setup = of_lead.setup;
    assert_eq!(
        (setup.model.id.as_str(), setup.model.effort),
        ("astra", None)
    );
    assert_eq!(of_lead.inherited, Some(profession.spec.setup));

    world.claim(&lead).await;
    let mut helper = helper(&lead, "helper", "Count errors");
    helper.deviations = deviations(json!({"effort": "low"}));
    let helper = world.start_below(&lead.id, &helper).await;
    let of_helper = db.agent_with_setup(&helper).await.expect("setups");
    assert_eq!(of_helper.setup.model.effort, Some(Effort::Low));
    assert_eq!(of_helper.inherited, Some(setup));

    db.delete_profession(&profession.id).await.expect("deleted");
    let of_lead = db.agent_with_setup(&lead.id).await.expect("setups");
    assert_eq!(of_lead.inherited, None, "it stands alone now");
}

#[tokio::test]
async fn an_agent_passes_on_only_what_it_has() {
    let world = World::new().await;
    let db = &world.db;
    let own = db.create_skill(&world.space_id, &skill("own")).await;
    let other = db.create_skill(&world.space_id, &skill("other")).await;
    let (own, other) = (own.expect("a skill").id, other.expect("a skill").id);
    let other_environment = db
        .create_environment(&world.space_id, &common::environment("other"))
        .await
        .expect("an environment")
        .id;
    let reviewer = world
        .profession(
            "reviewer",
            json!({"environment_id": other_environment, "skill_ids": [other]}),
        )
        .await;
    let secret = world.profession("secret", json!({})).await;
    let engineer = world
        .profession(
            "engineer",
            json!({"skill_ids": [own], "profession_ids": [reviewer.id]}),
        )
        .await;
    let lead = db.start_lead(&world.lead_of(&engineer)).await;
    let lead = lead.expect("an agent");
    world.claim(&lead).await;

    let refused = [
        json!({"skill_ids": {"type": "extend", "items": [other]}}),
        json!({"environment_id": other_environment}),
        json!({"profession_ids": {"type": "extend", "items": [secret.id]}}),
        json!({"reachable_over_mcp": true}),
        // the sandbox is shared, and so is its memory
        json!({"memory": {"type": "override", "items": []}}),
    ];
    for change in refused {
        let mut new = helper(&lead, "helper", "Do it");
        new.deviations = deviations(change.clone());
        let result = db.start_subagent(&lead.id, POD, &new).await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{change}");
    }
    let from = |profession_id: &str| NewSubagent {
        name: None,
        source: Source::Profession {
            profession_id: profession_id.to_owned(),
        },
        ..helper(&lead, "", "Review it")
    };
    let result = db.start_subagent(&lead.id, POD, &from(&secret.id)).await;
    assert!(matches!(result, Err(Error::Invalid(_))));

    let id = world.start_below(&lead.id, &from(&reviewer.id)).await;
    let review = world.agent(&id).await;
    assert_eq!(review.name, "reviewer");
    assert_eq!(review.sandbox_of, review.id, "another environment");
    assert_eq!(review.crew_id, lead.crew_id);
    let shared = world
        .start_below(&lead.id, &helper(&lead, "a", "Do it"))
        .await;
    assert_eq!(world.agent(&shared).await.sandbox_of, lead.id);
    let mut alone = helper(&lead, "b", "Do it");
    alone.sandbox = SandboxChoice::Own;
    let alone = world.start_below(&lead.id, &alone).await;
    assert_eq!(world.agent(&alone).await.sandbox_of, alone);

    // what a person gives, an agent above may keep but not extend
    let given = deviations(json!({"skill_ids": {"type": "extend", "items": [other]}}));
    let saved = db
        .update_agent(&shared, "a", &given, Some(1), By::Outside)
        .await;
    assert_eq!(saved.expect("saved").agent.revision, 2);
    let late = db
        .update_agent(&shared, "z", &given, Some(1), By::Outside)
        .await;
    assert!(matches!(late, Err(Error::Conflict(_))));
    db.update_agent(&shared, "renamed", &given, None, by(&lead.id))
        .await
        .expect("only the name changes");
    let result = db
        .update_agent(&alone, "b", &given, None, by(&lead.id))
        .await;
    assert!(matches!(result, Err(Error::Invalid(_))));
    let result = db
        .update_agent(&lead.id, "b", &given, None, by(&alone))
        .await;
    assert!(matches!(result, Err(Error::Invalid(_))), "not below it");

    // someone two levels down works in an environment the lead does not have, and keeps it
    let review = world.agent(&id).await;
    let below = helper(&review, "part", "Look at a part");
    let below = world.start_below(&id, &below).await;
    let none = deviations(json!({}));
    db.update_agent(&below, "renamed", &none, None, by(&lead.id))
        .await
        .expect("nothing is added");
}

#[tokio::test]
async fn what_is_deleted_vanishes_everywhere() {
    let world = World::new().await;
    let db = &world.db;
    let one = db.create_skill(&world.space_id, &skill("one")).await;
    let two = db.create_skill(&world.space_id, &skill("two")).await;
    let (one, two) = (one.expect("a skill").id, two.expect("a skill").id);
    let store = db.create_memory_store(&world.space_id, "notes", None).await;
    let store = store.expect("a store").id;
    let budget = json!({"max_list_cost_usd": 5});
    let extra = json!({
        "skill_ids": [one], "memory": [{"memory_store_id": store}], "budget": budget,
    });
    let engineer = world.profession("engineer", extra).await;
    let mut new = world.lead_of(&engineer);
    new.deviations = deviations(json!({"skill_ids": {"type": "extend", "items": [two]}}));
    let lead = db.start_lead(&new).await.expect("an agent");

    let everyone = Affected {
        agents: 1,
        professions: vec!["engineer".to_owned()],
    };
    for used in [
        Used::Skill(&one),
        Used::MemoryStore(&store),
        Used::Environment(&world.environment_id),
    ] {
        let affected = db.affected(&world.space_id, used).await.expect("counted");
        assert_eq!(affected, everyone, "{used:?}");
    }
    let refused = db.delete_environment(&world.environment_id).await;
    assert!(matches!(refused, Err(Error::Conflict(_))));
    for skill in [&one, &two] {
        db.delete_skill(skill).await.expect("deleted");
    }
    db.delete_memory_store(&store).await.expect("deleted");
    let setup = db.setup(&lead.id).await.expect("a setup");
    assert!(setup.skill_ids.is_empty() && setup.memory.is_empty());
    let versions = db.profession_versions(&engineer.id).await;
    let versions = versions.expect("versions");
    assert_eq!(versions.len(), 3);
    assert_eq!(versions[0].updated_by, None, "Switchboard saved it");

    // agents of a deleted profession keep what they have, and their crew the budget
    db.delete_profession(&engineer.id).await.expect("deleted");
    assert_eq!(db.setup(&lead.id).await.expect("a setup"), setup);
    assert_eq!(world.agent(&lead.id).await.source, Source::Own);
    let crew = db.crew(&lead.crew_id).await.expect("read").expect("a crew");
    let limit = crew.budget.expect("a budget").max_list_cost_usd;
    assert_eq!(limit, Usd::from_micros(5_000_000));

    let refused = db.delete_space(&world.space_id).await;
    assert!(matches!(refused, Err(Error::Conflict(_))));
    db.delete_agent(&lead.id, By::Outside)
        .await
        .expect("deleted");
    db.delete_environment(&world.environment_id)
        .await
        .expect("deleted");
    db.delete_space(&world.space_id).await.expect("deleted");
}

#[tokio::test]
async fn an_agent_goes_with_everyone_below_it() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let first = world
        .start_below(&lead.id, &helper(&lead, "first", "Do it"))
        .await;
    let first_agent = world.agent(&first).await;
    let second = world
        .start_below(&first, &helper(&first_agent, "second", "Do it"))
        .await;
    let deleted = db.delete_agent(&first, By::Outside).await.expect("deleted");
    assert_eq!(deleted.agent_ids.len(), 2);
    assert!(db.agent(&second).await.expect("read").is_none());
    let log = world.log(&lead.id).await;
    let told = log.iter().any(
        |body| matches!(body, EventBody::MessageReceived { text, .. } if text.contains(&first)),
    );
    assert!(told, "{log:?}");
    let again = db.delete_agent(&first, By::Outside).await.expect("nothing");
    assert!(again.agent_ids.is_empty());

    db.delete_agent(&lead.id, By::Outside)
        .await
        .expect("deleted");
    assert!(db.crew(&lead.crew_id).await.expect("read").is_none());
}

#[tokio::test]
async fn inactive_agents_expire_from_the_bottom_up() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let below = world
        .start_below(&lead.id, &helper(&lead, "helper", "Do it"))
        .await;
    world.read(&below).await;
    world.end_turn(&below, "Done").await;
    world.read(&lead.id).await;
    world.end_turn(&lead.id, "Done").await;
    let long = Duration::from_secs(91 * 24 * 60 * 60);
    assert!(db.expired_agents(10).await.expect("asked").is_empty());
    db.age_agent(&lead.id, long).await.expect("aged");
    assert!(
        db.expired_agents(10).await.expect("asked").is_empty(),
        "someone below it is still active"
    );
    db.age_agent(&below, long).await.expect("aged");
    assert_eq!(
        db.expired_agents(10).await.expect("asked"),
        [below.as_str()]
    );
    let early = db.delete_expired_agent(&lead.id).await;
    assert_eq!(early.expect("looked"), Deleted::default(), "not yet");
    let deleted = db.delete_expired_agent(&below).await.expect("deleted");
    assert_eq!(deleted.agent_ids, [below.as_str()]);
    assert!(world.read(&lead.id).await.is_empty(), "it had its answer");
    assert_eq!(
        db.expired_agents(10).await.expect("asked"),
        [lead.id.as_str()]
    );
    let rhythm = serde_json::from_value(json!({"type": "every", "minutes": 60})).expect("a rhythm");
    db.create_loop(&lead.id, "Look again", &rhythm, By::Outside)
        .await
        .expect("a loop");
    assert!(db.expired_agents(10).await.expect("asked").is_empty());
    // it was found before, but does something again
    let late = db.delete_expired_agent(&lead.id).await.expect("looked");
    assert_eq!(late, Deleted::default());
}

#[tokio::test]
async fn a_list_shows_the_crews_a_person_may_read() {
    let world = World::new().await;
    let db = &world.db;
    let own = world.lead().await;
    let profession = world.profession("engineer", json!({})).await;
    let mut new = world.lead_of(&profession);
    new.started_by = Some(person("bob"));
    let foreign = db.start_lead(&new).await.expect("an agent");
    let listed = |filter: CrewFilter| async move {
        let filter = CrewFilter {
            limit: 50,
            ..filter
        };
        let crews = db.crews(&filter).await.expect("listed");
        crews.into_iter().map(|crew| crew.id).collect::<Vec<_>>()
    };
    let sees = |read_all: bool, run: bool| CrewFilter {
        visible: Some(Visible {
            person_id: "ada".to_owned(),
            read_all: read_all
                .then(|| world.space_id.clone())
                .into_iter()
                .collect(),
            run: run.then(|| world.space_id.clone()).into_iter().collect(),
        }),
        ..CrewFilter::default()
    };
    let both = [foreign.crew_id.clone(), own.crew_id.clone()];
    assert_eq!(listed(CrewFilter::default()).await, both);
    assert_eq!(listed(sees(true, false)).await, both);
    assert_eq!(listed(sees(false, true)).await, [own.crew_id.as_str()]);
    assert!(listed(sees(false, false)).await.is_empty());
    let of_profession = CrewFilter {
        profession_id: Some(profession.id.clone()),
        ..CrewFilter::default()
    };
    assert_eq!(listed(of_profession).await, [foreign.crew_id.as_str()]);
    db.update_agent(&own.id, "Night 100%", &own.deviations, None, By::Outside)
        .await
        .expect("renamed");
    let named = |name: &str| CrewFilter {
        name: Some(name.to_owned()),
        ..CrewFilter::default()
    };
    assert_eq!(listed(named("nIGHT 100%")).await, [own.crew_id.as_str()]);
    assert!(listed(named("night_")).await.is_empty());
    assert_eq!(listed(named(&own.id)).await, [own.crew_id.as_str()]);
    assert!(listed(named("agent_")).await.is_empty(), "not a part of it");

    let limited = BudgetOverride::Limited {
        budget: Budget {
            max_list_cost_usd: Usd::from_micros(1),
            period: Default::default(),
        },
    };
    let crew = db.set_crew_budget(&own.crew_id, Some(&limited)).await;
    assert!(!crew.expect("saved").is_spent());
    let crew = db.set_crew_budget(&own.crew_id, None).await;
    assert_eq!(crew.expect("saved").budget, None);
}

#[tokio::test]
async fn files_stay_as_long_as_a_message_names_them() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let other = world.lead().await;
    let kept = db.put_file("a.csv", "text/csv", b"1", Some("ada")).await;
    let stray = db.put_file("b.csv", "text/csv", b"2", None).await;
    let (kept, stray) = (kept.expect("stored"), stray.expect("stored"));
    assert!(db.is_upload_of("ada", &kept.id).await.expect("checked"));
    assert!(!db.is_upload_of("ada", &stray.id).await.expect("checked"));

    let with = |id: &str| NewMessage {
        file_ids: vec![id.to_owned()],
        ..from_person("")
    };
    db.send(&lead.id, &with(&kept.id), By::Outside)
        .await
        .expect("sent");
    let missing = db.send(&lead.id, &with("file_unknown1"), By::Outside).await;
    assert!(matches!(missing, Err(Error::Invalid(_))));
    let has = |agent: String| {
        let kept = kept.id.clone();
        async move { db.agent_has_file(&agent, &kept).await.expect("checked") }
    };
    assert!(has(lead.id.clone()).await && !has(other.id.clone()).await);

    let missing = || async { db.missing_files(&lead.id, "box-1").await.expect("asked") };
    assert_eq!(missing().await, std::slice::from_ref(&kept));
    db.set_file_placed(&lead.id, &kept.id, "box-1")
        .await
        .expect("noted");
    assert!(missing().await.is_empty());
    assert_eq!(
        db.missing_files(&lead.id, "box-2").await.expect("asked"),
        std::slice::from_ref(&kept),
        "a new sandbox gets it again"
    );
    db.send(&lead.id, &with(&kept.id), By::Outside)
        .await
        .expect("sent");
    assert_eq!(
        missing().await,
        std::slice::from_ref(&kept),
        "and so does this one with another message: the agent may have removed it"
    );

    sqlx::query("update files set created_at = now() - interval '2 days'")
        .execute(db.pool())
        .await
        .expect("aged");
    assert_eq!(db.remove_unused_files().await.expect("removed"), 1);
    assert!(db.file(&stray.id).await.expect("read").is_none());
    let (_, content) = db.file(&kept.id).await.expect("read").expect("kept");
    assert_eq!(content, b"1");
    db.delete_agent(&lead.id, By::Outside)
        .await
        .expect("deleted");
    assert_eq!(db.remove_unused_files().await.expect("removed"), 1);
}

#[tokio::test]
async fn whoever_waits_is_told_when_nothing_comes_any_more() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let first = world
        .start_below(&lead.id, &helper(&lead, "first", "Do it"))
        .await;
    world.read(&first).await;
    let caller = world.agent(&first).await;
    let start = async |name: &str| {
        let id = world
            .start_below(&first, &helper(&caller, name, "Do a part"))
            .await;
        world.read(&id).await;
        id
    };
    let (second, third) = (start("second").await, start("third").await);
    world.end_turn(&first, "I wait").await;
    let notices = async |id: &str| {
        let events = world.read(id).await;
        events
            .into_iter()
            .filter_map(|event| match event.body {
                EventBody::MessageReceived {
                    from: Sender::Switchboard { notice },
                    text,
                    ..
                } => Some((notice, text)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // the lead asked for it; the one between waits
    db.delete_agent(&second, by(&lead.id))
        .await
        .expect("deleted");
    let told = notices(&first).await;
    assert_eq!(told[0].0, "subagent-deleted");
    assert!(told[0].1.contains(&second), "{told:?}");
    assert!(notices(&lead.id).await.is_empty());

    world.end_turn(&first, "I still wait").await;
    db.stop_agent(&third, By::Outside).await.expect("stopped");
    let told = notices(&first).await;
    assert_eq!(told[0].0, "subagent-stopped");
    assert!(told[0].1.contains(&third), "{told:?}");

    // it does not wait for anyone now, so the lead gets its answer
    world.end_turn(&first, "Nothing came").await;
    let events = world.read(&lead.id).await;
    let answer = events.iter().any(|event| {
        matches!(&event.body, EventBody::MessageReceived { text, .. } if text == "Nothing came")
    });
    assert!(answer, "{events:?}");
}

#[tokio::test]
async fn nobody_starts_agents_below_one_that_was_stopped() {
    let world = World::new().await;
    let other = world.other_pod().await;
    for round in 0..15 {
        let lead = world.running_lead().await;
        let new = helper(&lead, "helper", "Do it");
        let (started, stopped) = tokio::join!(
            world.db.start_subagent(&lead.id, POD, &new),
            other.stop_agent(&lead.id, By::Outside),
        );
        stopped.expect("stopped");
        match started {
            Ok((id, _)) => {
                let worker = world.db.worker(&id).await.expect("read");
                let agent = world.agent(&id).await;
                let is_stopping = worker.is_some_and(|worker| worker.stop_requested);
                assert!(agent.is_stopped || is_stopping, "round {round}");
            }
            Err(error) => assert!(matches!(error, Error::Conflict(_)), "{error}"),
        }
        let late = world.db.start_subagent(&lead.id, POD, &new).await;
        assert!(matches!(late, Err(Error::Conflict(_))));
    }
}

#[tokio::test]
async fn definitions_change_while_agents_start() {
    let world = World::new().await;
    let (db, other) = (&world.db, world.other_pod().await);
    for round in 0..10 {
        let one = db
            .create_skill(&world.space_id, &skill(&format!("one-{round}")))
            .await;
        let two = db
            .create_skill(&world.space_id, &skill(&format!("two-{round}")))
            .await;
        let (one, two) = (one.expect("a skill").id, two.expect("a skill").id);
        let extra = json!({"skill_ids": [one, two]});
        let engineer = world
            .profession(&format!("engineer-{round}"), extra.clone())
            .await;
        let mut new = world.lead_of(&engineer);
        new.deviations =
            deviations(json!({"skill_ids": {"type": "override", "items": [two, one]}}));
        let (first, second, lead) = tokio::join!(
            db.delete_skill(&one),
            other.delete_skill(&two),
            db.start_lead(&new),
        );
        first.expect("deleted");
        second.expect("deleted");
        let profession = db.profession(&engineer.id).await.expect("read");
        let profession = profession.expect("a profession");
        assert!(profession.spec.setup.skill_ids.is_empty(), "round {round}");
        match lead {
            Ok(lead) => {
                let setup = db.setup(&lead.id).await.expect("a setup");
                assert!(setup.skill_ids.is_empty(), "round {round}");
            }
            Err(error) => assert!(matches!(error, Error::Invalid(_)), "{error}"),
        }

        // of two people who change the same version, one is told
        let version = profession.version;
        let spec = |system: &str| {
            world.profession_spec(&format!("engineer-{round}"), json!({"system": system}))
        };
        let (ada, bob) = (person("ada"), person("bob"));
        let (spec_a, spec_b) = (spec("A"), spec("B"));
        let (one, two) = tokio::join!(
            db.update_profession(&engineer.id, version, &spec_a, &ada),
            other.update_profession(&engineer.id, version, &spec_b, &bob),
        );
        assert!(one.is_ok() != two.is_ok(), "round {round}");
        let refused = one.err().or(two.err());
        assert!(matches!(refused, Some(Error::Conflict(_))));
    }
}

#[tokio::test]
async fn who_waits_for_an_agent_learns_that_it_expired() {
    let world = World::new().await;
    let db = &world.db;
    let lead = world.running_lead().await;
    let below = world
        .start_below(&lead.id, &helper(&lead, "helper", "Do it"))
        .await;
    world.read(&below).await;
    let call = world.new_call(&below, CallStatus::NeedsApproval).await;
    world.put_off(&below, &call).await;
    world.end_turn(&below, "Someone has to allow it").await;
    world.end_turn(&lead.id, "I wait").await;
    let long = Duration::from_secs(91 * 24 * 60 * 60);
    db.age_agent(&below, long).await.expect("aged");
    let deleted = db.delete_expired_agent(&below).await.expect("deleted");
    assert_eq!(deleted.agent_ids, [below.as_str()]);
    assert_eq!(world.agent(&lead.id).await.status, AgentStatus::Working);
    let messages = world.read(&lead.id).await;
    let told = matches!(&messages[..], [event]
        if matches!(&event.body, EventBody::MessageReceived { text, .. } if text.contains(&below)));
    assert!(told, "{messages:?}");
}

#[tokio::test]
async fn deleting_a_profession_locks_agents_in_order() {
    let world = World::new().await;
    let db = &world.db;
    let profession = world.profession("engineer", json!({})).await;
    let mut leads = Vec::new();
    for _ in 0..2 {
        let lead = db.start_lead(&world.lead_of(&profession)).await;
        leads.push(lead.expect("an agent"));
    }
    leads.sort_by(|one, other| one.id.cmp(&other.id));
    let (low, high) = (&leads[0], &leads[1]);
    world.claim(high).await;
    // someone below `high` with deviations and a later ID
    let helper_id = loop {
        let mut new = helper(high, "helper", "Do it");
        new.deviations = deviations(json!({"effort": "low"}));
        let id = world.start_below(&high.id, &new).await;
        if id > high.id {
            break id;
        }
        db.delete_agent(&id, By::Outside).await.expect("deleted");
    };

    let mut holder = db.pool().begin().await.expect("a transaction");
    sqlx::query("select id from agents where id = $1 for no key update")
        .bind(&low.id)
        .execute(&mut *holder)
        .await
        .expect("locked");
    let deleting = tokio::spawn({
        let (db, id) = (db.clone(), profession.id.clone());
        async move { db.delete_profession(&id).await }
    });
    world.wait_for_locks(1).await;
    // it waits for the first agent and holds none of the later ones
    let stop = db.stop_agent(&high.id, By::Outside);
    let stopped = tokio::time::timeout(Duration::from_secs(5), stop).await;
    stopped.expect("nothing is in the way").expect("stopped");
    holder.rollback().await.expect("released");
    deleting.await.expect("no panic").expect("deleted");
    for id in [&low.id, &high.id] {
        assert_eq!(world.agent(id).await.source, Source::Own);
    }
    assert!(world.agent(&helper_id).await.is_stopped);
}

#[tokio::test]
async fn an_agent_whose_setup_became_unusable_still_counts() {
    let world = World::new().await;
    let db = &world.db;
    let own = db
        .create_environment(&world.space_id, &common::environment("own"))
        .await
        .expect("an environment")
        .id;
    let long = |count: usize| json!({"system": "x".repeat(count)});
    let profession = world.profession("engineer", long(300_000)).await;
    let mut new = world.lead_of(&profession);
    new.deviations = deviations(json!({
        "environment_id": own, "system": {"type": "extend", "text": "y".repeat(50_000)},
    }));
    let lead = db.start_lead(&new).await.expect("an agent");
    let longer = world.profession_spec("engineer", long(390_000));
    db.update_profession(&profession.id, 1, &longer, &person("ada"))
        .await
        .expect("saved");
    let setup = db.setup(&lead.id).await;
    assert!(matches!(setup, Err(Error::Invalid(_))));

    let used = Used::Environment(&own);
    let affected = db.affected(&world.space_id, used).await.expect("counted");
    assert_eq!(affected.agents, 1);
    let refused = db.delete_environment(&own).await;
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    let deleted = db.delete_profession(&profession.id).await;
    deleted.expect("nobody else is kept from working");

    // whoever looks after it can shorten it
    let setup = db.agent_with_setup(&lead.id).await.expect("a setup").setup;
    assert_eq!(setup.environment_id, own);
    let mut shorter = world.agent(&lead.id).await.deviations;
    let system = deviations(json!({"system": {"type": "override", "text": "Be brief."}}));
    shorter.system = system.system;
    db.update_agent(&lead.id, "engineer", &shorter, None, By::Outside)
        .await
        .expect("repaired");
    let setup = db.setup(&lead.id).await.expect("a setup");
    assert_eq!(setup.system.as_deref(), Some("Be brief."));
}

#[tokio::test]
async fn a_crew_starts_or_counts_as_gone_but_not_both() {
    let world = World::new().await;
    let (db, other) = (&world.db, world.other_pod().await);
    let profession = world.profession("engineer", json!({})).await;
    let new = world.lead_of(&profession);
    let due = async || {
        sqlx::query("update gone_crews set gone_at = now()")
            .execute(db.pool())
            .await
            .expect("time passes");
    };
    let late = new_id(Kind::Crew);
    db.expect_crew(&late).await.expect("noted");
    due().await;
    assert_eq!(other.gone_crews(10).await.expect("read"), [late.as_str()]);
    let refused = db.start_expected_crew(&late, &new).await;
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    other.crew_forgotten(&late).await.expect("noted");
    let refused = db.start_expected_crew(&late, &new).await;
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");

    // while it waits for the workspace, its time passes; nobody is told that it is gone
    let slow = new_id(Kind::Crew);
    db.expect_crew(&slow).await.expect("noted");
    sqlx::query("update gone_crews set gone_at = now() + interval '1 second'")
        .execute(db.pool())
        .await
        .expect("time passes");
    let mut held = db.pool().begin().await.expect("begun");
    sqlx::query("select 1 from spaces where id = $1 for update")
        .bind(&world.space_id)
        .execute(&mut *held)
        .await
        .expect("held");
    let told = async {
        world.wait_for_locks(1).await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let waiting = other.gone_crews(10).await.expect("read");
        held.rollback().await.expect("released");
        waiting
    };
    let (started, told) = tokio::join!(db.start_expected_crew(&slow, &new), told);
    assert_eq!(started.expect("an agent").crew_id, slow);
    assert!(told.is_empty(), "{told:?}");
    assert!(other.gone_crews(10).await.expect("read").is_empty());
}
