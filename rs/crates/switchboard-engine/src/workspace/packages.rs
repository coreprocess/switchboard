//! Installing an environment's packages.

use std::time::Duration;

use switchboard_core::{environment::Packages, sandbox::SandboxError};
use switchboard_sandbox::shell::Shell;
use tokio_util::sync::CancellationToken;

use super::{Workspace, WorkspaceError, shell_word};

const TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// The shell session of the setup; agents use their own IDs.
const SHELL: &str = "setup";

impl Workspace {
    pub(super) async fn install_packages(
        &self,
        id: &str,
        packages: &Packages,
    ) -> Result<(), WorkspaceError> {
        let Some(script) = install_script(packages) else {
            return Ok(());
        };
        let shell = Shell::new(&*self.engine.sandboxes, id, 4_000);
        let output = shell
            .run(SHELL, &script, TIMEOUT, &CancellationToken::new())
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
