//! Questions that wait for an answer before something happens.

use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::look;
use crate::shell::Shell;
use crate::words::t;

type Yes = Box<dyn FnOnce(&mut Shell)>;
type Typed = Box<dyn FnOnce(&mut Shell, String)>;

enum Kind {
    Confirm(Option<Yes>),
    Type(String, Option<Typed>),
}

pub struct Question {
    text: String,
    button: String,
    danger: bool,
    kind: Kind,
}

/// The question stays while it fades out.
#[derive(Default)]
pub struct Asking {
    question: Option<Question>,
    pub open: bool,
}

impl Shell {
    /// Ask before something that is hard to take back.
    pub fn confirm(
        &mut self,
        text: impl Into<String>,
        button: &str,
        yes: impl FnOnce(&mut Self) + 'static,
    ) {
        self.put(
            text.into(),
            button,
            true,
            Kind::Confirm(Some(Box::new(yes))),
        );
    }

    /// Ask for one line. An empty answer counts as none.
    pub fn prompt(
        &mut self,
        text: impl Into<String>,
        value: impl Into<String>,
        button: &str,
        then: impl FnOnce(&mut Self, String) + 'static,
    ) {
        let kind = Kind::Type(value.into(), Some(Box::new(then)));
        self.put(text.into(), button, false, kind);
    }

    fn put(&mut self, text: String, button: &str, danger: bool, kind: Kind) {
        self.asking = Asking {
            question: Some(Question {
                text,
                button: button.into(),
                danger,
                kind,
            }),
            open: true,
        };
    }
}

pub fn show(ctx: &mut Context, shell: &mut Shell) {
    let mut asking = std::mem::take(&mut shell.asking);
    let Some(question) = &mut asking.question else {
        return;
    };
    let mut yes = false;
    let mut close = false;
    let was_open = asking.open;
    modal(ctx, Id::new("question"), &mut asking.open, 420.0, |ui| {
        ui.label(&question.text);
        if let Kind::Type(value, _) = &mut question.kind {
            let field = ui.add(TextEdit::new(value));
            ui.ctx.access_label(field.id, question.text.as_str());
            let once = Id::new("question asked");
            if !ui.ctx.get::<bool>(once) {
                ui.ctx.set(once, true);
                ui.ctx.set_focus(Some(field.id));
            }
            yes |= ui.ctx.input.key_once(Key::Enter);
        }
        ui.space(6.0);
        ui.horizontal_right(|ui| {
            close |= look::small_button(ui, t("cancel"));
            yes |= if question.danger {
                look::danger_button(ui, &question.button)
            } else {
                look::main_button(ui, &question.button)
            };
        });
    });
    if yes && was_open {
        asking.open = false;
        match &mut question.kind {
            Kind::Confirm(then) => {
                if let Some(then) = then.take() {
                    then(shell);
                }
            }
            Kind::Type(value, then) => {
                let value = value.trim().to_string();
                if let Some(then) = then.take().filter(|_| !value.is_empty()) {
                    then(shell, value);
                }
            }
        }
    } else if close {
        asking.open = false;
    }
    if !asking.open {
        ctx.set(Id::new("question asked"), false);
    }
    // The answer may have led to the next question.
    if shell.asking.question.is_none() {
        shell.asking = asking;
    }
}
