//! Files people upload for a session: where the agent finds them, and bringing them into the sandbox.

use switchboard_core::{Error, content::ContentBlock};

use super::{Workspace, WorkspaceError, patiently, upload_path};
use crate::Engine;

/// Each upload has a directory of its own: two files may have the same name.
fn path_of(id: &str, name: &str) -> String {
    upload_path(Some(&format!("{id}/{name}")), name)
}

impl Engine {
    /// The part of a message that tells the agent where it finds these uploads.
    pub async fn describe_uploads(&self, ids: &[String]) -> Result<ContentBlock, Error> {
        let mut text = "[switchboard:files] in your sandbox:".to_owned();
        for file in self.db.uploads(ids).await? {
            let path = path_of(&file.id, &file.name);
            text.push_str(&format!("\n- {path} ({} bytes)", file.size_bytes));
        }
        Ok(ContentBlock::text(text))
    }
}

impl Workspace {
    /// Writes the uploads the sandbox does not have yet; they may come with any message.
    pub(super) async fn place_uploads(&self) -> Result<(), WorkspaceError> {
        let sandbox_id = self.id().await?;
        // a call that runs at the same time must not find half a file
        let _placing = self.placing.lock().await;
        let db = &self.engine.db;
        for (id, name) in db.missing_uploads(&self.session_id, &sandbox_id).await? {
            let Some((_, content)) = db.file_content(&id).await? else {
                continue;
            };
            let path = path_of(&id, &name);
            let sandboxes = &self.engine.sandboxes;
            let written = patiently(|| sandboxes.write_file(&sandbox_id, &path, &content)).await;
            self.seen(&sandbox_id, written).await?;
            db.set_upload_placed(&id, &sandbox_id).await?;
        }
        Ok(())
    }
}
