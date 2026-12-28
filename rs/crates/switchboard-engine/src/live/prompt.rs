//! The system prompt: the agent's own instructions, how things work here, and what the agent has. The same setup always
//! gives the same text; what changes by itself, such as the time, stays out of it.

use std::fmt::Write as _;

use switchboard_core::{
    agent::Agent,
    credential::GithubApp,
    environment::{Networking, PACKAGE_HOSTS},
    memory::MemoryAccess,
    model::ModelNote,
    profession::Profession,
    skill::Skill,
    text::{neutralise, quoted},
};
use switchboard_db::run::Worker;

use super::{
    Basis,
    toolbox::{Toolbox, has_artifacts, has_sandbox, reads_files},
};
use crate::{
    crew::Member,
    flow::Flow,
    platform::LIST_ACCOUNTS,
    workspace::{FILES_ROOT, MEMORY_ROOT, Mount, SKILLS_ROOT, Variable, home_of, skill_dir},
};

const APPENDIX: &str = include_str!("../../../../../prompt/switchboard-appendix.md");
/// For agents that have the tools.
const ARTIFACTS: &str = include_str!("../../../../../prompt/switchboard-artifacts.md");

/// What an agent finds around it.
pub(super) struct Surroundings {
    pub skills: Vec<Skill>,
    pub professions: Vec<Profession>,
    pub caller: Option<Agent>,
    /// Whose sandbox it shares.
    pub host: Option<Agent>,
    /// The working directory.
    pub home: String,
    /// The provider's ID of the sandbox, if there is one.
    pub sandbox_id: Option<String>,
    /// These three are the sandbox's, so they come from the agent it belongs to.
    pub networking: Networking,
    pub variables: Vec<Variable>,
    pub mounts: Vec<Mount>,
}

impl Member {
    pub(super) async fn surroundings(
        &self,
        worker: &Worker,
        agent: &Agent,
        basis: &Basis,
    ) -> Flow<Surroundings> {
        let engine = self.engine();
        let db = &engine.db;
        let mut skills = Vec::new();
        for id in &basis.setup.skill_ids {
            skills.extend(db.skill(id).await?);
        }
        let mut professions = Vec::new();
        for id in &basis.setup.profession_ids {
            professions.extend(db.profession(id).await?);
        }
        let caller = match &agent.caller_id {
            Some(id) => db.agent(id).await?,
            None => None,
        };
        let is_own = worker.sandbox_of == worker.id;
        let host = if is_own {
            None
        } else {
            db.agent(&worker.sandbox_of).await?
        };
        let equipment = engine.equipment(&worker.sandbox_of).await?;
        let sandbox = db.sandbox(&worker.sandbox_of).await?;
        let workspace = self.crew.workspace(&worker.sandbox_of);
        if let Some(state) = &sandbox
            && state.provider_id.is_some()
            && state.access != workspace.access_of(&equipment)
            && let Err(error) = workspace.follow_access(&equipment).await
        {
            // the next request or tool call tries again
            let reason = error.for_model()?;
            tracing::warn!(agent = %self.id, reason, "the sandbox did not get its new rights yet");
        }
        Ok(Surroundings {
            skills,
            professions,
            caller,
            host,
            home: home_of(&worker.sandbox_of, &worker.id),
            // nobody has worked in one that is not ready
            sandbox_id: sandbox
                .filter(|state| state.ready)
                .and_then(|state| state.provider_id),
            networking: equipment.environment.spec.networking,
            variables: equipment.variables,
            mounts: equipment.mounts,
        })
    }
}

pub(super) fn write(
    agent: &Agent,
    basis: &Basis,
    around: &Surroundings,
    toolbox: &Toolbox,
) -> String {
    let mut parts = Vec::new();
    parts.extend(basis.setup.system.clone());
    parts.push(APPENDIX.trim().to_owned());
    if has_artifacts(&toolbox.routes) {
        parts.push(ARTIFACTS.trim().to_owned());
    }
    parts.push(describe_agent(agent, around));
    parts.push(describe_model(basis));
    if has_sandbox(&toolbox.routes) {
        parts.push(describe_sandbox(basis, around));
    }
    if reads_files(&toolbox.routes) {
        parts.extend(describe_skills(&around.skills));
        parts.extend(describe_memory(&around.mounts));
    }
    parts.extend(describe_professions(&around.professions));
    parts.extend(toolbox.instructions.iter().cloned());
    parts.join("\n\n")
}

