// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/diagnostic/IdeErrorsDialog.kt.

//! The dialog with a crash (`IdeErrorsDialog`): what happened, a comment, and what to do about it. It is the only window of its
//! program. There is one error, so what goes from one to the next is left out, and the list of what a report has.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Window,
};
use gpui::{div, px, size};
use jolt_ui::ActiveTheme as _;
use jolt_ui::balloon::Position;
use jolt_ui::dialog::{ButtonBounds, ButtonOrder, DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::text_area::TextArea;
use jolt_ui::text_field::TextField;
use jolt_ui::text_metrics::FontMetrics;
use jolt_ui::tool_window_balloon::MessageType;
use jolt_ui::wrapped_text::{self, Run, WrappedText};

use super::{Crash, Progress, Restarting};
use crate::updates;

/// DiagnosticBundle.properties: `error.list.title`, `error.dialog.comment.prompt`.
const TITLE: &str = "Internal Error";
const COMMENT: &str = "Comment on what you were doing when the exception occurred";
/// In place of the notice that comes with a report to JetBrains.
const NOTICE: &str = "This opens a public issue on GitHub in your browser. Nothing is sent until you submit it there.";

const REPORT: &str = "Report on GitHub";
const RESTART: &str = "Restart";
const RESTARTING: &str = "Restarting…";
const CLOSE: &str = "Close";
const COPY: &str = "Copy Details";
/// DiffBundle.properties: `patch.dialog.copy.change.command.balloon`.
const COPIED: &str = "Copied to clipboard";
/// As long as the balloons above the settings' schemes (`AbstractSchemesPanel.showStatus`).
const BALLOON_TIME: Duration = Duration::from_secs(5);

/// `createCenterPanel`: the panel's size, and its least.
const PANEL: (f32, f32) = (800., 400.);
const LEAST: (f32, f32) = (680., 400.);
/// Above and below the labels (`JBUI.insets(3, 0)`).
const LABEL_INSET: f32 = 3.;
/// Above each of the text areas (`emptyTop(5)`), and their margin.
const AREA_TOP: f32 = 5.;
const MARGIN: f32 = 2.;
const COMMENT_ROWS: usize = 5;
/// Around the notice: `accountRow`'s border above, without an account, and `bottomRow`'s below.
const NOTICE_TOP: f32 = 12.;
const NOTICE_BOTTOM: f32 = 6.;

struct CrashView {
    crash: Rc<Crash>,
    comment: Entity<TextField>,
    details: Entity<TextField>,
    balloons: LabelBalloons<Self>,
    restarting: Option<Restarting>,
}

fn label_height(cx: &App) -> f32 {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32
}

impl CrashView {
    fn new(crash: Rc<Crash>, cx: &mut Context<Self>) -> Self {
        let (comment, details) = (TextArea::field(cx), TextArea::field(cx));
        comment.update(cx, |field, _| field.set_empty_text(COMMENT));
        details.update(cx, |field, cx| {
            field.set_text(&crash.details(), cx);
            field.set_read_only(true);
            field.select_range(0, 0, cx);
        });
        let balloons = LabelBalloons::new(|this: &mut Self| &mut this.balloons);
        Self { crash, comment, details, balloons, restarting: None }
    }

    /// Tells above the button that the details are in the clipboard. IntelliJ's dialog has no such button; its patch viewer tells
    /// it so after a copy (`ApplyPatchViewer.copyChangeToClipboard`).
    fn tell_copied(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.tell(MessageType::Info, COPIED.into(), button, window, cx);
    }

    fn tell(&mut self, kind: MessageType, text: SharedString, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let at = gpui::point(button.center().x, button.top());
        self.balloons.show_message(kind, text, at, Position::Above, BALLOON_TIME, window, cx);
    }

    /// Starts Jolt again. The dialog stays until Jolt has a window, which can take a while, and when it doesn't get that far.
    fn restart(&mut self, button: ButtonBounds, window: &mut Window, cx: &mut Context<Self>) {
        match Restarting::start(&self.crash.projects) {
            Ok(restarting) => self.restarting = Some(restarting),
            Err(error) => {
                let text = format!("Cannot start {}: {error}", updates::product());
                return self.tell(MessageType::Error, text.into(), button.get(), window, cx);
            }
        }
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(super::POLL).await;
                let progress = view.update(cx, |view, _| view.restarting.as_mut().map(Restarting::progress));
                match progress {
                    Ok(Some(Progress::Starting)) => {}
                    Ok(Some(Progress::HasWindow)) => {
                        cx.update(|window, cx| DialogWrapper::close_window(DialogResult::Cancel, window, cx)).ok();
                        return;
                    }
                    Ok(Some(Progress::Ended)) => {
                        view.update_in(cx, |view, window, cx| {
                            view.restarting = None;
                            let text = format!("{} ended before it had a window", updates::product());
                            view.tell(MessageType::Error, text.into(), button.get(), window, cx);
                        })
                        .ok();
                        return;
                    }
                    Ok(None) | Err(_) => return,
                }
            }
        })
        .detach();
    }
}

