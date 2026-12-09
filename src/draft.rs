//! Composers with more than one line.
//!
//! A `Draft` is a text editor's content plus a copy of its text, so the rest of
//! the app can read it like a `String` (via `Deref`) and change it with the few
//! methods below. Enter either sends (Shift + Enter = new line) or makes a new
//! line (Ctrl + Enter = send), switched in the composer or in the settings.

use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use iced::keyboard::key::Named;
use iced::widget::text_editor::{self, Action, Binding, Edit, KeyPress, Motion, Status};
use iced::widget::{button, text, tooltip};
use iced::{Element, Length};

static ENTER_SENDS: AtomicBool = AtomicBool::new(true);

pub fn enter_sends() -> bool {
    ENTER_SENDS.load(Ordering::Relaxed)
}

pub fn set_enter_sends(on: bool) {
    ENTER_SENDS.store(on, Ordering::Relaxed);
}

#[derive(Default)]
pub struct Draft {
    text: String,
    content: text_editor::Content,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.text.fmt(f)
    }
}

impl Deref for Draft {
    type Target = String;
    fn deref(&self) -> &String {
        &self.text
    }
}

impl Draft {
    /// Applies what the user did in the editor.
    pub fn perform(&mut self, action: Action) {
        let edits = action.is_edit();
        self.content.perform(action);
        if edits {
            self.text = self.content.text();
        }
    }

    /// Replaces the whole text; the cursor goes to the end.
    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.content = text_editor::Content::with_text(&self.text);
        self.content.perform(Action::Move(Motion::DocumentEnd));
    }

    pub fn clear(&mut self) {
        self.set(String::new());
    }

    /// Adds text at the end.
    pub fn push_str(&mut self, more: &str) {
        self.content.perform(Action::Move(Motion::DocumentEnd));
        self.content.perform(Action::Edit(Edit::Paste(Arc::new(more.to_string()))));
        self.text = self.content.text();
    }

    pub fn push(&mut self, c: char) {
        self.push_str(c.encode_utf8(&mut [0; 4]));
    }
}

/// The editor of a composer. `on_action` = None: read-only (or sending).
pub fn editor<'a, M: Clone + 'a>(
    draft: &'a Draft,
    id: &'static str,
    placeholder: impl text::IntoFragment<'a>,
    on_action: Option<fn(Action) -> M>,
    on_send: M,
    padding: u16,
) -> Element<'a, M> {
    let mut e = iced::widget::TextEditor::new(&draft.content)
        .id(id)
        .placeholder(placeholder)
        .padding(padding)
        .height(Length::Shrink)
        .max_height(200)
        .wrapping(text::Wrapping::WordOrGlyph)
        .style(crate::style::editor);
    if let Some(f) = on_action {
        e = e.on_action(f).key_binding(move |kp: KeyPress| {
            if matches!(kp.status, Status::Focused { .. })
                && matches!(kp.key.as_ref(), iced::keyboard::Key::Named(Named::Enter))
            {
                let send = if enter_sends() { !kp.modifiers.shift() } else { kp.modifiers.command() };
                return Some(if send { Binding::Custom(on_send.clone()) } else { Binding::Enter });
            }
            Binding::from_key_press(kp)
        });
    }
    e.into()
}


/// The small switch beside a composer: what Enter does.
pub fn enter_switch<'a, M: Clone + 'a>(on_toggle: M) -> Element<'a, M> {
    let (glyph, tip) = if enter_sends() {
        ("↵", crate::tr("Enter sends · Shift + Enter = new line (click to switch)", "Enter sendet · Umschalt + Enter = neue Zeile (Klick wechselt)"))
    } else {
        ("¶", crate::tr("Enter = new line · Ctrl + Enter sends (click to switch)", "Enter = neue Zeile · Strg + Enter sendet (Klick wechselt)"))
    };
    tooltip(
        button(text(glyph).size(17).font(crate::style::MANROPE_BOLD)).padding([6, 9]).style(crate::style::ghost).on_press(on_toggle),
        container_tip(tip),
        tooltip::Position::Top,
    )
    .into()
}

fn container_tip<'a, M: 'a>(tip: &'static str) -> Element<'a, M> {
    iced::widget::container(text(tip).size(12)).padding([4, 8]).style(crate::style::card).into()
}