fn describe_agent(agent: &Agent, around: &Surroundings) -> String {
    let mut text = format!(
        "# Who you are\n\nYou are the agent {} (`{}`) of the crew `{}`.",
        quoted(&agent.name),
        agent.id,
        agent.crew_id
    );
    match &around.caller {
        None => text.push_str(
            " You lead the crew: every other agent in it was started by you or below you.",
        ),
        Some(caller) => {
            let _ = write!(
                text,
                " You are a subagent of {} (`{}`), which started you. When an agent above you \
                 writes to you, it gets what you say last before you rest.",
                quoted(&caller.name),
                caller.id
            );
        }
    }
    text
}

fn describe_model(basis: &Basis) -> String {
    let effort = match basis.setup.model.effort {
        Some(effort) => format!(" with {} effort", format!("{effort:?}").to_lowercase()),
        None => String::new(),
    };
    format!(
        "# Your model\n\nYou run on the model {}{effort}.{}",
        quoted(&basis.model.id),
        describe_note(&basis.note)
    )
}

/// What an admin says about a model, as a continuation of a sentence about it.
fn describe_note(note: &ModelNote) -> String {
    let mut text = String::new();
    if let Some(league) = note.league {
        let _ = write!(text, " It is in league {league} (1 is the strongest).");
    }
    if let Some(strengths) = &note.strengths {
        let _ = write!(text, " Strengths: {}", neutralise(strengths));
    }
    text
}

fn describe_sandbox(basis: &Basis, around: &Surroundings) -> String {
    let home = &around.home;
    let mut text = format!(
        "# Your sandbox\n\nYour tools work in a Linux sandbox. You are root, and `{home}` is your working directory. \
         {} Files that come with messages are in `{FILES_ROOT}`. Run `date` for the time.",
        describe_lifetime(&around.mounts)
    );
    match &around.host {
        None => text.push_str(
            " The sandbox belongs to you; subagents that share it have directories of their own.",
        ),
        Some(host) => {
            let _ = write!(
                text,
                " The sandbox belongs to {} (`{}`), whose working directory is `{}`. You share its files, its memory \
                 and its network, but have a shell of your own.",
                quoted(&host.name),
                host.id,
                home_of(&host.id, &host.id)
            );
        }
    }
    if let Networking::Limited {
        allowed_hosts,
        allow_package_managers,
        allow_mcp_servers,
    } = &around.networking
    {
        let mut hosts: Vec<&str> = allowed_hosts.iter().map(String::as_str).collect();
        if *allow_package_managers {
            hosts.extend(PACKAGE_HOSTS);
        }
        let hosts = if hosts.is_empty() {
            "no hosts at all".to_owned()
        } else {
            hosts.join(", ")
        };
        let _ = write!(text, "\n\nFrom the sandbox you reach only: {hosts}.");
        if *allow_mcp_servers && !basis.environment.spec.mcp_servers.is_empty() {
            text.push_str(" The hosts of the MCP servers are open, too.");
        }
    }
    if !around.variables.is_empty() {
        text.push_str(
            "\n\nThese environment variables hold credentials. You see placeholders; the real values are put into the \
             headers of HTTPS requests to the named hosts. Use them as if they were real, and don't write them into \
             files, messages or URLs.\n",
        );
        for Variable {
            name,
            hosts,
            github,
            ..
        } in &around.variables
        {
            let _ = write!(text, "\n- `{name}`: {}", hosts.join(", "));
            if let Some(app) = github {
                text.push_str(&describe_accounts(name, app));
            }
        }
    }
    text
}

fn describe_lifetime(mounts: &[Mount]) -> String {
    let lasting = if mounts.is_empty() {
        "nothing in it"
    } else {
        "only what is in the memory directories"
    };
    format!(
        "Its files are a work surface, not a store: they go with the agent that the sandbox belongs to at the latest, \
         and {lasting} outlives it."
    )
}

fn describe_skills(skills: &[Skill]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut text = format!(
        "# Skills\n\nSkills are folders in `{SKILLS_ROOT}` with instructions for particular tasks. When a task \
         matches a description, read the skill's `SKILL.md` first and follow it; it names the other files it needs.\n",
    );
    for skill in skills {
        let _ = write!(
            text,
            "\n- {} (`{}`): {} (`{}/SKILL.md`)",
            skill.name,
            skill.id,
            neutralise(&skill.description),
            skill_dir(&skill.name)
        );
    }
    Some(text)
}

