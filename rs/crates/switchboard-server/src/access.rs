//! What the person behind a request may do in which workspace. Admins may do everything everywhere; everyone else
//! has the rights an admin gave them, workspace by workspace. A workspace somebody has no right in does not exist
//! for them: what it holds is "not found", like something that was never there.

use std::{collections::HashMap, sync::Arc};

use axum::{extract::FromRequestParts, http::request::Parts};
use switchboard_core::{
    Error,
    agent::Agent,
    crew::Crew,
    space::{InSpace, Person, Right, Rights},
};
use switchboard_db::agents::Visible;

use crate::{
    AppState,
    error::{ApiError, ApiResult, ErrorKind},
    identity::{Identity, Role},
};

/// Changing definitions and reading them.
pub const CONFIGURE: &[Right] = &[Right::Configure];
/// Reading what agents remember.
pub const READ: &[Right] = &[Right::ReadAll, Right::Configure];
/// Starting agents, and working with those one started.
pub const START: &[Right] = &[Right::Run, Right::Configure];
/// Writing to agents, one's own or those of others, and so naming files in a message.
pub const WRITE: &[Right] = &[Right::Run, Right::ContinueAll, Right::Configure];
/// Any right at all (`continue_all` comes with `read_all`).
pub const MEMBER: &[Right] = &[Right::Run, Right::ReadAll, Right::Configure];

/// What a person starts: it is theirs, and so are the agents that were started below it.
pub trait Started: InSpace {
    /// How "not found" names it.
    const WHAT: &'static str;

    fn started_by(&self) -> Option<&Person>;
}

impl Started for Agent {
    const WHAT: &'static str = "the agent";

    fn started_by(&self) -> Option<&Person> {
        self.started_by.as_ref()
    }
}

impl Started for Crew {
    const WHAT: &'static str = "the crew";

    fn started_by(&self) -> Option<&Person> {
        self.started_by.as_ref()
    }
}

pub struct Access {
    pub identity: Identity,
    /// By workspace; not used for admins.
    rights: HashMap<String, Rights>,
}

impl FromRequestParts<Arc<AppState>> for Access {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let identity = Identity::from_request_parts(parts, state).await?;
        Self::of(state, identity).await
    }
}

fn refused(what: &str) -> ApiError {
    ApiError::new(
        ErrorKind::PermissionError,
        format!("Your rights in this workspace do not cover {what}."),
    )
}

impl Access {
    /// Read from the database with every request: a right that was taken away is gone at once, on every pod.
    pub async fn of(state: &AppState, identity: Identity) -> ApiResult<Self> {
        let rights = match identity.role {
            Role::Admin => HashMap::new(),
            Role::User => state.db.rights_of(&identity.id).await?,
        };
        Ok(Self { identity, rights })
    }

    pub fn is_admin(&self) -> bool {
        self.identity.role == Role::Admin
    }

    pub fn person(&self) -> Person {
        Person {
            id: self.identity.id.clone(),
            name: self.identity.name.clone(),
        }
    }

    pub fn rights_in(&self, space_id: &str) -> Rights {
        if self.is_admin() {
            return Rights::ALL;
        }
        self.rights.get(space_id).copied().unwrap_or_default()
    }

    pub fn has(&self, space_id: &str, right: Right) -> bool {
        self.rights_in(space_id).has(right)
    }

    /// Whether the person has one of the rights in any workspace.
    pub fn has_anywhere(&self, rights: &[Right]) -> bool {
        self.is_admin()
            || self
                .rights
                .values()
                .any(|held| rights.iter().any(|&right| held.has(right)))
    }

    /// Lets pass who has one of the rights in the workspace. `what` is the thing as "not found" names it, `doing`
    /// what is refused to members who lack the right.
    pub fn require(
        &self,
        space_id: &str,
        rights: &[Right],
        what: &str,
        doing: &str,
    ) -> ApiResult<()> {
        let held = self.rights_in(space_id);
        if rights.iter().any(|&right| held.has(right)) {
            return Ok(());
        }
        if held.any() {
            return Err(refused(doing));
        }
        Err(Error::not_found(what).into())
    }

