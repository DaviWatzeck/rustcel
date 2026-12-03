use super::{FileRevision, Result, lock_workbook_replacement};
use std::{
    fs::{self, OpenOptions},
    io,
    path::Path,
};
use tempfile::NamedTempFile;

pub(crate) fn create_export(path: &Path, expected: Option<FileRevision>) -> Result<NamedTempFile> {
    verify_destination(path, expected)?;
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    NamedTempFile::new_in(parent).map_err(|error| error.to_string())
}

pub(crate) fn publish_export(
    temporary: NamedTempFile,
    path: &Path,
    expected: Option<FileRevision>,
) -> Result<()> {
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    if expected.is_some() {
        let _locked = lock_workbook_replacement(path).map_err(|error| error.to_string())?;
        verify_destination(path, expected)?;
        OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        temporary.persist(path).map_err(|error| error.to_string())?;
    } else {
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn verify_destination(path: &Path, expected: Option<FileRevision>) -> Result<()> {
    let valid = match expected {
        Some(revision) => FileRevision::read(path).ok() == Some(revision),
        None => {
            matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        }
    };
    if valid {
        Ok(())
    } else {
        Err("O destino já existe ou mudou desde a seleção. Escolha o arquivo de exportação novamente.".into())
    }
}
