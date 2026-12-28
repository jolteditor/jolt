// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - updater/src/com/intellij/updater/SwingUpdaterUI.java
// - updater/resources/messages/UpdaterBundle.properties

//! The window that shows how an update of Jolt goes while there is no Jolt (`SwingUpdaterUI`), in a program of its own that
//! `jolt_update`'s helper starts. IntelliJ's is drawn by the system's look and feel, this one as Jolt's dialogs are.

use futures::StreamExt as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled as _,
    Window, div, px, size,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::button::{self, Button};
use jolt_ui::dialog::{DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::progress_bar::{self, ProgressBar};
use jolt_ui::text_metrics::{FontMetrics, java_string_width};
use jolt_update::window::{Answer, News, Stage};

use crate::updates;

/// UpdaterBundle.properties: `main.title`, `error.title`, `button.cancel`, `button.abort`, `button.continue`.
const TITLE: &str = "Update";
const ERROR_TITLE: &str = "Update Error";
const CANCEL: &str = "Cancel";
const ABORT: &str = "Abort";
const CONTINUE: &str = "Continue";
/// `confirm.abort`, of an update that isn't a patch.
const CONFIRM_ABORT: &str = "The update has not been installed yet.\nAre you sure you want to abort the operation?";

/// `FRAME_BORDER`, and the top of `BUTTONS_BORDER`.
const BORDER: f32 = 8.;
const BUTTONS_TOP: f32 = 5.;
/// `myFrame.setMinimumSize`.
const LEAST: (f32, f32) = (500., 50.);
/// Above and below the bar. The systems' bars are thick or have room around them, which this one hasn't: it has what the IDE's
/// own progress dialog gives it, `GridLayoutManager.DEFAULT_VGAP`.
const BAR_GAP: f32 = 5.;

/// Shows the update until the helper has no more news.
pub fn show() {
    let (sender, mut news) = futures::channel::mpsc::unbounded();
    std::thread::spawn(move || jolt_update::window::news().try_for_each(|news| sender.unbounded_send(news)));
    // The first tells which versions it is about.
    let Some(News::Versions { from, to }) = futures::executor::block_on(news.next()) else { return };
    // Jolt itself is in the Dock, before and after.
    crate::application_in_dock(false).run(move |cx: &mut App| {
        crate::init_ui(cx);
        let view = open(&from.to_string(), &to.to_string(), cx);
        #[cfg(feature = "debug-port")]
        crate::debug_port::start_beside(cx);
        if crate::takes_focus() {
            cx.activate(true);
        }
        cx.spawn(async move |cx| {
            while let Some(news) = news.next().await {
                cx.update(|cx| view.update(cx, |view, cx| view.hear(news, cx)));
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn open(from: &str, to: &str, cx: &mut App) -> Entity<UpdateView> {
    let view = cx.new(|cx| UpdateView::new(from, to, cx));
    let options = {
        let shown = view.read(cx);
        let content = size(shown.width(cx).max(LEAST.0), shown.height(cx));
        let closed = view.clone();
        DialogOptions {
            content_border: false,
            window_min_size: Some(size(LEAST.0, LEAST.1)),
            focus: Some(shown.focus.clone()),
            // `windowClosing`: only the helper closes it.
            before_close: Some(std::rc::Rc::new(move |_: DialogResult, _: &mut Window, cx: &mut App| {
                closed.update(cx, |view, cx| view.cancel(cx));
                false
            })),
            ..DialogOptions::new(TITLE, view.clone(), content)
        }
    };
    DialogWrapper::open_alone(options, |_, _| {}, cx);
    view
}

struct UpdateView {
    to: SharedString,
    /// `updating.x.to.y`.
    description: SharedString,
    stage: Stage,
    bar: Entity<ProgressBar>,
    focus: FocusHandle,
    /// Whether the user is asked whether to cancel.
    asks: bool,
    cancelled: bool,
}

fn is_before_start(stage: Stage) -> bool {
    matches!(stage, Stage::Waiting | Stage::Installing)
}

/// What a stage is called (`startProcess`): `preparing.update` and `reverting`, and two without a counterpart.
fn title(stage: Stage) -> String {
    match stage {
        Stage::Waiting => "Preparing Update…".into(),
        Stage::Installing => "Installing Update…".into(),
        Stage::Reverting => "Reverting…".into(),
        Stage::Starting => format!("Starting {}…", updates::product()),
    }
}

/// `showError`'s text. `see.log`, and `corrupted.reinstall` if not even the old version is left.
fn failure(to: &str, reason: &str, back: bool, log: Option<&str>) -> String {
    let product = updates::product();
    let mut text = format!("{product} {to} could not be installed: {reason}.");
    if !back {
        text += &format!("\n\nFiles may be corrupted. Please reinstall {product}.");
    }
    if let Some(log) = log {
        text += &format!("\n\nMore details in the log: {log}");
    }
    text
}

/// The helper's log, in the folder that has the folder of this program.
fn log() -> Option<String> {
    let log = std::env::current_exe().ok()?.parent()?.parent()?.join("update.log");
    log.is_file().then(|| log.display().to_string())
}

fn metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx)
}

impl UpdateView {
    fn new(from: &str, to: &str, cx: &mut Context<Self>) -> Self {
        Self {
            to: to.to_owned().into(),
            description: format!("Updating {} {from} to {to}", updates::product()).into(),
            stage: Stage::Waiting,
            bar: cx.new(|_| ProgressBar::default()),
            focus: cx.focus_handle(),
            asks: false,
            cancelled: false,
        }
    }

    fn width(&self, cx: &App) -> f32 {
        let theme = cx.theme();
        let text = java_string_width(&self.description, &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, cx);
        f32::from(text).ceil() + 2. * BORDER
    }

    fn height(&self, cx: &App) -> f32 {
        let lines = 2. * metrics(cx).height as f32 + progress_bar::HEIGHT + 2. * BAR_GAP;
        BORDER + lines + BUTTONS_TOP + button::height(cx) + BORDER
    }

    fn can_cancel(&self) -> bool {
        !self.cancelled && is_before_start(self.stage)
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Versions { .. } => {}
            News::Stage(stage) => {
                self.stage = stage;
                if stage == Stage::Starting {
                    // While this window is in front, Jolt's would open behind the others.
                    crate::instance::allow_activation();
                }
            }
            // Nobody is there to read it, so the old version tells it.
            News::Failed { .. } if cfg!(feature = "update-test") => cx.quit(),
            News::Failed { reason, back } => {
                let message = failure(&self.to, &reason, back, log().as_deref());
                let options = alert(ERROR_TITLE, message.into(), AlertIcon::Error, &["OK"], 0);
                show_alert(options, |_, _| jolt_update::window::answer(Answer::Read), cx);
            }
        }
        cx.notify();
    }

    /// `doCancel`.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.can_cancel() || self.asks {
            return;
        }
        self.asks = true;
        jolt_update::window::answer(Answer::Pause);
        let view = cx.entity();
        let answered = move |choice: Option<usize>, cx: &mut App| {
            view.update(cx, |view, cx| {
                view.asks = false;
                view.cancelled = choice == Some(0);
                jolt_update::window::answer(if view.cancelled { Answer::Abort } else { Answer::Continue });
                cx.notify();
            });
        };
        show_alert(alert(TITLE, CONFIRM_ABORT.into(), AlertIcon::Question, &[ABORT, CONTINUE], 1), answered, cx);
    }
}

fn alert(title: &str, message: SharedString, icon: AlertIcon, options: &[&'static str], default: usize) -> AlertOptions {
    let options = options.iter().map(|&option| option.into()).collect();
    AlertOptions { title: title.to_owned().into(), message, options, default, icon, do_not_ask: None, help: None }
}

/// Over the window.
fn show_alert(options: AlertOptions, on_close: impl FnOnce(Option<usize>, &mut App) + 'static, cx: &mut Context<UpdateView>) {
    let view = cx.entity_id();
    cx.defer(move |cx| {
        let bounds: Option<Bounds<Pixels>> =
            DialogWrapper::window_of(view, cx).and_then(|window| window.update(cx, |_, window, _| window.bounds()).ok());
        AlertDialog::show_over(options, bounds, move |choice, _, cx| on_close(choice, cx), cx);
    });
}

impl Render for UpdateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let metrics = metrics(cx);
        let foreground = cx.theme().color_or("Label.foreground", 0xDFE1E5);
        let label = |text: SharedString| {
            let text = div().absolute().left_0().top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height))).child(text);
            div().relative().flex_none().h(px(metrics.height as f32)).line_height(metrics.line_height()).whitespace_nowrap().child(text)
        };
        let cancel = Button::new("update-cancel", CANCEL)
            .focus_handle(self.focus.clone())
            .enabled(self.can_cancel())
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(BORDER))
            .text_color(foreground)
            .child(label(self.description.clone()))
            .child(div().flex_none().py(px(BAR_GAP)).child(self.bar.clone()))
            .child(label(title(self.stage).into()))
            // What a larger window has more is the process panel's.
            .child(div().flex_1())
            .child(div().flex_none().pt(px(BUTTONS_TOP)).flex().justify_end().child(cancel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_says_what_is_left() {
        let product = updates::product();
        assert_eq!(
            failure("0.2.0", "Jolt is still in use", true, None),
            format!("{product} 0.2.0 could not be installed: Jolt is still in use.")
        );
        assert_eq!(
            failure("0.2.0", "disk full", false, Some("/caches/update.log")),
            format!(
                "{product} 0.2.0 could not be installed: disk full.\n\nFiles may be corrupted. Please reinstall {product}.\n\n\
                 More details in the log: /caches/update.log"
            )
        );
    }

    #[test]
    fn only_an_update_under_way_can_be_cancelled() {
        let stages = [Stage::Waiting, Stage::Installing, Stage::Reverting, Stage::Starting];
        assert_eq!(stages.map(is_before_start), [true, true, false, false]);
    }
}
