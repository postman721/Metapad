// SPDX-License-Identifier: GPL-2.0-only
//! Local, searchable A4 PDFs. Pango shapes one logical line at a time and
//! Cairo embeds the fonts and writes each page to the atomic save file.
//! One job per process. This gives Fontconfig a single owner and lets us
//! release its global configuration without affecting iced or other jobs.
//! The input protocol uses LF-normalized UTF-8. Cap the read in bytes,
//! then enforce the editor's limit in scalars before handing text to Pango.
#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
use engine::MAX_LINE;
type Result<T> = std::result::Result<T, String>;
use std::cell::OnceCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::os::fd::AsFd;
use std::ptr;
use std::sync::{Condvar, Mutex};

const WIDTH: f64 = 595.28;
const HEIGHT: f64 = 841.89;
const MARGIN: f64 = 36.;
const SCALE: f64 = 1024.; // Pango units per point at 72 dpi
const WORD_CHAR: c_int = 2;
const WRITE_ERROR: c_int = 11;

#[repr(C)]
#[derive(Default)]
struct Rect {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

// Use opaque pointers only. Link the versioned sonames directly, so the
// runtime packages suffice on all three supported Linux distributions.
type Handle = *mut c_void;
#[link(name = "libcairo.so.2", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn cairo_pdf_surface_create_for_stream(
        write: unsafe extern "C" fn(Handle, *const u8, u32) -> c_int,
        data: Handle,
        width: f64,
        height: f64,
    ) -> Handle;
    fn cairo_surface_finish(surface: Handle);
    fn cairo_surface_status(surface: Handle) -> c_int;
    fn cairo_surface_destroy(surface: Handle);
    fn cairo_create(surface: Handle) -> Handle;
    fn cairo_status(cr: Handle) -> c_int;
    fn cairo_status_to_string(status: c_int) -> *const c_char;
    fn cairo_move_to(cr: Handle, x: f64, y: f64);
    fn cairo_show_page(cr: Handle);
    fn cairo_destroy(cr: Handle);
}
#[link(
    name = "libpangocairo-1.0.so.0",
    kind = "dylib",
    modifiers = "+verbatim"
)]
unsafe extern "C" {
    fn pango_cairo_font_map_get_default() -> Handle;
    fn pango_cairo_font_map_set_default(font_map: Handle);
    fn pango_cairo_create_layout(cr: Handle) -> Handle;
    fn pango_cairo_show_layout_line(cr: Handle, line: Handle);
}
#[link(name = "libpango-1.0.so.0", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn pango_font_description_from_string(name: *const c_char) -> Handle;
    fn pango_font_description_free(font: Handle);
    fn pango_layout_set_font_description(layout: Handle, font: Handle);
    fn pango_layout_set_width(layout: Handle, width: c_int);
    fn pango_layout_set_wrap(layout: Handle, wrap: c_int);
    fn pango_layout_set_text(layout: Handle, text: *const c_char, len: c_int);
    fn pango_layout_get_line_count(layout: Handle) -> c_int;
    fn pango_layout_get_line_readonly(layout: Handle, index: c_int) -> Handle;
    fn pango_layout_line_get_extents(line: Handle, ink: *mut Rect, logical: *mut Rect);
}
#[link(name = "libgobject-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn g_object_unref(object: Handle);
    fn g_object_set_data_full(
        object: Handle,
        key: *const c_char,
        data: Handle,
        destroy: extern "C" fn(Handle),
    );
}

// Cairo can strand a stream allocation if its callback fails during
// finish. On the first I/O error switch to discarding bytes, let Cairo
// unwind its own resources normally, and report the failure to the parent.
struct Output<'a> {
    writer: BufWriter<File>,
    failure: &'a OnceCell<io::Error>,
}

