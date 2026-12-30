// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/IdeUpdateToolbarWidget.kt
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/PlatformUpdateDialog.java
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/UpdateChecker.kt
// - platform/platform-impl/src/com/intellij/openapi/updateSettings/impl/CheckForUpdateAction.java

//! What the update button, its popup and Check for Updates do in a project's window.

use std::rc::Rc;

use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};

use super::*;
use crate::app_update::dialog::{self, Choice};
use crate::app_update::popup::{self, ide};
use crate::app_update::{AppUpdate, Found, Status};
use crate::background_processes;

/// `UpdateChecker.getNotificationGroup` and `getNotificationGroupForIdeUpdateResults`, whose balloons are sticky.
const UPDATES: &str = "IDE and Plugin Updates";
const RESULTS: &str = "IDE Update Results";
/// Where a version can be got by hand.
const DOWNLOADS: &str = "https://github.com/jolteditor/jolt/releases";

impl Workbench {
    /// `IdeUpdateToolbarWidget.actionPerformed`.
    pub(super) fn update_button_clicked(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(updates) = AppUpdate::get(cx) else { return };
        match updates.read(cx).status() {
            Status::Available => {
                let (workbench, handle) = (cx.weak_entity(), window.window_handle());
                let perform = move |id: &str, cx: &mut App| {
                    handle
                        .update(cx, |_, window, cx| workbench.update(cx, |this, cx| this.perform_update_action(id, window, cx)).ok())
                        .ok();
                };
                popup::open(super::under_button(bounds, window), window, perform, cx);
            }
            Status::Restart => restart_to_update(window, cx),
            Status::None | Status::Downloading => {}
        }
    }

