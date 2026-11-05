use crate::prelude::*;

use super::{ExecutionRuntime, io_error, read_bounded};
use crate::Error;
use std::path::{Component, Path};

impl ExecutionRuntime {
    pub(crate) async fn latest_workspace_output(
        &self,
        session_id: id_base::Id,
    ) -> Result<Option<String>, Error> {
        let workspace = Box::pin(self.session_workspace(session_id, false)).await?;
        let bytes =
            match read_bounded(&workspace.journal_path.with_extension("output"), 32 * 1024).await {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(io_error(error)),
            };
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|error| master_err!(Protocol, "workspace output is not utf-8", error))
    }

    pub(crate) async fn read_workspace_artifact(
        &self,
        session_id: id_base::Id,
        relative_path: String,
    ) -> Result<String, Error> {
        if relative_path == "@output" {
            let workspace = Box::pin(self.session_workspace(session_id, false)).await?;
            let bytes = read_bounded(&workspace.journal_path.with_extension("output"), 32 * 1024)
                .await
                .map_err(io_error)?;
            return String::from_utf8(bytes)
                .map(wire_artifact)
                .map_err(|error| master_err!(Protocol, "workspace output is not utf-8", error));
        }
        let relative = Path::new(&relative_path);
        if relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|component| matches!(component, Component::Normal(value) if value != ".git"))
        {
            return Err(master_err!(
                Protocol,
                "workspace artifact path must be a normal relative path outside git metadata"
            ));
        }
        let workspace = Box::pin(self.session_workspace(session_id, false)).await?;
        let mut path = workspace.worktree.path().to_path_buf();
        for component in relative.components() {
            path.push(component);
            let metadata = tokio::fs::symlink_metadata(&path).await.map_err(io_error)?;
            if metadata.is_symlink() {
                return Err(master_err!(
                    Protocol,
                    "workspace artifact path contains a symlink"
                ));
            }
        }
        if !tokio::fs::metadata(&path)
            .await
            .map_err(io_error)?
            .is_file()
        {
            return Err(master_err!(
                Protocol,
                "workspace artifact is not a regular file"
            ));
        }
        let bytes = read_bounded(&path, 32 * 1024).await.map_err(io_error)?;
        String::from_utf8(bytes)
            .map(wire_artifact)
            .map_err(|error| master_err!(Protocol, "workspace artifact is not utf-8", error))
    }
}

fn wire_artifact(text: String) -> String {
    let (text, truncated) = super::bounded_wire_text(text, 31 * 1024);
    if truncated {
        format!("{text}\n...artifact truncated...")
    } else {
        text
    }
}