unsafe extern "C" fn write_pdf(data: Handle, bytes: *const u8, len: u32) -> c_int {
    if len == 0 {
        return 0;
    }
    if data.is_null() || bytes.is_null() || len as usize > isize::MAX as usize {
        return WRITE_ERROR;
    }
    // SAFETY: main supplies the live, exclusively borrowed writer. Cairo
    // calls synchronously with a readable buffer for the duration of this call.
    let (output, chunk) = unsafe {
        (
            &mut *data.cast::<Output<'_>>(),
            std::slice::from_raw_parts(bytes, len as usize),
        )
    };
    if output.failure.get().is_none() {
        if let Err(error) = output.writer.write_all(chunk) {
            let _ = output.failure.set(error);
        }
    }
    0
}

fn check(status: c_int) -> Result<()> {
    if status == 0 {
        return Ok(());
    }
    // SAFETY: Cairo returns a static NUL-terminated description for every status.
    Err(unsafe { CStr::from_ptr(cairo_status_to_string(status)) }
        .to_string_lossy()
        .into_owned())
}

#[link(name = "libfontconfig.so.1", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    // FcInit accepts no pointers, supports repeated initialization and
    // reports failure via its return value. Only finalization needs exclusivity.
    safe fn FcInit() -> c_int;
    fn FcFini();
}

// One font map per helper process. Pango can retain its last reference
// on a font matching worker. The destroy notification can run on that
// worker or synchronously when the main thread clears its default map.
static MAP_DONE: Mutex<bool> = Mutex::new(false);
static MAP_CHANGED: Condvar = Condvar::new();

extern "C" fn map_released(_: Handle) {
    *MAP_DONE.lock().unwrap_or_else(|e| e.into_inner()) = true;
    MAP_CHANGED.notify_one();
}

fn map_finished() -> bool {
    let done = MAP_DONE.lock().unwrap_or_else(|e| e.into_inner());
    if *done {
        return true;
    }
    // Never block export indefinitely if a backend retains the map.
    // In that case leave process-global cleanup to the OS at helper exit.
    let (done, _) = MAP_CHANGED
        .wait_timeout_while(done, std::time::Duration::from_secs(5), |done| !*done)
        .unwrap_or_else(|e| e.into_inner());
    *done
}

fn read_line(input: &mut impl BufRead, buf: &mut String) -> Result<bool> {
    // At most MAX_LINE four-byte scalars plus LF. Read one extra byte
    // to distinguish oversized input from an unterminated final line.
    buf.clear();
    let n = input
        .take((MAX_LINE * 4 + 2) as u64)
        .read_line(buf)
        .map_err(|e| e.to_string())?;
    if buf.ends_with('\n') {
        buf.pop();
    }
    if buf.contains(['\0', '\r']) || (buf.len() > MAX_LINE && buf.chars().count() > MAX_LINE) {
        return Err("Invalid PDF input line.".into());
    }
    Ok(n != 0)
}

