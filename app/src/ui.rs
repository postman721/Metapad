// SPDX-License-Identifier: GPL-2.0-only
//! Presentation and controls. Keep the editor at the same child index
//! when panels open or close, so iced can retain its viewport and cursor.
//! Browser and print preview content is intentionally bounded per frame.
//!
//! The view borrows application state. Controls publish messages and the
//! update handler checks whether each command still applies. In particular,
//! text and PDF overwrite buttons must send distinct messages.
use super::*;
use iced::{
    Center, Element, Fill, Font,
    widget::{
        Column, Row, button, checkbox, column, container, horizontal_space, row, scrollable, text,
    },
};
use std::fmt::Write;

fn action(label: &str, msg: Msg) -> Element<'_, Msg> {
    button(text(label).size(14))
        .on_press(msg)
        .padding([6, 10])
        .style(button::secondary)
        .into()
}
fn primary(label: &str, msg: Msg) -> Element<'_, Msg> {
    button(text(label).size(14))
        .on_press(msg)
        .padding([6, 14])
        .into()
}
fn link(label: &str, msg: Msg) -> Element<'_, Msg> {
    button(text(label).size(14))
        .on_press(msg)
        .padding([6, 10])
        .style(button::text)
        .into()
}
fn panel(label: &str, p: Panel) -> Element<'_, Msg> {
    link(label, Msg::Panel(p))
}
/// Keep untruncated labels borrowed. Stop at the first excess scalar
/// even if an error message or file path is very long.
fn short(s: Cow<'_, str>, n: usize) -> Cow<'_, str> {
    if s.len() <= n {
        return s;
    }
    let mut chars = s.char_indices();
    if let Some((cut, _)) = chars.nth(n.saturating_sub(1)) {
        if chars.next().is_some() {
            return Cow::Owned(format!("{}…", &s[..cut]));
        }
    }
    s
}
impl App {
    fn drawer(&self) -> Element<'_, Msg> {
        use Panel::*;
        let close = panel("Close", None);
        let input = |hint: &'static str| {
            text_input(hint, &self.input)
                .id(field())
                .on_input(Msg::Input)
                .on_submit(Msg::Submit)
        };
        let cancel = action("Cancel", Msg::Panel(None));
        match self.panel {
            None => iced::widget::vertical_space().height(0).into(),
            File => row![
                link("New", Msg::Request(Intent::New)),
                panel("Open…", Open),
                panel("Recent", Recent),
                button(text("Reload").size(14))
                    .style(button::text)
                    .on_press_maybe(self.target.as_ref().map(|_| Msg::Reload)),
                link("Save", Msg::Save),
                panel("Save as…", SaveAs),
                panel("Save format", Format),
                panel("Print…", Print),
                link("Quit", Msg::Request(Intent::Quit)),
                close
            ]
            .align_y(Center)
            .wrap()
            .into(),
            Edit => row![
                button(text("Undo").size(14))
                    .on_press_maybe(self.doc.can_undo().then_some(Msg::Undo(false)))
                    .style(button::text),
                button(text("Redo").size(14))
                    .on_press_maybe(self.doc.can_redo().then_some(Msg::Undo(true)))
                    .style(button::text),
                link("Cut", Msg::Cut),
                link("Copy", Msg::Copy),
                link("Paste", Msg::Paste),
                link("Delete", Msg::Delete),
                link("Select all", Msg::SelectAll),
                panel("Find and replace", Find),
                panel("Go to line", Go),
                link("Count", Msg::Stats),
                link("Date and time", Msg::Date),
                panel("Undo limit", Limit),
                close
            ]
            .align_y(Center)
            .wrap()
            .into(),
            View => row![
                action("Appearance", Msg::Panel(Themes)),
                checkbox("Wrap", self.prefs.wrap)
                    .on_toggle(Msg::Wrap)
                    .size(17),
                checkbox("Line numbers", self.prefs.numbers)
                    .on_toggle(Msg::Numbers)
                    .size(17),
                iced::widget::pick_list(
                    ["Monospace", "Sans", "Serif"],
                    Some(self.prefs.font.as_str()),
                    |s| Msg::Font(s.into())
                )
                .text_size(14),
                action("−", Msg::Zoom(-1)),
                link("Reset", Msg::Zoom(0)),
                action("+", Msg::Zoom(1)),
                close
            ]
            .spacing(12)
            .align_y(Center)
            .wrap()
            .into(),
            Themes => {
                let mut options = Row::with_capacity(self.colors.len() + 1).spacing(6);
                let current = &self.color().id;
                for c in &self.colors {
                    let msg = Msg::Theme(c.id.clone());
                    options = options.push(if current == &c.id {
                        primary(&c.name, msg)
                    } else {
                        action(&c.name, msg)
                    });
                }
                scrollable(options.push(close).wrap()).height(95).into()
            }
            Format => row![
                text("Line endings").size(14),
                iced::widget::pick_list(
                    [Ending::Lf, Ending::CrLf, Ending::Cr],
                    Some(self.doc.format.ending),
                    Msg::Ending
                ),
                checkbox("UTF-8 BOM", self.doc.format.bom)
                    .on_toggle(Msg::Bom)
                    .size(17),
                close
            ]
            .align_y(Center)
            .spacing(15)
            .into(),
            About => column![
                row![
                    text(format!("Metapad {VERSION}")).size(20),
                    horizontal_space(),
                    close
                ]
                .align_y(Center),
                text("A UTF-8 editor built with Rust and iced 0.13.1   ·   GPL-2.0-only").size(14),
                text(concat!(
                    "Ctrl+O   Open      Ctrl+S   Save      Ctrl+Shift+S   Save as      ",
                    "Ctrl+R   Reload      Ctrl+P   Print"
                ))
                .size(14),
                text(concat!(
                    "Ctrl+Z   Undo      Ctrl+Y   Redo      Ctrl+F   Find      ",
                    "F3   Next      Ctrl+G   Go to line      F5   Timestamp"
                ))
                .size(14),
                text(concat!(
                    "Ctrl+Shift+C   Count      Ctrl + / −   Zoom      ",
                    "Esc   Close panel      Ctrl+Q   Quit"
                ))
                .size(14)
            ]
            .spacing(7)
            .into(),
            Recent => {
                let mut list = Column::with_capacity(self.prefs.recent.len()).spacing(4);
                for p in &self.prefs.recent {
                    list = list.push(
                        button(text(p.display().to_string()).size(14))
                            .style(button::text)
                            .on_press(Msg::Request(Intent::Open(p.clone()))),
                    );
                }
                column![
                    row![
                        text("Recent files"),
                        horizontal_space(),
                        link("Clear history", Msg::ClearRecent),
                        close
                    ]
                    .align_y(Center),
                    scrollable(list).height(150)
                ]
                .into()
            }
            Go | Limit => {
                let label = if self.panel == Go {
                    "Go to line"
                } else {
                    "Undo groups (0–1000)"
                };
                row![
                    text(label),
                    input("Number").width(150),
                    primary("Apply", Msg::Submit),
                    cancel
                ]
                .spacing(10)
                .align_y(Center)
                .into()
            }
            Find => column![
                row![
                    text_input("Find text", &self.query)
                        .id(field())
                        .on_input(Msg::Query)
                        .on_submit(Msg::Search(Search::Next)),
                    action("Previous", Msg::Search(Search::Previous)),
                    primary("Find next", Msg::Search(Search::Next)),
                    checkbox("Match case", self.case)
                        .size(16)
                        .text_size(14)
                        .on_toggle(Msg::Case),
                    close
                ]
                .spacing(9)
                .align_y(Center),
                row![
                    text_input("Replace with", &self.value)
                        .on_input(Msg::Value)
                        .on_submit(Msg::Search(Search::One)),
                    action("Replace", Msg::Search(Search::One)),
                    action("Replace all", Msg::Search(Search::All)),
                    link("Count matches", Msg::Search(Search::Count))
                ]
                .align_y(Center)
                .spacing(9)
            ]
            .spacing(7)
            .into(),
            Open | SaveAs | Pdf => {
                let dir = &self.browser.dir;
                let mut list = Column::with_capacity(self.browser.visible().len()).width(Fill);
                for (path, is_dir) in self.browser.visible() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let entry = format!("{}{}", if *is_dir { "▸  " } else { "    " }, name);
                    list = list.push(
                        button(text(entry).size(14))
                            .width(Fill)
                            .style(button::text)
                            .on_press(Msg::Browse(path.clone())),
                    );
                }
                let mut nav = row![
                    action("Home", Msg::Browse(settings::home())),
                    action("Up", Msg::Browse(dir.parent().unwrap_or(dir).into())),
                    text(short(dir.to_string_lossy(), 34)).size(14).width(Fill)
                ]
                .spacing(8)
                .align_y(Center);
                let page = self.browser.page;
                let pages = self.browser.pages();
                if pages > 1 {
                    nav = nav
                        .push(
                            button(text("Prev").size(14))
                                .on_press_maybe(page.checked_sub(1).map(Msg::Page)),
                        )
                        .push(text(format!("{}/{}", page + 1, pages)).size(14))
                        .push(
                            button(text("Next").size(14))
                                .on_press_maybe((page + 1 < pages).then_some(Msg::Page(page + 1))),
                        );
                }
                let label = match self.panel {
                    Open => "Open",
                    Pdf => "Save PDF",
                    _ => "Save as",
                };
                column![
                    nav,
                    scrollable(list)
                        .id(scrollable::Id::new("files"))
                        .height(158),
                    row![
                        input("File name or absolute path"),
                        primary(label, Msg::Submit),
                        cancel
                    ]
                    .align_y(Center)
                    .spacing(8)
                ]
                .spacing(8)
                .into()
            }
            Confirm => row![
                text("Save changes before continuing?"),
                horizontal_space(),
                primary("Save", Msg::Save),
                action("Discard", Msg::Discard),
                cancel
            ]
            .spacing(9)
            .align_y(Center)
            .into(),
            Overwrite | PdfOverwrite => {
                let Some(target) = self.overwrite.as_ref() else {
                    return row![text("No destination selected."), horizontal_space(), cancel]
                        .align_y(Center)
                        .into();
                };
                let path = target.path.display();
                let (prompt, warning, confirm) = if self.panel == PdfOverwrite {
                    (
                        format!("Replace {path} with a PDF?"),
                        "The original file will be replaced.",
                        primary("Replace PDF", Msg::ReplacePdf),
                    )
                } else {
                    let verb = if target.stamp.is_some() {
                        "Replace"
                    } else {
                        "Write"
                    };
                    let warning = if self.mixed {
                        "Mixed line endings will be normalized."
                    } else {
                        "This replaces the existing file."
                    };
                    (
                        format!("{verb} {path}?"),
                        warning,
                        primary("Save", Msg::Overwrite),
                    )
                };
                column![
                    text(prompt),
                    row![text(warning).size(14), horizontal_space(), confirm, cancel]
                        .align_y(Center)
                        .spacing(8)
                ]
                .spacing(8)
                .into()
            }
            Print => self.print_panel(),
        }
    }

    fn print_panel(&self) -> Element<'_, Msg> {
        let end = self.doc.now.text.len_chars().min(4096);
        let printers = self.printers.as_deref().and_then(|r| r.as_ref().ok());
        let queues = printers.map(|p| p.queues.as_slice()).unwrap_or_default();
        let selected = printers.and_then(|p| p.selected.as_ref());
        let status = match self.printers.as_deref() {
            None => "Default printer · Checking…".into(),
            Some(Err(e)) => format!("Default printer · {e}"),
            Some(Ok(p)) => format!(
                "Default printer · {}",
                p.default.as_deref().unwrap_or("None configured")
            ),
        };
        let picker = iced::widget::pick_list(queues, selected, Msg::SelectPrinter)
            .width(Fill)
            .text_size(14)
            .placeholder(if self.printers.is_none() {
                "Checking…"
            } else if queues.is_empty() {
                "No printers available"
            } else {
                "Choose a printer"
            });
        let submit = button(text("Print entire document").size(14))
            .padding([6, 12])
            .on_press_maybe(selected.map(|_| Msg::Print));
        column![
            row![
                text("Printer").size(14),
                picker,
                submit,
                action("Print to PDF…", Msg::Pdf),
                link("Cancel", Msg::Panel(Panel::None))
            ]
            .spacing(8)
            .align_y(Center),
            text(status).size(14),
            text("Text preview · first 4,096 characters").size(13),
            scrollable(
                text(self.doc.now.text.slice(..end).to_string())
                    .font(Font::MONOSPACE)
                    .width(Fill)
                    .shaping(iced::widget::text::Shaping::Advanced)
                    .size(14)
            )
            .height(125)
        ]
        .spacing(8)
        .into()
    }
    pub fn view(&self) -> Element<'_, Msg> {
        let c = self.color();
        let (line, col) = self.doc.location();
        let selection = self.doc.now.range().len();
        let top = if self.panel.blocking() {
            row![
                text(short(self.name(), 40)).size(15),
                horizontal_space(),
                text("Metapad").size(14).color(c.accent)
            ]
        } else {
            let tab = |label, p| {
                if self.panel == p {
                    action(label, Msg::Panel(Panel::None))
                } else {
                    panel(label, p)
                }
            };
            row![
                tab("File", Panel::File),
                tab("Edit", Panel::Edit),
                tab("View", Panel::View),
                tab("Help", Panel::About),
                horizontal_space(),
                text(short(self.name(), 22)).size(14),
                horizontal_space(),
                panel("Find", Panel::Find),
                primary("Save", Msg::Save)
            ]
        }
        .padding([7, 12])
        .align_y(Center)
        .spacing(3);
        // A single spacer keeps the editor at the same child index
        // without building hidden controls and a styled container.
        let drawer: Element<'_, Msg> = if self.panel == Panel::None {
            iced::widget::vertical_space().height(0).into()
        } else {
            container(self.drawer())
                .width(Fill)
                .padding([9, 15])
                .style(move |_| container::background(c.panel))
                .into()
        };
        let editor = Element::new(viewport::Editor {
            doc: &self.doc,
            prefs: &self.prefs,
            colors: c,
            python: self.python(),
            active: !self.panel.blocking() && self.panel != Panel::Find,
        });
        let (row, column) = (line + 1, col + 1);
        // A single buffer holds all cursor fields. Size both widget lists
        // once since iced builds a new view on every application update.
        let mut location = String::with_capacity(if selection == 0 { 32 } else { 56 });
        let _ = write!(location, "Ln {row}    Col {column}");
        if selection != 0 {
            let _ = write!(location, "    {selection} selected");
        }
        let mut footer = Row::with_capacity(if self.panel.blocking() { 2 } else { 5 })
            .push(text(location).size(13))
            .push(horizontal_space())
            .align_y(Center)
            .spacing(12);
        if !self.panel.blocking() {
            let fmt = match (self.doc.format.bom, self.mixed, self.doc.format.ending) {
                (false, true, _) => "UTF-8    Mixed",
                (true, true, _) => "UTF-8 BOM    Mixed",
                (false, false, Ending::Lf) => "UTF-8    LF",
                (true, false, Ending::Lf) => "UTF-8 BOM    LF",
                (false, false, Ending::CrLf) => "UTF-8    CRLF",
                (true, false, Ending::CrLf) => "UTF-8 BOM    CRLF",
                (false, false, Ending::Cr) => "UTF-8    CR",
                (true, false, Ending::Cr) => "UTF-8 BOM    CR",
            };
            footer = footer
                .push(
                    button(text(short(Cow::Borrowed(&c.name), 24)).size(13))
                        .style(button::text)
                        .on_press(Msg::Panel(Panel::Themes)),
                )
                .push(
                    button(text(fmt).size(13))
                        .style(button::text)
                        .on_press(Msg::Panel(Panel::Format)),
                )
                .push(text(&self.zoom_label).size(13));
        }
        let mut layout = Column::with_capacity(if self.note.is_empty() { 4 } else { 5 })
            .push(top)
            .push(drawer)
            .push(editor);
        if !self.note.is_empty() {
            layout = layout.push(
                container(
                    text(short(Cow::Borrowed(&self.note), 180))
                        .size(14)
                        .color(c.accent),
                )
                .padding([5, 16]),
            );
        }
        keys::route(
            self,
            layout
                .push(footer.padding([3, 16]))
                .width(Fill)
                .height(Fill),
        )
    }
}
impl std::fmt::Display for Ending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_labels_borrow_or_truncate_at_scalar_boundaries() {
        assert!(matches!(
            short(Cow::Borrowed("🌿å"), 2),
            Cow::Borrowed("🌿å")
        ));
        assert_eq!(short(Cow::Borrowed("🌿åx"), 2), "🌿…");
        assert_eq!(short(Cow::Owned("šírka".into()), 1), "…");
    }
}
