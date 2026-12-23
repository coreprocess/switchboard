//! What a sandbox is given: the environment, the credentials and the memory of the agent it belongs to.

use std::collections::BTreeMap;

use switchboard_core::{
    Error, Result, Timestamp,
    credential::{CredentialAuth, GITHUB_HOSTS, GithubApp},
    environment::Environment,
    memory::{MemoryAccess, MemoryStore},
};

use crate::Engine;

/// An environment variable with a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Variable {
    pub name: String,
    pub credential_id: String,
    pub hosts: Vec<String>,
    /// Whose tokens it stands for, when it belongs to a GitHub App.
    pub github: Option<GithubApp>,
    pub updated_at: Timestamp,
}

/// A memory store as the users of the sandbox see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mount {
    pub store: MemoryStore,
    pub access: MemoryAccess,
    pub instructions: Option<String>,
}

pub(crate) struct Equipment {
    pub environment: Environment,
    /// Sorted by name.
    pub variables: Vec<Variable>,
    pub mounts: Vec<Mount>,
}

impl Engine {
    pub(crate) async fn equipment(&self, owner_id: &str) -> Result<Equipment> {
        let setup = self.db.setup(owner_id).await?;
        let environment = self.db.environment(&setup.environment_id).await?;
        let environment = environment.ok_or_else(|| Error::not_found("the environment"))?;
        let mut mounts = Vec::new();
        for memory in setup.memory {
            if let Some(store) = self.db.memory_store(&memory.memory_store_id).await? {
                mounts.push(Mount {
                    store,
                    access: memory.access,
                    instructions: memory.instructions,
                });
            }
        }
        Ok(Equipment {
            variables: self.variables(&environment.id).await?,
            environment,
            mounts,
        })
    }

    /// The credentials of an environment that scripts may use.
    async fn variables(&self, environment_id: &str) -> Result<Vec<Variable>> {
        let mut variables: BTreeMap<String, Variable> = BTreeMap::new();
        for credential in self.db.credentials(environment_id).await? {
            let (name, hosts, github) = match credential.auth {
                CredentialAuth::EnvironmentVariable {
                    secret_name,
                    allowed_hosts,
                } => (secret_name, allowed_hosts, None),
                CredentialAuth::GithubApp(app) => {
                    let hosts = GITHUB_HOSTS.map(str::to_owned).into();
                    (app.secret_name.clone(), hosts, Some(app))
                }
                CredentialAuth::StaticBearer { .. }
                | CredentialAuth::McpOauth { .. }
                | CredentialAuth::AzureIdentity { .. } => continue,
            };
            variables.entry(name.clone()).or_insert(Variable {
                name,
                credential_id: credential.id,
                hosts,
                github,
                updated_at: credential.updated_at,
            });
        }
        Ok(variables.into_values().collect())
    }
}
