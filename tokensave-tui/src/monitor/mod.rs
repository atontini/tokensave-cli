mod dashboard;
pub(crate) mod history;
mod input;
mod tui;

pub use tui::run;

pub(crate) use input::classify_event;
pub(crate) use tui::MonitorView;
