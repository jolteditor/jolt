use gpui::{Modifiers, TestAppContext, VisualTestContext};
use jolt_actions::customization::CustomActionsSchema;
use jolt_util::machine_path::MachinePath;

use super::*;

const MAIN: &str = "MainToolbarNewUI";

/// A panel in a window, with the changes saved in a folder of the test's own.
struct Shown {
    panel: Entity<CustomizePanel>,
    cx: VisualTestContext,
    folder: tempfile::TempDir,
}

impl Shown {
    fn new(id: &'static str, cx: &mut TestAppContext) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        crate::storage::use_test_folder(folder.path().join("settings"));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            jolt_ui::tree::bind_keys(cx);
            cx.set_global(ActionKeystrokes(Rc::new(|id| {
                if id == "$Delete" { vec!["delete".into(), "ctrl-delete".into()] } else { Vec::new() }
            })));
            Customization::load(cx);
        });
        let panel = cx.update(|cx| CustomizePanel::new(id, "Toolbar", cx)).expect("a group");
        let shown = panel.clone();
        let (_, mut cx) = cx.add_window_view(|_, _| Host(shown));
        cx.simulate_resize(size(px(576.), px(1000.)));
        cx.update(|window, cx| window.focus(&panel.focus_handle(cx), cx));
        Self { panel, cx, folder }
    }

    /// The rows' names, each after as many dots as it is deep.
    fn rows(&mut self) -> Vec<String> {
        self.panel.read_with(&self.cx, |panel, cx| {
            let (group, tree) = (panel.group.borrow(), panel.tree.read(cx));
            let name = |key: u64| panel.system.component_text(&group.node(key).expect("a node").component);
            tree.rows().iter().map(|row| format!("{}{}", ".".repeat(row.depth - 1), name(row.id))).collect()
        })
    }

    fn row(&mut self, name: &str) -> u64 {
        let index = self.rows().iter().position(|row| row.trim_start_matches('.') == name).unwrap_or_else(|| panic!("no {name}"));
        self.panel.read_with(&self.cx, |panel, cx| panel.tree.read(cx).rows()[index].id)
    }

    fn select(&mut self, names: &[&str]) {
        let keys: Vec<_> = names.iter().map(|name| self.row(name)).collect();
        self.panel.update(&mut self.cx, |panel, cx| panel.tree.update(cx, |tree, cx| tree.select_many(keys, cx)));
    }

    fn selected(&mut self) -> Vec<String> {
        self.panel.read_with(&self.cx, |panel, cx| {
            let group = panel.group.borrow();
            panel.selection(cx).into_iter().map(|key| panel.system.component_text(&group.node(key).expect("a node").component)).collect()
        })
    }

    fn perform(&mut self, command: Command) {
        self.panel.update_in(&mut self.cx, |panel, window, cx| panel.perform(command, window, cx));
        self.cx.run_until_parked();
    }

    fn enabled(&mut self) -> Vec<Command> {
        self.panel.read_with(&self.cx, |panel, cx| Command::ALL.into_iter().filter(|command| panel.is_enabled(*command, cx)).collect())
    }

    fn apply(&mut self) {
        self.panel.update(&mut self.cx, |panel, cx| panel.apply(cx));
    }

    fn saved(&mut self) -> Rc<CustomActionsSchema> {
        self.cx.update(|_, cx| Customization::schema(cx))
    }
}

