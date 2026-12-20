use std::path::{Path, PathBuf};

use crate::{Result, WhyChangedError};

const MARKER_DIR: &str = ".whychanged";
const MARKER_FILE: &str = "project";

#[derive(Debug, Clone)]
pub struct Project {
    pub id: String,
    pub root: PathBuf,
    pub cwd: PathBuf,
    pub relative_cwd: PathBuf,
}

pub fn initialize(cwd: &Path) -> Result<Project> {
    let cwd = cwd.canonicalize()?;
    let git_root = git_root(&cwd);
    let root = git_root
        .clone()
        .unwrap_or_else(|| find_marker(&cwd).unwrap_or_else(|| cwd.clone()));
    if git_root.is_none() {
        let marker_dir = root.join(MARKER_DIR);
        std::fs::create_dir_all(&marker_dir)?;
        let marker = marker_dir.join(MARKER_FILE);
        if !marker.exists() {
            std::fs::write(marker, b"whychanged project marker\n")?;
        }
    }
    project_for(&root, &cwd)
}

pub fn discover(cwd: &Path) -> Result<Project> {
    let cwd = cwd.canonicalize()?;
    let root = git_root(&cwd)
        .or_else(|| find_marker(&cwd))
        .ok_or_else(|| {
            WhyChangedError::Message(
                "this folder is not initialized. Run `whychanged init` here first".into(),
            )
        })?;
    project_for(&root, &cwd)
}

fn project_for(root: &Path, cwd: &Path) -> Result<Project> {
    let root = root.canonicalize()?;
    let cwd = cwd.canonicalize()?;
    let relative_cwd = cwd
        .strip_prefix(&root)
        .map_err(|_| {
            WhyChangedError::Message(
                "current directory is outside the detected project root".into(),
            )
        })?
        .to_path_buf();
    let id = format!(
        "p_{}",
        blake3::hash(root.as_os_str().as_encoded_bytes()).to_hex()
    );
    Ok(Project {
        id,
        root,
        cwd,
        relative_cwd,
    })
}

fn git_root(cwd: &Path) -> Option<PathBuf> {
    let mut cursor = Some(cwd);
    while let Some(path) = cursor {
        let git_entry = path.join(".git");
        if git_entry.is_dir() || git_entry.is_file() {
            return Some(path.to_path_buf());
        }
        cursor = path.parent();
    }
    None
}

fn find_marker(cwd: &Path) -> Option<PathBuf> {
    let mut cursor = Some(cwd);
    while let Some(path) = cursor {
        if path.join(MARKER_DIR).join(MARKER_FILE).is_file() {
            return Some(path.to_path_buf());
        }
        cursor = path.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_git_init_and_nested_discovery_share_project_but_keep_cwd_context() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("src").join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let initialized = initialize(dir.path()).unwrap();
        let discovered = discover(&nested).unwrap();
        assert_eq!(initialized.id, discovered.id);
        assert_eq!(discovered.relative_cwd, Path::new("src/nested"));
    }

    #[test]
    fn git_checkout_root_is_selected_from_nested_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let nested = dir.path().join("src");
        std::fs::create_dir(&nested).unwrap();
        let project = discover(&nested).unwrap();
        assert_eq!(project.root, dir.path().canonicalize().unwrap());
        assert!(!project.root.join(MARKER_DIR).exists());
    }
}
