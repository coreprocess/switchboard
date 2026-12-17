//! Creating a sandbox and filling it.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use switchboard_core::{
    Error,
    agent::Tool,
    environment::{Networking, PACKAGE_HOSTS, Packages},
    id::random_token,
    sandbox::{EgressHook, NetworkPolicy, SandboxError, SandboxSpec},
    session::Resource,
};
use switchboard_db::credentials::Secret;
use switchboard_sandbox::shell::Shell;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{
    MEMORY_ROOT, SKILLS_ROOT, WORKSPACE, Workspace, WorkspaceError, patiently, shell_word,
    upload_path,
};
use crate::egress::token_hash;

const PACKAGE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const ARCHIVE: &str = "/tmp/switchboard-setup.tar";
/// The shell session of the setup; threads use their own IDs.
const SHELL: &str = "setup";

impl Workspace {
    /// The session's sandbox, running and filled. A pod that died on the way left a sandbox that is not ready; it is
    /// filled again.
    pub(super) async fn prepare(&self) -> Result<String, WorkspaceError> {
        let db = &self.engine.db;
        let id = match db.sandbox(&self.session_id).await? {
            Some(state) => {
                self.wake(&state.id).await?;
                if state.ready {
                    return Ok(state.id);
                }
                state.id
            }
            None => {
                let spec = self.specify().await?;
                let id = patiently(|| self.engine.sandboxes.create(&spec)).await?;
                tracing::info!(session = %self.session_id, sandbox = %id, "sandbox created");
                let stored = db
                    .set_sandbox(&self.session_id, &self.engine.owner, Some(&id))
                    .await;
                if let Err(error) = stored {
                    // nobody else knows it; the cleanup finds it when this fails, too
                    let _ = self.engine.sandboxes.delete(&id).await;
                    return Err(error.into());
                }
                id
            }
        };
        self.fill(&id).await?;
        db.set_sandbox_ready(&self.session_id, &self.engine.owner)
            .await?;
        Ok(id)
    }

    async fn specify(&self) -> Result<SandboxSpec, WorkspaceError> {
        let (env, hook) = self.credentials().await?;
        Ok(SandboxSpec {
            session_id: self.session_id.clone(),
            network: self.network(),
            hook,
            env,
        })
    }

    /// The variables of the sandbox. Their values are random placeholders that the egress hook replaces; only a
    /// provider without a hook (development) gets the real ones.
    async fn credentials(
        &self,
    ) -> Result<(BTreeMap<String, String>, Option<EgressHook>), WorkspaceError> {
        let db = &self.engine.db;
        let variables = self.variables().await?;
        let mut env = BTreeMap::new();
        if variables.is_empty() {
            return Ok((env, None));
        }
        if !self.engine.sandboxes.supports_egress_hook() {
            for variable in variables {
                let value = match &variable.github {
                    Some(app) => {
                        let token = self.engine.github.token(app, app.first_account()).await;
                        Some(token.map_err(|error| SandboxError::Failed(error.to_string()))?)
                    }
                    None => match db.secret(&variable.credential_id).await? {
                        Some(Secret::Token { token }) => Some(token),
                        _ => None,
                    },
                };
                env.extend(value.map(|value| (variable.name.clone(), value)));
            }
            return Ok((env, None));
        }
        let Some(url) = &self.engine.config.egress_hook_url else {
            return Err(SandboxError::Failed(
                "the session has credentials for scripts, but no address for the egress hook is configured".to_owned(),
            )
            .into());
        };
        let mut placeholders = BTreeMap::new();
        let mut hosts = BTreeSet::new();
        for variable in variables {
            let placeholder = format!("swb_{}", random_token(36));
            env.insert(variable.name.clone(), placeholder.clone());
            placeholders.insert(placeholder, variable.credential_id.clone());
            hosts.extend(variable.hosts.iter().cloned());
        }
        let token = random_token(43);
        db.prepare_hook(
            &self.session_id,
            &self.engine.owner,
            &token_hash(&token),
            &placeholders,
        )
        .await?;
        let hook = EgressHook {
            url: url.clone(),
            token,
            hosts: hosts.into_iter().collect(),
        };
        Ok((env, Some(hook)))
    }

