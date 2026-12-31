use std::path::{Path, PathBuf};

use crate::{Result, WhyChangedError};

const MARKER_DIR: &str = ".whychanged";
const MARKER_FILE: &str = "project";
const AUTO_FILE: &str = "automatic";
const LOCAL_FILES: &[&str] = &[
    MARKER_FILE,
    AUTO_FILE,
    "commands",
    "snapshot.json",
    "runtime-probes.json",
];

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeinitOutcome {
    pub root: PathBuf,
    pub removed_files: usize,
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
    project_for_canonical(root, cwd)
}

/// Remove WhyChanged's recognized project-local files while preserving history.
/// Git metadata remains the root marker for Git projects; non-Git projects are
/// uninitialized when their project marker is removed.
pub fn deinitialize(cwd: &Path) -> Result<Option<DeinitOutcome>> {
    remove_local_setup(&forget_target(cwd)?.root)
}

pub(crate) fn forget_target(cwd: &Path) -> Result<Project> {
    let cwd = cwd.canonicalize()?;
    let root = git_root(&cwd)
        .or_else(|| find_deinit_candidate(&cwd))
        .unwrap_or_else(|| cwd.clone());
    project_for_canonical(root, cwd)
}

pub(crate) fn forget_exact_root(cwd: &Path) -> Result<Project> {
    let cwd = cwd.canonicalize()?;
    project_for_canonical(cwd.clone(), cwd)
}

#[cfg(unix)]
fn cleanup_directory_flags() -> rustix::fs::OFlags {
    use rustix::fs::OFlags;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let access = OFlags::PATH;
    #[cfg(target_vendor = "apple")]
    let access = OFlags::from_bits_retain(libc::O_SEARCH as _);
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let access = OFlags::RDONLY;
    access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

#[cfg(unix)]
pub(crate) fn open_cleanup_directory(root: &Path) -> std::io::Result<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, open, openat};
    let flags = cleanup_directory_flags();
    let mut parent = open("/", flags, Mode::empty())?;
    for component in root.components().skip(1) {
        parent = openat(&parent, component.as_os_str(), flags, Mode::empty())?;
    }
    Ok(parent)
}

#[cfg(unix)]
pub(crate) fn remove_local_setup(root: &Path) -> Result<Option<DeinitOutcome>> {
    use rustix::{
        fs::{AtFlags, FileType, Mode, openat, statat, unlinkat},
        io::Errno,
    };

    let parent = open_cleanup_directory(root)?;
    let flags = cleanup_directory_flags();
    let marker = match openat(&parent, MARKER_DIR, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => {
            return Err(WhyChangedError::Message(format!(
                "unsafe .whychanged directory: {error}"
            )));
        }
    };
    let mut files = Vec::new();
    for &name in LOCAL_FILES {
        match statat(&marker, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
                files.push(name)
            }
            Ok(_) => return Err(unsafe_local_file(name)),
            Err(Errno::NOENT) => {}
            Err(error) => return Err(std::io::Error::from(error).into()),
        }
    }
    let mut removed_files = 0;
    for name in files {
        match unlinkat(&marker, name, AtFlags::empty()) {
            Ok(()) => removed_files += 1,
            Err(Errno::NOENT) => {}
            Err(error) => return Err(std::io::Error::from(error).into()),
        }
    }
    match unlinkat(&parent, MARKER_DIR, AtFlags::REMOVEDIR) {
        Ok(()) | Err(Errno::NOTEMPTY | Errno::EXIST | Errno::NOENT) => {}
        Err(error) => return Err(std::io::Error::from(error).into()),
    }
    Ok(Some(DeinitOutcome {
        root: root.to_owned(),
        removed_files,
    }))
}

fn unsafe_local_file(name: &str) -> WhyChangedError {
    WhyChangedError::Message(format!(
        "unsafe .whychanged/{name} path: expected a regular file"
    ))
}

