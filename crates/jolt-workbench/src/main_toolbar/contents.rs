// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainToolbar.kt.

//! What is in the main toolbar, and where, with the user's changes.

use std::rc::Rc;

use gpui::{App, Global, SharedString};
use jolt_actions::customization::{Component, Item};
use jolt_settings::customization::Customization;
use jolt_settings::keymap::Keymaps;
use jolt_ui::popup_menu::ActionAvailability;

use super::{MainToolbarModel, ToolbarWidget, has_settings};

/// The toolbar's group (`MAIN_TOOLBAR_ID`).
pub const GROUP: &str = "MainToolbarNewUI";

/// `main.toolbar.title`, which the changes remember the group by.
pub fn title(cx: &App) -> SharedString {
    super::bundle("KeyMapBundle", "main.toolbar.title", &[], cx).into()
}

/// A part of the toolbar.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolbarItem {
    Widget(ToolbarWidget),
    /// Another action the user has added, or a group, whose button opens it.
    Action(ToolbarAction),
    Separator,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolbarAction {
    pub id: SharedString,
    pub text: SharedString,
    pub icon: SharedString,
    /// What is in a group.
    pub menu: Option<Rc<Vec<jolt_actions::MenuEntry>>>,
    /// Its place among all items, which its focus goes by.
    pub index: usize,
}

/// The items of `MainToolbarLeft`, `MainToolbarCenter` and `MainToolbarRight`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolbarContents(pub [Vec<ToolbarItem>; 3]);

impl Default for ToolbarContents {
    fn default() -> Self {
        use ToolbarWidget::{File, Project, RunConfiguration, SearchEverywhere, Settings, Vcs};
        let widgets = |widgets: &[ToolbarWidget]| widgets.iter().map(|&widget| ToolbarItem::Widget(widget)).collect();
        Self([widgets(&[Project, Vcs]), widgets(&[File]), widgets(&[RunConfiguration, SearchEverywhere, Settings])])
    }
}

/// The contents that all windows show, kept as working them out goes through all the group's actions.
struct Shown(Rc<ToolbarContents>);

impl Global for Shown {}

/// Looks again at what is in the toolbar, after the keymap or the user's changes are others.
pub fn update(cx: &mut App) {
    let contents = ToolbarContents::current(cx);
    cx.set_global(Shown(Rc::new(contents)));
}

/// The part of the toolbar that Jolt draws itself for an action or a group.
fn widget(id: &str) -> Option<ToolbarWidget> {
    Some(match id {
        "main.toolbar.Project" => ToolbarWidget::Project,
        "main.toolbar.git.Branches" => ToolbarWidget::Vcs,
        "main.toolbar.Filename" => ToolbarWidget::File,
        "NewUiRunWidget" => ToolbarWidget::RunConfiguration,
        "SearchEverywhere" => ToolbarWidget::SearchEverywhere,
        "SettingsEntryPoint" => ToolbarWidget::Settings,
        _ => return None,
    })
}

/// What Jolt has nothing for: the widget of a merge or rebase, and the targets to run on.
const LEFT_OUT: [&str; 2] = ["main.toolbar.git.MergeRebase", "ExecutionTargetsToolbarGroup"];

impl ToolbarContents {
    pub fn get(cx: &App) -> Rc<Self> {
        cx.try_global::<Shown>().map(|shown| shown.0.clone()).unwrap_or_default()
    }

