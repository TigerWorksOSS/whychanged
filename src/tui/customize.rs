use super::{Theme, l10n::Locale, move_cursor};
use crossterm::event::KeyCode;

#[derive(Clone, Copy, Default)]
pub(super) struct Draft {
    pub language: usize,
    pub theme: Theme,
}

impl Draft {
    pub fn locale(self) -> Locale {
        language_at(self.language).unwrap_or_else(Locale::system)
    }
}

pub(super) fn language_at(index: usize) -> Option<Locale> {
    index.checked_sub(1).and_then(|i| Locale::all().nth(i))
}

#[derive(Clone, Copy)]
pub(super) enum Field {
    Language,
    Theme,
}

pub(super) struct Picker {
    pub field: Field,
    pub cursor: usize,
}

impl Picker {
    pub fn new(field: Field, draft: Draft) -> Self {
        let cursor = match field {
            Field::Language => draft.language,
            Field::Theme => draft.theme.index(),
        };
        Self { field, cursor }
    }

    pub fn navigate(&mut self, key: KeyCode, height: usize) {
        let last = match self.field {
            Field::Language => Locale::all().len(),
            Field::Theme => Theme::ALL.len() - 1,
        };
        self.cursor = move_cursor(key, self.cursor, height.max(1)).min(last);
    }

    pub fn select(&self, draft: &mut Draft) {
        match self.field {
            Field::Language => draft.language = self.cursor,
            Field::Theme => draft.theme = Theme::ALL[self.cursor],
        }
    }
}

#[derive(Default)]
pub(super) struct Settings {
    pub draft: Draft,
    pub picker: Option<Picker>,
    pub cursor: usize,
    pub save_failed: bool,
}