impl Render for CrashView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (size, foreground) = (theme.ui_font_size, theme.color_or("Label.foreground", 0xDFE1E5));
        // `UIUtil.getContextHelpForeground`.
        let grey = theme.color_or("Label.infoForeground", 0x73767C);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: FontWeight::BOLD, ..font.clone() };
        // `error.list.message.blame.core`.
        let blame = vec![
            Run::new("Exception in ", font.clone(), foreground),
            Run::new(format!("{} core", updates::product()), bold, foreground),
            Run::new(".", font.clone(), foreground),
        ];
        // `error.list.message.info`.
        let when = format!("{}, occurred once", jolt_ui::date_format::pretty_date(self.crash.time, &chrono::Local::now()));
        let when = vec![Run::new(when, font.clone(), grey)];
        let notice = vec![Run::new(NOTICE, font, grey)];
        let label = |runs: Vec<Run>, window: &Window, cx: &App| {
            let width = wrapped_text::natural_width(&runs, size, window, cx).ceil() + 1.;
            WrappedText::new(runs, width, size)
        };
        let balloons = self.balloons.render(&cx.entity(), window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(balloons)
            .child(div().py(px(LABEL_INSET)).flex().justify_between().child(label(blame, window, cx)).child(label(when, window, cx)))
            .child(
                div().pt(px(AREA_TOP)).child(
                    div().h(px(TextArea::height(COMMENT_ROWS, MARGIN, cx))).child(TextArea::new(self.comment.clone()).margin(MARGIN)),
                ),
            )
            .child(div().pt(px(AREA_TOP)).flex_1().min_h_0().child(TextArea::new(self.details.clone()).margin(MARGIN)))
            .child(div().pt(px(NOTICE_TOP)).pb(px(NOTICE_BOTTOM)).child(label(notice, window, cx)))
    }
}

/// Shows the crash until its window is closed.
pub(super) fn run(crash: Crash) {
    crate::application().run(move |cx: &mut App| {
        crate::init_ui(cx);
        jolt_ui::text_field::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        open(Rc::new(crash), cx);
        #[cfg(feature = "debug-port")]
        crate::debug_port::start(cx);
        // As the Jolt that failed, a test instance stays behind.
        if !(cfg!(feature = "debug-port") && std::env::var("JOLT_BACKGROUND").as_deref() == Ok("1")) {
            cx.activate(true);
        }
    });
}

fn open(crash: Rc<Crash>, cx: &mut App) {
    let view = cx.new(|cx| CrashView::new(crash.clone(), cx));
    let north = label_height(cx) + 2. * LABEL_INSET;
    // `createActions`: the first is the one that reports; it is the last one elsewhere than on Windows.
    let texts = if cfg!(target_os = "windows") { [REPORT, RESTART, CLOSE] } else { [RESTART, CLOSE, REPORT] };
    let restart_bounds = ButtonBounds::default();
    let restarts = |view: &Entity<CrashView>| {
        let view = view.clone();
        move |cx: &App| view.read(cx).restarting.is_some()
    };
    let button = |text: &'static str| match text {
        REPORT => DialogButton::default(text),
        RESTART => {
            let (waits, told) = (restarts(&view), restarts(&view));
            DialogButton::new(text)
                .bounds_in(restart_bounds.clone())
                .enabled_when(move |cx| !waits(cx))
                .label_when(move |cx| if told(cx) { RESTARTING.into() } else { RESTART.into() })
        }
        _ => DialogButton::new(text),
    };
    let comment = view.read(cx).comment.clone();
    let focus = gpui::Focusable::focus_handle(comment.read(cx), cx);
    let copy_bounds = ButtonBounds::default();
    let copy = DialogButton::new(COPY).bounds_in(copy_bounds.clone());
    let (shown, restarts_at) = (view.clone(), restart_bounds.clone());
    let before_close = move |result: DialogResult, window: &mut Window, cx: &mut App| match result {
        // The dialog stays, so that Jolt can be started again after the report.
        DialogResult::Button(index) if texts[index] == REPORT => {
            cx.open_url(&super::issue(&crash, comment.read(cx).text()));
            false
        }
        DialogResult::Left(_) => {
            cx.write_clipboard(gpui::ClipboardKind::Standard, ClipboardItem::new_string(crash.details()));
            shown.update(cx, |view, cx| view.tell_copied(copy_bounds.get(), window, cx));
            false
        }
        DialogResult::Button(index) if texts[index] == RESTART => {
            shown.update(cx, |view, cx| view.restart(restarts_at.clone(), window, cx));
            false
        }
        _ => true,
    };
    let options = DialogOptions {
        content_min_size: Some(size(LEAST.0, north + LEAST.1)),
        buttons: texts.map(button).into(),
        button_order: ButtonOrder::AsGiven,
        left_buttons: vec![copy],
        focus: Some(focus),
        before_close: Some(Rc::new(before_close)),
        ..DialogOptions::new(format!("{} {TITLE}", updates::product()), view, size(PANEL.0, north + PANEL.1))
    };
    DialogWrapper::open_alone(options, |_, _| {}, cx);
}
