//! The banner over the files of a server that Jolt has no connection to. Jolt's own.

use gpui::App;
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_util::machine_path::Machine;

use crate::project_sidebar::machine_name;
use crate::workers::servers::{self, Standing};
use crate::{connection_popup, workers};

/// The banner over the editor of the group `side`, once files can't be changed any more.
pub(super) fn banner(machine: &Machine, side: usize, cx: &App) -> Option<EditorNotificationPanel> {
    if servers::takes_changes(machine, cx) {
        return None;
    }
    let new = |status, text: String| EditorNotificationPanel::new(format!("connection-banner-{side}"), status, text);
    let name = machine_name(machine);
    let (to_try, to_show) = (machine.clone(), machine.clone());
    Some(match Standing::of(machine, cx) {
        // The answers that Jolt waits for come first.
        Standing::Connected => return None,
        Standing::Connecting { .. } | Standing::NotConnected => new(Status::Info, format!("Connecting to {name}\u{2026}")),
        Standing::Lost { .. } => {
            let banner = new(Status::Warning, format!("No connection to {name}. Files are read-only while disconnected."));
            banner.link("Try Now", move |_, _, cx| workers::connect(&to_try, cx))
        }
        Standing::Refused { .. } => new(Status::Error, format!("Cannot connect to {name}. Files are read-only."))
            .link("Details", move |_, window, cx| connection_popup::show(&to_show, None, window, cx))
            .link("Try Again", move |_, _, cx| workers::connect(&to_try, cx)),
    })
}
