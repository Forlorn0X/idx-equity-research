//! One place that decides where mutable files live.
//!
//! The app used to write everything relative to the process working directory,
//! which breaks a double-clicked or installed exe (its CWD is arbitrary and may
//! be read-only, e.g. Program Files). Resolution order:
//! `IDXRESEARCH_DATA_DIR` > platform app-data dir > `data` in the working
//! directory (last resort, keeps plain dev runs working).

use std::path::{Path, PathBuf};

pub const DATA_DIR_ENV: &str = "IDXRESEARCH_DATA_DIR";
const APP_DIR_NAME: &str = "idxresearch";

/// Platform app-data directory, if the environment tells us one.
pub fn app_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(APP_DIR_NAME))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join(APP_DIR_NAME)
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .map(|p| p.join(APP_DIR_NAME))
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

/// Pure precedence rule, so tests do not have to mutate the process env.
pub fn resolve(env_override: Option<PathBuf>, app_dir: Option<PathBuf>) -> PathBuf {
    env_override
        .or(app_dir)
        .unwrap_or_else(|| PathBuf::from("data"))
}

/// Root for the database, uploads, caches and generated outputs.
pub fn data_root() -> PathBuf {
    resolve(
        std::env::var_os(DATA_DIR_ENV).map(PathBuf::from),
        app_data_dir(),
    )
}

/// Where generated reports/models land (the CLI can still override with `--out-dir`).
pub fn outputs_dir() -> PathBuf {
    data_root().join("outputs")
}

/// Create every directory the app writes into.
pub fn ensure_dirs(root: &Path) -> std::io::Result<()> {
    for sub in [
        "",
        "cache",
        "cache/pdfs",
        "cache/logos",
        "uploads",
        "raw",
        "outputs",
    ] {
        std::fs::create_dir_all(root.join(sub))?;
    }
    Ok(())
}

/// One-time import from the old CWD-relative layout: the database (with its
/// WAL files) and user uploads only; raw downloads and caches can re-fetch.
/// Never overwrites an existing database. Returns true when it imported.
pub fn import_legacy_data_from(legacy: &Path, root: &Path) -> std::io::Result<bool> {
    if legacy == root {
        return Ok(false);
    }
    let new_db = root.join("idxresearch.db");
    if !legacy.join("idxresearch.db").is_file() || new_db.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(root)?;
    for name in ["idxresearch.db", "idxresearch.db-wal", "idxresearch.db-shm"] {
        let src = legacy.join(name);
        // Never follow a link planted at the legacy path: the import would
        // copy whatever it points at into the app's data folder.
        if let Ok(meta) = std::fs::symlink_metadata(&src) {
            if meta.is_file() && !is_link(&meta) {
                std::fs::copy(&src, root.join(name))?;
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    copy_dir(&legacy.join("uploads"), &root.join("uploads"), &mut seen, 0)?;
    Ok(true)
}

/// True for symlinks and (on Windows) junctions / other reparse points, which
/// are directory links that `FileType::is_symlink` does not report.
fn is_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Import old data from the working directory when the data root moved away from it.
pub fn import_legacy_data(root: &Path) -> std::io::Result<bool> {
    import_legacy_data_from(Path::new("data"), root)
}

fn copy_dir(
    from: &Path,
    to: &Path,
    seen: &mut std::collections::HashSet<PathBuf>,
    depth: usize,
) -> std::io::Result<()> {
    if depth > 32 {
        return Ok(());
    }
    let Ok(meta) = std::fs::symlink_metadata(from) else {
        return Ok(());
    };
    if !meta.is_dir() || is_link(&meta) {
        return Ok(());
    }
    // Guard against cycles (hard links on some filesystems, bind mounts).
    if let Ok(canon) = std::fs::canonicalize(from) {
        if !seen.insert(canon) {
            return Ok(());
        }
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        // Skip symlinks, junctions and anything else that is not a plain
        // file or directory: the import only reproduces regular files.
        if ft.is_symlink() || is_link(&entry.metadata()?) {
            continue;
        }
        let target = to.join(entry.file_name());
        if ft.is_dir() {
            copy_dir(&entry.path(), &target, seen, depth + 1)?;
        } else if ft.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_prefers_env_then_app_dir_then_cwd() {
        assert_eq!(
            resolve(Some(PathBuf::from("x")), Some(PathBuf::from("y"))),
            PathBuf::from("x")
        );
        assert_eq!(resolve(None, Some(PathBuf::from("y"))), PathBuf::from("y"));
        assert_eq!(resolve(None, None), PathBuf::from("data"));
    }

    #[test]
    fn ensure_dirs_creates_every_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        ensure_dirs(&root).unwrap();
        for sub in ["cache/pdfs", "cache/logos", "uploads", "raw", "outputs"] {
            assert!(root.join(sub).is_dir(), "missing {sub}");
        }
    }

    #[test]
    fn import_copies_db_and_uploads_once() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("data");
        let root = tmp.path().join("app");
        std::fs::create_dir_all(legacy.join("uploads")).unwrap();
        std::fs::write(legacy.join("idxresearch.db"), b"db-bytes").unwrap();
        std::fs::write(legacy.join("idxresearch.db-wal"), b"wal").unwrap();
        std::fs::write(legacy.join("uploads").join("f.pdf"), b"pdf").unwrap();

        assert!(import_legacy_data_from(&legacy, &root).unwrap());
        assert_eq!(
            std::fs::read(root.join("idxresearch.db")).unwrap(),
            b"db-bytes"
        );
        assert!(root.join("idxresearch.db-wal").is_file());
        assert!(root.join("uploads").join("f.pdf").is_file());

        // Second run must not overwrite the already-imported database.
        std::fs::write(legacy.join("idxresearch.db"), b"changed").unwrap();
        assert!(!import_legacy_data_from(&legacy, &root).unwrap());
        assert_eq!(
            std::fs::read(root.join("idxresearch.db")).unwrap(),
            b"db-bytes"
        );
    }

    #[test]
    fn import_without_legacy_db_is_a_no_op() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        assert!(!import_legacy_data_from(&tmp.path().join("data"), &root).unwrap());
        assert!(!root.exists());
        // Same directory: never imports into itself.
        assert!(!import_legacy_data_from(&root, &root).unwrap());
    }
}
