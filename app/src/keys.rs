// SPDX-License-Identifier: GPL-2.0-only
//! Route keyboard commands in the same iced event batch as widget messages.
//! A subscription runs later than a text input's on_input callbacks. Mixing
//! the two could lose the first letter or run Find Next on a stale query.
//!
//! The opening flag belongs to the event batch. The focus request lives on
//! App until layout transfers editing to the Find field. Keeping these
//! lifetimes separate lets a fast paste and Enter see the same query.
use super::{App, Msg, Panel, Search, field};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
    widget::{Operation, Tree, operation},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    event::Status,
    keyboard::{self, Key, key::Named},
    widget::Column,
};
use std::cell::Cell;
use unicode_segmentation::UnicodeSegmentation;

/// Select the prefilled query once, unless a key in the opening batch
/// has already replaced it. Relayout must not reset a live selection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Focus {
    Select,
    End,
}

struct Keyboard<'a> {
    content: Column<'a, Msg>,
    opening: bool,
    focus: Option<&'a Cell<Option<Focus>>>,
}

pub(super) fn route<'a>(app: &'a App, content: Column<'a, Msg>) -> Element<'a, Msg> {
    Element::new(Keyboard {
        content,
        opening: false,
        focus: (app.panel == Panel::Find).then_some(&app.find_focus),
    })
}

impl App {
    /// Ctrl+F and the next keys can be delivered before the drawer is
    /// constructed. Handle that prefix only. Once mounted, the actual
    /// text input owns editing, including cursor and clipboard commands.
    pub(super) fn opening_key(&mut self, k: &Key<&str>, text: Option<&str>) -> bool {
        let Some(focus) = self.find_focus.get() else {
            return false;
        };
        let replace = focus == Focus::Select;
        match k {
            Key::Named(Named::Enter) => {
                let _ = self.update(Msg::Search(Search::Next));
                return true;
            }
            Key::Named(Named::Backspace) => {
                let cut = if replace {
                    0
                } else {
                    self.query
                        .grapheme_indices(true)
                        .next_back()
                        .map_or(0, |(i, _)| i)
                };
                self.query.truncate(cut);
            }
            Key::Named(Named::Delete) if replace => self.query.clear(),
            _ => {
                let Some(text) = text.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                else {
                    return false;
                };
                if replace {
                    self.query.clear();
                }
                self.query.push_str(text);
            }
        }
        self.find_focus.set(Some(Focus::End));
        true
    }
}

