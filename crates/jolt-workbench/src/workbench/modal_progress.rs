// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/openapi/progress/impl/PlatformTaskSupport.kt.

//! Work that the window waits for (`withModalProgress`): a panel over it shows how far it is, and can cancel it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AsyncWindowContext, Context, Entity, SharedString, Window};
use jolt_ui::progress_dialog::{ProgressDialog, UPDATES};

use super::Workbench;

#[derive(Clone, Default)]
struct Shown {
    text: SharedString,
    details: SharedString,
    fraction: Option<f64>,
}

/// What the work tells the panel, and is told by it.
#[derive(Clone)]
pub(crate) struct ModalProgress {
    shown: Rc<RefCell<Shown>>,
    /// Closed by cancelling.
    cancelled: async_channel::Receiver<()>,
}

impl ModalProgress {
    /// What is being done, to what, and how much of it is done, of 1, if that is known.
    pub fn set(&self, text: impl Into<SharedString>, details: impl Into<SharedString>, fraction: Option<f64>) {
        *self.shown.borrow_mut() = Shown { text: text.into(), details: details.into(), fraction };
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.is_closed()
    }

    /// Waits for `work`, or until the user cancels, which gives none.
    pub async fn unless_cancelled<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        use futures::future::{Either, select};
        let cancelled = self.cancelled.clone();
        let cancelled = std::pin::pin!(async move { cancelled.recv().await.is_err() });
        match select(std::pin::pin!(work), cancelled).await {
            Either::Left((done, _)) => Some(done),
            Either::Right(_) => None,
        }
    }
}

impl Workbench {
    /// Runs `work` while nothing in the project's windows can be used, then `done` with what came of it.
    pub(crate) fn run_modally<T: 'static>(
        &mut self,
        title: impl Into<SharedString>,
        work: impl AsyncFnOnce(ModalProgress, &mut AsyncWindowContext) -> T + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (cancel, cancelled) = async_channel::bounded::<()>(1);
        let progress = ModalProgress { shown: Default::default(), cancelled };
        let dialog = ProgressDialog::open(title, move |_| _ = cancel.close(), window, cx);
        self.wait_for(dialog, progress, work, done, window, cx);
    }

    /// As [`Self::run_modally`], for work that can't be cancelled.
    pub(crate) fn run_modally_to_the_end<T: 'static>(
        &mut self,
        title: impl Into<SharedString>,
        work: impl AsyncFnOnce(&mut AsyncWindowContext) -> T + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let progress = ModalProgress { shown: Default::default(), cancelled: async_channel::bounded::<()>(1).1 };
        let dialog = ProgressDialog::open_to_the_end(title, window, cx);
        self.wait_for(dialog, progress, async move |_, cx| work(cx).await, done, window, cx);
    }

    fn wait_for<T: 'static>(
        &mut self,
        dialog: Entity<ProgressDialog>,
        progress: ModalProgress,
        work: impl AsyncFnOnce(ModalProgress, &mut AsyncWindowContext) -> T + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modal_progress = Some(dialog.clone());
        cx.notify();
        let (updated, shown) = (dialog.downgrade(), progress.shown.clone());
        cx.spawn(async move |_, cx| {
            loop {
                let Shown { text, details, fraction } = shown.borrow().clone();
                if updated.update(cx, |dialog, cx| dialog.update(text, details, fraction, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(UPDATES).await;
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let result = work(progress, cx).await;
            this.update_in(cx, |this, window, cx| {
                this.close_modal_progress(dialog, window, cx);
                done(this, result, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn is_waiting(&self) -> bool {
        self.modal_progress.is_some()
    }

    fn close_modal_progress(&mut self, dialog: Entity<ProgressDialog>, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_progress = None;
        dialog.update(cx, |dialog, cx| dialog.closed(window, cx));
        cx.notify();
    }
}
