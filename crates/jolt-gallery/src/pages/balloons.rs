//! What shows over the frame without a window of its own.

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};
use jolt_ui::balloon::Position;
use jolt_ui::editor_hint::{EditorHint, HintLink, HintLinkColors};
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationBalloons, NotificationType};
use jolt_ui::parameter_info::{ParameterInfo, Signature};
use jolt_ui::rename_popup::{RenamePopup, RenamePopupEvent};
use jolt_ui::tool_window_balloon::{BalloonLink, BalloonPlace, MessageType, ToolWindowBalloon};

use crate::gallery::{Content, say};
use crate::specimen::{opened, section, still};

/// Shows a hint once asked to, over the window.
#[derive(Default)]
struct HintHost {
    hint: Option<(Hint, (f32, f32))>,
}

#[derive(Clone)]
enum Hint {
    Text(EditorHint),
    Parameters(ParameterInfo),
}

const LINE_HEIGHT: f32 = 22.;

impl Render for HintHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let hide = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.hint = None;
                cx.notify();
            })
            .ok();
        };
        let hint = self.hint.clone().map(|(hint, line)| match hint {
            Hint::Text(hint) => hint.render(line, LINE_HEIGHT, hide, window, cx),
            Hint::Parameters(info) => info.render(line, LINE_HEIGHT, Position::Above, hide, window, cx),
        });
        div().absolute().inset_0().children(hint)
    }
}

/// Shows a rename popup once asked to, over the window.
#[derive(Default)]
struct RenameHost {
    popup: Option<gpui::Entity<RenamePopup>>,
}

impl Render for RenameHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().absolute().inset_0().children(self.popup.clone())
    }
}

pub fn rename_popup(_: &mut Window, cx: &mut App) -> Content {
    let host = cx.new(|_| RenameHost::default());
    let shown = host.clone();
    Content::new(move |_, _| {
        let host = shown.clone();
        let button = opened("Rename", move |bounds, window, cx| {
            host.update(cx, |host, cx| {
                let popup = cx.new(|cx| RenamePopup::new("Session name:", "Local", bounds, window, cx));
                cx.subscribe(&popup, |host, _, event: &RenamePopupEvent, cx| match event {
                    RenamePopupEvent::Applied(name) => say(format!("Renamed to {name}"), cx),
                    RenamePopupEvent::Closed => {
                        host.popup = None;
                        cx.notify();
                    }
                })
                .detach();
                host.popup = Some(popup);
                cx.notify();
            });
        });
        vec![section("Above its target", vec![button])]
    })
    .over(host)
}

pub fn hints(_: &mut Window, cx: &mut App) -> Content {
    let host = cx.new(|_| HintHost::default());
    let shown = host.clone();
    Content::new(move |_, _| {
        let hint = |name: &'static str, hint: Hint| {
            let host = shown.clone();
            opened(name, move |bounds, _, cx| {
                let line = (f32::from(bounds.center().x), f32::from(bounds.top()));
                host.update(cx, |host, cx| {
                    host.hint = Some((hint.clone(), line));
                    cx.notify();
                });
            })
        };
        let text = |text: &'static str| EditorHint::new(text, Position::Above);
        let link = HintLink {
            text: "Show usages".into(),
            suffix: " ⌥F7".into(),
            run: Rc::new(|_, cx| say("Pressed Show usages", cx)),
            colors: HintLinkColors::Link,
        };
        let signature = |label: &'static str, current| Signature { label: label.into(), current: Some(current) };
        let overloads =
            ParameterInfo { signatures: vec![signature("x: f32, y: f32", 0..6), signature("point: Point<f32>", 0..17)], highlighted: 0 };
        let one = ParameterInfo {
            signatures: vec![signature("id: impl Into<ElementId>, label: impl Into<SharedString>", 25..56)],
            highlighted: 0,
        };
        vec![
            section(
                "Hints",
                vec![
                    hint("Text", Hint::Text(text("Cannot find declaration to go to"))),
                    hint("Link", Hint::Text(text("2 usages").link(link))),
                    hint("Error", Hint::Text(text("Cannot rename this element").error())),
                    hint("Warning", Hint::Text(text("The file is read-only").warning())),
                ],
            ),
            section("Parameter info", vec![hint("One signature", Hint::Parameters(one)), hint("Overloads", Hint::Parameters(overloads))]),
        ]
    })
    .over(host)
}

struct LabelHost {
    balloons: LabelBalloons<Self>,
}

impl Render for LabelHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        div().absolute().inset_0().children(self.balloons.render(&this, window, cx))
    }
}