    fn network(&self) -> NetworkPolicy {
        let Networking::Limited {
            allowed_hosts,
            allow_package_managers,
            allow_mcp_servers,
        } = &self.session.environment.networking
        else {
            return NetworkPolicy::Unrestricted;
        };
        let mut hosts: BTreeSet<String> = allowed_hosts.iter().cloned().collect();
        if *allow_package_managers {
            hosts.extend(PACKAGE_HOSTS.map(str::to_owned));
        }
        if *allow_mcp_servers {
            let agents = std::iter::once(&self.session.agent).chain(&self.session.agent.subagents);
            for agent in agents {
                let used = agent.mcp_servers.iter().filter(|server| {
                    agent.tools.iter().any(|tool| {
                        matches!(tool, Tool::McpToolset { mcp_server_name, .. } if *mcp_server_name == server.name)
                    })
                });
                hosts.extend(used.filter_map(|server| {
                    Url::parse(&server.url).ok()?.host_str().map(str::to_owned)
                }));
            }
        }
        NetworkPolicy::Limited {
            hosts: hosts.into_iter().collect(),
        }
    }

    async fn fill(&self, id: &str) -> Result<(), WorkspaceError> {
        let sandboxes = &self.engine.sandboxes;
        let archive = self.skills_archive().await?;
        patiently(|| sandboxes.write_file(id, ARCHIVE, &archive)).await?;
        let mut memory = String::new();
        for mount in self.mounts().await?.iter() {
            // an empty store is an empty directory, not a missing one
            memory.push_str(&format!(" {MEMORY_ROOT}/{}", mount.store.name));
        }
        let unpack = format!(
            "mkdir -p {WORKSPACE} {SKILLS_ROOT}{memory} && tar -xf {ARCHIVE} -C {SKILLS_ROOT} --no-same-owner && rm {ARCHIVE}"
        );
        let output = patiently(|| sandboxes.exec(id, &unpack, super::SHORT_COMMAND)).await?;
        if output.exit_code != 0 {
            return Err(SandboxError::Failed(format!(
                "the skills were not unpacked: {}",
                output.stderr.trim()
            ))
            .into());
        }
        for resource in &self.resources {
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
            let Some((_, content)) = self.engine.db.file_content(file_id).await? else {
                continue;
            };
            let path = upload_path(mount_path.as_deref(), &info.name);
            patiently(|| sandboxes.write_file(id, &path, &content)).await?;
        }
        self.install_packages(id).await
    }

    async fn skills_archive(&self) -> Result<Vec<u8>, WorkspaceError> {
        let mut archive = tar::Builder::new(Vec::new());
        for skill in &self.skills {
            let files = self
                .engine
                .db
                .skill_files(&skill.skill_id, skill.version)
                .await?;
            for file in files {
                let path = format!("{}/{}", skill.name, file.path);
                let is_script = file.content.starts_with(b"#!");
                let mut header = tar::Header::new_gnu();
                header.set_size(file.content.len() as u64);
                header.set_mode(if is_script { 0o755 } else { 0o644 });
                archive
                    .append_data(&mut header, path, file.content.as_slice())
                    .map_err(Error::internal)?;
            }
        }
        Ok(archive.into_inner().map_err(Error::internal)?)
    }

    async fn install_packages(&self, id: &str) -> Result<(), WorkspaceError> {
        let Some(script) = install_script(&self.session.environment.packages) else {
            return Ok(());
        };
        let shell = Shell::new(&*self.engine.sandboxes, id, 4_000);
        let output = shell
            .run(SHELL, &script, PACKAGE_TIMEOUT, &CancellationToken::new())
            .await?;
        if output.exit_code == Some(0) {
            return Ok(());
        }
        Err(SandboxError::Failed(format!(
            "the environment's packages were not installed:\n{}",
            output.output.trim()
        ))
        .into())
    }
}

/// The names were checked when the environment was saved; quoting them is the second line of defence.
fn install_script(packages: &Packages) -> Option<String> {
    let words = |names: &[String]| {
        let quoted: Vec<String> = names.iter().map(|name| shell_word(name)).collect();
        quoted.join(" ")
    };
    let Packages { apt, npm, pip } = packages;
    let mut commands = Vec::new();
    if !apt.is_empty() {
        commands.push(format!(
            "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends {}",
            words(apt)
        ));
    }
    if !pip.is_empty() {
        commands.push(format!(
            "pip install --quiet --break-system-packages --root-user-action=ignore {}",
            words(pip)
        ));
    }
    if !npm.is_empty() {
        commands.push(format!("npm install --global --silent {}", words(npm)));
    }
    (!commands.is_empty()).then(|| commands.join(" && "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_become_one_script() {
        assert_eq!(install_script(&Packages::default()), None);
        let packages = Packages {
            apt: vec!["jq".into()],
            npm: Vec::new(),
            pip: vec!["duckdb==1.4".into(), "pandas".into()],
        };
        let script = install_script(&packages).expect("a script");
        assert!(script.contains("--no-install-recommends 'jq' && pip install"));
        assert!(script.ends_with("'duckdb==1.4' 'pandas'"));
    }
}
