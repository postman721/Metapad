// SPDX-License-Identifier: GPL-2.0-only
//! Discover CUPS destinations only on demand. Discovery and submission run
//! on blocking workers. Neither operation is needed to export a local PDF.
//!
//! A job owns a cheap snapshot of the rope. Its contents stay fixed while
//! the user edits. The queue selection is local to the print panel and
//! never changes the system default.
use crate::{document::Result, files, pdf};
use ropey::Rope;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

#[derive(Default, Debug, Clone)]
pub struct Printers {
    pub queues: Vec<String>,
    pub default: Option<String>,
    pub selected: Option<String>,
}

impl Printers {
    // Fix the locale in discover() so translated status messages never
    // become queue names. Preserve a per-user default such as Office/draft.
    fn parse(list: &str) -> Self {
        let mut printers = Self::default();
        for line in list.lines() {
            if let Some(name) = line.strip_prefix("system default destination: ") {
                if valid(name.trim()) {
                    printers.default = Some(name.trim().into());
                }
            } else if let Some((name, status)) = line.split_once(' ') {
                if valid(name) && status.starts_with("accepting requests") {
                    printers.queues.push(name.into());
                }
            }
        }
        if let Some(name) = &printers.default {
            let queue = name.split_once('/').map_or(name.as_str(), |(q, _)| q);
            if printers.queues.iter().any(|q| q == queue) {
                printers.selected = Some(name.clone());
                if !printers.queues.contains(name) {
                    printers.queues.push(name.clone());
                }
            }
        }
        // Never send to an arbitrary printer if no default was configured.
        printers.queues.sort();
        printers.queues.dedup();
        printers
    }

    pub fn select(&mut self, name: String) {
        if self.queues.contains(&name) {
            self.selected = Some(name);
        }
    }