    /// The thing, for who has one of the rights in its workspace.
    pub fn check<T: InSpace>(
        &self,
        found: Option<T>,
        rights: &[Right],
        what: &str,
        doing: &str,
    ) -> ApiResult<T> {
        let thing = found.ok_or_else(|| Error::not_found(what))?;
        self.require(thing.space_id(), rights, what, doing)?;
        Ok(thing)
    }

    /// What is left of a list for this person: the things of workspaces they have one of the rights in, and only
    /// those of `space_id` when it is given.
    pub fn only<T: InSpace>(
        &self,
        mut things: Vec<T>,
        rights: &[Right],
        space_id: Option<&str>,
    ) -> Vec<T> {
        things.retain(|thing| {
            let held = self.rights_in(thing.space_id());
            space_id.is_none_or(|wanted| wanted == thing.space_id())
                && rights.iter().any(|&right| held.has(right))
        });
        things
    }

    pub fn require_admin(&self, doing: &str) -> ApiResult<()> {
        if self.is_admin() {
            return Ok(());
        }
        Err(ApiError::new(
            ErrorKind::PermissionError,
            format!("Only administrators of Switchboard can {doing}."),
        ))
    }

    /// Whether the person started it and may still start agents there.
    fn is_own(&self, thing: &impl Started) -> bool {
        let held = self.rights_in(thing.space_id());
        START.iter().any(|&right| held.has(right))
            && thing
                .started_by()
                .is_some_and(|person| person.id == self.identity.id)
    }

    /// The crew or agent, for who may read it: one's own, and with `read_all` every one.
    pub fn readable<T: Started>(&self, found: Option<T>) -> ApiResult<T> {
        self.own_or(found, Right::ReadAll, "reading it")
    }

    /// The same for writing: messages, stopping, clicks, decisions about tool calls, ending loops.
    pub fn writable<T: Started>(&self, found: Option<T>) -> ApiResult<T> {
        self.own_or(found, Right::ContinueAll, "working with it")
    }

    /// The same for deleting.
    pub fn deletable<T: Started>(&self, found: Option<T>) -> ApiResult<T> {
        self.own_or(found, Right::Configure, "deleting it")
    }

    fn own_or<T: Started>(&self, found: Option<T>, right: Right, doing: &str) -> ApiResult<T> {
        let thing = found.ok_or_else(|| Error::not_found(T::WHAT))?;
        if self.is_own(&thing) || self.has(thing.space_id(), right) {
            return Ok(thing);
        }
        if self.rights_in(thing.space_id()).any() {
            return Err(refused(doing));
        }
        Err(Error::not_found(T::WHAT).into())
    }

    /// The agents a list may show; `None` shows all.
    pub fn visible(&self) -> Option<Visible> {
        if self.is_admin() {
            return None;
        }
        let spaces_with = |rights: &[Right]| {
            let held = self
                .rights
                .iter()
                .filter(|(_, held)| rights.iter().any(|&right| held.has(right)));
            held.map(|(space_id, _)| space_id.clone()).collect()
        };
        Some(Visible {
            person_id: self.identity.id.clone(),
            read_all: spaces_with(&[Right::ReadAll]),
            run: spaces_with(START),
        })
    }

