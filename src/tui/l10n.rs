use std::path::Path;

pub(super) struct Language {
    pub code: &'static str,
    pub name: &'static str,
    pub rtl: bool,
    messages: &'static [(&'static str, &'static str)],
}

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Locale(usize);

impl Locale {
    pub fn all() -> impl ExactSizeIterator<Item = Self> {
        (0..LANGUAGES.len()).map(Self)
    }

    pub fn language(self) -> &'static Language {
        &LANGUAGES[self.0]
    }

    pub fn resolve(requested: &str) -> Option<Self> {
        let tag = requested
            .split(['.', '@'])
            .next()?
            .replace('_', "-")
            .to_ascii_lowercase();
        let mut parts = tag.split('-');
        let base = parts.next()?;
        if matches!(base, "c" | "posix") {
            return Some(Self::default());
        }
        if let Some(locale) =
            Self::all().find(|locale| locale.language().code.eq_ignore_ascii_case(&tag))
        {
            return Some(locale);
        }
        // Chinese script and legacy region aliases. Keep these rules together
        // so locale matching stays independent of the language picker.
        let preferred = if base == "zh" {
            let variants: Vec<_> = parts.collect();
            Some(
                if variants.contains(&"hant")
                    || (!variants.contains(&"hans")
                        && variants
                            .iter()
                            .any(|part| matches!(*part, "tw" | "hk" | "mo")))
                {
                    "zh-TW"
                } else {
                    "zh-CN"
                },
            )
        } else {
            None
        };
        preferred
            .and_then(|code| Self::all().find(|locale| locale.language().code == code))
            .or_else(|| {
                Self::all().find(|locale| locale.language().code.eq_ignore_ascii_case(base))
            })
            .or_else(|| {
                let mut candidates = Self::all().filter(|locale| {
                    locale
                        .language()
                        .code
                        .split_once('-')
                        .is_some_and(|(language, _)| language.eq_ignore_ascii_case(base))
                });
                let locale = candidates.next()?;
                candidates.next().is_none().then_some(locale)
            })
    }

    pub fn system() -> Self {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(key)
                && !value.is_empty()
            {
                return Self::resolve(&value).unwrap_or_default();
            }
        }
        sys_locale::get_locales()
            .find_map(|tag| Self::resolve(&tag))
            .unwrap_or_default()
    }

    pub fn text(self, key: &str) -> &'static str {
        message(self.language(), key)
    }

    pub fn format(self, key: &str, args: &[(&str, &str)]) -> String {
        let mut rest = self.text(key);
        let mut output = String::new();
        while let Some((literal, tail)) = rest.split_once('{') {
            output.push_str(literal);
            let Some((name, after)) = tail.split_once('}') else {
                output.push('{');
                rest = tail;
                break;
            };
            if let Some((_, value)) = args.iter().find(|(arg, _)| *arg == name) {
                output.push_str(value);
            } else {
                debug_assert!(false, "missing argument {name} for {key}");
            }
            rest = after;
        }
        output.push_str(rest);
        output
    }
}

fn message(language: &Language, key: &str) -> &'static str {
    let lookup = |language: &Language| {
        let messages = language.messages;
        messages
            .binary_search_by_key(&key, |(key, _)| *key)
            .ok()
            .map(|i| messages[i].1)
    };
    let translation = lookup(language);
    #[cfg(test)]
    let translation = translation.or_else(|| test_translation(language.code, key));
    translation
        .or_else(|| lookup(Locale::default().language()))
        .unwrap_or_else(|| {
            debug_assert!(false, "unknown localization key: {key}");
            ""
        })
}

// Keep labels used by localized rendering tests available when the
// reviewed Crowdin catalogs have not yet reached main. A real catalog entry
// always takes precedence, so the same assertions exercise exported catalogs
// once they are present.
#[cfg(test)]
fn test_translation(language: &str, key: &str) -> Option<&'static str> {
    match (language, key) {
        ("ja", "settings_title") => Some("設定"),
        ("ja", "save_error_title") => Some("設定を保存できませんでした"),
        ("fr", "save_error_title") => Some("Préférences non enregistrées"),
        ("fr", "setup_save_failed_keys") => {
            Some("Entrée Réessayer  c Utiliser pour la session  Échap Retour  q Quitter")
        }
        _ => None,
    }
}

pub(super) fn load_preference(path: &Path) -> Option<Locale> {
    let saved = std::fs::read_to_string(path).ok()?;
    Locale::resolve(saved.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_translations_fall_back_per_message() {
        let partial = Language {
            code: "test",
            name: "Test",
            rtl: false,
            messages: &[("title_history", "Translated title")],
        };
        assert_eq!(message(&partial, "title_history"), "Translated title");
        assert_eq!(
            message(&partial, "title_overview"),
            Locale::default().text("title_overview")
        );
    }

    #[test]
    fn interpolation_keeps_user_values_verbatim() {
        let command = "cargo test -- {id} 试验";
        let result = Locale::default().format("before", &[("command", command), ("id", "12")]);
        assert!(result.contains("#12"));
        assert!(result.contains(command));
    }
}
