use std::path::PathBuf;

use crate::{Result, WhyChangedError};

pub fn data_dir() -> Result<PathBuf> {
    data_dir_from_values(
        std::env::var_os("WHICHANGED_DATA_DIR").map(PathBuf::from),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
    )
}

fn data_dir_from_values(
    whichanged_data_dir: Option<PathBuf>,
    _xdg_data_home: Option<PathBuf>,
    _home: Option<PathBuf>,
    _appdata: Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(path) = whichanged_data_dir.filter(|path| !path.as_os_str().is_empty()) {
        return Ok(path);
    }

    #[cfg(target_os = "macos")]
    {
        let home = _home.ok_or_else(|| {
            WhyChangedError::Message("HOME is not set; cannot locate WhyChanged storage".into())
        })?;
        return Ok(home
            .join("Library")
            .join("Application Support")
            .join("WhyChanged"));
    }

    #[cfg(target_os = "windows")]
    {
        let base = _appdata.ok_or_else(|| {
            WhyChangedError::Message("APPDATA is not set; cannot locate WhyChanged storage".into())
        })?;
        return Ok(base.join("WhyChanged"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return xdg_data_dir(_xdg_data_home, _home);
    }

    #[allow(unreachable_code)]
    Err(WhyChangedError::Message(
        "this platform does not have a configured application data directory".into(),
    ))
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn xdg_data_dir(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = xdg_data_home.filter(|path| path.is_absolute()) {
        return Ok(path.join("whychanged"));
    }
    let home = home.ok_or_else(|| {
        WhyChangedError::Message("HOME is not set; cannot locate WhyChanged storage".into())
    })?;
    Ok(home.join(".local").join("share").join("whychanged"))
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

#[cfg(test)]
mod tests {
    use super::{data_dir_from_values, xdg_data_dir};
    use std::path::PathBuf;

    #[cfg(target_os = "macos")]
    fn platform_default() -> PathBuf {
        PathBuf::from("/test-home/Library/Application Support/WhyChanged")
    }

    #[cfg(target_os = "windows")]
    fn platform_default() -> PathBuf {
        PathBuf::from("C:/test-appdata/WhyChanged")
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn platform_default() -> PathBuf {
        PathBuf::from("/test-home/.local/share/whychanged")
    }

    fn values(
        override_path: &str,
        xdg: Option<&str>,
    ) -> (
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
    ) {
        (
            Some(PathBuf::from(override_path)),
            xdg.map(PathBuf::from),
            Some(PathBuf::from("/test-home")),
            Some(PathBuf::from("C:/test-appdata")),
        )
    }

    #[test]
    fn empty_whichanged_override_uses_platform_default() {
        let (override_path, xdg, home, appdata) = values("", None);
        assert_eq!(
            data_dir_from_values(override_path, xdg, home, appdata).unwrap(),
            platform_default()
        );
    }

    #[test]
    fn nonempty_whichanged_override_takes_precedence() {
        let (override_path, xdg, home, appdata) = values("/custom/whychanged", Some("/test-xdg"));
        assert_eq!(
            data_dir_from_values(override_path, xdg, home, appdata).unwrap(),
            PathBuf::from("/custom/whychanged")
        );
    }

    #[test]
    fn absolute_xdg_data_home_is_used() {
        #[cfg(windows)]
        let xdg = PathBuf::from("C:/test-xdg");
        #[cfg(not(windows))]
        let xdg = PathBuf::from("/test-xdg");
        assert_eq!(
            xdg_data_dir(Some(xdg.clone()), Some(PathBuf::from("/test-home"))).unwrap(),
            xdg.join("whychanged")
        );
    }

    #[test]
    fn empty_or_relative_xdg_data_home_uses_home_fallback() {
        for xdg in [Some(""), Some("relative/data"), None] {
            assert_eq!(
                xdg_data_dir(xdg.map(PathBuf::from), Some(PathBuf::from("/test-home"))).unwrap(),
                PathBuf::from("/test-home/.local/share/whychanged")
            );
        }
    }

    #[test]
    fn missing_home_without_absolute_xdg_is_an_error() {
        assert!(xdg_data_dir(Some(PathBuf::from("relative/data")), None).is_err());
    }
}
