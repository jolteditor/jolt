// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/IdleTracker.kt
// - platform/configuration-store-impl/src/SaveAndSyncHandlerImpl.kt (`listenIdleAndActivate`, `executeOnIdle`)

//! Saving files once the user has done nothing for a while.

use std::time::Instant;

use gpui::{App, Global};
use jolt_settings::GeneralOptions;

use crate::OpenProjects;
use crate::workbench::Workbench;

#[derive(Default)]
struct IdleTracker {
    last_activity: Option<Instant>,
    waiting: bool,
}

impl Global for IdleTracker {}

pub(crate) fn init(cx: &mut App) {
    cx.observe_keystrokes(|_, _, cx| user_activity(cx)).detach();
    cx.observe_global::<GeneralOptions>(user_activity).detach();
}

/// The user did something (`IdeEventQueue.isUserActivityEvent`: keys and the mouse's buttons, not its
/// moves), or a text changed: waits anew.
pub(crate) fn user_activity(cx: &mut App) {
    if GeneralOptions::save_after_idle(cx).is_none() {
        return;
    }
    let tracker = cx.default_global::<IdleTracker>();
    tracker.last_activity = Some(Instant::now());
    if std::mem::replace(&mut tracker.waiting, true) {
        return;
    }
    cx.spawn(async move |cx| {
        while let Some(left) = cx.update(time_left) {
            cx.background_executor().timer(left).await;
        }
    })
    .detach();
}

/// How long until the files are saved; none once they are, or aren't to be.
fn time_left(cx: &mut App) -> Option<std::time::Duration> {
    let delay = GeneralOptions::save_after_idle(cx);
    let tracker = cx.default_global::<IdleTracker>();
    if let (Some(delay), Some(last)) = (delay, tracker.last_activity) {
        let left = delay.saturating_sub(last.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
    }
    tracker.waiting = false;
    if delay.is_some() {
        save_all(cx);
    }
    None
}

/// `executeOnIdle`: saves the files of all projects.
fn save_all(cx: &mut App) {
    let projects: Vec<_> = cx.default_global::<OpenProjects>().0.iter().map(|project| project.window).collect();
    for window in cx.windows().into_iter().filter(|window| projects.contains(&window.window_id())) {
        if let Some(window) = window.downcast::<Workbench>() {
            window.update(cx, |workbench, window, cx| workbench.save_when_idle(window, cx)).ok();
        }
    }
}
