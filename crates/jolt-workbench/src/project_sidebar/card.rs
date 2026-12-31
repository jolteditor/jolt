//! What shows beside a project under the mouse.

use gpui::{App, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_ui::current_theme::{popup, window as window_theme};
use jolt_ui::fonts::small_font_size;
use jolt_ui::help_tooltip::{Alignment, HelpTooltip, PopupPanel};
use jolt_ui::{ActiveTheme as _, icon};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::listing::{CloneRow, Row};
use super::{BRANCH, ProjectSidebar, machine_name};
use crate::OpenProjects;
use crate::cloning::CloneState;

/// What shows beside a project under the mouse: its name, its folder, its branch and how much is changed in it.
pub(super) fn card(list: &ProjectSidebar, row: &Row) -> HelpTooltip {
    let (root, read) = (row.root.clone(), list.read_branch(&row.root));
    card_with(row.name.clone(), row.root.clone(), move |cx| {
        let line = |branch: Option<SharedString>, more: SharedString| Some(branch.map(|text| CardLine { icon: Some(BRANCH), text, more }));
        if let Some(waiting) = cx.global::<OpenProjects>().0.iter().find(|project| project.is_waiting && project.root == root) {
            return line(waiting.branch.clone(), "Not loaded".into());
        }
        let workbench = OpenProjects::at(&root, cx)?.workbench.upgrade()?;
        let workbench = workbench.read(cx);
        if !workbench.is_trusted() {
            let safe_mode = workbench.toolbar().branch.as_ref()?;
            if read.is_some() {
                return line(read.clone(), safe_mode.text.clone());
            }
            return Some(Some(CardLine { icon: Some(safe_mode.icon), text: safe_mode.text.clone(), more: "".into() }));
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

/// The same for one that isn't open, with its branch.
pub(super) fn closed_card(list: &ProjectSidebar, name: SharedString, root: &MachinePath) -> HelpTooltip {
    let branch = list.read_branch(root).map(|text| CardLine { icon: Some(BRANCH), text, more: SharedString::default() });
    card_with(name, root.to_owned(), move |_| Some(branch.clone()))
}

/// The same for a worktree, open or not.
pub(super) fn worktree_card(list: &ProjectSidebar, root: &MachinePath) -> HelpTooltip {
    let name = list.name_of_worktree(root);
    if let Some(row) = list.row(root) {
        return card(list, &Row { name, ..row.clone() });
    }
    closed_card(list, name, root)
}

/// A project's card. `last` gives its last line, if it has one; there is no card once it gives nothing.
fn card_with(name: SharedString, root: MachinePathBuf, last: impl Fn(&App) -> Option<Option<CardLine>> + 'static) -> HelpTooltip {
    const WIDTH: f32 = 340.;
    const PADDING: (f32, f32) = (12., 10.);
    const LINE: f32 = 22.;
    const GAP: f32 = 4.;
    let panel = move |_: &mut Window, cx: &mut App| {
        let last = last(cx)?;
        let machine = machine_name(&root.machine());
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
                        .child(div().flex_none().text_size(small).text_color(muted).child(machine.clone())),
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
