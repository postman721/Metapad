// SPDX-License-Identifier: GPL-2.0-only
//! Run one PDF job outside the editor. The save file descriptor and input stream
//! cross the process boundary. Never search PATH for the private helper.
//!
//! The parent owns publication of the temporary file. The child receives
//! normalized text on stdin, writes PDF bytes to stdout and reports errors
//! on stderr. A successful export requires both the pipe and the renderer.
use crate::{document::Result, printing};
use ropey::Rope;
#[cfg(test)]
use std::path::Path;
use std::{fs::File, process::Command};

// Cargo puts the helper in the profile directory, but the unit test runs
// under either deps/ or build/<package>/<hash>/out/.
#[cfg(test)]
fn test_bin_dir(dir: &Path) -> Option<&Path> {
    if dir.ends_with("deps") {
        return dir.parent();
    }
    let package = dir.parent()?.parent()?;
    if dir.ends_with("out") && package.ends_with(concat!("build/", env!("CARGO_PKG_NAME"))) {
        return package.parent()?.parent();
    }
    None
}

pub fn render(file: &mut File, text: &Rope) -> Result<()> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("Cannot locate Metapad")?;
    #[cfg(test)]
    let dir = test_bin_dir(dir).unwrap_or(dir);
    let helper = if dir.ends_with("bin") {
        dir.parent()
            .ok_or("Cannot locate installation")?
            .join("libexec/metapad/metapad-pdf")
    } else {
        dir.join("metapad-pdf")
    };
    let mut cmd = Command::new(&helper);
    cmd.stdout(file.try_clone().map_err(|e| e.to_string())?);
    let out = printing::pipe_job(&mut cmd, text)
        .map_err(|e| format!("PDF export ({}): {e}", helper.display()))?;
    if !out.status.success() {
        return Err(format!(
            "PDF export failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

#[test]
fn finds_test_binaries_in_both_cargo_layouts() {
    let profile = Path::new("/custom target/release");
    let nested = profile
        .join("build")
        .join(env!("CARGO_PKG_NAME"))
        .join("abc123/out");
    assert_eq!(test_bin_dir(&profile.join("deps")), Some(profile));
    assert_eq!(test_bin_dir(&nested), Some(profile));
    assert_eq!(test_bin_dir(&profile.join("build/other/abc123/out")), None);
    assert_eq!(test_bin_dir(profile), None);
}
