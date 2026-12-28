//! Labels that also show how something is going.

use gpui::{App, AppContext as _, Entity, IntoElement as _, ParentElement as _, Styled as _, Window, div, px};
use jolt_ui::button::Button;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme;
use jolt_ui::diff_status::DiffStatus;
use jolt_ui::error_label::ErrorLabel;
use jolt_ui::spinning_icon::BusyIcon;
use jolt_ui::status_panel::StatusPanel;
use jolt_ui::text_with_progress::TextWithProgress;

use crate::gallery::Content;
use crate::specimen::{section, still};

const WIDTH: f32 = 260.;

pub fn labels(_: &mut Window, cx: &mut App) -> Content {
    let status = |end: &dyn Fn(jolt_ui::status_panel::StatusAction, &mut App), cx: &mut App| {
        let panel = cx.new(|_| StatusPanel::default());
        let action = panel.update(cx, |panel, cx| panel.progress(true, cx));
        end(action, cx);
        panel
    };
    let statuses = [
        ("In progress", status(&|_, _| {}, cx)),
        ("An error", status(&|action, cx| action.failed("Can't connect to the server", cx), cx)),
        ("Done", status(&|action, cx| action.done_with("Connected", cx), cx)),
    ];
    let mut busy = BusyIcon::default();
    busy.set(true, cx);
    let tried = cx.new(|_| StatusPanel::default());
    let foreground = current_theme::window::foreground(jolt_ui::ActiveTheme::theme(cx));
    let height = ColoredCell::preferred_height(cx);
    let text = ColoredCell::new(height).append(Fragment::new("Collecting data...", foreground));
    let progress: [Entity<TextWithProgress>; 2] = [true, false].map(|loading| {
        cx.new(|cx| {
            let mut label = TextWithProgress::new(text.clone(), height, cx);
            label.set_loading(loading, cx);
            label
        })
    });
    Content::new(move |_, cx| {
        let theme = jolt_ui::ActiveTheme::theme(cx);
        let label = |id: &'static str| ErrorLabel::new(id, "Shared profile");
        let wrong = |id: &'static str| label(id).error("The name is taken", ErrorLabel::red(cx));
        let wide = |panel: &Entity<StatusPanel>| div().w(px(WIDTH)).child(panel.clone());
        let try_it = |id: &'static str, text: &'static str, works: bool| {
            let panel = tried.clone();
            Button::new(id, text).on_click(move |_, _, cx| {
                let action = panel.update(cx, |panel, cx| panel.progress(true, cx));
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    cx.update(
                        |cx| if works { action.done_with("Connected", cx) } else { action.failed("Can't connect to the server", cx) },
                    );
                })
                .detach();
            })
        };
        let buttons = div().flex().child(try_it("works", "Connect", true)).child(try_it("fails", "Connect Wrongly", false));
        let with_text = |label: &Entity<TextWithProgress>| div().w(px(160.)).child(label.clone());
        vec![
            section(
                "With an error",
                vec![
                    still("Without one", label("right")),
                    still("An error", wrong("wrong")),
                    still("With an icon", wrong("icon").icon("expui/nodes/folder.svg")),
                    still("In the middle", wrong("middle").centered_in(160.)),
                ],
            ),
            section("Status", statuses.iter().map(|(name, panel)| still(*name, wide(panel))).collect()),
            section(
                "What a comparison found",
                vec![
                    still("A count", DiffStatus::new(Some("3 differences".into()))),
                    still("At work", DiffStatus::new(None).busy(&busy)),
                    still("At work again", DiffStatus::new(Some("3 differences".into())).busy(&busy)),
                    still(
                        "All resolved",
                        DiffStatus::new(Some("All changes have been processed".into()))
                            .icon("expui/general/greenCheckmark.svg")
                            .color(theme.color_or("VersionControl.Merge.Status.NoConflicts.foreground", 0x57965C)),
                    ),
                ],
            ),
            section(
                "Try a status",
                vec![still(
                    "Two outcomes",
                    div().flex().flex_col().gap(px(8.)).child(buttons).child(wide(&tried).h(px(21.))).into_any_element(),
                )],
            ),
            section("Text with progress", vec![still("Running", with_text(&progress[0])), still("Done", with_text(&progress[1]))]),
        ]
    })
}