    /// Those with the changes made in the Customize Toolbar dialog.
    fn current(cx: &App) -> Self {
        let Some(system) = cx.try_global::<Keymaps>().map(|keymaps| keymaps.active.clone()) else { return Self::default() };
        let schema = Customization::schema(cx);
        let Some(toolbar) = system.corrected_group(GROUP, &title(cx), &schema) else { return Self::default() };
        let mut index = 0;
        let mut add = |item: &Item, items: &mut Vec<ToolbarItem>| {
            let component = &item.component;
            let Some(id) = component.action_id() else { return items.push(ToolbarItem::Separator) };
            if let Some(widget) = widget(id) {
                // The second of two widgets would have the first one's popup and focus.
                return items.push(ToolbarItem::Widget(widget));
            }
            index += 1;
            // `ActionButton.getFallbackIcon`.
            let icon = jolt_settings::customization::action_icon(id, &schema, &system);
            items.push(ToolbarItem::Action(ToolbarAction {
                id: id.to_owned().into(),
                text: system.component_text(component).into(),
                icon: icon.unwrap_or_else(|| jolt_settings::customize_toolbar::UNKNOWN_ICON.into()),
                menu: matches!(component, Component::Group { .. }).then(|| Rc::new(system.registry.menu_of(item, None))),
                index: index - 1,
            }));
        };
        let mut sections = toolbar.children.iter().map(|section| {
            let mut items = Vec::new();
            section.children.iter().for_each(|item| expand(item, &mut |item| add(item, &mut items)));
            items
        });
        let mut next = || sections.next().unwrap_or_default();
        let mut contents = Self([next(), next(), next()]);
        contents.leave_one_of_each_widget();
        contents
    }

    /// A widget has one popup and one focus: added again, it stays where it is first.
    fn leave_one_of_each_widget(&mut self) {
        let mut seen = Vec::new();
        for items in &mut self.0 {
            items.retain(|item| {
                let ToolbarItem::Widget(widget) = item else { return true };
                let is_first = !seen.contains(widget);
                seen.push(*widget);
                is_first
            });
        }
    }

    /// The action whose place is `index`.
    pub fn action(&self, index: usize) -> Option<&ToolbarAction> {
        self.0.iter().flatten().find_map(|item| match item {
            ToolbarItem::Action(action) if action.index == index => Some(action),
            _ => None,
        })
    }

    /// Those that show now, with separators only between others.
    pub fn shown(&self, model: &MainToolbarModel, cx: &App) -> [Vec<ToolbarItem>; 3] {
        let shows = |item: &&ToolbarItem| match item {
            ToolbarItem::Widget(ToolbarWidget::Vcs) => model.branch.is_some(),
            ToolbarItem::Widget(ToolbarWidget::Server) => model.server.is_some(),
            ToolbarItem::Widget(ToolbarWidget::File) => model.file.is_some(),
            ToolbarItem::Widget(ToolbarWidget::Settings) => has_settings(cx),
            ToolbarItem::Action(action) => {
                crate::main_menu::present_at_focus(&action.id, &action.text, cx).is_none_or(|presentation| presentation.visible)
            }
            _ => true,
        };
        // After the branch. It isn't among what the user can take away, as it only shows while there is no connection.
        let server = ToolbarItem::Widget(ToolbarWidget::Server);
        let mut items: [Vec<&ToolbarItem>; 3] = self.0.each_ref().map(|items| items.iter().collect());
        let is_before = |item: &&ToolbarItem| matches!(item, ToolbarItem::Widget(ToolbarWidget::Vcs | ToolbarWidget::Project));
        let place = items[0].iter().rposition(is_before).map_or(0, |at| at + 1);
        items[0].insert(place, &server);
        items.map(|items| {
            let mut shown: Vec<ToolbarItem> = Vec::new();
            for item in items.into_iter().filter(shows) {
                let is_needless = shown.last().is_none_or(|last| *last == ToolbarItem::Separator);
                if *item != ToolbarItem::Separator || !is_needless {
                    shown.push(item.clone());
                }
            }
            if shown.last() == Some(&ToolbarItem::Separator) {
                shown.pop();
            }
            shown
        })
    }
}

/// An item's own component, or what is in a group that isn't a popup.
fn expand(item: &Item, add: &mut dyn FnMut(&Item)) {
    match &item.component {
        Component::Group { id, .. } if LEFT_OUT.contains(&id.as_str()) => {}
        Component::Action(id) if LEFT_OUT.contains(&id.as_str()) => {}
        Component::Group { id, popup: false, .. } if widget(id).is_none() => item.children.iter().for_each(|child| expand(child, add)),
        _ => add(item),
    }
}

impl ToolbarAction {
    /// Whether it can be performed now, and whether it is a toggle that is on.
    pub fn state(&self, cx: &App) -> jolt_ui::popup_menu::ActionState {
        match &self.menu {
            Some(_) => jolt_ui::popup_menu::ActionState { enabled: true, selected: false },
            None => ActionAvailability::in_toolbar(&self.id, &self.text, cx),
        }
    }

