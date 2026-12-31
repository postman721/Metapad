// SPDX-License-Identifier: GPL-2.0-only
//! Background jobs for the desktop shell.
//!
//! A single asynchronous worker handles subscriptions, clipboard tasks and
//! timers on any CPU count. Blocking programs must use spawn_blocking so
//! a slow print spooler cannot interrupt keyboard or theme events.
//!
//! The palette subscription compares filesystem metadata. Parsing and
//! retaining the last usable palette belong to settings, so a failed read
//! does not require a separate copy of the active colors here.
use crate::{Msg, files::Stamp, settings};
use std::time::Duration;

pub struct Workers(tokio::runtime::Runtime);
impl iced::Executor for Workers {
    fn new() -> std::io::Result<Self> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .thread_name("metapad-events")
            .build()
            .map(Self)
    }
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        drop(self.0.spawn(task))
    }
    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.0.enter();
        f()
    }
}

/// Only wake the UI when file identity, timestamps or accessibility change.
/// Always refresh on subscription start, including switching back to Follow.
pub fn palette_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::futures::stream::unfold(None, |last| async move {
        loop {
            let stamp = settings::palette_path().map(|p| {
                p.symlink_metadata()
                    .map(|m| Stamp::from(&m))
                    .map_err(|e| e.kind())
            });
            if last.as_ref() != Some(&stamp) {
                return Some((Msg::Refresh, Some(stamp)));
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
}
