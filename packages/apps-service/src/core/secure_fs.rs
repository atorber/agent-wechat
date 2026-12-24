use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Create `path` and any missing parent, owner-only on Unix. A directory that
/// already exists keeps the mode it has.
pub fn create_dir_owner_only(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Write `content` to `path` so that only its owner can read it on Unix. A file
/// that already holds exactly `content` is left untouched apart from its mode,
/// so a regenerated file does not churn on disk.
pub fn write_owner_only(path: &Path, content: &str) -> io::Result<()> {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return set_owner_only_file(path);
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    set_owner_only_file(path)
}

/// Restrict an existing file to its owner on Unix. A no-op elsewhere.
pub fn set_owner_only_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