    /// Whether Jolt can't perform it at all.
    pub fn is_unported(&self, cx: &App) -> bool {
        let presentation = crate::main_menu::present_at_focus(&self.id, &self.text, cx);
        self.menu.is_none() && presentation.map_or(!self.state(cx).enabled, |presentation| presentation.unported)
    }
}

#[cfg(test)]
mod tests {
    use jolt_actions::ActionSystem;
    use jolt_actions::customization::{EditedGroup, Node};

    use super::*;
    use crate::branch_widget::BranchWidget;
    use crate::main_toolbar::ServerWidget;

    fn model(branch: bool) -> MainToolbarModel {
        MainToolbarModel {
            project_name: "Jolt".into(),
            branch: branch.then(|| BranchWidget { icon: "expui/general/vcs.svg", text: "master".into(), tooltip: None }),
            server: None,
            branch_place: Default::default(),
            stored_color: None,
            file: None,
            gradient: false,
            subject: crate::main_toolbar::ToolbarSubject::Project,
            popup: None,
        }
    }

    fn names(items: &[ToolbarItem]) -> Vec<String> {
        let name = |item: &ToolbarItem| match item {
            ToolbarItem::Widget(widget) => format!("{widget:?}"),
            ToolbarItem::Action(action) => action.id.to_string(),
            ToolbarItem::Separator => "-".into(),
        };
        items.iter().map(name).collect()
    }

    #[gpui::test]
    fn the_toolbar_has_what_the_user_put_there(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().expect("a folder");
        jolt_settings::use_test_folder(folder.path().join("settings"));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            let system = Rc::new(ActionSystem::load_bundled("$default"));
            cx.set_global(Keymaps { bundled: system.clone(), active: system.clone() });
            update(cx);
            let before = ToolbarContents::get(cx);
            assert_eq!(names(&before.0[2]), ["RunConfiguration", "SearchEverywhere", "Settings"]);
            // The separator after the branch is needless, as nothing follows it.
            let shown = before.shown(&model(true), cx);
            assert_eq!(names(&shown[0]), ["Project", "Vcs"]);
            assert_eq!(names(&shown[1]), [""; 0]);
            let server = |branch| {
                let server = ServerWidget { name: "build".into(), color: Default::default(), tooltip: Default::default() };
                MainToolbarModel { server: Some(server), ..model(branch) }
            };
            assert_eq!(names(&before.shown(&server(true), cx)[0]), ["Project", "Vcs", "Server"]);
            assert_eq!(names(&before.shown(&server(false), cx)[0]), ["Project", "Server"]);

            let mut group = EditedGroup::new(GROUP, &title(cx), &Customization::schema(cx), &system).expect("the group");
            let key = |group: &EditedGroup, id: &str| {
                fn find(node: &Node, id: &str) -> Option<u64> {
                    let own = (node.component.action_id() == Some(id)).then_some(node.key);
                    own.or_else(|| node.children.iter().find_map(|child| find(child, id)))
                }
                find(group.root(), id).unwrap_or_else(|| panic!("no {id}"))
            };
            let search = key(&group, "SearchEverywhere");
            let actions = ["SaveAll", "main.toolbar.Project"].map(|id| Component::Action(id.into()));
            let mut added = actions.to_vec();
            added.push(Component::Group { id: "HelpMenu".into(), name: "Help".into(), popup: true });
            group.add(search, added, &system);
            let run = key(&group, "NewUiRunWidget");
            group.remove(&[run]);
            group.set_icon("SaveAll", Some("Back".into()));
            Customization::set(group.optimize(&system), cx);
            update(cx);
            let after = ToolbarContents::get(cx);
            // The project's widget is there already.
            assert_eq!(names(&after.0[2]), ["SearchEverywhere", "SaveAll", "HelpMenu", "Settings"]);
            let (save, help) = (after.action(0).expect("the first"), after.action(1).expect("the second"));
            assert_eq!(save.icon.as_ref(), "expui/general/left.svg");
            assert!(save.menu.is_none());
            assert!(help.menu.as_ref().is_some_and(|menu| !menu.is_empty()));
            assert_eq!(help.icon.as_ref(), jolt_settings::customize_toolbar::UNKNOWN_ICON);
        });
    }
}
