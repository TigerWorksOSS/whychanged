use std::path::{Path, PathBuf};

use crate::{Result, WhyChangedError};

const MARKER_DIR: &str = ".whychanged";
const MARKER_FILE: &str = "project";
const AUTO_FILE: &str = "automatic";

pub(crate) fn default_tracking_commands() -> Vec<String> {
    [
        "cargo", "npm", "pnpm", "yarn", "git", "python", "python3", "go", "make", "cmake",
        "gradle", "mvn", "pytest", "uv", "bun", "just",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

pub fn tracking_commands(root: &Path) -> Result<Vec<String>> {
    use std::io::{ErrorKind, Read};

    const LIMIT: u64 = 16 * 1024;
    let dir = root.join(MARKER_DIR);
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
        return Ok(default_tracking_commands());
    }

    let path = dir.join("commands");
    let invalid =
        |reason| WhyChangedError::Message(format!("Invalid .whychanged/commands: {reason}"));
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(invalid("expected a regular file")),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(default_tracking_commands()),
        Err(error) => return Err(error.into()),
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut contents = String::new();
    options
        .open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut contents)?;
    if contents.len() as u64 > LIMIT {
        return Err(invalid("file exceeds 16 KiB"));
    }

    let mut commands = Vec::new();
    for line in contents.lines() {
        let name = line.trim();
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
            || matches!(name, "whychanged" | "command")
        {
            return Err(invalid("expected one executable basename per line"));
        }
        if !commands.iter().any(|command| command == name) {
            commands.push(name.to_owned());
        }
    }
    Ok(commands)
}

pub fn automatic_enabled(root: &Path) -> bool {
    let dir = root.join(MARKER_DIR);
    std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir())
        && std::fs::symlink_metadata(dir.join(AUTO_FILE)).is_ok_and(|m| m.file_type().is_file())
}
pub fn set_automatic(root: &Path, enabled: bool) -> Result<()> {
    let dir = root.join(MARKER_DIR);
    std::fs::create_dir_all(&dir)?;
    if !std::fs::symlink_metadata(&dir)?.file_type().is_dir() {
        return Err(WhyChangedError::Message(
            "unsafe project configuration directory".into(),
        ));
    }
    let path = dir.join(AUTO_FILE);
    if enabled {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        o.open(path)?.write_all(b"enabled\n")?;
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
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
        create_marker(&root)?;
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
        if has_git_metadata(path) {
            return Some(path.to_path_buf());
        }
        cursor = path.parent();
    }
    None
}

pub fn has_git_metadata(root: &Path) -> bool {
    std::fs::symlink_metadata(root.join(".git"))
        .is_ok_and(|metadata| metadata.file_type().is_dir() || metadata.file_type().is_file())
}

fn create_marker(root: &Path) -> Result<()> {
    let marker_dir = root.join(MARKER_DIR);
    match std::fs::create_dir(&marker_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    if !std::fs::symlink_metadata(&marker_dir)?.file_type().is_dir() {
        return Err(WhyChangedError::Message(
            "WhyChanged project marker directory must not be a symbolic link".into(),
        ));
    }

    let marker = marker_dir.join(MARKER_FILE);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(b"whychanged project marker\n")?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::symlink_metadata(&marker)?.file_type().is_file() {
                return Err(WhyChangedError::Message(
                    "WhyChanged project marker must not be a symbolic link".into(),
                ));
            }
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn find_marker(cwd: &Path) -> Option<PathBuf> {
    let mut cursor = Some(cwd);
    while let Some(path) = cursor {
        let marker_dir = path.join(MARKER_DIR);
        let marker = marker_dir.join(MARKER_FILE);
        let valid_marker_dir = std::fs::symlink_metadata(&marker_dir)
            .is_ok_and(|metadata| metadata.file_type().is_dir());
        let valid_marker =
            std::fs::symlink_metadata(marker).is_ok_and(|metadata| metadata.file_type().is_file());
        if valid_marker_dir && valid_marker {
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
    fn automatic_tracking_is_explicit_and_removable() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!automatic_enabled(dir.path()));
        set_automatic(dir.path(), true).unwrap();
        assert!(automatic_enabled(dir.path()));
        set_automatic(dir.path(), false).unwrap();
        assert!(!automatic_enabled(dir.path()));
    }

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

    #[cfg(unix)]
    #[test]
    fn init_rejects_a_symlinked_marker_directory_without_writing_outside_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(MARKER_DIR)).unwrap();

        assert!(initialize(&root).is_err());
        assert!(!outside.join(MARKER_FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn init_rejects_a_symlinked_marker_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let target = dir.path().join("target");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join(MARKER_DIR)).unwrap();
        std::os::unix::fs::symlink(&target, root.join(MARKER_DIR).join(MARKER_FILE)).unwrap();

        assert!(initialize(&root).is_err());
        assert!(!target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn git_root_discovery_does_not_follow_a_git_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(".git")).unwrap();

        assert!(git_root(&root).is_none());
    }
}