    /// An agent as the person may see it: how it is set up is for those who configure its workspace.
    pub fn shown(&self, agent: Agent) -> Agent {
        if self.has(&agent.space_id, Right::Configure) {
            return agent;
        }
        agent.summary()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const OPS: &str = "space_ops";

    fn person(role: Role, rights: Rights) -> Access {
        Access {
            identity: Identity {
                id: "ada".to_owned(),
                name: "Ada".to_owned(),
                role,
            },
            rights: HashMap::from([(OPS.to_owned(), rights)]),
        }
    }

    fn agent(space_id: &str, started_by: Option<&str>) -> Option<Agent> {
        let started_by = started_by.map(|id| json!({"id": id, "name": id}));
        let agent = serde_json::from_value(json!({
            "id": "agent_1", "space_id": space_id, "crew_id": "crew_1", "name": "a", "task": "t",
            "source": {"type": "own"}, "deviations": {"model": "m"}, "revision": 1,
            "sandbox_of": "agent_1", "status": "sleeping",
            "is_stopped": false, "waiting_approvals": 0, "running_calls": 0, "loops": 0, "channels": [], "started_by": started_by,
            "created_at": "2026-01-01T00:00:00Z", "last_active_at": "2026-01-01T00:00:00Z",
        }));
        Some(agent.expect("an agent"))
    }

    const NOTHING: Rights = Rights {
        run: false,
        read_all: false,
        continue_all: false,
        configure: false,
    };
    const RUN: Rights = Rights {
        run: true,
        ..NOTHING
    };

    fn kind<T>(result: ApiResult<T>) -> Option<ErrorKind> {
        result.err().map(|error| error.kind())
    }

    #[test]
    fn people_work_with_what_they_started() {
        let ada = person(Role::User, RUN);
        let all = [Access::readable, Access::writable, Access::deletable];
        for may in all {
            assert_eq!(kind(may(&ada, agent(OPS, Some("ada")))), None);
            for other in [Some("bob"), None] {
                let refused = kind(may(&ada, agent(OPS, other)));
                assert_eq!(refused, Some(ErrorKind::PermissionError));
            }
            // one's own agent in a workspace one may not start agents in any more
            let lost = kind(may(&ada, agent("space_other", Some("ada"))));
            assert_eq!(lost, Some(ErrorKind::NotFoundError));
            assert_eq!(kind(may(&ada, None)), Some(ErrorKind::NotFoundError));
        }
    }

    #[test]
    fn each_right_opens_one_thing_of_others() {
        let theirs = || agent(OPS, Some("bob"));
        let may = |rights| {
            let ada = person(Role::User, rights);
            [
                ada.readable(theirs()).is_ok(),
                ada.writable(theirs()).is_ok(),
                ada.deletable(theirs()).is_ok(),
            ]
        };
        let reader = Rights {
            read_all: true,
            ..NOTHING
        };
        assert_eq!(may(reader), [true, false, false]);
        let colleague = Rights {
            continue_all: true,
            ..reader
        };
        assert_eq!(may(colleague), [true, true, false]);
        let configurer = Rights {
            configure: true,
            ..NOTHING
        };
        assert_eq!(may(configurer), [false, false, true]);
    }

    #[test]
    fn a_foreign_workspace_does_not_exist() {
        let ada = person(Role::User, RUN);
        let configure = |space| ada.require(space, CONFIGURE, "the skill", "changing skills");
        assert_eq!(kind(configure(OPS)), Some(ErrorKind::PermissionError));
        assert_eq!(
            kind(configure("space_other")),
            Some(ErrorKind::NotFoundError)
        );
        assert!(ada.require(OPS, START, "the workspace", "starting").is_ok());
    }

    #[test]
    fn admins_need_no_membership() {
        let admin = person(Role::Admin, NOTHING);
        assert!(admin.writable(agent("space_other", Some("bob"))).is_ok());
        assert!(admin.visible().is_none());
        assert!(admin.has_anywhere(CONFIGURE));
        let ada = person(Role::User, RUN);
        let visible = ada.visible().expect("a limit");
        assert_eq!(
            (visible.run, visible.read_all),
            (vec![OPS.to_owned()], vec![])
        );
        assert!(!ada.has_anywhere(CONFIGURE));
    }

    #[test]
    fn a_setup_is_shown_to_who_may_change_it() {
        let shown = |rights| {
            let agent = agent(OPS, None).expect("an agent");
            person(Role::User, rights).shown(agent).deviations
        };
        assert_eq!(shown(RUN), Default::default());
        assert_ne!(shown(Rights::ALL), Default::default());
    }
}