struct Host(Entity<CustomizePanel>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

#[gpui::test]
fn rows_are_removed_moved_and_restored(cx: &mut TestAppContext) {
    let mut shown = Shown::new(MAIN, cx);
    let first = shown.rows();
    assert_eq!(first[..3], ["Toolbar", ".Left", "..Project Widget"]);
    assert_eq!(shown.selected(), ["Toolbar"]);
    // The group itself takes no change, and nothing is there to restore.
    assert_eq!(shown.enabled(), []);
    shown.select(&["Search Everywhere"]);
    use Command::*;
    assert_eq!(shown.enabled(), [Add, AddSeparator, EditIcon, MoveUp, MoveDown, Remove]);
    shown.perform(MoveUp);
    assert_eq!(shown.selected(), ["Search Everywhere"]);
    let rows = shown.rows();
    let place = |name: &str, rows: &[String]| rows.iter().position(|row| row.trim_start_matches('.') == name).expect("a row");
    assert_eq!(place("Search Everywhere", &rows) + 1, place("Run Widget", &rows));
    shown.select(&["Project Widget"]);
    shown.perform(Remove);
    assert!(!shown.rows().contains(&"..Project Widget".to_owned()));
    assert_eq!(shown.selected(), [""; 0]);
    assert_eq!(shown.enabled(), [RestoreLastState, RestoreDefaults]);
    shown.apply();
    assert_eq!(shown.enabled(), [RestoreDefaults]);
    shown.select(&["Run Widget"]);
    shown.perform(Remove);
    shown.perform(RestoreLastState);
    assert!(shown.rows().contains(&"..Run Widget".to_owned()));
    assert!(!shown.rows().contains(&"..Project Widget".to_owned()));
    shown.perform(RestoreDefaults);
    assert_eq!(shown.rows(), first);
    assert!(!shown.saved().is_empty());
    shown.apply();
    assert!(shown.saved().is_empty());
}

#[gpui::test]
fn the_changes_are_there_in_the_next_session(cx: &mut TestAppContext) {
    let mut shown = Shown::new(MAIN, cx);
    shown.select(&["Project Widget"]);
    shown.perform(Command::Remove);
    shown.apply();
    let saved = shown.saved();
    assert!(!saved.is_empty());
    assert!(shown.folder.path().join("settings").exists());
    shown.cx.update(|_, cx| {
        Customization::load(cx);
        assert_eq!(*Customization::schema(cx), *saved);
    });
}

#[gpui::test]
fn keys_do_what_the_buttons_do(cx: &mut TestAppContext) {
    let mut shown = Shown::new(MAIN, cx);
    shown.cx.run_until_parked_with_frame();
    shown.select(&["Search Everywhere"]);
    let before = shown.rows();
    shown.cx.simulate_keystrokes("alt-up");
    assert_ne!(shown.rows(), before);
    shown.cx.simulate_keystrokes("alt-down");
    assert_eq!(shown.rows(), before);
    // Delete alone is left to speed search.
    shown.cx.simulate_keystrokes("delete");
    assert_eq!(shown.rows(), before);
    shown.cx.simulate_keystrokes("ctrl-delete");
    assert_eq!(shown.rows().len(), before.len() - 1);
}

#[gpui::test]
fn actions_are_added_after_the_selected_row(cx: &mut TestAppContext) {
    let mut shown = Shown::new(MAIN, cx);
    shown.select(&["Search Everywhere"]);
    shown.perform(Command::AddSeparator);
    let rows = shown.rows();
    let place = rows.iter().position(|row| row == "..Search Everywhere").expect("the row");
    assert!(rows[place + 1].contains("----"), "{rows:?}");
    shown.select(&["Search Everywhere"]);
    shown.perform(Command::Add);
    let window = *shown.cx.windows().last().expect("the dialog");
    let mut dialog = VisualTestContext::from_window(window, &shown.cx);
    dialog.run_until_parked_with_frame();
    dialog.update(|window, _| window.activate_window());
    // What the filter finds is added with OK.
    dialog.simulate_input("save all");
    dialog.advance_clock(std::time::Duration::from_millis(100));
    dialog.run_until_parked();
    dialog.update(|window, cx| DialogWrapper::close_window(DialogResult::Button(1), window, cx));
    dialog.run_until_parked();
    let rows = shown.rows();
    assert_eq!(rows[place + 1], "..Save All", "{rows:?}");
    assert_eq!(shown.selected(), ["Save All"]);
}

#[gpui::test]
fn a_double_click_adds_too(cx: &mut TestAppContext) {
    let mut shown = Shown::new(MAIN, cx);
    let count = shown.rows().len();
    shown.select(&["Search Everywhere"]);
    shown.perform(Command::Add);
    let windows = shown.cx.windows().len();
    let window = *shown.cx.windows().last().expect("the dialog");
    let mut dialog = VisualTestContext::from_window(window, &shown.cx);
    dialog.run_until_parked_with_frame();
    let tree = dialog.debug_bounds("actions").expect("the tree");
    let row = tree.origin + gpui::point(px(100.), px(14.));
    for click_count in [1, 2] {
        dialog.simulate_event(gpui::MouseDownEvent {
            position: row,
            click_count,
            button: gpui::MouseButton::Left,
            modifiers: Modifiers::default(),
            first_mouse: false,
        });
        dialog.simulate_event(gpui::MouseUpEvent {
            position: row,
            click_count,
            button: gpui::MouseButton::Left,
            modifiers: Modifiers::default(),
        });
    }
    shown.cx.run_until_parked();
    assert_eq!(shown.cx.windows().len(), windows - 1);
    assert_eq!(shown.rows().len(), count + 1);
    assert!(shown.selected()[0].contains("----"));
}

#[gpui::test]
fn an_icon_is_chosen_for_an_action(cx: &mut TestAppContext) {
    let mut shown = Shown::new(MAIN, cx);
    let folder = shown.folder.path().to_owned();
    let (system, schema) = shown.panel.read_with(&shown.cx, |panel, _| (panel.system.clone(), CustomActionsSchema::default()));
    let chooser = shown.cx.new(|cx| IconChooser::new(&schema, system, cx));
    chooser.update(&mut shown.cx, |chooser, cx| {
        chooser.select_for(Some("SearchEverywhere"), &schema, cx);
        assert_eq!(chooser.selected(cx).map(|info| info.icon.as_ref()), Some("expui/general/search.svg"));
        assert!(chooser.validate(cx));
        // A file that is no icon, and one that isn't there.
        std::fs::write(folder.join("text.svg"), "text").expect("written");
        for name in ["text.svg", "none.svg"] {
            chooser.add_file(MachinePath::new(&folder.join(name)), cx);
            assert_eq!(chooser.selected(cx).map(|info| info.text.as_ref()), Some(name));
            assert!(!chooser.validate(cx));
        }
        std::fs::write(folder.join("own.svg"), r#"<svg width="16" height="16"><path d="M0 0H16V16Z"/></svg>"#).expect("written");
        chooser.add_file(MachinePath::new(&folder.join("own.svg")), cx);
        assert!(chooser.validate(cx));
    });
    let own = chooser.read_with(&shown.cx, |chooser, cx| chooser.selected(cx).cloned()).expect("the file");
    shown.panel.update(&mut shown.cx, |panel, _| panel.set_icon("SearchEverywhere", &own));
    assert!(shown.enabled().contains(&Command::RestoreLastState));
    shown.apply();
    assert_eq!(shown.saved().icon("SearchEverywhere"), Some(own.reference.as_ref()));
    // Its own icon again is no change.
    let first = chooser.update(&mut shown.cx, |chooser, cx| {
        chooser.select_for(Some("SearchEverywhere"), &CustomActionsSchema::default(), cx);
        chooser.selected(cx).cloned()
    });
    shown.panel.update(&mut shown.cx, |panel, _| panel.set_icon("SearchEverywhere", &first.expect("its own")));
    shown.apply();
    assert!(shown.saved().is_empty());
}

#[gpui::test]
fn the_filter_selects_what_it_finds(cx: &mut TestAppContext) {
    let mut shown = Shown::new("Floating.CodeToolbar", cx);
    let filter = shown.panel.read_with(&shown.cx, |panel, _| panel.filter.clone());
    shown.cx.update(|window, cx| window.focus(&filter.focus_handle(cx), cx));
    shown.cx.run_until_parked_with_frame();
    shown.cx.simulate_input("reformat");
    shown.cx.advance_clock(std::time::Duration::from_millis(100));
    shown.cx.run_until_parked();
    assert_eq!(shown.selected(), ["Reformat Code"]);
    // The filter keeps every row.
    assert!(shown.rows().len() > 10);
}
