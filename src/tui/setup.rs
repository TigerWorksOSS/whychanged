use super::{App, BetaAction, Draft, Field, Picker, beta_key};
use crossterm::event::KeyCode;

pub(super) enum Step {
    Welcome,
    Pick(Picker),
    Confirm,
}

pub(super) struct Setup {
    pub step: Step,
    pub draft: Draft,
    pub continue_selected: bool,
    pub disclosure_scroll: u16,
    pub save_failed: bool,
    pub picker_height: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Wait,
    Exit,
    Done,
}

impl Setup {
    pub fn new(draft: Draft) -> Self {
        Self {
            step: Step::Welcome,
            draft,
            continue_selected: false,
            disclosure_scroll: 0,
            save_failed: false,
            picker_height: 1,
        }
    }

    pub fn key(&mut self, key: KeyCode, usable: bool, app: &mut App) -> Action {
        use KeyCode::*;
        if key == Char('q') {
            return Action::Exit;
        }
        if let Step::Welcome = self.step {
            match key {
                PageUp => self.disclosure_scroll = self.disclosure_scroll.saturating_sub(1),
                PageDown => self.disclosure_scroll = self.disclosure_scroll.saturating_add(1),
                _ => {}
            }
            return match beta_key(key, usable, &mut self.continue_selected) {
                BetaAction::Exit => Action::Exit,
                BetaAction::Accept => {
                    self.step = Step::Pick(Picker::new(Field::Language, self.draft));
                    Action::Wait
                }
                BetaAction::Wait => Action::Wait,
            };
        }
        match (&mut self.step, key) {
            (Step::Pick(picker), Esc) => match picker.field {
                Field::Language => {
                    self.continue_selected = false;
                    self.step = Step::Welcome;
                }
                Field::Theme => self.step = Step::Pick(Picker::new(Field::Language, self.draft)),
            },
            (Step::Confirm, Esc) => self.step = Step::Pick(Picker::new(Field::Theme, self.draft)),
            (Step::Pick(picker), Enter | Char('s')) if usable => {
                if key == Enter {
                    picker.select(&mut self.draft);
                }
                self.step = match picker.field {
                    Field::Language => Step::Pick(Picker::new(Field::Theme, self.draft)),
                    Field::Theme => Step::Confirm,
                };
            }
            (Step::Pick(picker), _) if usable => picker.navigate(key, self.picker_height),
            (Step::Confirm, Enter) if usable => {
                if app.persist_customization(self.draft, true, true).is_ok() {
                    app.apply_customization(self.draft);
                    return Action::Done;
                }
                self.save_failed = true;
            }
            (Step::Confirm, Char('c')) if usable && self.save_failed => {
                app.apply_customization(self.draft);
                return Action::Done;
            }
            _ => {}
        }
        Action::Wait
    }
}
