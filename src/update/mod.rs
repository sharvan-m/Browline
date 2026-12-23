//! Browline has no updater yet, so there is never anything newer. What the rest
//! of the app asks for is here all the same, ready for one.

use std::cell::RefCell;

use crate::config::data_dir;
use crate::events::{AppEvent, EventSender};
use crate::setup::install;
use crate::window::tray::TrayCommand;

/// The project's page.
pub const PAGE: &str = "https://github.com/sharvan-m/Browline";

#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Status {
    #[default]
    Unknown,
    Ready(Offer),
}

thread_local! {
    static TO_APP: RefCell<Option<EventSender>> = const { RefCell::new(None) };
}

/// UI thread: remembers whom to ask to start again (after a restore).
pub fn sync(tx: &EventSender) {
    TO_APP.set(Some(tx.clone()));
}

pub fn status() -> Status {
    Status::Unknown
}

pub fn ask_restart() {
    TO_APP.with_borrow(|t| {
        if let Some(tx) = t {
            tx.send(AppEvent::Run(TrayCommand::Restart));
        }
    });
}

/// At the start: takes away what an earlier copy left behind.
pub fn finish() {
    if let Some(app) = data_dir().parent() {
        install::tidy(app);
    }
}
