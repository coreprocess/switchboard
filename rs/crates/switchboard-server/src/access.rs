//! What the person behind a request may do in which workspace. Admins may do everything everywhere; everyone else
//! has the rights an admin gave them, workspace by workspace. A workspace somebody has no right in does not exist
//! for them: what it holds is "not found", like something that was never there.

use std::{collections::HashMap, sync::Arc};

use axum::{extract::FromRequestParts, http::request::Parts};
use switchboard_core::{
    Error,
    session::Session,
    space::{InSpace, Person, Right, Rights},
};
use switchboard_db::sessions::Visible;

use crate::{
    AppState,
    error::{ApiError, ApiResult, ErrorKind},
    identity::{Identity, Role},
};

/// Changing definitions and reading them.
pub const CONFIGURE: &[Right] = &[Right::Configure];
/// Reading what agents remember.
pub const READ: &[Right] = &[Right::ReadAll, Right::Configure];
/// Any right at all (`continue_all` comes with `read_all`).
pub const MEMBER: &[Right] = &[Right::Run, Right::ReadAll, Right::Configure];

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

    fn is_own(&self, session: &Session) -> bool {
        session.created_by_id() == Some(self.identity.id.as_str())
    }

    /// Everyone reads the sessions they started where they may run agents; `read_all` opens the others.
    pub fn can_read(&self, session: &Session) -> bool {
        let held = self.rights_in(&session.space_id);
        held.read_all || (held.run && self.is_own(session))
    }

    /// The same for writing: messages, interruptions, decisions about tool calls, archiving.
    pub fn can_continue(&self, session: &Session) -> bool {
        let held = self.rights_in(&session.space_id);
        held.continue_all || (held.run && self.is_own(session))
    }

    /// The session, for who may read it.
    pub fn readable(&self, found: Option<Session>) -> ApiResult<Session> {
        self.session(found, Self::can_read, "reading this session")
    }

    /// The session, for who may write to it.
    pub fn continuable(&self, found: Option<Session>) -> ApiResult<Session> {
        self.session(found, Self::can_continue, "working with this session")
    }

    fn session(
        &self,
        found: Option<Session>,
        may: fn(&Self, &Session) -> bool,
        doing: &str,
    ) -> ApiResult<Session> {
        const WHAT: &str = "the session";
        let session = found.ok_or_else(|| Error::not_found(WHAT))?;
        if may(self, &session) {
            return Ok(session);
        }
        if self.rights_in(&session.space_id).any() {
            return Err(refused(doing));
        }
        Err(Error::not_found(WHAT).into())
    }

    /// The sessions a list may show; `None` shows all.
    pub fn visible_sessions(&self) -> Option<Visible> {
        if self.is_admin() {
            return None;
        }
        let spaces_with = |right| {
            let held = self.rights.iter().filter(|(_, held)| held.has(right));
            held.map(|(space_id, _)| space_id.clone()).collect()
        };
        Some(Visible {
            person_id: self.identity.id.clone(),
            read_all: spaces_with(Right::ReadAll),
            run: spaces_with(Right::Run),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;
    use switchboard_core::session::CREATED_BY_ID;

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

    fn session(space_id: &str, started_by: Option<&str>) -> Session {
        let metadata: BTreeMap<String, String> = started_by
            .map(|id| (CREATED_BY_ID.to_owned(), id.to_owned()))
            .into_iter()
            .collect();
        serde_json::from_value(json!({
            "id": "sesn_1", "space_id": space_id, "title": null, "status": "idle",
            "agent": {"name": "a", "model": {"id": "m"}}, "environment_id": "env_1",
            "environment": {"packages": {}, "networking": {"type": "unrestricted"}},
            "vault_ids": [], "resources": [], "metadata": metadata,
            "usage": {"input_tokens": 0, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0,
                      "output_tokens": 0, "list_cost_usd": 0},
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        }))
        .expect("a session")
    }

    const RUN: Rights = Rights {
        run: true,
        read_all: false,
        continue_all: false,
        configure: false,
    };

    #[test]
    fn people_work_with_their_own_sessions_only() {
        let ada = person(Role::User, RUN);
        let own = session(OPS, Some("ada"));
        let foreign = session(OPS, Some("bob"));
        let of_teams = session(OPS, None);
        assert!(ada.can_read(&own) && ada.can_continue(&own));
        for other in [&foreign, &of_teams] {
            assert!(!ada.can_read(other) && !ada.can_continue(other));
        }
        // one's own session in a workspace one may not run agents in any more
        assert!(!ada.can_read(&session("space_other", Some("ada"))));
    }

    #[test]
    fn reading_all_is_not_writing() {
        let reader = person(
            Role::User,
            Rights {
                read_all: true,
                ..Rights::default()
            },
        );
        let foreign = session(OPS, Some("bob"));
        assert!(reader.can_read(&foreign) && !reader.can_continue(&foreign));
        let colleague = person(
            Role::User,
            Rights {
                read_all: true,
                continue_all: true,
                ..Rights::default()
            },
        );
        assert!(colleague.can_continue(&foreign) && colleague.can_continue(&session(OPS, None)));
    }

    #[test]
    fn a_foreign_workspace_does_not_exist() {
        let ada = person(Role::User, RUN);
        let kind = |result: ApiResult<()>| result.expect_err("refused").kind();
        let configure = [Right::Configure];
        assert_eq!(
            kind(ada.require(OPS, &configure, "the agent", "changing agents")),
            ErrorKind::PermissionError
        );
        assert_eq!(
            kind(ada.require("space_other", &configure, "the agent", "changing agents")),
            ErrorKind::NotFoundError
        );
        assert!(
            ada.require(OPS, &[Right::Run], "the deployment", "starting sessions")
                .is_ok()
        );
        let foreign = ada.readable(Some(session("space_other", Some("bob"))));
        assert_eq!(
            foreign.expect_err("refused").kind(),
            ErrorKind::NotFoundError
        );
        let hidden = ada.readable(Some(session(OPS, Some("bob"))));
        assert_eq!(
            hidden.expect_err("refused").kind(),
            ErrorKind::PermissionError
        );
    }

    #[test]
    fn admins_need_no_membership() {
        let admin = person(Role::Admin, Rights::default());
        assert!(admin.can_continue(&session("space_other", Some("bob"))));
        assert!(admin.visible_sessions().is_none());
        assert!(admin.has_anywhere(&[Right::Configure]));
        let ada = person(Role::User, RUN);
        let visible = ada.visible_sessions().expect("a limit");
        assert_eq!(
            (visible.run, visible.read_all),
            (vec![OPS.to_owned()], vec![])
        );
        assert!(!ada.has_anywhere(&[Right::Configure]));
    }
}
