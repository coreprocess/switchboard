//! The system prompt: the agent's own instructions, then what it finds in its sandbox.

use switchboard_core::{
    agent::Tool,
    environment::{Networking, PACKAGE_HOSTS},
    session::{MemoryAccess, Resource},
    vault::GithubApp,
};
use switchboard_db::run::Thread;

use crate::{
    run::{Flow, Run},
    toolbox::Toolbox,
    workspace::{MEMORY_ROOT, SKILLS_ROOT, UPLOADS_ROOT, Variable, skill_dir, upload_path},
};

const SUBAGENT: &str = "# Your place in this session\n\nYou are a subagent. Your last message goes back to the agent \
                        that started you and to nobody else; put everything it needs into it. You share the sandbox \
                        with that agent.";

impl Run {
    /// The same text for every request of a thread, as far as nothing outside changes: providers cache it.
    pub async fn system_prompt(&self, thread: &Thread, toolbox: &Toolbox) -> Flow<String> {
        let mut parts = Vec::new();
        parts.extend(thread.agent.system.clone());
        if thread.tool_call_id.is_some() {
            parts.push(SUBAGENT.to_owned());
        }
        if toolbox.has_toolset() {
            parts.push(self.describe_sandbox(thread).await?);
            parts.extend(describe_skills(thread));
            parts.extend(self.describe_memory().await?);
            parts.extend(self.describe_files().await?);
        }
        if !toolbox.unavailable.is_empty() {
            let servers: Vec<String> = toolbox
                .unavailable
                .iter()
                .map(|(name, reason)| format!("- {name}: {reason}"))
                .collect();
            parts.push(format!(
                "# MCP servers that are not available now\n\nTheir tools are missing. Say so if your task needs \
                 them.\n\n{}",
                servers.join("\n")
            ));
        }
        Ok(parts.join("\n\n"))
    }

    async fn describe_sandbox(&self, thread: &Thread) -> Flow<String> {
        let created = self.session.created_at.to_string();
        let day = created.split('T').next().unwrap_or_default();
        let mut text = format!(
            "# Your sandbox\n\nYour tools work in a Linux sandbox that belongs to this session alone. You are root, and \
             `/workspace` is the working directory. Files stay as long as the session exists; nothing outside \
             `{MEMORY_ROOT}` outlives it. The session started on {day}; run `date` for the current time.",
        );
        match &self.session.environment.networking {
            Networking::Unrestricted => {}
            Networking::Limited {
                allowed_hosts,
                allow_package_managers,
                allow_mcp_servers,
            } => {
                let mut hosts: Vec<&str> = allowed_hosts.iter().map(String::as_str).collect();
                if *allow_package_managers {
                    hosts.extend(PACKAGE_HOSTS);
                }
                let hosts = if hosts.is_empty() {
                    "no hosts at all".to_owned()
                } else {
                    hosts.join(", ")
                };
                text.push_str(&format!("\n\nFrom the sandbox you reach only: {hosts}."));
                let has_servers = thread
                    .agent
                    .tools
                    .iter()
                    .any(|tool| matches!(tool, Tool::McpToolset { .. }));
                if *allow_mcp_servers && has_servers {
                    text.push_str(" The hosts of your MCP servers are open, too.");
                }
            }
        }
        let variables = self.workspace.variables().await?;
        if !variables.is_empty() {
            text.push_str(
                "\n\nThese environment variables hold credentials. You see placeholders; the real values are put into \
                 the headers of HTTPS requests to the named hosts. Use them as if they were real, and don't write \
                 them into files, messages or URLs.\n",
            );
            for variable in variables {
                let Variable { name, hosts, .. } = variable;
                text.push_str(&format!("\n- `{name}`: {}", hosts.join(", ")));
                if let Some(app) = &variable.github {
                    text.push_str(&describe_accounts(name, app));
                }
            }
        }
        Ok(text)
    }

