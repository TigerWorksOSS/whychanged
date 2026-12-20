use std::path::PathBuf;

use crate::{Result, WhyChangedError};

pub fn data_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("WHICHANGED_DATA_DIR") {
        return Ok(PathBuf::from(path));
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            WhyChangedError::Message("HOME is not set; cannot locate WhyChanged storage".into())
        })?;
        return Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("WhyChanged"));
    }

    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("APPDATA").ok_or_else(|| {
            WhyChangedError::Message("APPDATA is not set; cannot locate WhyChanged storage".into())
        })?;
        return Ok(PathBuf::from(base).join("WhyChanged"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(path).join("whychanged"));
        }
        let home = std::env::var_os("HOME").ok_or_else(|| {
            WhyChangedError::Message("HOME is not set; cannot locate WhyChanged storage".into())
        })?;
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("whychanged"));
    }

    #[allow(unreachable_code)]
    Err(WhyChangedError::Message(
        "this platform does not have a configured application data directory".into(),
    ))
}

pub fn secure_dir(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        match builder.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !std::fs::symlink_metadata(path)?.file_type().is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "WhyChanged data directory is not a regular directory",
            ));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(path)?;
    Ok(())
}

pub fn secure_file(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
