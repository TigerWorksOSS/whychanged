use super::l10n::{self, Locale};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::Path,
};

const BETA_VERSION: u64 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Theme {
    #[default]
    Default,
    Light,
    Nord,
    Dracula,
    Monochrome,
}
impl Theme {
    pub const ALL: [Self; 5] = [
        Self::Default,
        Self::Light,
        Self::Nord,
        Self::Dracula,
        Self::Monochrome,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Light => "Light",
            Self::Nord => "Nord",
            Self::Dracula => "Dracula",
            Self::Monochrome => "Monochrome",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}
fn deserialize_opt_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .map(str::to_owned))
}

fn deserialize_lenient_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_bool()
        .unwrap_or(false))
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    pub language: Option<String>,
    // Parse separately so an unknown theme never discards a valid language.
    pub theme: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_lenient_bool")]
    pub beta_accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    beta_acknowledgement: Option<serde_json::Value>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl Preferences {
    pub fn theme(&self) -> Theme {
        self.theme
            .as_ref()
            .and_then(|s| serde_json::from_value(s.clone()).ok())
            .unwrap_or_default()
    }
    pub fn locale(&self) -> Option<Locale> {
        self.language.as_deref().and_then(Locale::resolve)
    }
    pub fn load(path: &Path, legacy_language: &Path, legacy_beta: &Path) -> Self {
        let loaded = std::fs::read(path)
            .ok()
            .and_then(|v| serde_json::from_slice::<Self>(&v).ok());
        let mut result = loaded.unwrap_or_else(|| Self {
            language: l10n::load_preference(legacy_language).map(|l| l.language().code.to_owned()),
            ..Self::default()
        });
        result.beta_accepted |= super::beta_accepted(legacy_beta);
        result
    }
    pub fn has_beta_acknowledgement(&self) -> bool {
        self.beta_accepted
            || self
                .beta_acknowledgement
                .as_ref()
                .and_then(serde_json::Value::as_u64)
                == Some(BETA_VERSION)
    }
    pub fn acknowledge_beta(&mut self) {
        self.beta_acknowledgement = Some(BETA_VERSION.into());
    }
    pub fn lock(path: &Path) -> io::Result<std::fs::File> {
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        crate::platform::secure_dir(dir)?;
        // Keep the lock separate from the preferences file replaced by save().
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("tui-preferences.lock"))?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(file)
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        crate::platform::secure_dir(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        writeln!(temp)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        #[cfg(unix)]
        // The rename commits the update. A directory sync failure after it
        // cannot be retried as though the previous preferences still exist.
        let _ = std::fs::File::open(dir).and_then(|dir| dir.sync_all());
        Ok(())
    }
}