fn describe_memory(mounts: &[Mount]) -> Option<String> {
    if mounts.is_empty() {
        return None;
    }
    let mut text = "# Memory\n\nThese directories outlive you and are shared with other agents. What you change there is saved \
         after each tool call; changes by others appear by themselves. Files are plain text of at most 100 kB. Look \
         into the ones your task may touch before you start. Others rely on what they find: keep the files correct, \
         short and free of secrets.\n"
        .to_owned();
    for mount in mounts {
        let access = match mount.access {
            MemoryAccess::ReadWrite => "",
            MemoryAccess::ReadOnly => ", read only",
        };
        let about = [
            mount.store.description.as_deref(),
            mount.instructions.as_deref(),
        ];
        let about: Vec<String> = about.into_iter().flatten().map(neutralise).collect();
        let _ = write!(
            text,
            "\n- `{MEMORY_ROOT}/{}` (`{}`{access}): {}",
            mount.store.name,
            mount.store.id,
            about.join(" ")
        );
    }
    Some(text)
}

fn describe_professions(professions: &[Profession]) -> Option<String> {
    if professions.is_empty() {
        return None;
    }
    let mut text = "# Professions\n\nYou may start subagents from these professions; each brings its own instructions, \
                    tools and sandbox. Besides them you can always start one like yourself.\n"
        .to_owned();
    for profession in professions {
        let about = profession
            .spec
            .description
            .as_deref()
            .unwrap_or("(no description)");
        let _ = write!(
            text,
            "\n- {} (`{}`): {}",
            quoted(&profession.spec.name),
            profession.id,
            neutralise(about)
        );
    }
    Some(text)
}

/// How a script gets a token for each of the accounts a GitHub App is installed for. Accounts that GitHub names are
/// not listed here: they change by themselves, and the agent asks for them.
fn describe_accounts(variable: &str, app: &GithubApp) -> String {
    let (accounts, first, other) = if app.all_accounts {
        let accounts =
            format!("every account the GitHub App is installed for; `{LIST_ACCOUNTS}` names them");
        let first = match app.first_account() {
            Some(first) => first.to_owned(),
            None => format!("the account that `{LIST_ACCOUNTS}` calls the default"),
        };
        (accounts, first, "<account>")
    } else {
        let listed = app.accounts.join(", ");
        let [first, .., other] = app.accounts.as_slice() else {
            return format!(" (for the account {listed})");
        };
        (
            format!("the accounts {listed}"),
            first.clone(),
            other.as_str(),
        )
    };
    format!(
        ". It stands for {accounts}. A request whose path names one of them, like `git` and \
         `gh api repos/{other}/…`, gets the right token by itself. Others, such as most `gh` commands, get the one \
         for {first}; for another account add its name after a dot: `GH_TOKEN=\"${variable}.{other}\" gh pr list -R \
         {other}/…`"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(accounts: &[&str], all_accounts: bool) -> GithubApp {
        GithubApp {
            app_client_id: "Iv1.0000000000000000".into(),
            key_url: "https://example.vault.azure.net/keys/app".into(),
            identity_client_id: None,
            accounts: accounts.iter().map(|name| (*name).to_owned()).collect(),
            all_accounts,
            secret_name: "GITHUB_TOKEN".into(),
            mcp_server_url: None,
        }
    }

    #[test]
    fn scripts_learn_how_to_choose_an_account() {
        assert_eq!(
            describe_accounts("GITHUB_TOKEN", &app(&["acme"], false)),
            " (for the account acme)"
        );
        let text = describe_accounts("GITHUB_TOKEN", &app(&["acme", "acme-labs"], false));
        assert!(
            text.starts_with(". It stands for the accounts acme, acme-labs. "),
            "{text}"
        );
        assert!(
            text.contains("GH_TOKEN=\"$GITHUB_TOKEN.acme-labs\" gh"),
            "{text}"
        );
    }

    /// The accounts GitHub names change by themselves, so the prompt tells where to ask for them.
    #[test]
    fn scripts_learn_where_to_ask_for_all_accounts() {
        let named = describe_accounts("GITHUB_TOKEN", &app(&["acme", "acme-labs"], true));
        assert!(
            named.starts_with(
                ". It stands for every account the GitHub App is installed for; `list_github_accounts` names them. "
            ),
            "{named}"
        );
        assert!(named.contains("get the one for acme;"), "{named}");
        assert!(
            named.contains("GH_TOKEN=\"$GITHUB_TOKEN.<account>\" gh"),
            "{named}"
        );
        assert!(!named.contains("acme-labs"), "{named}");
        let open = describe_accounts("GITHUB_TOKEN", &app(&[], true));
        assert!(
            open.contains(
                "get the one for the account that `list_github_accounts` calls the default;"
            ),
            "{open}"
        );
    }
}