// Forward the Column's own tree and layout, adding no extra widget layer
// or persistent text buffer. Keep overlays and operations transparent.
impl Widget<Msg, Theme, Renderer> for Keyboard<'_> {
    fn size(&self) -> Size<Length> {
        self.content.size()
    }
    fn children(&self) -> Vec<Tree> {
        self.content.children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.content.diff(tree);
    }
    fn layout(&self, tree: &mut Tree, r: &Renderer, limits: &layout::Limits) -> layout::Node {
        let node = self.content.layout(tree, r, limits);
        if let Some(focus) = self.focus.and_then(Cell::take) {
            let layout = Layout::new(&node);
            self.content.operate(
                tree,
                layout,
                r,
                &mut operation::focusable::focus(field().into()),
            );
            if focus == Focus::Select {
                self.content.operate(
                    tree,
                    layout,
                    r,
                    &mut operation::text_input::select_all(field().into()),
                );
            }
        }
        node
    }
    fn operate(&self, t: &mut Tree, l: Layout<'_>, r: &Renderer, op: &mut dyn Operation) {
        self.content.operate(t, l, r, op);
    }
    fn draw(
        &self,
        t: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        s: &renderer::Style,
        l: Layout<'_>,
        c: mouse::Cursor,
        b: &Rectangle,
    ) {
        self.content.draw(t, r, theme, s, l, c, b);
    }
    fn mouse_interaction(
        &self,
        t: &Tree,
        l: Layout<'_>,
        c: mouse::Cursor,
        b: &Rectangle,
        r: &Renderer,
    ) -> mouse::Interaction {
        self.content.mouse_interaction(t, l, c, b, r)
    }
    fn overlay<'b>(
        &'b mut self,
        t: &'b mut Tree,
        l: Layout<'_>,
        r: &Renderer,
        v: Vector,
    ) -> Option<overlay::Element<'b, Msg, Theme, Renderer>> {
        self.content.overlay(t, l, r, v)
    }
    fn on_event(
        &mut self,
        t: &mut Tree,
        e: Event,
        l: Layout<'_>,
        c: mouse::Cursor,
        r: &Renderer,
        clip: &mut dyn Clipboard,
        shell: &mut Shell<'_, Msg>,
        b: &Rectangle,
    ) -> Status {
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            text,
            ..
        }) = &e
        else {
            return self.content.on_event(t, e, l, c, r, clip, shell, b);
        };
        // Let focused inputs consume editing keys. Escape also closes the
        // drawer, and F3 remains a shortcut even inside a focused field.
        let (key, modifiers, text) = (key.clone(), *modifiers, text.clone());
        let status = self.content.on_event(t, e, l, c, r, clip, shell, b);
        if status == Status::Ignored
            || matches!(key, Key::Named(Named::Escape))
            || self.focus.is_some() && matches!(key, Key::Named(Named::F3))
        {
            // Before the first layout there is no text field to handle a
            // paste. Read at event time so the next Enter sees the query.
            match key.as_ref() {
                Key::Named(Named::Escape) => self.opening = false,
                Key::Character(k) if modifiers.control() && !modifiers.alt() => {
                    if k.eq_ignore_ascii_case("f") || k.eq_ignore_ascii_case("h") {
                        self.opening = true;
                    } else if self.opening && k.eq_ignore_ascii_case("v") {
                        if let Some(text) = clip.read(iced::advanced::clipboard::Kind::Standard) {
                            shell.publish(Msg::OpeningPaste(text));
                        }
                        return Status::Captured;
                    }
                }
                _ => {}
            }
            // Preserve composed input (including AltGr) independently of
            // the physical key. Only true Ctrl shortcuts need its name.
            shell.publish(match key {
                Key::Character(k) if modifiers.control() && !modifiers.alt() => {
                    Msg::Shortcut(k, modifiers)
                }
                Key::Named(k) => Msg::Key(Some(k), modifiers, text),
                _ => Msg::Key(None, modifiers, text),
            });
        }
        Status::Captured
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, Format, Prefs, settings};
    use iced::advanced::clipboard;
    use iced::keyboard::{
        Location, Modifiers,
        key::{NativeCode, Physical},
    };

    struct TestClipboard;
    impl Clipboard for TestClipboard {
        fn read(&self, _: clipboard::Kind) -> Option<String> {
            Some("h\ne".to_owned())
        }
        fn write(&mut self, _: clipboard::Kind, _: String) {}
    }
    // Exercise actual iced widgets. Split the exact same event stream at
    // different points, including a complete sequence between two layouts.
    fn batch(app: &mut App, tree: &mut Tree, renderer: &Renderer, keys: &[(&str, Modifiers)]) {
        let mut ui = app.view();
        tree.diff(&ui);
        let size = Size::new(1040., 740.);
        let node = ui
            .as_widget()
            .layout(tree, renderer, &layout::Limits::new(Size::ZERO, size));
        let mut messages = vec![];
        for &(value, modifiers) in keys {
            let key = match value {
                "F3" => Key::Named(Named::F3),
                "Escape" => Key::Named(Named::Escape),
                "Enter" => Key::Named(Named::Enter),
                "Backspace" => Key::Named(Named::Backspace),
                "Home" => Key::Named(Named::Home),
                _ => Key::Character(value.into()),
            };
            let text = if !modifiers.control() && matches!(key, Key::Character(_)) {
                Some(value.into())
            } else {
                None
            };
            let press = keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: Physical::Unidentified(NativeCode::Unidentified),
                location: Location::Standard,
                modifiers,
                text,
            };
            for event in [keyboard::Event::ModifiersChanged(modifiers), press] {
                ui.as_widget_mut().on_event(
                    tree,
                    Event::Keyboard(event),
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    renderer,
                    &mut TestClipboard,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
            }
        }
        drop(ui);
        for m in messages {
            let _ = app.update(m);
        }
    }

    #[test]
    fn rapid_find_preserves_keys_across_every_batch_boundary() {
        let ctrl = Modifiers::CTRL;
        let plain = Modifiers::empty();
        let keys = [
            ("Home", ctrl),
            ("f", ctrl),
            ("h", plain),
            ("e", plain),
            ("Enter", plain),
            ("Escape", plain),
            ("F3", plain),
            ("x", plain),
        ];
        let r = Renderer::new(iced::Font::default(), iced::Pixels(15.));
        let original = "xHelsinki — Καλημέρα 🌲\nRow 000 Helsinki";
        // Every possible grouping of the eight key presses.
        for mask in 0..128 {
            let mut app = App::new(Prefs::default(), settings::themes());
            app.doc = Document::new(original, Format::default(), 50);
            app.query = "previous".into();
            let mut tree = Tree::empty();
            let mut begin = 0;
            for end in 1..=keys.len() {
                if end == keys.len() || mask & (1 << (end - 1)) != 0 {
                    batch(&mut app, &mut tree, &r, &keys[begin..end]);
                    begin = end;
                }
            }
            assert_eq!(app.query, "he", "mask {mask}");
            assert_eq!(
                app.doc.now.text, "xHelsinki — Καλημέρα 🌲\nRow 000 xlsinki",
                "mask {mask}"
            );
            app.doc.step(false);
            assert_eq!(app.doc.now.text, original);
        }
    }

    #[test]
    fn early_clipboard_shortcuts_only_edit_the_query() {
        let ctrl = Modifiers::CTRL;
        let mut app = App::new(Prefs::default(), settings::themes());
        app.doc = Document::new("old Helsinki", Format::default(), 10);
        app.doc.select(0..3);
        let r = Renderer::new(iced::Font::default(), iced::Pixels(15.));
        batch(
            &mut app,
            &mut Tree::empty(),
            &r,
            &[
                ("f", ctrl),
                ("x", ctrl),
                ("v", ctrl),
                ("Enter", Modifiers::empty()),
            ],
        );
        assert_eq!(app.query, "he");
        assert_eq!(app.doc.now.range(), 4..6);
        assert_eq!(app.doc.now.text, "old Helsinki");
        assert!(!app.doc.modified());
    }
    #[test]
    fn find_prefill_handles_unicode_backspace_and_f3_in_the_field() {
        let ctrl = Modifiers::CTRL;
        let plain = Modifiers::empty();
        let mut app = App::new(Prefs::default(), settings::themes());
        app.doc = Document::new("old Äλ äλ", Format::default(), 10);
        app.doc.select(0..3);
        let r = Renderer::new(iced::Font::default(), iced::Pixels(15.));
        let mut tree = Tree::empty();
        batch(
            &mut app,
            &mut tree,
            &r,
            &[
                ("f", ctrl),
                ("a\u{301}", plain),
                ("Backspace", plain),
                ("Ä", plain),
            ],
        );
        batch(&mut app, &mut tree, &r, &[("λ", plain), ("Enter", plain)]);
        assert_eq!(app.query, "Äλ");
        assert_eq!(app.doc.now.range(), 4..6);
        batch(&mut app, &mut tree, &r, &[("F3", plain)]);
        assert_eq!(app.doc.now.range(), 7..9);
        batch(&mut app, &mut tree, &r, &[("F3", Modifiers::SHIFT)]);
        assert_eq!(app.doc.now.range(), 4..6);
        assert!(!app.doc.modified());
    }
}