fn main() -> Result<()> {
    let fd = io::stdout()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|e| e.to_string())?;
    let mut input = io::stdin().lock();
    let mut buf = String::new();
    let has_text = read_line(&mut input, &mut buf)?;
    // A blank PDF needs only Cairo. Invalid first lines need no native work.
    if has_text && FcInit() == 0 {
        return Err("Cannot initialize Fontconfig.".into());
    }
    let file = File::from(fd);
    // Drop the surface (including any pending output) before the writer,
    // even on an early return. Never hand a partially written PDF to persist.
    struct Page {
        surface: Handle,
        cr: Handle,
        layout: Handle,
        // Borrowed from this thread until set_default releases it.
        map: Handle,
        finish_fonts: bool,
    }
    impl Drop for Page {
        fn drop(&mut self) {
            // SAFETY: each owned handle is released once. The default map
            // stays live until set_default. Its private key is set once and
            // the callback uses only static state, never the map pointer.
            unsafe {
                if !self.layout.is_null() {
                    g_object_unref(self.layout);
                }
                cairo_destroy(self.cr);
                cairo_surface_destroy(self.surface);
                if !self.map.is_null() {
                    g_object_set_data_full(
                        self.map,
                        c"metapad-pdf".as_ptr(),
                        self.map,
                        map_released,
                    );
                    pango_cairo_font_map_set_default(ptr::null_mut());
                }
            }
            if self.finish_fonts && (self.map.is_null() || map_finished()) {
                // SAFETY: no font map was created or its finalizer released
                // the Fontconfig resources. This helper runs only one job.
                unsafe { FcFini() };
            }
        }
    }
    let failure = OnceCell::new();
    let mut output = Output {
        writer: BufWriter::new(file),
        failure: &failure,
    };
    // SAFETY: Cairo returns non-null handles even on failure. The writer
    // outlives Page. Pango copies the description and each sized UTF-8 input.
    // A borrowed layout line expires on the next change of layout text.
    let page = unsafe {
        let surface = cairo_pdf_surface_create_for_stream(
            write_pdf,
            ptr::from_mut(&mut output).cast(),
            WIDTH,
            HEIGHT,
        );
        let cr = cairo_create(surface);
        let mut page = Page {
            surface,
            cr,
            layout: ptr::null_mut(),
            map: ptr::null_mut(),
            finish_fonts: has_text,
        };
        check(cairo_status(cr))?;
        if has_text {
            // The font backend can initialize asynchronously. On setup
            // failure before layout, leave its globals to process exit.
            page.finish_fonts = false;
            page.map = pango_cairo_font_map_get_default();
            if page.map.is_null() {
                return Err("Cannot create PDF font map.".into());
            }
            let layout = pango_cairo_create_layout(cr);
            if layout.is_null() {
                return Err("Cannot create PDF text layout.".into());
            }
            page.layout = layout;
            let font = pango_font_description_from_string(c"Monospace 10px".as_ptr());
            if font.is_null() {
                return Err("Cannot select a PDF font.".into());
            }
            pango_layout_set_font_description(layout, font);
            pango_font_description_free(font);
            pango_layout_set_width(layout, ((WIDTH - 2. * MARGIN) * SCALE) as i32);
            pango_layout_set_wrap(layout, WORD_CHAR);
            page.finish_fonts = true;
        }
        page
    };
    let Page {
        layout,
        cr,
        surface,
        ..
    } = page;
    let mut y = MARGIN;
    let mut more = has_text;
    while more {
        // SAFETY: page owns both handles. Pango copies the bounded UTF-8
        // input. Each borrowed row is consumed before changing the layout.
        unsafe {
            pango_layout_set_text(layout, buf.as_ptr().cast(), buf.len() as i32);
            for i in 0..pango_layout_get_line_count(layout) {
                let row = pango_layout_get_line_readonly(layout, i);
                if row.is_null() {
                    return Err("PDF line layout failed.".into());
                }
                let mut rect = Rect::default();
                pango_layout_line_get_extents(row, ptr::null_mut(), &mut rect);
                let advance = (rect.height as f64 / SCALE + 2.).max(13.);
                if y + advance > HEIGHT - MARGIN {
                    cairo_show_page(cr);
                    check(cairo_status(cr))?;
                    if failure.get().is_some() {
                        break;
                    }
                    y = MARGIN;
                }
                cairo_move_to(cr, MARGIN, y - rect.y as f64 / SCALE);
                pango_cairo_show_layout_line(cr, row);
                y += advance;
            }
        }
        more = failure.get().is_none() && read_line(&mut input, &mut buf)?;
    }
    // SAFETY: page and its writer remain live until the surface is finished.
    unsafe {
        cairo_show_page(cr);
        check(cairo_status(cr))?;
        cairo_surface_finish(surface);
        check(cairo_surface_status(surface))?;
    }
    drop(page);
    if let Some(error) = failure.get() {
        // Do not retry a partially completed write on BufWriter destruction.
        drop(output.writer.into_parts());
        return Err(error.to_string());
    }
    let result = output.writer.flush();
    drop(output.writer.into_parts());
    result.map_err(|e| e.to_string())
}
