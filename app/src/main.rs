// SPDX-License-Identifier: GPL-2.0-only
//! Entry point and application state machine.
//!
//! The iced view emits messages. Only update and its helpers may change a
//! document or advance a pending file operation. Keep the document and
//! target together on failed loads. Delayed clipboard results carry the
//! original navigation token so they cannot edit a newly opened file.
//! A single event batch can contain messages from a drawer that has
//! since closed. Check modal actions against the panel at dispatch time.
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
mod document;
mod files;
mod keys;
mod pdf;
mod printing;
mod runtime;
mod settings;
mod ui;
mod viewport;
use document::{Document, Ending, Format, Search};
use files::Target;
use iced::{
    Event, Size, Subscription, Task,
    keyboard::{self, Key, key::Named},
    widget::text_input,
    window,
};
use printing::{Destination, Printers};
use settings::{Colors, Prefs};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

const VERSION: &str = env!("CARGO_PKG_VERSION");
#[derive(Clone, Debug)]
enum Intent {
    New,
    Open(PathBuf),
    Quit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    None,
    File,
    Edit,
    View,
    About,
    Recent,
    Open,
    SaveAs,
    Pdf,
    PdfOverwrite,
    Confirm,
    Overwrite,
    Find,
    Go,
    Limit,
    Format,
    Themes,
    Print,
}
impl Panel {
    fn blocking(self) -> bool {
        matches!(
            self,
            Self::Confirm
                | Self::Overwrite
                | Self::SaveAs
                | Self::Pdf
                | Self::PdfOverwrite
                | Self::Open
                | Self::Go
                | Self::Limit
                | Self::Print
        )
    }
}
#[derive(Clone, Debug)]
enum Msg {
    // Ctrl shortcuts use the logical key, ordinary typing uses the
    // composed text. Storing both strings would enlarge every iced button.
    Shortcut(iced_graphics::core::SmolStr, keyboard::Modifiers),
    Key(
        Option<Named>,
        keyboard::Modifiers,
        Option<iced_graphics::core::SmolStr>,
    ),
    Move(usize, bool, u8),
    Panel(Panel),
    Request(Intent),
    Discard,
    Save,
    Reload,
    Overwrite,
    Browse(PathBuf),
    Input(String),
    Submit,
    ClearRecent,
    Undo(bool),
    Cut,
    Copy,
    Paste,
    Pasted(Option<String>, u64),
    SelectAll,
    Delete,
    Date,
    Stats,
    Query(String),
    OpeningPaste(String),
    Value(String),
    Case(bool),
    Search(Search),
    Zoom(i16),
    Wrap(bool),
    Numbers(bool),
    Font(String),
    Theme(String),
    Refresh,
    Page(usize),
    Ending(Ending),
    Bom(bool),
    Print,
    Pdf,
    ReplacePdf,
    Printers(u64, Box<Result<Printers, String>>),
    SelectPrinter(String),
    Printed(Result<String, String>),
}
#[derive(Default)]
struct Browser {
    page: usize,
    dir: PathBuf,
    entries: Vec<(PathBuf, bool)>,
}
impl Browser {
    // Limit button and path allocations even when the directory is large.
    const PAGE: usize = 32;
    fn pages(&self) -> usize {
        self.entries.len().div_ceil(Self::PAGE).max(1)
    }
    fn visible(&self) -> &[(PathBuf, bool)] {
        let first = self.page * Self::PAGE;
        &self.entries[first..(first + Self::PAGE).min(self.entries.len())]
    }
    fn reset_scroll() -> Task<Msg> {
        use iced::widget::scrollable;
        scrollable::snap_to(
            scrollable::Id::new("files"),
            scrollable::RelativeOffset::START,
        )
    }
}
struct App {
    prefs: Prefs,
    zoom_label: String,
    colors: Vec<Colors>,
    doc: Document,
    target: Option<Target>,
    mixed: bool,
    panel: Panel,
    pending: Option<Intent>,
    overwrite: Option<Target>,
    browser: Browser,
    input: String,
    query: String,
    find_focus: std::cell::Cell<Option<keys::Focus>>,
    value: String,
    case: bool,
    note: String,
    printer_request: u64,
    printers: Option<Box<Result<Printers, String>>>,
    printing: bool,
}
fn field() -> text_input::Id {
    text_input::Id::new("primary")
}
impl App {
    fn new(prefs: Prefs, colors: Vec<Colors>) -> Self {
        Self {
            doc: Document::new("", Format::default(), prefs.limit),
            zoom_label: format!("{} px", prefs.zoom),
            prefs,
            colors,
            target: None,
            mixed: false,
            panel: Panel::None,
            pending: None,
            overwrite: None,
            browser: Browser::default(),
            input: String::new(),
            query: String::new(),
            find_focus: Default::default(),
            value: String::new(),
            case: false,
            note: String::new(),
            printer_request: 0,
            printers: None,
            printing: false,
        }
    }
    fn color(&self) -> &Colors {
        self.colors
            .iter()
            .find(|c| c.id == self.prefs.theme)
            .unwrap_or(&self.colors[0])
    }
    fn python(&self) -> bool {
        self.doc.now.text.len_bytes() <= 1_048_576
            && self
                .target
                .as_ref()
                .and_then(|t| t.path.extension())
                .is_some_and(|ext| ext == "py" || ext == "pyw")
    }
    fn base_name(&self) -> Cow<'_, str> {
        self.target
            .as_ref()
            .and_then(|t| t.path.file_name())
            .map(|n| n.to_string_lossy())
            .unwrap_or("Untitled".into())
    }
    fn name(&self) -> Cow<'_, str> {
        let name = self.base_name();
        if self.doc.modified() {
            Cow::Owned(format!("• {name}"))
        } else {
            name
        }
    }
    fn title(&self) -> String {
        let name = self.base_name();
        let prefix = if self.doc.modified() { "• " } else { "" };
        let suffix = " — Metapad";
        let mut title = String::with_capacity(prefix.len() + name.len() + suffix.len());
        title.push_str(prefix);
        title.push_str(&name);
        title.push_str(suffix);
        title
    }
    fn zoom(&mut self, i: i16) {
        self.prefs.zoom = if i == 0 {
            16
        } else {
            self.prefs.zoom.saturating_add_signed(i).clamp(10, 48)
        };
        self.zoom_label = format!("{} px", self.prefs.zoom);
    }
    fn persist(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.note = format!("Cannot save preferences · {e}")
        }
    }
    fn subscription(&self) -> Subscription<Msg> {
        let events = iced::event::listen_with(|e, _, _| match e {
            Event::Window(window::Event::CloseRequested) => Some(Msg::Request(Intent::Quit)),
            _ => None,
        });
        if self.color().id == "desktop" {
            Subscription::batch([events, Subscription::run(runtime::palette_events)])
        } else {
            events
        }
    }
    /// Called only after the current document is clean or discard was
    /// confirmed. Decode into a separate rope before replacing the old one.
    fn load_intent(&mut self, intent: Intent) -> Task<Msg> {
        self.pending = None;
        self.panel = Panel::None;
        self.browser = Browser::default();
        let reveal = self.doc.reveal.wrapping_add(1);
        match intent {
            Intent::Quit => return iced::exit(),
            Intent::New => {
                self.doc = Document::new("", Format::default(), self.prefs.limit);
                self.target = None;
                self.mixed = false;
            }
            Intent::Open(path) => match files::load(&path) {
                Ok(f) => {
                    self.doc = Document::from_rope(f.text, f.format, self.prefs.limit);
                    self.mixed = f.mixed;
                    self.prefs.remember(&f.target.path);
                    self.target = Some(f.target);
                    self.persist();
                }
                Err(e) => {
                    self.note = format!("Could not open {} · {e}", path.display());
                    return Task::none();
                }
            },
        }
        self.doc.reveal = reveal;
        Task::none()
    }
    /// A pending request (New, Open, Quit) survives Save As and overwrite
    /// confirmation. Only an atomic save may resume it. Errors cancel it.
    fn save_to(&mut self, target: Target, confirmed: bool) -> Task<Msg> {
        if !confirmed
            && (self.mixed
                || target.stamp.is_some()
                    && self.target.as_ref().is_none_or(|t| t.path != target.path))
        {
            self.overwrite = Some(target);
            self.panel = Panel::Overwrite;
            return Task::none();
        }
        match files::save(&self.doc, &target) {
            Ok(saved) => {
                self.browser = Browser::default();
                self.doc.mark_saved();
                self.mixed = false;
                self.note = "Saved".into();
                self.panel = Panel::None;
                self.prefs.remember(&saved.path);
                self.target = Some(saved);
                self.persist();
                if let Some(intent) = self.pending.take() {
                    return self.load_intent(intent);
                }
            }
            Err(e) => {
                self.browser = Browser::default();
                self.note = format!("Save failed · {e}");
                self.panel = Panel::None;
                self.pending = None;
            }
        }
        Task::none()
    }
    fn browse(&mut self, path: &Path) {
        match path.read_dir() {
            Ok(entries) => {
                let mut entries: Vec<_> = entries
                    .flatten()
                    .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                    .take(2001)
                    .map(|e| {
                        let path = e.path();
                        let dir = e.file_type().map_or_else(
                            |_| path.is_dir(),
                            |t| t.is_dir() || (t.is_symlink() && path.is_dir()),
                        );
                        (path, dir)
                    })
                    .collect();
                if entries.len() > 2000 {
                    self.note = "Showing 2,000 entries. Type a path to access other files.".into();
                    entries.truncate(2000)
                }
                entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                self.browser = Browser {
                    dir: path.into(),
                    entries,
                    page: 0,
                };
            }
            Err(e) => self.note = e.to_string(),
        }
    }
    fn show(&mut self, p: Panel) -> Task<Msg> {
        if p == Panel::None {
            self.pending = None;
            self.overwrite = None;
            self.browser = Browser::default();
        }
        if matches!(p, Panel::Print | Panel::Pdf) && self.printing {
            self.note = "Please wait for the current print job to finish.".into();
            return Task::none();
        }
        // Release discovery results as soon as the print panel closes.
        self.printers = None;
        self.panel = p;
        match p {
            Panel::Print => {
                self.printer_request = self.printer_request.wrapping_add(1);
                let id = self.printer_request;
                return Task::perform(printing::discover(), move |r| {
                    Msg::Printers(id, Box::new(r))
                });
            }
            Panel::Open | Panel::SaveAs | Panel::Pdf => {
                let dir = self
                    .target
                    .as_ref()
                    .and_then(|t| t.path.parent())
                    .map(PathBuf::from)
                    .unwrap_or_else(settings::home);
                self.browser.dir = dir.clone();
                self.browse(&dir);
                self.input = if p == Panel::Open {
                    String::new()
                } else if p == Panel::Pdf {
                    let stem = self
                        .target
                        .as_ref()
                        .and_then(|t| t.path.file_stem()?.to_str())
                        .unwrap_or("Untitled");
                    format!("{stem}.pdf")
                } else {
                    self.target
                        .as_ref()
                        .and_then(|t| t.path.file_name()?.to_str())
                        .unwrap_or("Untitled.txt")
                        .into()
                };
            }
            Panel::Find => {
                self.find_focus.set(Some(keys::Focus::Select));
                if (1..=512).contains(&self.doc.now.range().len()) {
                    let s = self.doc.now.selected();
                    if !s.contains('\n') {
                        self.query = s
                    }
                }
                return Task::none();
            }
            Panel::Go => self.input = String::new(),
            Panel::Limit => self.input = self.doc.limit.to_string(),
            Panel::Themes => {
                let mut themes = settings::themes();
                themes[0] = settings::live(Some(&self.colors[0]));
                self.colors = themes;
                return Task::none();
            }
            _ => return Task::none(),
        }
        Task::batch([text_input::focus(field()), text_input::select_all(field())])
    }
    fn start_print(&mut self, destination: Destination) -> Task<Msg> {
        if self.printing {
            return Task::none();
        }
        self.printing = true;
        self.note = match &destination {
            Destination::Pdf(_) => "Creating PDF…".into(),
            Destination::Printer(name) => format!("Sending to {name}…"),
        };
        let _ = self.show(Panel::None);
        Task::perform(
            printing::send(self.doc.now.text.clone(), destination),
            Msg::Printed,
        )
    }

    /// The PDF is a copy. Never route its overwrite prompt through save_to,
    /// which would change the current document's identity and undo history.
    fn export_pdf(&mut self, mut path: PathBuf) -> Task<Msg> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            path.as_mut_os_string().push(".pdf");
        }
        match files::destination(&path) {
            Err(e) => self.note = e,
            Ok(t)
                if self
                    .target
                    .as_ref()
                    .is_some_and(|source| source.path == t.path) =>
            {
                self.note = "Choose a PDF name different from the open document.".into()
            }
            Ok(t) if t.stamp.is_some() => {
                self.overwrite = Some(t);
                self.panel = Panel::PdfOverwrite;
            }
            Ok(t) => return self.start_print(Destination::Pdf(t)),
        }
        Task::none()
    }
    fn submit(&mut self) -> Task<Msg> {
        match self.panel {
            Panel::Go => match self.input.parse::<usize>() {
                Ok(n) if (1..=self.doc.now.text.len_lines()).contains(&n) => {
                    self.doc
                        .move_to(self.doc.now.text.line_to_char(n - 1), false);
                    self.panel = Panel::None
                }
                _ => self.note = "Enter a valid line number.".into(),
            },
            Panel::Limit => match self.input.parse::<usize>() {
                Ok(n) if n <= 1000 => {
                    self.doc.trim(n);
                    self.prefs.limit = n;
                    self.persist();
                    self.panel = Panel::None;
                }
                _ => self.note = "Choose a limit from 0 to 1,000.".into(),
            },
            Panel::Open | Panel::SaveAs | Panel::Pdf => {
                if self.panel == Panel::Pdf && self.input.trim().is_empty() {
                    self.note = "Enter a PDF filename.".into();
                    return Task::none();
                }
                let path = self.browser.dir.join(&self.input);
                if path.is_dir() {
                    self.browse(&path);
                    self.input.clear();
                    return Browser::reset_scroll();
                } else if self.panel == Panel::Open {
                    return self.update(Msg::Request(Intent::Open(path)));
                } else if self.panel == Panel::Pdf {
                    return self.export_pdf(path);
                } else {
                    match files::destination(&path) {
                        Ok(mut dest) => {
                            // Never refresh the expected stamp when saving over our own document.
                            if let Some(current) =
                                self.target.as_ref().filter(|t| t.path == dest.path)
                            {
                                dest = current.clone()
                            }
                            return self.save_to(dest, false);
                        }
                        Err(e) => self.note = e,
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }
    fn report(&mut self, r: document::Result<()>) {
        if let Err(e) = r {
            self.note = e
        }
    }
    fn key(
        &mut self,
        key: Key,
        m: keyboard::Modifiers,
        text: Option<iced_graphics::core::SmolStr>,
    ) -> Task<Msg> {
        let ctrl = m.control() && !m.alt();
        let shift = m.shift();
        let k = key.as_ref();
        if k == Key::Named(Named::Escape) {
            return self.show(Panel::None);
        }
        if self.panel == Panel::Print {
            match k {
                Key::Named(Named::ArrowDown | Named::ArrowUp) => {
                    if let Some(Ok(printers)) = self.printers.as_deref_mut() {
                        printers.step(k == Key::Named(Named::ArrowDown));
                    }
                }
                Key::Named(Named::Enter) => return self.update(Msg::Print),
                Key::Character(c) if ctrl && shift && c.eq_ignore_ascii_case("p") => {
                    return self.update(Msg::Pdf);
                }
                _ => {}
            }
            return Task::none();
        }
        if self.panel.blocking() {
            return Task::none();
        }
        if ctrl {
            if let Key::Character(key) = k {
                let shortcut = key.to_ascii_lowercase();
                if self.panel == Panel::Find && self.find_focus.get().is_some() {
                    // The field has not received its first layout yet. Never
                    // let editing commands fall through to the document.
                    match shortcut.as_str() {
                        "a" => {
                            self.find_focus.set(Some(keys::Focus::Select));
                            return Task::none();
                        }
                        "c" | "x"
                            if !shift
                                && self.find_focus.get() == Some(keys::Focus::Select)
                                && !self.query.is_empty() =>
                        {
                            let text = if shortcut == "x" {
                                self.find_focus.set(Some(keys::Focus::End));
                                std::mem::take(&mut self.query)
                            } else {
                                self.query.clone()
                            };
                            return iced::clipboard::write(text);
                        }
                        "c" | "x" | "v" | "z" | "y" => return Task::none(),
                        _ => {}
                    }
                }
                return self.update(match shortcut.as_str() {
                    "n" => Msg::Request(Intent::New),
                    "o" => Msg::Panel(Panel::Open),
                    "r" => Msg::Reload,
                    "s" if shift => Msg::Panel(Panel::SaveAs),
                    "s" => Msg::Save,
                    "q" => Msg::Request(Intent::Quit),
                    "p" if shift => Msg::Panel(Panel::Pdf),
                    "p" => Msg::Panel(Panel::Print),
                    "z" => Msg::Undo(shift),
                    "y" => Msg::Undo(true),
                    "c" if shift => Msg::Stats,
                    "c" => Msg::Copy,
                    "x" => Msg::Cut,
                    "v" => Msg::Paste,
                    "a" => Msg::SelectAll,
                    "f" | "h" => Msg::Panel(Panel::Find),
                    "g" => Msg::Panel(Panel::Go),
                    "+" | "=" => Msg::Zoom(1),
                    "-" => Msg::Zoom(-1),
                    "0" => Msg::Zoom(0),
                    _ => return Task::none(),
                });
            }
        }
        if k == Key::Named(Named::F3) {
            return self.update(Msg::Search(if shift {
                Search::Previous
            } else {
                Search::Next
            }));
        }
        if self.panel == Panel::Find
            && !ctrl
            && (!m.alt() || m.control())
            && self.opening_key(&k, text.as_deref())
        {
            return Task::none();
        }
        if self.panel == Panel::Find || m.alt() && !m.control() {
            return Task::none();
        }
        self.panel = Panel::None;
        use Named::*;
        let now = &self.doc.now;

        match k {
            Key::Named(ArrowLeft | ArrowRight) => {
                let right = k == Key::Named(ArrowRight);
                let to = if !shift && !now.range().is_empty() {
                    if right {
                        now.range().end
                    } else {
                        now.range().start
                    }
                } else {
                    now.adjacent(right, ctrl)
                };
                self.doc.move_to(to, shift)
            }
            Key::Named(Home) => self.doc.move_to(
                if ctrl {
                    0
                } else {
                    now.text.line_to_char(self.doc.cursor_line())
                },
                shift,
            ),
            Key::Named(End) => self.doc.move_to(
                if ctrl {
                    now.text.len_chars()
                } else {
                    now.line_end(self.doc.cursor_line())
                },
                shift,
            ),
            Key::Named(ArrowUp | ArrowDown | PageUp | PageDown) => {
                let (n, c) = self.doc.location();
                let by = if matches!(k, Key::Named(PageUp | PageDown)) {
                    20
                } else {
                    1
                };
                let line = if matches!(k, Key::Named(ArrowUp | PageUp)) {
                    n.saturating_sub(by)
                } else {
                    (n + by).min(now.text.len_lines() - 1)
                };
                self.doc.move_to(
                    (now.text.line_to_char(line) + c).min(now.line_end(line)),
                    shift,
                )
            }
            Key::Named(F5) => return self.update(Msg::Date),
            Key::Named(Backspace | Delete) => {
                let r = self.doc.delete(k == Key::Named(Delete), ctrl);
                self.report(r);
            }
            _ if !ctrl => {
                let value = match k {
                    Key::Named(Enter) => "\n",
                    Key::Named(Tab) => "\t",
                    _ => match text.as_deref() {
                        Some(s) if !s.chars().any(char::is_control) => s,
                        _ => return Task::none(),
                    },
                };
                let result = self.doc.insert(value, value != "\n" && value != "\t");
                self.report(result)
            }
            _ => {}
        }
        Task::none()
    }
    fn change_view(&mut self, change: impl FnOnce(&mut Self)) {
        change(self);
        self.doc.reveal = self.doc.reveal.wrapping_add(1);
        self.persist();
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        // A queued edit must not dismiss a confirmation while leaving its
        // pending New, Open or Quit armed for an unrelated future save.
        if self.panel.blocking()
            && matches!(
                msg,
                Msg::Undo(_)
                    | Msg::Cut
                    | Msg::Copy
                    | Msg::Paste
                    | Msg::SelectAll
                    | Msg::Delete
                    | Msg::Date
                    | Msg::Stats
                    | Msg::Search(_)
            )
        {
            return Task::none();
        }
        if !matches!(msg, Msg::Refresh | Msg::Printers(..)) {
            self.note.clear();
        }
        match msg {
            Msg::Shortcut(k, m) => return self.key(Key::Character(k), m, None),
            Msg::Key(k, m, text) => {
                return self.key(k.map_or(Key::Unidentified, Key::Named), m, text);
            }
            // Right-clicking the editor must not dismiss a modal prompt
            // and leave a latent Quit or New to fire on the next save.
            Msg::Panel(p) if self.panel.blocking() && p != Panel::None => {}
            Msg::Panel(p) => return self.show(p),
            Msg::Page(page) if matches!(self.panel, Panel::Open | Panel::SaveAs | Panel::Pdf) => {
                self.browser.page = page.min(self.browser.pages() - 1);
                return Browser::reset_scroll();
            }
            Msg::Page(_) => {}
            Msg::Request(Intent::Quit) if self.printing => {
                self.note = "Wait for printing to finish before closing Metapad.".into();
            }
            Msg::Request(i) => {
                if self.doc.modified() {
                    self.pending = Some(i);
                    return self.show(Panel::Confirm);
                }
                return self.load_intent(i);
            }
            Msg::Discard if self.panel != Panel::Confirm => {}
            Msg::Discard => {
                if let Some(intent) = self.pending.take() {
                    return self.load_intent(intent);
                }
            }
            Msg::Save if self.panel.blocking() && self.panel != Panel::Confirm => {}
            Msg::Save => {
                if let Some(t) = self.target.clone() {
                    return self.save_to(t, false);
                }
                return self.show(Panel::SaveAs);
            }
            Msg::Overwrite if self.panel != Panel::Overwrite => {}
            Msg::Overwrite => {
                if let Some(target) = self.overwrite.take() {
                    return self.save_to(target, true);
                }
            }
            Msg::Reload => {
                if let Some(t) = &self.target {
                    return self.update(Msg::Request(Intent::Open(t.path.clone())));
                }
            }
            Msg::Browse(p) => {
                if p.is_dir() {
                    self.browse(&p);
                    if self.panel == Panel::Open {
                        self.input.clear()
                    }
                    return Browser::reset_scroll();
                } else if self.panel == Panel::Open {
                    return self.update(Msg::Request(Intent::Open(p)));
                } else if let Some(s) = p.file_name().and_then(|n| n.to_str()) {
                    self.input = s.into()
                } else {
                    self.note = "Choose a UTF-8 filename.".into();
                }
            }
            Msg::Submit => return self.submit(),
            Msg::Input(s) => self.input = s,
            Msg::ClearRecent => {
                self.prefs.recent.clear();
                self.persist();
            }
            Msg::Undo(redo) => {
                self.doc.step(redo);
                self.panel = Panel::None
            }
            Msg::Move(pos, extend, clicks) => {
                if self.panel.blocking() {
                    return Task::none();
                }
                self.panel = Panel::None;
                self.doc.move_to(pos, extend);
                if clicks == 2 {
                    self.doc.select_word();
                }
                if clicks == 3 {
                    let n = self.doc.cursor_line();
                    self.doc
                        .select(self.doc.now.text.line_to_char(n)..self.doc.now.line_end(n));
                }
            }
            Msg::Copy | Msg::Cut => {
                self.panel = Panel::None;
                let s = self.doc.now.selected();
                if !s.is_empty() {
                    if matches!(msg, Msg::Cut) {
                        let result = self.doc.insert("", false);
                        self.report(result);
                    }
                    return iced::clipboard::write(s);
                }
            }
            Msg::Paste => {
                self.panel = Panel::None;
                let id = self.doc.reveal;
                return iced::clipboard::read().map(move |s| Msg::Pasted(s, id));
            }
            Msg::Pasted(Some(s), id)
                if id == self.doc.reveal && !s.is_empty() && self.panel == Panel::None =>
            {
                let result = self.doc.paste(s);
                self.report(result);
            }
            Msg::Pasted(..) => {}
            Msg::Delete => {
                let result = self.doc.delete(true, false);
                self.report(result);
                self.panel = Panel::None;
            }
            Msg::Date => {
                let result = self.doc.insert(
                    &chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                    false,
                );
                self.report(result);
                self.panel = Panel::None;
            }
            Msg::SelectAll => {
                self.doc.select(0..self.doc.now.text.len_chars());
                self.panel = Panel::None;
            }
            Msg::Stats => {
                self.note = self.doc.stats();
                self.panel = Panel::None;
            }
            Msg::OpeningPaste(mut text) => {
                if self.panel == Panel::Find {
                    text.retain(|c| !c.is_control());
                    self.opening_key(&Key::Character("v"), Some(&text));
                }
            }
            Msg::Query(s) => self.query = s,
            Msg::Value(s) => self.value = s,
            Msg::Case(v) => self.case = v,
            Msg::Search(op) => {
                if self.query.is_empty() {
                    return self.show(Panel::Find);
                }
                self.note = self
                    .doc
                    .search(&self.query, &self.value, self.case, op)
                    .unwrap_or_else(|e| e)
            }
            Msg::Refresh => self.colors[0] = settings::live(Some(&self.colors[0])),
            Msg::Ending(e) => self.doc.format.ending = e,
            Msg::Bom(v) => self.doc.format.bom = v,
            Msg::Printers(id, result) => {
                if self.panel == Panel::Print && self.printer_request == id {
                    self.printers = Some(result);
                }
            }
            Msg::SelectPrinter(name) => {
                if let Some(Ok(printers)) = self.printers.as_deref_mut() {
                    printers.select(name);
                }
            }
            Msg::Pdf if self.panel == Panel::Print => return self.show(Panel::Pdf),
            Msg::ReplacePdf if self.panel == Panel::PdfOverwrite => {
                if let Some(t) = self.overwrite.take() {
                    return self.start_print(Destination::Pdf(t));
                }
            }
            Msg::Print if self.panel == Panel::Print => {
                if let Some(Ok(printers)) = self.printers.as_deref() {
                    if let Some(name) = &printers.selected {
                        return self.start_print(Destination::Printer(name.clone()));
                    }
                    self.note = "Choose a printer or print to PDF.".into();
                }
            }
            Msg::Print | Msg::Pdf | Msg::ReplacePdf => {}
            Msg::Printed(result) => {
                self.printing = false;
                self.note = result.unwrap_or_else(|e| format!("Print failed · {e}"));
            }
            Msg::Zoom(i) => self.change_view(|app| app.zoom(i)),
            Msg::Wrap(v) => self.change_view(|app| app.prefs.wrap = v),
            Msg::Numbers(v) => self.change_view(|app| app.prefs.numbers = v),
            Msg::Font(f) => self.change_view(|app| app.prefs.font = f),
            Msg::Theme(id) => self.change_view(|app| {
                app.prefs.theme = id;
                app.panel = Panel::None;
            }),
        }
        Task::none()
    }
}
fn main() -> iced::Result {
    let mut args = std::env::args_os().skip(1);
    let mut path = None;
    let mut theme = None;
    let mut options = true;
    let colors = settings::themes();
    while let Some(arg) = args.next() {
        match arg.to_str().filter(|_| options) {
            Some("--") => options = false,
            Some("--help" | "-h") => {
                println!("metapad [--theme ID] [--] [FILE]\nmetapad --list-themes | --version");
                return Ok(());
            }
            Some("--version" | "-V") => {
                println!("Metapad {VERSION} · Rust · iced 0.13.1");
                return Ok(());
            }
            Some("--list-themes") => {
                for c in colors {
                    println!("{}\t{}", c.id, c.name)
                }
                return Ok(());
            }
            Some("--theme") => {
                let id = args
                    .next()
                    .and_then(|a| a.into_string().ok())
                    .unwrap_or_default();
                if !colors.iter().any(|c| c.id == id) {
                    eprintln!("Expected a theme from --list-themes");
                    std::process::exit(2)
                }
                theme = Some(id)
            }
            Some(s) if s.starts_with('-') => {
                eprintln!("Unknown option {s}");
                std::process::exit(2)
            }
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => {
                eprintln!("Open one file at a time.");
                std::process::exit(2)
            }
        }
    }
    let mut app = App::new(Prefs::load(), colors);
    if let Some(theme) = theme {
        app.prefs.theme = theme;
        app.persist();
    }
    if let Some(path) = path {
        if matches!(path.try_exists(), Ok(false)) {
            match files::destination(&path) {
                Ok(t) => {
                    app.target = Some(t);
                    app.note = "New file · save to create".into();
                }
                Err(e) => app.note = e,
            }
        } else {
            let _ = app.load_intent(Intent::Open(path));
        }
    }
    iced::application(App::title, App::update, App::view)
        .executor::<runtime::Workers>()
        .theme(|a: &App| a.color().theme())
        .subscription(App::subscription)
        .window(window::Settings {
            size: Size::new(980., 680.),
            min_size: Some(Size::new(640., 440.)),
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "net.techtimejourney.Metapad".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .run_with(move || (app, Task::none()))
}

#[cfg(test)]
mod tests;
