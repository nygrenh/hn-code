use crate::prelude::*;

use super::*;
pub(super) async fn read_journal(path: &Path) -> Result<Journal, std::io::Error> {
    let bytes = read_bounded(path, METADATA_LIMIT).await?;
    json_base::serde_json::from_slice(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}
pub(super) async fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, std::io::Error> {
    let metadata = tokio::fs::symlink_metadata(path).await?;
    if !metadata.is_file() || metadata.is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "workspace file is not a regular file",
        ));
    }
    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take((limit as u64) + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "workspace file exceeds its bound",
        ));
    }
    Ok(bytes)
}
pub(super) async fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<(), Error> {
    use tokio::io::AsyncWriteExt;
    let bytes = json_base::serde_json::to_vec(value)
        .map_err(|error| master_err!(Lifecycle, "workspace journal cannot be encoded", error))?;
    if bytes.len() > METADATA_LIMIT {
        return Err(master_err!(Resource, "workspace journal exceeds its bound"));
    }
    let temporary = path.with_extension("pending");
    let mut file = tokio::fs::File::create(&temporary)
        .await
        .map_err(io_error)?;
    file.write_all(&bytes).await.map_err(io_error)?;
    file.sync_all().await.map_err(io_error)?;
    drop(file);
    tokio::fs::rename(temporary, path).await.map_err(io_error)?;
    let parent = path
        .parent()
        .ok_or_else(|| master_err!(Lifecycle, "workspace journal parent is missing"))?;
    tokio::fs::File::open(parent)
        .await
        .map_err(io_error)?
        .sync_all()
        .await
        .map_err(io_error)
}
