//! Local permanent archiving for the Files app.
//!
//! Files the user downloads can be copied into a private, per-account archive
//! under the app's local data directory, then revealed again later from the
//! Workplace Files view. Every path is verified to stay strictly inside the
//! archive root, including through symlinks.

use crate::{
    files::{resolve_download_source, stream_download_to_path, DownloadSource},
    Desktop,
};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
use tauri::Manager;
use tauri::State;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveFileResult {
    archive_rel_path: String,
    absolute_path: String,
    size_bytes: u64,
}

/// The archive root for an app local data directory.
fn archive_root(app_local_data_dir: &Path) -> PathBuf {
    app_local_data_dir.join("apps").join("archive")
}

/// A single archive path segment: an account or file name. No path separators,
/// no `..`, no control characters, and not empty.
fn sanitize_segment(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("archive segment is empty");
    }
    if trimmed.len() > 255 {
        bail!("archive segment is too long");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("archive segment contains control characters");
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains("/") || trimmed.contains('\\') {
        bail!("archive segment contains a path separator or parent");
    }
    Ok(trimmed.to_string())
}

/// Create the archive directory for an account and month, made 0700 on Unix.
fn ensure_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path)
        .with_context(|| format!("create archive directory {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("restrict archive directory {}", path.display()))?;
    }
    Ok(())
}

/// A file name inside a directory that does not collide: `name`, `name (1).ext`,
/// `name (2).ext`, and so on.
fn unique_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => (stem, Some(name[stem.len()..].to_string())),
        _ => (name, None),
    };
    for index in 1..10_000u32 {
        let candidate = match &extension {
            Some(extension) => format!("{stem} ({index}){extension}"),
            None => format!("{name} ({index})"),
        };
        if !dir.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{name}-{}", uuid::Uuid::new_v4())
}

/// Resolve an archive-relative path and verify its canonical location stays
/// strictly inside the archive root, rejecting `..`, absolute paths and symlink
/// escapes.
fn resolve_within_root(root: &Path, rel: &str) -> Result<PathBuf> {
    let path = Path::new(rel);
    if path.is_absolute() {
        bail!("archive path must be relative");
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            bail!("archive path contains an invalid component");
        }
    }
    let canonical_root = fs::canonicalize(root)
        .with_context(|| format!("resolve archive root {}", root.display()))?;
    let canonical = fs::canonicalize(root.join(rel))
        .with_context(|| format!("resolve archive path {}", rel))?;
    if !canonical.starts_with(&canonical_root) {
        bail!("archive path escapes the archive root");
    }
    Ok(canonical)
}

/// Copy a file into the archive.
///
/// `account_id` and `file_name` are validated segments; `month` is a `YYYY-MM`
/// directory classifier supplied by the caller. The copy lands at
/// `<root>/<account>/<month>/<name>` and always resolves inside `root`, checked
/// after canonicalization.
fn archive_file(
    root: &Path,
    account_id: &str,
    file_name: &str,
    source_path: &str,
    month: &str,
) -> Result<ArchiveFileResult> {
    let account = sanitize_segment(account_id)?;
    let name = sanitize_segment(file_name)?;
    if month.is_empty() || month.contains('/') || month.contains('\\') {
        bail!("archive month is invalid");
    }
    let source = Path::new(source_path);
    let metadata =
        fs::metadata(source).with_context(|| format!("read source file {}", source.display()))?;
    if !metadata.is_file() {
        bail!("source is not a regular file");
    }

    let account_dir = root.join(&account);
    let month_dir = account_dir.join(month);
    ensure_dir(&month_dir)?;

    let canonical_root = fs::canonicalize(root)
        .with_context(|| format!("resolve archive root {}", root.display()))?;
    let canonical_month = fs::canonicalize(&month_dir)
        .with_context(|| format!("resolve archive directory {}", month_dir.display()))?;
    if !canonical_month.starts_with(&canonical_root) {
        bail!("archive directory escapes the archive root");
    }

    let chosen = unique_name(&canonical_month, &name);
    let destination = canonical_month.join(&chosen);
    fs::copy(source, &destination)
        .with_context(|| format!("copy {} into the archive", source.display()))?;

    let canonical_destination = fs::canonicalize(&destination)
        .with_context(|| format!("resolve archived file {}", destination.display()))?;
    if !canonical_destination.starts_with(&canonical_root) {
        bail!("archived file escapes the archive root");
    }
    let size_bytes = fs::metadata(&canonical_destination)
        .with_context(|| format!("read archived file {}", canonical_destination.display()))?
        .len();
    let archive_rel_path = format!("{account}/{month}/{chosen}");
    Ok(ArchiveFileResult {
        archive_rel_path,
        absolute_path: canonical_destination.to_string_lossy().into_owned(),
        size_bytes,
    })
}

