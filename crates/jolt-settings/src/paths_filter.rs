//! The log's Paths filter for the settings pages, which the crate with the log provides.

use gpui::{App, Bounds, Global, Pixels, SharedString, Window};
use jolt_util::machine_path::MachinePathBuf;

/// Paths being edited, from a project's root.
pub struct PathsFilter {
    pub project_root: MachinePathBuf,
    pub paths: Option<Vec<String>>,
    pub on_change: Box<dyn Fn(Option<Vec<String>>, &mut App)>,
}

pub struct PathsFilterUi {
    /// What the filter's field shows, and its tooltip.
    pub text: fn(&[String]) -> String,
    pub tooltip: fn(&[String], &App) -> SharedString,
    /// Shows its popup under the field at these bounds.
    pub show: fn(PathsFilter, Bounds<Pixels>, &mut Window, &mut App),
}

impl Global for PathsFilterUi {}