#[cfg(not(unix))]
pub(crate) fn remove_local_setup(root: &Path) -> Result<Option<DeinitOutcome>> {
    #[cfg(windows)]
    let _ancestors = pin_directory_tree(root)?;
    let marker_dir = root.join(MARKER_DIR);

    let metadata = match std::fs::symlink_metadata(&marker_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.file_type().is_dir() {
        return Err(WhyChangedError::Message(
            "unsafe .whychanged path: expected a regular directory".into(),
        ));
    }

    #[cfg(windows)]
    let marker_handle = pin_directory(&marker_dir)?;
    let mut files = Vec::new();
    for name in LOCAL_FILES {
        let path = marker_dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => files.push(name),
            Ok(_) => {
                return Err(unsafe_local_file(name));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    let mut removed_files = 0;
    for name in files {
        let path = marker_dir.join(name);
        match std::fs::remove_file(path) {
            Ok(()) => removed_files += 1,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    #[cfg(windows)]
    drop(marker_handle);
    match std::fs::remove_dir(&marker_dir) {
        Ok(()) => {}
        // Unknown entries are unrelated project data and must remain untouched.
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Some(DeinitOutcome {
        root: root.to_owned(),
        removed_files,
    }))
}

#[cfg(windows)]
pub(crate) fn pin_directory_tree(root: &Path) -> Result<Vec<std::fs::File>> {
    let mut paths: Vec<_> = root.ancestors().filter(|path| path.has_root()).collect();
    paths.reverse();
    paths.into_iter().map(pin_directory).collect()
}

#[cfg(windows)]
fn pin_directory(path: &Path) -> Result<std::fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(WhyChangedError::Message("unsafe project directory".into()));
    }
    Ok(file)
}

fn find_deinit_candidate(cwd: &Path) -> Option<PathBuf> {
    let mut cursor = Some(cwd);
    while let Some(path) = cursor {
        let marker_dir = path.join(MARKER_DIR);
        if std::fs::symlink_metadata(&marker_dir).is_ok() {
            return Some(path.to_path_buf());
        }
        cursor = path.parent();
    }
    None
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
    project_for_canonical(root, cwd)
}

fn project_for_canonical(root: PathBuf, cwd: PathBuf) -> Result<Project> {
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

    #[test]
    fn deinit_from_nested_directory_removes_known_config_and_reinit_reuses_identity() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();
        let initialized = initialize(dir.path()).unwrap();
        std::fs::write(
            initialized.root.join(MARKER_DIR).join(MARKER_FILE),
            "unrecognized marker contents are still a regular project marker\n",
        )
        .unwrap();
        set_automatic(&initialized.root, true).unwrap();
        for name in ["commands", "snapshot.json", "runtime-probes.json"] {
            std::fs::write(initialized.root.join(MARKER_DIR).join(name), "fixture\n").unwrap();
        }
        std::fs::write(
            initialized.root.join(MARKER_DIR).join("user-data"),
            "keep\n",
        )
        .unwrap();

        let root = deinitialize(&nested).unwrap().unwrap();
        assert_eq!(root.root, initialized.root);
        assert_eq!(root.removed_files, 5);
        assert!(!root.root.join(MARKER_DIR).join(MARKER_FILE).exists());
        assert!(!root.root.join(MARKER_DIR).join(AUTO_FILE).exists());
        assert!(!root.root.join(MARKER_DIR).join("commands").exists());
        assert!(!root.root.join(MARKER_DIR).join("snapshot.json").exists());
        assert!(
            !root
                .root
                .join(MARKER_DIR)
                .join("runtime-probes.json")
                .exists()
        );
        assert_eq!(
            std::fs::read_to_string(root.root.join(MARKER_DIR).join("user-data")).unwrap(),
            "keep\n"
        );

        let reinitialized = initialize(&root.root).unwrap();
        assert_eq!(reinitialized.id, initialized.id);
        assert_eq!(reinitialized.root, initialized.root);
    }

    #[test]
    fn deinit_handles_disabled_tracking_missing_marker_and_repetition() {
        let dir = tempfile::tempdir().unwrap();
        let project = initialize(dir.path()).unwrap();
        assert!(!automatic_enabled(&project.root));
        let outcome = deinitialize(dir.path()).unwrap().unwrap();
        assert_eq!(outcome.root, project.root);
        assert_eq!(outcome.removed_files, 1);
        assert_eq!(deinitialize(dir.path()).unwrap(), None);

        let missing = tempfile::tempdir().unwrap();
        assert_eq!(deinitialize(missing.path()).unwrap(), None);
    }

    #[test]
    fn deinit_preserves_git_discovery_and_removes_enabled_tracking() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let nested = dir.path().join("src");
        std::fs::create_dir(&nested).unwrap();
        let project = initialize(&nested).unwrap();
        set_automatic(&project.root, true).unwrap();

        let outcome = deinitialize(&nested).unwrap().unwrap();
        assert_eq!(outcome.root, project.root);
        assert_eq!(outcome.removed_files, 1);
        assert!(!automatic_enabled(&project.root));
        assert_eq!(discover(&nested).unwrap().id, project.id);
        assert!(project.root.join(".git").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn deinit_refuses_symlinked_marker_paths_without_following_or_deleting_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("automatic"), "keep\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join(MARKER_DIR)).unwrap();
        assert!(deinitialize(&root).is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("automatic")).unwrap(),
            "keep\n"
        );

        std::fs::remove_file(root.join(MARKER_DIR)).unwrap();
        std::fs::create_dir(root.join(MARKER_DIR)).unwrap();
        std::os::unix::fs::symlink(
            outside.join("automatic"),
            root.join(MARKER_DIR).join(AUTO_FILE),
        )
        .unwrap();
        assert!(deinitialize(&root).is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("automatic")).unwrap(),
            "keep\n"
        );
    }

    #[test]
    fn deinit_preflights_unsafe_entries_and_reports_filesystem_failures() {
        let dir = tempfile::tempdir().unwrap();
        let project = initialize(dir.path()).unwrap();
        let marker = project.root.join(MARKER_DIR).join(MARKER_FILE);
        let commands = project.root.join(MARKER_DIR).join("commands");
        std::fs::create_dir(&commands).unwrap();
        assert!(deinitialize(dir.path()).is_err());
        assert!(
            marker.is_file(),
            "preflight must not partially remove setup"
        );
        std::fs::remove_dir(&commands).unwrap();

        let file = project.root.join(MARKER_DIR);
        std::fs::remove_dir_all(&file).unwrap();
        std::fs::write(&file, "not a directory").unwrap();
        assert!(deinitialize(dir.path()).is_err());
        assert!(file.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn deinit_returns_permission_failures_without_removing_setup() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let project = initialize(dir.path()).unwrap();
        let marker_dir = project.root.join(MARKER_DIR);
        let marker = marker_dir.join(MARKER_FILE);
        std::fs::set_permissions(&marker_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = deinitialize(dir.path());
        std::fs::set_permissions(&marker_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert!(marker.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn deinit_finds_symlinked_project_candidate_from_nested_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let nested = root.join("src");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::create_dir(root.join(MARKER_DIR)).unwrap();
        std::os::unix::fs::symlink(
            outside.join("missing"),
            root.join(MARKER_DIR).join(MARKER_FILE),
        )
        .unwrap();

        let error = deinitialize(&nested).unwrap_err().to_string();
        assert!(error.contains("unsafe .whychanged/project path"));
        assert!(std::fs::symlink_metadata(root.join(MARKER_DIR).join(MARKER_FILE)).is_ok());
    }

    #[test]
    fn deinit_retry_stays_at_nearest_marker_directory_after_project_marker_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let nested = root.join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();
        let project = initialize(&root).unwrap();
        std::fs::remove_file(project.root.join(MARKER_DIR).join(MARKER_FILE)).unwrap();
        std::fs::write(project.root.join(MARKER_DIR).join("user-data"), "keep\n").unwrap();

        let outcome = deinitialize(&nested).unwrap().unwrap();
        assert_eq!(outcome.root, project.root);
        assert_eq!(outcome.removed_files, 0);
        assert_eq!(
            std::fs::read_to_string(project.root.join(MARKER_DIR).join("user-data")).unwrap(),
            "keep\n"
        );
    }
}
