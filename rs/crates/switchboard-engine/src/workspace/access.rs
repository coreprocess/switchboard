//! What a sandbox may reach, and the credentials its scripts use. Both follow the environment while the sandbox runs.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use switchboard_core::{
    environment::{Networking, PACKAGE_HOSTS},
    id::random_token,
    sandbox::{EgressHook, NetworkPolicy, SandboxError, SandboxSpec},
};
use switchboard_db::credentials::Secret;
use url::Url;

use super::{
    Sandbox, Workspace, WorkspaceError,
    equipment::{Equipment, Variable},
    paths::STATE_ROOT,
    patiently,
    prepare::digest,
    shell_word,
};
use crate::egress::token_hash;

/// How placeholders begin, which stand for credentials in the sandbox.
const PLACEHOLDER: &str = "swb_";

/// The rights a sandbox gets, and what has to be stored for them.
pub(super) struct Grant {
    pub spec: SandboxSpec,
    pub hook_token_hash: Option<String>,
    /// Placeholder → credential ID.
    pub placeholders: BTreeMap<String, String>,
}

/// The variables of the current environment, which each command loads when they are news for its shell.
pub(super) fn env_file() -> String {
    format!("{STATE_ROOT}/env")
}

impl Workspace {
    /// Everything that decides about the sandbox's access, in one word.
    pub fn access_of(&self, equipment: &Equipment) -> String {
        let hosts = match network(equipment) {
            NetworkPolicy::Unrestricted => None,
            NetworkPolicy::Limited { hosts } => Some(hosts),
        };
        let has_hook = self.engine.sandboxes.supports_egress_hook();
        let variables: Vec<_> = equipment
            .variables
            .iter()
            .map(|variable| {
                // the hook always uses the current secret; without it the sandbox holds a copy
                let copied = (!has_hook).then(|| variable.updated_at.to_string());
                json!([
                    variable.name,
                    variable.credential_id,
                    variable.hosts,
                    copied
                ])
            })
            .collect();
        digest(&json!([hosts, variables]))
    }

    /// Gives the running sandbox what its environment says now.
    pub(super) async fn update_access(
        &self,
        known: &mut Sandbox,
        equipment: &Equipment,
    ) -> Result<(), WorkspaceError> {
        let access = self.access_of(equipment);
        if known.access == access {
            return Ok(());
        }
        let engine = &self.engine;
        let placeholders = engine.db.placeholders(&self.owner_id).await?;
        let grant = self.grant(equipment, &placeholders).await?;
        // the hook has to know its new token before the sandbox uses it
        engine
            .db
            .set_sandbox_hook(
                &self.owner_id,
                &engine.owner,
                grant.hook_token_hash.as_deref(),
                &grant.placeholders,
            )
            .await?;
        patiently(|| engine.sandboxes.set_network(&known.id, &grant.spec)).await?;
        let variables = env_script(&access, &grant.spec.env);
        let file = env_file();
        patiently(|| {
            engine
                .sandboxes
                .write_file(&known.id, &file, variables.as_bytes())
        })
        .await?;
        engine
            .db
            .set_sandbox_access(&self.owner_id, &engine.owner, &access)
            .await?;
        tracing::info!(agent = %self.owner_id, sandbox = %known.id, "the sandbox got new rights");
        known.access = access;
        Ok(())
    }

    /// The values of the variables are random placeholders that the egress hook replaces; only a provider without a
    /// hook (development) gets the real ones. A credential keeps the placeholder it has in `known`.
    pub(super) async fn grant(
        &self,
        equipment: &Equipment,
        known: &BTreeMap<String, String>,
    ) -> Result<Grant, WorkspaceError> {
        let variables = &equipment.variables;
        let mut grant = Grant {
            spec: SandboxSpec {
                agent_id: self.owner_id.clone(),
                network: network(equipment),
                hook: None,
                env: BTreeMap::new(),
            },
            hook_token_hash: None,
            placeholders: BTreeMap::new(),
        };
        if variables.is_empty() {
            return Ok(grant);
        }
        if !self.engine.sandboxes.supports_egress_hook() {
            grant.spec.env = self.secrets(variables).await?;
            return Ok(grant);
        }
        let Some(url) = &self.engine.config.egress_hook_url else {
            return Err(SandboxError::Failed(
                "the environment has credentials for scripts, but no address for the egress hook is configured"
                    .to_owned(),
            )
            .into());
        };
        let mut hosts = BTreeSet::new();
        for variable in variables {
            let before = known
                .iter()
                .find(|(_, credential_id)| **credential_id == variable.credential_id)
                .map(|(placeholder, _)| placeholder.clone());
            let placeholder =
                before.unwrap_or_else(|| format!("{PLACEHOLDER}{}", random_token(36)));
            grant
                .spec
                .env
                .insert(variable.name.clone(), placeholder.clone());
            grant
                .placeholders
                .insert(placeholder, variable.credential_id.clone());
            hosts.extend(variable.hosts.iter().cloned());
        }
        let token = random_token(43);
        grant.hook_token_hash = Some(token_hash(&token));
        grant.spec.hook = Some(EgressHook {
            url: url.clone(),
            token,
            hosts: hosts.into_iter().collect(),
        });
        Ok(grant)
    }

    async fn secrets(
        &self,
        variables: &[Variable],
    ) -> Result<BTreeMap<String, String>, WorkspaceError> {
        let mut env = BTreeMap::new();
        for variable in variables {
            let value = match &variable.github {
                Some(app) => {
                    let github = &self.engine.github;
                    let token = async {
                        github
                            .token(app, &github.account_for(app, None).await?)
                            .await
                    };
                    Some(
                        token
                            .await
                            .map_err(|error| SandboxError::Failed(error.to_string()))?,
                    )
                }
                None => match self.engine.db.secret(&variable.credential_id).await? {
                    Some(Secret::Token { token }) => Some(token),
                    _ => None,
                },
            };
            env.extend(value.map(|value| (variable.name.clone(), value)));
        }
        Ok(env)
    }
}

fn network(equipment: &Equipment) -> NetworkPolicy {
    let spec = &equipment.environment.spec;
    let Networking::Limited {
        allowed_hosts,
        allow_package_managers,
        allow_mcp_servers,
    } = &spec.networking
    else {
        return NetworkPolicy::Unrestricted;
    };
    let mut hosts: BTreeSet<String> = allowed_hosts.iter().cloned().collect();
    if *allow_package_managers {
        hosts.extend(PACKAGE_HOSTS.map(str::to_owned));
    }
    if *allow_mcp_servers {
        hosts.extend(
            spec.mcp_servers
                .iter()
                .filter_map(|server| Url::parse(&server.url).ok()?.host_str().map(str::to_owned)),
        );
    }
    NetworkPolicy::Limited {
        hosts: hosts.into_iter().collect(),
    }
}

/// Sets the variables in a shell that does not have them yet, and takes away placeholders of credentials that are gone.
fn env_script(access: &str, env: &BTreeMap<String, String>) -> String {
    let mut script = format!(
        "[ \"${{SWITCHBOARD_ACCESS-}}\" = '{access}' ] && return 0\n\
         for _switchboard_name in $(compgen -e); do\n  \
         case \"${{!_switchboard_name}}\" in {PLACEHOLDER}*) unset \"$_switchboard_name\" ;; esac\n\
         done\n\
         unset _switchboard_name\n\
         export SWITCHBOARD_ACCESS='{access}'\n"
    );
    for (name, value) in env {
        script.push_str(&format!("export {name}={}\n", shell_word(value)));
    }
    script
}