    fn perform_update_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(updates) = AppUpdate::get(cx) else { return };
        match id {
            popup::DOWNLOAD => self.download_update(window, cx),
            popup::WHATS_NEW => {
                let (workbench, handle) = (cx.weak_entity(), window.window_handle());
                show_update(window, cx, move |cx| {
                    handle.update(cx, |_, window, cx| workbench.update(cx, |this, cx| this.download_update(window, cx)).ok()).ok();
                });
            }
            popup::SKIP => updates.update(cx, |updates, cx| updates.skip(cx)),
            popup::REMIND_LATER => updates.update(cx, |updates, cx| updates.remind_later(cx)),
            popup::CONFIGURE => {
                jolt_settings::open_at(Some((self.toolbar.project_name.clone(), self.root.clone())), jolt_settings::UPDATES, cx)
            }
            _ => log::warn!("no update action {id}"),
        }
    }

    /// `startPatchTask`: downloads in the background, and leaves the restart to the button.
    pub(crate) fn download_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(updates) = AppUpdate::get(cx) else { return };
        let Some(size) = updates.read(cx).found().map(|update| update.size()) else { return };
        let cancel = updates.downgrade();
        let cancel = Rc::new(move |cx: &mut App| {
            cancel.update(cx, |updates, _| updates.cancel_download()).ok();
        });
        let title = ide("update.preparing", &[], cx).replace("IDE", updates.read(cx).product());
        let process = self.processes.update(cx, |processes, cx| processes.start(title.clone(), Some(cancel), Default::default(), cx));
        let progress = cx.observe(&updates, move |this, updates, cx| {
            let updates = updates.read(cx);
            if updates.status() != Status::Downloading {
                return;
            }
            let details = format!("{} / {} MB", updates.downloaded() >> 20, dialog::megabytes(size));
            let fraction = Some(updates.downloaded() as f64 / size.max(1) as f64);
            let status = background_processes::Status { text: SharedString::default(), details: details.into(), fraction };
            this.processes.update(cx, |processes, cx| processes.set_status(process, status, cx));
        });
        let download = updates.update(cx, |updates, cx| updates.download(cx));
        cx.spawn_in(window, async move |this, cx| {
            let done = download.await;
            drop(progress);
            this.update_in(cx, |this, window, cx| {
                this.processes.update(cx, |processes, cx| processes.finish(process, cx));
                match done {
                    Ok(true) if !has_toolbar(cx) => this.tell_ready(window, cx),
                    Ok(_) => {}
                    Err(error) => {
                        log::error!("cannot get the update: {error:#}");
                        notify_failure(&error, window, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// `CheckForUpdateAction` (`UpdateChecker.updateAndShowResult`): the button shows a new version, and notifications the rest.
    pub(crate) fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(updates) = AppUpdate::get(cx) else { return };
        let title = ide("updates.checking.progress", &[], cx);
        let process = self.processes.update(cx, |processes, cx| processes.start(title, None, Default::default(), cx));
        let check = updates.update(cx, |updates, cx| updates.check(true, cx));
        cx.spawn_in(window, async move |this, cx| {
            let found = check.await;
            this.update_in(cx, |this, window, cx| {
                this.processes.update(cx, |processes, cx| processes.finish(process, cx));
                match found {
                    Ok(Found::Update(_)) if has_toolbar(cx) => {}
                    Ok(Found::Update(update)) => {
                        let product = updates.read(cx).product().clone();
                        let message = ide("updates.new.build.notification.title", &[&product, &update.version.to_string()], cx);
                        let workbench = cx.weak_entity();
                        let action = NotificationAction::expiring(ide("updates.notification.update.action", &[], cx), move |window, cx| {
                            workbench.update(cx, |this, cx| this.perform_update_action(popup::WHATS_NEW, window, cx)).ok();
                        });
                        tell(UPDATES, "", &message, NotificationType::Information, vec![action], window, cx);
                    }
                    Ok(Found::Nothing) => tell(UPDATES, "", &no_updates(cx), NotificationType::Information, vec![], window, cx),
                    Err(error) => tell(UPDATES, "", &failed(&error, cx), NotificationType::Warning, vec![], window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// `startPatchTask`: without the button, a notification offers the restart.
    fn tell_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restart = NotificationAction::expiring(ide("update.ready.restart", &[], cx), restart_to_update);
        let product = AppUpdate::get(cx).map(|updates| updates.read(cx).product().clone()).unwrap_or_default();
        let message = ide("update.ready.message", &[], cx).replace("The IDE", &product);
        tell(RESULTS, &update_title(cx), &message, NotificationType::Information, vec![restart], window, cx);
    }
}

fn restart_to_update(window: &mut Window, cx: &mut App) {
    let Some(updates) = AppUpdate::get(cx) else { return };
    let handle = window.window_handle();
    // Saving goes through the windows, this one too, which has to be done with its own update first.
    cx.defer(move |cx| {
        let restarted = move |restarted: anyhow::Result<()>, cx: &mut App| {
            let Err(error) = restarted else { return };
            log::error!("cannot install the update: {error:#}");
            handle.update(cx, |_, window, cx| notify_failure(&error, window, cx)).ok();
        };
        updates.update(cx, |updates, cx| updates.restart(cx, restarted));
    });
}

/// What the button does in a window without a project.
pub(crate) fn button_clicked_without_project(bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(updates) = AppUpdate::get(cx) else { return };
    match updates.read(cx).status() {
        Status::Available => {
            let handle = window.window_handle();
            let perform = move |id: &str, cx: &mut App| {
                let performed = handle.update(cx, |_, window, cx| match id {
                    popup::DOWNLOAD => download_without_project(window, cx),
                    popup::WHATS_NEW => {
                        let handle = window.window_handle();
                        show_update(window, cx, move |cx| {
                            handle.update(cx, |_, window, cx| download_without_project(window, cx)).ok();
                        });
                    }
                    popup::SKIP => updates.update(cx, |updates, cx| updates.skip(cx)),
                    popup::REMIND_LATER => updates.update(cx, |updates, cx| updates.remind_later(cx)),
                    popup::CONFIGURE => jolt_settings::open_at(None, jolt_settings::UPDATES, cx),
                    _ => log::warn!("no update action {id}"),
                });
                performed.ok();
            };
            popup::open(super::under_button(bounds, window), window, perform, cx);
        }
        Status::Restart => restart_to_update(window, cx),
        Status::None | Status::Downloading => {}
    }
}

/// There is no status bar to show how far it is: the button comes back once the update is there.
fn download_without_project(window: &mut Window, cx: &mut App) {
    let Some(updates) = AppUpdate::get(cx) else { return };
    let download = updates.update(cx, |updates, cx| updates.download(cx));
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = download.await {
                log::error!("cannot get the update: {error:#}");
                cx.update(|window, cx| notify_failure(&error, window, cx)).ok();
            }
        })
        .detach();
}

/// Shows a sticky balloon with text that isn't HTML.
fn tell(
    group: &'static str,
    title: &str,
    message: &str,
    kind: NotificationType,
    actions: Vec<NotificationAction>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut notification = Notification::new(group, title.to_owned(), escape_html(message), kind);
    notification.actions = actions;
    notification.sticky = true;
    notify(window, notification, cx);
}

/// `update.downloading.patch.error`, with the page to get the version from. Balloons are a project's: without one it is a dialog.
fn notify_failure(error: &anyhow::Error, window: &mut Window, cx: &mut App) {
    if crate::front_workbench(window, cx).is_none() {
        let options = AlertOptions {
            title: update_title(cx),
            message: ide("update.downloading.patch.error", &[&format!("{error:#}")], cx),
            options: vec!["OK".into(), ide("update.downloading.patch.open", &[], cx)],
            default: 0,
            icon: AlertIcon::Error,
            do_not_ask: None,
            help: None,
        };
        let chosen = |choice, cx: &mut App| {
            if choice == Some(1) {
                cx.open_url(DOWNLOADS);
            }
        };
        return AlertDialog::show(options, window, chosen, cx);
    }
    let message = ide("update.downloading.patch.error", &[&escape_html(&format!("{error:#}"))], cx);
    let mut notification = Notification::new(RESULTS, update_title(cx), message, NotificationType::Error);
    notification.actions =
        vec![NotificationAction::expiring(ide("update.downloading.patch.open", &[], cx), |_, cx| cx.open_url(DOWNLOADS))];
    notification.sticky = true;
    notify(window, notification, cx);
}

/// Whether the window has a main toolbar with the button (`isWidgetShown`).
fn has_toolbar(cx: &App) -> bool {
    !has_compact_header(cx)
}

/// `updates.notification.title`, which names plugins too.
fn update_title(cx: &App) -> SharedString {
    let product = AppUpdate::get(cx).map(|updates| updates.read(cx).product().clone()).unwrap_or_default();
    format!("{product} {}", ide("updates.settings.title", &[], cx)).into()
}

/// `updates.no.updates.message` without its plugins.
fn no_updates(cx: &App) -> SharedString {
    let product = AppUpdate::get(cx).map(|updates| updates.read(cx).product().clone()).unwrap_or_default();
    ide("updates.no.updates.message", &[&product], cx).replace(" and plugins", "").into()
}

fn failed(error: &anyhow::Error, cx: &App) -> SharedString {
    ide("updates.error.connection.failed", &[&jolt_update::reason(error)], cx)
}

/// The dialog about the update that was found; `download` runs if the user wants it.
fn show_update(parent: &Window, cx: &mut App, download: impl FnOnce(&mut App) + 'static) {
    let Some(updates) = AppUpdate::get(cx) else { return };
    let (product, version) = (updates.read(cx).product().clone(), updates.read(cx).version().clone());
    let Some(update) = updates.read(cx).found().cloned() else { return };
    let on_close = move |choice: Choice, cx: &mut App| match choice {
        Choice::Skip => updates.update(cx, |updates, cx| updates.skip(cx)),
        Choice::Later => {}
        Choice::Download => download(cx),
    };
    dialog::show(&product, &version, &update, parent, on_close, cx);
}

/// The settings page's Check for Updates (`updateAndShowResult` with settings), which tells what it finds in a dialog over it.
pub fn check_for_updates_over(window: &mut Window, cx: &mut App) {
    let Some(updates) = AppUpdate::get(cx) else { return };
    let check = updates.update(cx, |updates, cx| updates.check(true, cx));
    window
        .spawn(cx, async move |cx| {
            let found = check.await;
            cx.update(|window, cx| match found {
                Ok(Found::Update(_)) if updates.read(cx).status() == Status::Available => show_update(window, cx, |cx| {
                    // A project's window shows the download.
                    in_window(cx, |workbench, window, cx| match workbench {
                        Some(workbench) => workbench.update(cx, |workbench, cx| workbench.download_update(window, cx)),
                        None => download_without_project(window, cx),
                    });
                }),
                // Being downloaded already, or there.
                Ok(Found::Update(_)) => {}
                Ok(Found::Nothing) => dialog::show_no_updates(update_title(cx), no_updates(cx), window, cx),
                // `Messages.showErrorDialog`.
                Err(error) => {
                    let options = AlertOptions {
                        title: ide("updates.error.connection.title", &[], cx),
                        message: failed(&error, cx),
                        options: vec!["OK".into()],
                        default: 0,
                        icon: AlertIcon::Error,
                        do_not_ask: None,
                        help: None,
                    };
                    AlertDialog::show(options, window, |_, _| {}, cx);
                }
            })
            .ok();
        })
        .detach();
}

/// Whether there is something to check for: packages of apt or dnf and builds from source are updated by others.
pub fn updates_itself(cx: &App) -> bool {
    AppUpdate::get(cx).is_some()
}

/// Check for Updates in the menu bar: tells what it finds in the active project's window, or the first one.
pub fn check_for_updates(cx: &mut App) {
    // The menu's action runs during the window's own update.
    cx.defer(|cx| {
        in_window(cx, |workbench, window, cx| match workbench {
            Some(workbench) => workbench.update(cx, |workbench, cx| workbench.check_for_updates(window, cx)),
            None => check_for_updates_over(window, cx),
        })
    });
}

/// Tells in the first project's window that the version before could not be replaced.
pub fn tell_update_failed(failure: String, cx: &mut App) {
    in_window(cx, |_, window, cx| notify_failure(&anyhow::anyhow!(failure), window, cx));
}

/// Runs `run` in the active project's window, or the first one's, with the project it shows; without any project, in the window
/// that says so.
fn in_window(cx: &mut App, run: impl FnOnce(Option<Entity<Workbench>>, &mut Window, &mut App)) {
    let windows = crate::project_windows(cx);
    let active = cx.active_window().filter(|window| windows.contains(window));
    let none = || crate::ProjectsWindow::find(cx).map(Into::into);
    if let Some(window) = active.or(windows.first().copied()).or_else(none) {
        let ran = window.update(cx, |_, window, cx| run(crate::front_workbench(window, cx), window, cx));
        if let Err(error) = ran {
            log::error!("cannot tell of an update: {error}");
        }
    }
}