pub fn balloons(_: &mut Window, cx: &mut App) -> Content {
    let tool_window = cx.new(|_| ToolWindowBalloon::default());
    let labels = cx.new(|_| LabelHost { balloons: LabelBalloons::new(|host: &mut LabelHost| &mut host.balloons) });
    let (shown_tool_window, shown_labels) = (tool_window.clone(), labels.clone());
    Content::new(move |_, _| {
        let tool_window = |name: &'static str, kind: MessageType, text: &'static str| {
            let host = shown_tool_window.clone();
            opened(name, move |bounds, _, cx| {
                let point = gpui::point(bounds.right(), bounds.center().y);
                let target = Rc::new(move |_: &Window, _: &App| Some(BalloonPlace { point, position: Some(Position::AtRight) }));
                let links =
                    ["Show details", "Undo"].map(|text| BalloonLink::action(text, move |_, cx| say(&format!("Pressed {text}"), cx)));
                host.update(cx, |host, cx| host.show(None, text.into(), kind, links.into(), target, cx));
            })
        };
        let label = |name: &'static str, kind: MessageType, side: Position, text: &'static str| {
            let host = shown_labels.clone();
            opened(name, move |bounds, window, cx| {
                let (center, middle) = (bounds.center().x, bounds.center().y);
                let at = match side {
                    Position::Below => gpui::point(center, bounds.bottom()),
                    Position::Above => gpui::point(center, bounds.top()),
                    Position::AtLeft => gpui::point(bounds.left(), middle),
                    Position::AtRight => gpui::point(bounds.right(), middle),
                };
                host.update(cx, |host, cx| {
                    host.balloons.show_message(kind, text, at, side, Duration::from_secs(5), window, cx);
                });
            })
        };
        vec![
            section(
                "Beside a tool window's button",
                vec![
                    tool_window("Information", MessageType::Info, "Build finished"),
                    tool_window("Warning", MessageType::Warning, "Build finished with 2 warnings"),
                    tool_window("Error", MessageType::Error, "Build failed"),
                ],
            ),
            section(
                "Labels",
                vec![
                    label("Below", MessageType::Info, Position::Below, "Copied"),
                    label("Above", MessageType::Warning, Position::Above, "The name is taken"),
                    label("At the left", MessageType::Error, Position::AtLeft, "Error"),
                    label("At the right", MessageType::Error, Position::AtRight, "Cannot read the file"),
                ],
            )
            .note("They go by themselves."),
        ]
    })
    .over(tool_window)
    .over(labels)
}

pub fn notifications(window: &mut Window, cx: &mut App) -> Content {
    let mut new = |notification: Notification| {
        cx.new(|cx| {
            let mut balloons = NotificationBalloons::new(window, cx);
            balloons.notify(notification, cx);
            balloons
        })
    };
    let action = |text: &'static str| NotificationAction::expiring(text, move |_, cx| say(format!("Pressed {text}"), cx));
    let information = Notification::new("gallery", "Update available", "Jolt 0.2 can be installed.", NotificationType::Information);
    let warning = Notification::new("gallery", "Large file", "The file has <b>40 MB</b>. It opens read-only.", NotificationType::Warning);
    let error = Notification::new(
        "gallery",
        "Push rejected",
        "The remote branch has commits that the local one doesn't have. Update it, then push again.",
        NotificationType::Error,
    );
    let shown = [
        ("Information", new(Notification { actions: vec![action("Update"), action("What's new")], ..information.clone() })),
        ("Suggestion", new(Notification { actions: vec![action("Update"), action("Later")], suggestion: true, ..information.clone() })),
        (
            "Many actions",
            new(Notification {
                actions: ["Reload", "Compare with the disk", "Keep the changes", "Ignore"].map(action).into(),
                ..warning.clone()
            }),
        ),
        ("Warning", new(warning)),
        ("Error", new(Notification { actions: vec![action("Update project")], ..error })),
    ];
    let (install, remind) = ("Install it now and restart the application", "Remind me about it at some later time");
    let mut wide = |button: &'static str, link: &'static str| {
        new(Notification { actions: vec![action(button), action(link)], suggestion: true, ..information.clone() })
    };
    let wide = [("Button", wide(install, "Later")), ("Link", wide("Update", remind)), ("Both", wide(install, remind))];
    // Numbered, a suggestion for each `s`.
    let mut several = |name: &'static str, kinds: &str| {
        let balloons = cx.new(|cx| {
            let mut balloons = NotificationBalloons::new(window, cx);
            for (index, kind) in kinds.chars().enumerate() {
                let (number, kind) = (index + 1, kind == 's');
                let text = format!("The text of number {number}.");
                let notification = Notification::new("gallery", format!("Title {number}"), text, NotificationType::Information);
                balloons.notify(Notification { suggestion: kind, ..notification }, cx);
            }
            balloons
        });
        (name, balloons)
    };
    let folded = [several("One more", "tttt"), several("Several more", "tttttt"), several("Of two kinds", "ttsst")];
    let mut long = |lines: usize, expanded: bool, cx: &mut App| {
        let text = (1..=lines).map(|line| format!("Line {line}")).collect::<Vec<_>>().join("<br>");
        cx.new(|cx| {
            let mut balloons = NotificationBalloons::new(window, cx);
            balloons.notify(Notification::new("gallery", "Files changed", text, NotificationType::Information), cx);
            balloons.expand_all(expanded, cx);
            balloons
        })
    };
    let long = [("Shortened", long(14, false, cx)), ("Whole", long(8, true, cx)), ("Longer than ten lines", long(14, true, cx))];
    Content::new(move |_, _| {
        // They stack up at the bottom right of what they are in.
        let specimens = shown.iter().map(|(name, balloons)| still(*name, div().relative().w(px(400.)).h(px(140.)).child(balloons.clone())));
        let specimens = specimens.collect();
        let wide = wide.iter().map(|(name, balloons)| still(*name, div().relative().w(px(400.)).h(px(140.)).child(balloons.clone())));
        let long = long.iter().map(|(name, balloons)| still(*name, div().relative().w(px(400.)).h(px(260.)).child(balloons.clone())));
        let folded = folded.iter().map(|(name, balloons)| still(*name, div().relative().w(px(400.)).h(px(400.)).child(balloons.clone())));
        vec![
            section("Notifications", specimens).note("The buttons at the top right show while the mouse is over one."),
            section("Too wide actions", wide.collect())
                .note("A button and a link are shortened to fit. Their tooltips have the whole texts."),
            section("Long texts", long.collect()).note("The arrow shows the whole text, or shortens it. Ten lines show at most."),
            section("More", folded.collect()).note("Three show at once. Older ones are counted under the next of their kind."),
        ]
    })
}
