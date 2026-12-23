//! The skills of everyone who works in the sandbox, as folders.

use std::collections::HashSet;

use switchboard_core::skill::Skill;

use super::{
    SKILLS_ROOT, Sandbox, Workspace, WorkspaceError,
    paths::STATE_ROOT,
    patiently,
    prepare::{archive_error, digest},
};

const ARCHIVE: &str = "/tmp/switchboard-skills.tar";

/// Which skills are in the sandbox: a word for all of them, then their names line by line.
fn list_file() -> String {
    format!("{STATE_ROOT}/skills")
}

impl Workspace {
    pub(super) async fn update_skills(&self, known: &mut Sandbox) -> Result<(), WorkspaceError> {
        let skills = self.shared_skills().await?;
        let versions: Vec<_> = skills
            .iter()
            .map(|skill| (&skill.id, &skill.name, skill.latest_version))
            .collect();
        let wanted = digest(&serde_json::json!(versions));
        if known.skills.is_none() {
            let list = list_file();
            let output = self
                .command(&known.id, &format!("head -n 1 {list} 2>/dev/null || true"))
                .await?;
            known.skills = Some(output.stdout.trim().to_owned());
        }
        if known.skills.as_ref() == Some(&wanted) {
            return Ok(());
        }
        let sandboxes = &self.engine.sandboxes;
        let archive = self.archive(&skills).await?;
        patiently(|| sandboxes.write_file(&known.id, ARCHIVE, &archive)).await?;
        let list = list_file();
        // whatever happens on the way, the list names every folder that has to go one day
        let names: Vec<&str> = skills.iter().map(|skill| skill.name.as_str()).collect();
        let unpack = format!(
            "touch {list} && tail -n +2 {list} | while read -r name; do rm -rf -- \"{SKILLS_ROOT}/$name\"; done && \
             printf '%s\\n' unfinished {names} > {list} && tar -xf {ARCHIVE} -C {SKILLS_ROOT} --no-same-owner && \
             rm {ARCHIVE} && sed -i '1s/.*/{wanted}/' {list}",
            names = names.join(" ")
        );
        self.command(&known.id, &unpack).await?;
        known.skills = Some(wanted);
        Ok(())
    }

    /// The owner's skills first: there is one folder per name.
    async fn shared_skills(&self) -> Result<Vec<Skill>, WorkspaceError> {
        let db = &self.engine.db;
        let crew = std::slice::from_ref(&self.crew_id);
        let setups = db.crew_setups(crew).await?;
        let mut users = db.agents_of_crews(crew).await?;
        users.retain(|agent| agent.sandbox_of == self.owner_id);
        users.sort_by_key(|agent| agent.id != self.owner_id);
        let mut seen = HashSet::new();
        let mut skills: Vec<Skill> = Vec::new();
        let ids = users
            .iter()
            .filter_map(|agent| setups.get(&agent.id))
            .flat_map(|setup| &setup.skill_ids);
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            if let Some(skill) = db.skill(id).await?
                && !skills.iter().any(|known| known.name == skill.name)
            {
                skills.push(skill);
            }
        }
        Ok(skills)
    }

    async fn archive(&self, skills: &[Skill]) -> Result<Vec<u8>, WorkspaceError> {
        let mut archive = tar::Builder::new(Vec::new());
        for skill in skills {
            let files = self
                .engine
                .db
                .skill_files(&skill.id, skill.latest_version)
                .await?;
            for file in files {
                let path = format!("{}/{}", skill.name, file.path);
                let is_script = file.content.starts_with(b"#!");
                let mut header = tar::Header::new_gnu();
                header.set_size(file.content.len() as u64);
                header.set_mode(if is_script { 0o755 } else { 0o644 });
                archive
                    .append_data(&mut header, path, file.content.as_slice())
                    .map_err(archive_error)?;
            }
        }
        archive.into_inner().map_err(archive_error)
    }
}
