// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/progress/impl/PlatformTaskSupport.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/InfoAndProgressPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ProgressComponent.kt

//! The work a project window does in the background, which the status bar and the Processes popup
//! show.

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, SharedString, Task};

/// `ProgressUIUtil.DEFAULT_PROGRESS_DELAY_MILLIS`: shorter work doesn't show.
const SHOW_DELAY: Duration = Duration::from_millis(300);
/// `updateRequests`' throttle and `removeProgressRequests`' delay.
const UPDATE_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ProcessId(usize);

impl ProcessId {
    /// For the ids of its elements.
    pub fn number(self) -> usize {
        self.0
    }
}

/// What a process says of itself (`ProgressModel`).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Status {
    pub text: SharedString,
    pub details: SharedString,
    /// From 0 to 1; none if unknown.
    pub fraction: Option<f64>,
}

impl Status {
    /// `updateProgressNow`: the bar's value of 100, or none while it only shows that work goes on
    /// (`isPaintingIndeterminate`).
    pub fn percent(&self) -> Option<i32> {
        self.fraction.filter(|fraction| *fraction > 0.).map(|fraction| (fraction * 99. + 1.) as i32)
    }
}

#[derive(Clone)]
pub(crate) struct Process {
    pub id: ProcessId,
    pub title: SharedString,
    pub status: Status,
    /// Asks the work to stop; none if it can't be asked.
    cancel: Option<Rc<dyn Fn(&mut App)>>,
    /// It was asked to (`isStopping`).
    pub stopping: bool,
    shown: bool,
    finished: bool,
}

impl Process {
    /// Whether it has a cancel button (`isCancellable`).
    pub fn has_cancel(&self) -> bool {
        self.cancel.is_some()
    }

    /// Whether that button shows and works (`updateCancelButton`).
    pub fn cancellable(&self) -> bool {
        self.cancel.is_some() && !self.stopping
    }
}

#[derive(Default)]
pub(crate) struct BackgroundProcesses {
    processes: Vec<Process>,
    last_id: usize,
    update: Option<Task<()>>,
}

impl BackgroundProcesses {
    /// The processes to show, in the order they started.
    pub fn shown(&self) -> impl Iterator<Item = &Process> {
        self.processes.iter().filter(|process| process.shown)
    }

    /// `withBackgroundProgress`. End it with [`Self::finish`].
    pub fn start(
        &mut self,
        title: impl Into<SharedString>,
        cancel: Option<Rc<dyn Fn(&mut App)>>,
        status: Status,
        cx: &mut Context<Self>,
    ) -> ProcessId {
        self.last_id += 1;
        let id = ProcessId(self.last_id);
        self.processes.push(Process { id, title: title.into(), status, cancel, stopping: false, shown: false, finished: false });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOW_DELAY).await;
            this.update(cx, |this, cx| {
                if let Some(process) = this.processes.iter_mut().find(|process| process.id == id && !process.finished) {
                    process.shown = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        id
    }

    pub fn set_status(&mut self, id: ProcessId, status: Status, cx: &mut Context<Self>) {
        if let Some(process) = self.processes.iter_mut().find(|process| process.id == id)
            && process.status != status
        {
            process.status = status;
            self.changed(cx);
        }
    }

    pub fn finish(&mut self, id: ProcessId, cx: &mut Context<Self>) {
        let Some(process) = self.processes.iter_mut().find(|process| process.id == id) else { return };
        process.finished = true;
        self.changed(cx);
    }

    /// `cancelRequest`.
    pub fn cancel(&mut self, id: ProcessId, cx: &mut Context<Self>) {
        let Some(process) = self.processes.iter_mut().find(|process| process.id == id && process.cancellable()) else { return };
        process.stopping = true;
        if let Some(cancel) = process.cancel.clone() {
            // The work may finish the process at once.
            cx.defer(move |cx| cancel(cx));
        }
        cx.notify();
    }

    /// Shows changes together, a little later.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.update.is_some() {
            return;
        }
        self.update = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UPDATE_INTERVAL).await;
            this.update(cx, |this, cx| {
                this.update = None;
                this.processes.retain(|process| !process.finished);
                cx.notify();
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};

    #[test]
    fn the_bars_value() {
        let percent = |fraction| Status { fraction, ..Status::default() }.percent();
        assert_eq!(percent(None), None);
        assert_eq!(percent(Some(0.)), None);
        assert_eq!(percent(Some(0.5)), Some(50));
        assert_eq!(percent(Some(1.)), Some(100));
    }

    #[gpui::test]
    fn processes_show_late_and_go(cx: &mut TestAppContext) {
        let processes = cx.new(|_| BackgroundProcesses::default());
        let titles = |cx: &TestAppContext| processes.read_with(cx, |this, _| this.shown().map(|p| p.title.to_string()).collect::<Vec<_>>());
        let start =
            |title: &'static str, cx: &mut TestAppContext| processes.update(cx, |this, cx| this.start(title, None, Status::default(), cx));
        let (long, short) = (start("long", cx), start("short", cx));
        processes.update(cx, |this, cx| this.finish(short, cx));
        assert!(titles(cx).is_empty());
        cx.advance_clock(SHOW_DELAY);
        cx.run_until_parked_with_frame();
        assert_eq!(titles(cx), ["long"]);
        processes.update(cx, |this, cx| this.finish(long, cx));
        cx.advance_clock(UPDATE_INTERVAL);
        cx.run_until_parked_with_frame();
        assert!(titles(cx).is_empty());
    }

    #[gpui::test]
    fn cancelling_asks_once(cx: &mut TestAppContext) {
        let asked = Rc::new(std::cell::Cell::new(0));
        let cancel: Rc<dyn Fn(&mut App)> = Rc::new({
            let asked = asked.clone();
            move |_| asked.set(asked.get() + 1)
        });
        let processes = cx.new(|_| BackgroundProcesses::default());
        let id = processes.update(cx, |this, cx| this.start("x", Some(cancel), Status::default(), cx));
        for _ in 0..2 {
            processes.update(cx, |this, cx| this.cancel(id, cx));
        }
        cx.run_until_parked_with_frame();
        assert_eq!(asked.get(), 1);
        processes.read_with(cx, |this, _| assert!(this.processes[0].stopping));
    }
}
