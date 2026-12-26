use std::path::Path;

use serde::Serialize;

use crate::Result;

#[derive(Serialize)]
struct RecordingStatus {
    recorded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

pub(crate) fn record_key_failure(data_dir: &Path, error: &crate::WhyChangedError) -> Result<()> {
    let message = error.to_string().to_ascii_lowercase();
    let reason = if message.contains("denied") {
        "keystore-denied"
    } else if message.contains("cancelled") || message.contains("canceled") {
        "keystore-cancelled"
    } else if message.contains("timed out") || message.contains("timeout") {
        "keystore-timeout"
    } else {
        "keystore-unavailable"
    };
    write(
        data_dir,
        RecordingStatus {
            recorded: false,
            reason: Some(reason),
        },
    )
}

pub(crate) fn record_success(data_dir: &Path) -> Result<()> {
    write(
        data_dir,
        RecordingStatus {
            recorded: true,
            reason: None,
        },
    )
}

pub(crate) fn record_failure(data_dir: &Path) -> Result<()> {
    write(
        data_dir,
        RecordingStatus {
            recorded: false,
            reason: None,
        },
    )
}

fn write(data_dir: &Path, status: RecordingStatus) -> Result<()> {
    crate::platform::secure_dir(data_dir)?;
    let path = data_dir.join("recording-status.json");
    let mut temp = tempfile::NamedTempFile::new_in(data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    serde_json::to_writer(&mut temp, &status)?;
    temp.as_file().sync_all()?;
    temp.persist(&path).map_err(|error| error.error)?;
    crate::platform::secure_file(&path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_recording_failure_clears_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        record_key_failure(
            dir.path(),
            &crate::WhyChangedError::Key("credential access denied"),
        )
        .unwrap();
        record_failure(dir.path()).unwrap();

        let status: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("recording-status.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(status, serde_json::json!({"recorded": false}));
    }
}