/// Prepare a safe, collision-free destination for a downloaded archive file.
fn prepare_archive_destination(
    root: &Path,
    account_id: &str,
    file_name: &str,
    month: &str,
) -> Result<(PathBuf, String)> {
    let account = sanitize_segment(account_id)?;
    let name = sanitize_segment(file_name)?;
    if month.is_empty() || month.contains('/') || month.contains('\\') {
        bail!("archive month is invalid");
    }
    let month_dir = root.join(&account).join(month);
    ensure_dir(&month_dir)?;
    let canonical_root = fs::canonicalize(root)
        .with_context(|| format!("resolve archive root {}", root.display()))?;
    let canonical_month = fs::canonicalize(&month_dir)
        .with_context(|| format!("resolve archive directory {}", month_dir.display()))?;
    if !canonical_month.starts_with(&canonical_root) {
        bail!("archive directory escapes the archive root");
    }
    let chosen = unique_name(&canonical_month, &name);
    let destination = canonical_month.join(&chosen);
    let archive_rel_path = format!("{account}/{month}/{chosen}");
    Ok((destination, archive_rel_path))
}

/// Stream a hub media content route directly into the archive.
async fn archive_remote_file(
    root: &Path,
    account_id: &str,
    file_name: &str,
    source: &DownloadSource,
    month: &str,
) -> Result<ArchiveFileResult> {
    let (destination, archive_rel_path) =
        prepare_archive_destination(root, account_id, file_name, month)?;
    let canonical_root = fs::canonicalize(root)
        .with_context(|| format!("resolve archive root {}", root.display()))?;
    stream_download_to_path(
        &source.http,
        source.url.clone(),
        source.bearer.as_str(),
        &destination,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let canonical_destination = fs::canonicalize(&destination)
        .with_context(|| format!("resolve archived file {}", destination.display()))?;
    if !canonical_destination.starts_with(&canonical_root) {
        bail!("archived file escapes the archive root");
    }
    let size_bytes = fs::metadata(&canonical_destination)
        .with_context(|| format!("read archived file {}", canonical_destination.display()))?
        .len();
    Ok(ArchiveFileResult {
        archive_rel_path,
        absolute_path: canonical_destination.to_string_lossy().into_owned(),
        size_bytes,
    })
}

/// `apps_archive_file`: archive a downloaded file locally and permanently.
#[tauri::command]
pub fn apps_archive_file(
    app: tauri::AppHandle,
    account_id: String,
    file_name: String,
    source_path: String,
) -> Result<ArchiveFileResult, String> {
    let result = (|| -> Result<ArchiveFileResult> {
        let data_dir = app
            .path()
            .app_local_data_dir()
            .context("resolve app local data directory")?;
        let root = archive_root(&data_dir);
        ensure_dir(&root)?;
        let month = chrono::Local::now().format("%Y-%m").to_string();
        archive_file(&root, &account_id, &file_name, &source_path, &month)
    })();
    result.map_err(|error| error.to_string())
}

/// `apps_archive_download`: stream a hub media file into the private archive.
#[tauri::command]
pub async fn apps_archive_download(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    connection_id: String,
    path: String,
    account_id: String,
    file_name: String,
) -> Result<ArchiveFileResult, String> {
    let result = async {
        let source = resolve_download_source(&state, &connection_id, &path)
            .await
            .map_err(anyhow::Error::msg)?;
        let data_dir = app
            .path()
            .app_local_data_dir()
            .context("resolve app local data directory")?;
        let root = archive_root(&data_dir);
        ensure_dir(&root)?;
        let month = chrono::Local::now().format("%Y-%m").to_string();
        archive_remote_file(&root, &account_id, &file_name, &source, &month).await
    }
    .await;
    result.map_err(|error| error.to_string())
}

/// `apps_reveal_archived_file`: reveal an archived file in the OS file manager.
#[tauri::command]
pub fn apps_reveal_archived_file(
    app: tauri::AppHandle,
    archive_rel_path: String,
) -> Result<(), String> {
    let result = (|| -> Result<()> {
        let data_dir = app
            .path()
            .app_local_data_dir()
            .context("resolve app local data directory")?;
        let root = archive_root(&data_dir);
        let path = resolve_within_root(&root, &archive_rel_path)?;
        tauri_plugin_opener::OpenerExt::opener(&app)
            .reveal_item_in_dir(&path)
            .context("reveal archived file in the file manager")?;
        Ok(())
    })();
    result.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn sanitizes_segments() {
        assert_eq!(sanitize_segment("spec.pdf").unwrap(), "spec.pdf");
        assert_eq!(sanitize_segment("  acc-1  ").unwrap(), "acc-1");
        for bad in ["", "  ", "..", ".", "a/b", r"a\b", "a\nb", "x\0y"] {
            assert!(sanitize_segment(bad).is_err(), "expected {bad:?} to fail");
        }
    }

    #[test]
    fn unique_names_deduplicate_on_collision() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("report.pdf"), b"x").unwrap();
        assert_eq!(unique_name(dir.path(), "report.pdf"), "report (1).pdf");
        fs::write(dir.path().join("report (1).pdf"), b"x").unwrap();
        assert_eq!(unique_name(dir.path(), "report.pdf"), "report (2).pdf");
        // A collision-free name stays unchanged.
        assert_eq!(unique_name(dir.path(), "fresh.txt"), "fresh.txt");
        // Extensionless names still deduplicate.
        fs::write(dir.path().join("README"), b"x").unwrap();
        assert_eq!(unique_name(dir.path(), "README"), "README (1)");
    }

    #[test]
    fn rejects_parent_absolute_and_symlink_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("apps").join("archive");
        ensure_dir(&root).unwrap();
        fs::write(root.join("kept.pdf"), b"x").unwrap();

        assert!(resolve_within_root(&root, "kept.pdf").is_ok());
        assert!(resolve_within_root(&root, "../secret.pdf").is_err());
        assert!(resolve_within_root(&root, "/etc/passwd").is_err());
        assert!(resolve_within_root(&root, "a/../../secret").is_err());
        assert!(resolve_within_root(&root, "missing.pdf").is_err());

        // A symlink inside the archive pointing outside must not resolve.
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, b"secret").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("escape.pdf")).unwrap();
            assert!(resolve_within_root(&root, "escape.pdf").is_err());
        }
    }

    #[test]
    fn archives_a_file_and_reports_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("apps").join("archive");
        let source = dir.path().join("download.bin");
        let mut handle = fs::File::create(&source).unwrap();
        handle.write_all(&[1u8, 2, 3, 4, 5]).unwrap();
        drop(handle);

        let result = archive_file(
            &root,
            "acc-1",
            "report.pdf",
            source.to_str().unwrap(),
            "2026-12",
        )
        .unwrap();
        assert_eq!(result.size_bytes, 5);
        assert_eq!(result.archive_rel_path, "acc-1/2026-12/report.pdf");
        let archived = fs::read(result.absolute_path).unwrap();
        assert_eq!(archived, vec![1, 2, 3, 4, 5]);

        // A second archive of the same name deduplicates instead of overwriting.
        let second = archive_file(
            &root,
            "acc-1",
            "report.pdf",
            source.to_str().unwrap(),
            "2026-12",
        )
        .unwrap();
        assert_eq!(second.archive_rel_path, "acc-1/2026-12/report (1).pdf");

        // Invalid segments are rejected before touching the filesystem.
        assert!(archive_file(
            &root,
            "../acc",
            "report.pdf",
            source.to_str().unwrap(),
            "2026-12"
        )
        .is_err());
        assert!(archive_file(
            &root,
            "acc-1",
            "a/b.pdf",
            source.to_str().unwrap(),
            "2026-12"
        )
        .is_err());
    }

    #[test]
    fn prepare_archive_destination_validates_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("apps").join("archive");
        ensure_dir(&root).unwrap();
        let (first, first_rel) =
            prepare_archive_destination(&root, "acc-1", "report.pdf", "2026-12").unwrap();
        assert_eq!(first_rel, "acc-1/2026-12/report.pdf");
        assert_eq!(first.file_name().unwrap(), "report.pdf");
        fs::write(&first, b"x").unwrap();
        let (second, second_rel) =
            prepare_archive_destination(&root, "acc-1", "report.pdf", "2026-12").unwrap();
        assert_eq!(second_rel, "acc-1/2026-12/report (1).pdf");
        assert_ne!(first, second);
        assert!(prepare_archive_destination(&root, "../acc", "report.pdf", "2026-12").is_err());
        assert!(prepare_archive_destination(&root, "acc-1", "a/b.pdf", "2026-12").is_err());
    }
}