    pub fn step(&mut self, forward: bool) {
        let len = self.queues.len();
        if len == 0 {
            return;
        }
        let current = self
            .queues
            .iter()
            .position(|q| Some(q) == self.selected.as_ref());
        let next = if forward {
            current.map_or(0, |i| (i + 1) % len)
        } else {
            current.map_or(len - 1, |i| (i + len - 1) % len)
        };
        self.selected = Some(self.queues[next].clone());
    }
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub async fn discover() -> Result<Printers> {
    tokio::task::spawn_blocking(|| {
        let out = Command::new("timeout")
            .args(["-k", "2", "10", "lpstat", "-a", "-d"])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Cannot check printers · {e}"))?;
        let printers = Printers::parse(&String::from_utf8_lossy(&out.stdout));
        if !out.status.success() && printers.queues.is_empty() {
            return Err(match out.status.code() {
                Some(127) => "CUPS client missing",
                Some(124 | 137) => "Printer lookup timed out",
                _ => "CUPS unavailable or no printers configured",
            }
            .into());
        }
        Ok(printers)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub enum Destination {
    Printer(String),
    Pdf(files::Target),
}

/// An immutable snapshot includes unsaved changes. An export must never
/// retarget the editor or mark the source saved, even on success.
pub async fn send(snapshot: Rope, dest: Destination) -> Result<String> {
    tokio::task::spawn_blocking(move || match dest {
        Destination::Pdf(target) => {
            files::atomic_write(&target, |f| pdf::render(f, &snapshot))?;
            Ok(format!("PDF saved · {}", target.path.display()))
        }
        Destination::Printer(queue) => {
            spool(&snapshot, &queue)?;
            Ok(format!("Print job submitted · {queue}"))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn spool(snapshot: &Rope, queue: &str) -> Result<()> {
    if !valid(queue) {
        return Err("Choose a printer.".into());
    }
    // Pass the displayed destination as one argument even for the default.
    // A changed system default must not silently redirect a print job.
    let mut cmd = Command::new("timeout");
    cmd.stdout(Stdio::null());
    cmd.args([
        "-k",
        "2",
        "60",
        "lp",
        "-d",
        queue,
        "-t",
        "Metapad",
        "-o",
        "document-format=text/plain",
    ]);
    let out = pipe_job(&mut cmd, snapshot)?;
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(124 | 137) => "Submission timed out. Check the queue before retrying.".into(),
            Some(127) => "Install the CUPS client to print.".into(),
            _ => format!(
                "{} · {}",
                queue,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        });
    }
    Ok(())
}

/// Feed both destinations the same immutable snapshot, batching small rope
/// chunks. Always close stdin and reap the child, even on a broken pipe.
pub(super) fn pipe_job(cmd: &mut Command, snapshot: &Rope) -> Result<std::process::Output> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let (Some(stdin), Some(mut diagnostics)) = (child.stdin.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Cannot open print job pipes.".into());
    };
    // Drain even a verbose failure while writing. Keep only the first 8 KiB.
    std::thread::scope(|scope| {
        let writer = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                let mut input = io::BufWriter::new(stdin);
                snapshot
                    .chunks()
                    .try_for_each(|part| input.write_all(part.as_bytes()))?;
                input.flush()
            })
            .map_err(|e| {
                let _ = child.kill();
                let _ = child.wait();
                e.to_string()
            })?;
        let mut stderr = Vec::new();
        let read = diagnostics
            .by_ref()
            .take(8192)
            .read_to_end(&mut stderr)
            .and_then(|_| io::copy(&mut diagnostics, &mut io::sink()));
        drop(diagnostics);
        let status = child.wait().map_err(|e| e.to_string());
        let written = writer.join();
        let status = status?;
        read.map_err(|e| e.to_string())?;
        // Prefer a specific child error over a consequential broken pipe.
        if status.success() {
            written
                .map_err(|_| "Print worker interrupted")?
                .map_err(|e| e.to_string())?;
        }
        Ok(std::process::Output {
            status,
            stderr,
            stdout: Vec::new(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const QUEUES: &str = concat!(
        "Studio accepting requests since Tue\n",
        "Office accepting requests since Wed\n",
        "Closed not accepting requests since Thu\n"
    );

    #[test]
    fn verbose_child_drains_both_pipes_and_preserves_exit_status() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "head -c 131072 /dev/zero >&2 && cat >/dev/null && exit 9",
        ]);
        let out = pipe_job(&mut cmd, &Rope::from_str(&"x".repeat(131072))).unwrap();
        assert_eq!(out.status.code(), Some(9));
        assert_eq!(out.stderr.len(), 8192);
    }

    #[test]
    fn default_and_explicit_choice_are_independent() {
        let mut p = Printers::parse(&format!(
            "system default destination: Office\n{QUEUES}{QUEUES}"
        ));
        assert_eq!(p.queues, ["Office", "Studio"]);
        assert_eq!(p.selected.as_deref(), Some("Office"));
        p.step(true);
        assert_eq!(p.selected.as_deref(), Some("Studio"));
        p.select("-h".into());
        assert_eq!(p.selected.as_deref(), Some("Studio"));
        assert_eq!(p.default.as_deref(), Some("Office"));
        p.select("Office".into());
        assert_eq!(p.selected, p.default);
        let p = Printers::parse(&format!(
            "{QUEUES}system default destination: Office/draft\n"
        ));
        assert_eq!(p.selected.as_deref(), Some("Office/draft"));
    }
    #[test]
    fn missing_or_disabled_default_never_selects_another_printer() {
        for line in [
            "no system default destination",
            "system default destination: Closed",
        ] {
            let mut p = Printers::parse(&format!("{line}\n{QUEUES}"));
            assert!(p.selected.is_none());
            p.step(false);
            assert_eq!(p.selected.as_deref(), Some("Studio"));
        }
        let mut p = Printers::parse("lpstat: No destinations added.\n");
        p.step(true);
        assert!(p.selected.is_none());
    }
}