    async fn describe_memory(&self) -> Flow<Option<String>> {
        let mounts = self.workspace.mounts().await?;
        if mounts.is_empty() {
            return Ok(None);
        }
        let mut text = format!(
            "# Memory\n\nThese directories outlive the session and are shared with other sessions. What you change \
             there is saved after each tool call; changes by others appear by themselves. Files are plain text of at \
             most 100 kB.\n\nBefore you start, look into the ones your task may touch. Other sessions rely on what \
             they find: keep the files correct, short and free of secrets.\n\nDirectories in `{MEMORY_ROOT}`:\n",
        );
        for mount in mounts.iter() {
            let access = match mount.access {
                MemoryAccess::ReadWrite => "",
                MemoryAccess::ReadOnly => " (read only)",
            };
            let about = [
                mount.store.description.as_deref(),
                mount.instructions.as_deref(),
            ];
            let about: Vec<&str> = about.into_iter().flatten().collect();
            text.push_str(&format!(
                "\n- `{MEMORY_ROOT}/{}`{access}: {}",
                mount.store.name,
                about.join(" ")
            ));
        }
        Ok(Some(text))
    }

    async fn describe_files(&self) -> Flow<Option<String>> {
        let mut lines = Vec::new();
        for resource in &self.session.resources {
            let Resource::File {
                file_id,
                mount_path,
            } = resource
            else {
                continue;
            };
            let Some(info) = self.engine.db.file_info(file_id).await? else {
                continue;
            };
            let path = upload_path(mount_path.as_deref(), &info.name);
            lines.push(format!(
                "- `{path}` ({}, {} bytes)",
                info.media_type, info.size_bytes
            ));
        }
        if lines.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!(
            "# Files\n\nThe user gave you these files in `{UPLOADS_ROOT}`:\n\n{}",
            lines.join("\n")
        )))
    }
}

fn describe_skills(thread: &Thread) -> Option<String> {
    if thread.agent.skills.is_empty() {
        return None;
    }
    let mut text = format!(
        "# Skills\n\nSkills are folders in `{SKILLS_ROOT}` with instructions for particular tasks. When a task \
         matches a description, read the skill's `SKILL.md` first and follow it; it names the other files it needs.\n",
    );
    for skill in &thread.agent.skills {
        text.push_str(&format!(
            "\n- {}: {} (`{}/SKILL.md`)",
            skill.name,
            skill.description,
            skill_dir(&skill.name)
        ));
    }
    Some(text)
}

/// How a script gets a token for each of the accounts a GitHub App is installed for.
fn describe_accounts(variable: &str, app: &GithubApp) -> String {
    let first = app.first_account();
    let [_, .., other] = app.accounts.as_slice() else {
        return format!(" (for the account {first})");
    };
    format!(
        ". It stands for the accounts {}. A request whose path names one of them, like `git` and \
         `gh api repos/{other}/…`, gets the right token by itself. Others, such as most `gh` commands, get the one \
         for {first}; for another account add its name after a dot: `GH_TOKEN=\"${variable}.{other}\" gh pr list -R \
         {other}/…`",
        app.accounts.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_learn_how_to_choose_an_account() {
        let app = |accounts: &[&str]| GithubApp {
            app_client_id: "Iv1.0000000000000000".into(),
            key_url: "https://example.vault.azure.net/keys/app".into(),
            identity_client_id: None,
            accounts: accounts.iter().map(|name| (*name).to_owned()).collect(),
            secret_name: "GITHUB_TOKEN".into(),
            mcp_server_url: None,
        };
        assert_eq!(
            describe_accounts("GITHUB_TOKEN", &app(&["acme"])),
            " (for the account acme)"
        );
        let text = describe_accounts("GITHUB_TOKEN", &app(&["acme", "acme-labs"]));
        assert!(
            text.contains("GH_TOKEN=\"$GITHUB_TOKEN.acme-labs\" gh"),
            "{text}"
        );
    }
}
