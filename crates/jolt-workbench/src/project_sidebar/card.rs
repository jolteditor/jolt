//! What shows beside a project under the mouse.

use std::path::PathBuf;

use gpui::{App, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_ui::current_theme::{popup, window as window_theme};
use jolt_ui::fonts::small_font_size;
use jolt_ui::help_tooltip::{Alignment, HelpTooltip, PopupPanel};
use jolt_ui::{ActiveTheme as _, icon};

use super::listing::{CloneRow, Row};
use super::{BRANCH, this_computer};
use crate::OpenProjects;
use crate::cloning::CloneState;

/// What shows beside a project under the mouse: its name, its folder, its branch and how much is changed in it.
pub(super) fn card(row: &Row) -> HelpTooltip {
    let root = row.root.clone();
    card_with(row.name.clone(), row.root.clone(), move |cx| {
        let line = |branch: Option<SharedString>, more: SharedString| Some(branch.map(|text| CardLine { icon: Some(BRANCH), text, more }));
        if let Some(waiting) = cx.global::<OpenProjects>().0.iter().find(|project| project.is_waiting && project.root == root) {
            return line(waiting.branch.clone(), "Not loaded".into());
        }
        let workbench = OpenProjects::at(&root, cx)?.workbench.upgrade()?;
        let workbench = workbench.read(cx);
        if !workbench.is_trusted() {
            let branch = workbench.toolbar().branch.as_ref()?;
            return Some(Some(CardLine { icon: Some(branch.icon), text: branch.text.clone(), more: "".into() }));
        }
        let changes = match workbench.changed_files(cx) {
            0 => "No changes".to_owned(),
            1 => "1 changed file".to_owned(),
            count => format!("{count} changed files"),
        };
        line(workbench.toolbar().branch.as_ref().map(|branch| branch.text.clone()), changes.into())
    })
}

/// The same for one that is being cloned, with what git is doing.
pub(super) fn clone_card(row: &CloneRow) -> HelpTooltip {
    let cloning = row.cloning.downgrade();
    card_with(row.name.clone(), row.root.clone(), move |cx| {
        let cloning = cloning.upgrade()?;
        let cloning = cloning.read(cx);
        let text = match cloning.state() {
            CloneState::Running => cloning.line().clone(),
            CloneState::Failed(error) => error.lines().next().unwrap_or_default().to_owned().into(),
            CloneState::Done => cloning.status(),
        };
        Some(Some(CardLine { icon: None, text, more: SharedString::default() }))
    })
}

/// The last line of a project's card.
#[derive(Clone)]
struct CardLine {
    icon: Option<&'static str>,
    text: SharedString,
    more: SharedString,
}

/// The same for one that isn't open.
pub(super) fn closed_card(name: SharedString, root: PathBuf) -> HelpTooltip {
    card_with(name, root, |_| Some(None))
}

/// A project's card. `last` gives its last line, if it has one; there is no card once it gives nothing.
fn card_with(name: SharedString, root: PathBuf, last: impl Fn(&App) -> Option<Option<CardLine>> + 'static) -> HelpTooltip {
    const WIDTH: f32 = 340.;
    const PADDING: (f32, f32) = (12., 10.);
    const LINE: f32 = 22.;
    const GAP: f32 = 4.;
    let panel = move |_: &mut Window, cx: &mut App| {
        let last = last(cx)?;
        let (name, path) = (name.clone(), SharedString::from(crate::project_widget::path_to_display(&root)));
        let lines = if last.is_some() { 3. } else { 2. };
        let render = move |_: &mut Window, cx: &mut App| {
            let theme = cx.theme();
            let muted = window_theme::info_foreground(theme);
            let small = small_font_size(theme.ui_font_size);
            let line = || div().h(px(LINE)).flex().items_center().gap(px(8.));
            div()
                .size_full()
                .px(px(PADDING.0))
                .py(px(PADDING.1))
                .flex()
                .flex_col()
                .gap(px(GAP))
                .bg(popup::background(theme))
                .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
                .text_size(theme.ui_font_size)
                .text_color(window_theme::foreground(theme))
                .child(
                    line()
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(name.clone()))
                        .child(div().flex_none().text_size(small).text_color(muted).child(this_computer())),
                )
                .child(line().child(div().min_w_0().truncate().text_color(muted).child(path.clone())))
                .children(last.clone().map(|last| {
                    line()
                        .children(last.icon.map(|path| icon(path).size(px(16.))))
                        .child(div().min_w_0().truncate().child(last.text))
                        .child(div().flex_none().text_color(muted).child(last.more))
                }))
                .into_any_element()
        };
        let size = gpui::size(px(WIDTH), px(lines * LINE + (lines - 1.) * GAP + 2. * PADDING.1));
        Some(PopupPanel { size, render: std::rc::Rc::new(render) })
    };
    HelpTooltip::panel(panel).location(Alignment::Right).ends_with_press()
}
