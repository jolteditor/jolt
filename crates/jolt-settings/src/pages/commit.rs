// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/configurable/CommitDialogConfigurable.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/CommitMessageInspectionsPanel.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/CommitMessageInspectionDetails.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/BodyLimitInspection.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/SubjectLimitInspection.kt
// - platform/lang-impl/src/com/intellij/profile/codeInspection/ui/inspectionsTree/InspectionsConfigTreeTable.java
// - platform/lang-impl/src/com/intellij/profile/codeInspection/ui/inspectionsTree/InspectionsConfigTreeRenderer.java
// - platform/lang-impl/src/com/intellij/profile/codeInspection/ui/LevelChooserAction.java

//! Version Control | Commit: what checks a commit message, and what is done before and after a commit.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, Styled as _, Subscription, WeakEntity, Window, div, px,
};
use jolt_editor::Severity;
use jolt_ui::ActiveTheme as _;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::combo_box_button::ComboBoxButton;
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::scrollbar::{Scrollbar, for_handle, for_handle_horizontal, pane_border, scroll_pane};
use jolt_ui::spinner::Spinner;
use jolt_ui::splitter::{PLAIN_DIVIDER_WIDTH, Splitter, layout_with_divider};
use jolt_ui::table::{CellState, TableColumn};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::centered;
use jolt_ui::tree::{CellPainter, TreeLayout, TreeNode, TreeRow};
use jolt_ui::tree_table::{TREE_COLUMN, TreeTable, TreeTableEvent};

use super::editor_general::field;
use crate::AppProperties;
use crate::commit_message_inspections::{CommitMessageSettings, InspectionProfile, MessageInspection};
use crate::form::{Cell, MEDIUM_ROW_GAP, Padding, Row, SMALL_GAP, layout, layout_dialog};
use crate::text::{control_text, message};
use crate::vcs_configuration::{CommitOption, is_on, set_on};

pub const ID: &str = "project.propVCSSupport.CommitDialog";

const VCS: &str = "messages.VcsBundle";
const APPLICATION: &str = "messages.ApplicationBundle";
/// `CommitMessageInspectionsPanel`'s preferred height and its splitter.
const INSPECTIONS_HEIGHT: f32 = 120.;
const PROPORTION_KEY: &str = "CommitMessageInspectionsPanelSplitter";
const PROPORTION: f32 = 0.5;
/// `InspectionsConfigTreeTable`'s columns after the tree: the severity's icon, and the check box with
/// `getAdditionalPadding`.
const SEVERITY_WIDTH: f32 = 22.;
const ENABLED_WIDTH: f32 = if cfg!(target_os = "macos") { 22. + 16. } else { 22. };
const ICON: f32 = 16.;
const SEVERITY_BORDER: f32 = 2.;
/// `spinner(0..10000)`.
const MARGINS: std::ops::RangeInclusive<i64> = 0..=10_000;
const EDIT_SEVERITIES: &str = "edit-severities";

/// The options that the page has boxes for.
const OPTIONS: [CommitOption; 9] = [
    CommitOption::ClearsMessage,
    CommitOption::ShowsMargin,
    CommitOption::WrapsTyping,
    CommitOption::Reformats,
    CommitOption::OptimizesImports,
    CommitOption::CleansUp,
    CommitOption::AnalyzesCode,
    CommitOption::ChecksTodo,
    CommitOption::PostponesChecks,
];

fn option_text(option: CommitOption, cx: &mut App) -> SharedString {
    let (bundle, key) = match option {
        CommitOption::ClearsMessage => (VCS, "checkbox.clear.initial.commit.message"),
        CommitOption::ShowsMargin => (VCS, "settings.commit.message.show.right.margin.label"),
        CommitOption::WrapsTyping => (APPLICATION, "checkbox.wrap.typing.on.right.margin"),
        CommitOption::Reformats => (VCS, "checkbox.checkin.options.reformat.code"),
        CommitOption::OptimizesImports => (VCS, "checkbox.checkin.options.optimize.imports"),
        CommitOption::CleansUp => (VCS, "before.checkin.cleanup.code"),
        CommitOption::AnalyzesCode => (VCS, "before.checkin.standard.options.check.smells"),
        CommitOption::ChecksTodo => (VCS, "before.checkin.new.todo.check.no.filter"),
        CommitOption::PostponesChecks => (VCS, "settings.commit.postpone.slow.checks"),
    };
    control_text(bundle, key, cx)
}

fn inspection_text(inspection: MessageInspection, cx: &mut App) -> SharedString {
    let name = match inspection {
        MessageInspection::SubjectBodySeparation => "SubjectBodySeparation",
        MessageInspection::BodyLimit => "BodyLimit",
        MessageInspection::SubjectLimit => "SubjectLimit",
    };
    message(VCS, &format!("inspection.{name}Inspection.display.name"), cx)
}

/// What the page shows, or a project has.
#[derive(Clone, Copy, PartialEq)]
struct Values {
    options: [bool; OPTIONS.len()],
    profile: InspectionProfile,
}

impl Values {
    fn read(root: Option<&std::path::Path>) -> Self {
        Self {
            options: OPTIONS.map(|option| root.map_or_else(|| option.default(), |root| is_on(root, option))),
            profile: root.map(InspectionProfile::read).unwrap_or_default(),
        }
    }

    fn is_on(&self, option: CommitOption) -> bool {
        OPTIONS.iter().zip(self.options).any(|(known, on)| *known == option && on)
    }

    fn set(&mut self, option: CommitOption, on: bool) {
        for (known, value) in OPTIONS.iter().zip(&mut self.options) {
            if *known == option {
                *value = on;
            }
        }
    }
}

/// `InspectionsConfigTreeTable`.
type InspectionTable = TreeTable<MessageInspection>;

/// `CommitDialogConfigurable`.
pub struct CommitPage {
    root: Option<PathBuf>,
    shown: Values,
    saved: Values,
    table: Entity<InspectionTable>,
    /// The spinners' fields of the inspections that have a margin.
    margins: [Entity<TextField>; 3],
    /// The details' scroll pane.
    details: (ScrollHandle, Entity<Scrollbar>, Entity<Scrollbar>),
    menu: ContextMenu,
    width: f32,
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits: Vec<_> = OPTIONS.map(|option| jolt_ui::mnemonic::without_marker(&option_text(option, cx)).into()).into();
    hits.push(message(VCS, "settings.commit.message.inspections", cx));
    hits.extend(MessageInspection::ALL.map(|inspection| inspection_text(inspection, cx)));
    hits
}

impl CommitPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let root = cx.try_global::<crate::ProjectRoot>().and_then(|root| root.0.clone());
        let saved = Values::read(root.as_deref());
        let page = cx.weak_entity();
        let table = cx.new(|cx| {
            let renderer = move |row: &TreeRow<MessageInspection>, column: usize, state: CellState, _: &mut Window, cx: &mut App| {
                Self::cell(&page, row.id, column, &state, cx)
            };
            // `TableColumn`'s least width and its width unless set, which `setMaxWidth` cuts.
            const LEAST: f32 = 15.;
            const DEFAULT: f32 = 75.;
            let narrow = |width: f32| TableColumn::new("", width).limits(LEAST, width);
            let columns = vec![TableColumn::new("", DEFAULT), narrow(SEVERITY_WIDTH), narrow(ENABLED_WIDTH)];
            let mut table = TreeTable::new(columns, renderer, cx);
            table.change_look(|look| look.header = false, cx);
            table.set_cell_width(
                |row, column, window, cx| {
                    let foreground = jolt_ui::current_theme::table::foreground(cx.theme());
                    match column {
                        TREE_COLUMN => Self::name_cell(row.id, foreground, cx).preferred_width(window, cx),
                        1 => ICON + 2. * SEVERITY_BORDER,
                        _ => jolt_ui::checkbox::ICON_SIZE,
                    }
                },
                cx,
            );
            table.set_roots(MessageInspection::ALL.map(TreeNode::leaf).into(), cx);
            // `InspectionsConfigTreeTable`'s transfer handler. No group is above an inspection here.
            let names = MessageInspection::ALL.map(|inspection| inspection_text(inspection, cx).to_string());
            table.set_copied_text(move |path, _| path.last().map_or_else(String::new, |&id| names[id as usize].clone()), cx);
            // `TreeUtil.ensureSelection`.
            table.select(MessageInspection::ALL.first(), cx);
            table
        });
        let margins = MessageInspection::ALL.map(|inspection| field(&saved.profile.of(inspection).right_margin.to_string(), cx));
        let mut subscriptions = vec![cx.subscribe(&table, Self::table_event)];
        subscriptions.extend(MessageInspection::ALL.map(|inspection| {
            cx.subscribe(&margins[inspection as usize], move |this, _, _: &TextFieldEvent, cx| this.margin_changed(inspection, cx))
        }));
        let handle = ScrollHandle::new();
        let details = (handle.clone(), for_handle(&handle, cx), for_handle_horizontal(&handle, cx));
        Self {
            root,
            shown: saved,
            saved,
            table,
            margins,
            details,
            menu: ContextMenu::default(),
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, _: &App) -> bool {
        self.shown != self.saved
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.root.as_deref().filter(|_| self.is_modified(cx)) {
            for option in OPTIONS {
                set_on(root, option, self.shown.is_on(option));
            }
            self.shown.profile.write(root);
            CommitMessageSettings::changed(cx);
        }
        self.saved = self.shown;
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved;
        for inspection in MessageInspection::ALL {
            let margin = saved.profile.of(inspection).right_margin.to_string();
            self.margins[inspection as usize].update(cx, |field, cx| field.set_text(&margin, cx));
        }
        self.change(|values| *values = saved, cx);
    }

    fn change(&mut self, change: impl FnOnce(&mut Values), cx: &mut Context<Self>) {
        change(&mut self.shown);
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn margin_changed(&mut self, inspection: MessageInspection, cx: &mut Context<Self>) {
        let (least, most) = MARGINS.into_inner();
        let margin = Spinner::value(&self.margins[inspection as usize], least as f64, most as f64, cx);
        if let Some(margin) = margin.filter(|_| inspection.has_margin()) {
            self.shown.profile.of_mut(inspection).right_margin = margin as usize;
        }
        cx.notify();
    }

    fn table_event(&mut self, _: Entity<InspectionTable>, event: &TreeTableEvent<MessageInspection>, cx: &mut Context<Self>) {
        match event {
            TreeTableEvent::SelectionChanged => cx.notify(),
            // The check box takes each click (`ThreeStateCheckBoxRenderer` as the cell's editor), and a double click anywhere on
            // the row switches it once more (`DoubleClickListener`).
            TreeTableEvent::Clicked { id, column, count } => {
                let times = usize::from(*column == 2) + usize::from(count % 2 == 0);
                if times == 1 {
                    self.switch(&[*id], cx);
                }
            }
            TreeTableEvent::ExpansionChanged(_) => {}
        }
    }

    /// `swapInspectionEnableState`: turns them off when all are on, else on.
    fn switch(&mut self, inspections: &[MessageInspection], cx: &mut Context<Self>) {
        let on = inspections.iter().all(|&inspection| self.shown.profile.of(inspection).enabled);
        self.change(
            |values| {
                for &inspection in inspections {
                    values.profile.of_mut(inspection).enabled = !on;
                }
            },
            cx,
        );
    }

    /// `registerKeyboardAction` for Space.
    fn table_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() || event.keystroke.key != "space" {
            return;
        }
        let selected = self.table.read(cx).selected(cx);
        self.switch(&selected, cx);
        cx.stop_propagation();
    }

    fn name_cell(inspection: MessageInspection, foreground: gpui::Hsla, cx: &mut App) -> ColoredCell {
        let text = Fragment::new(inspection_text(inspection, cx), foreground);
        ColoredCell::new(TreeLayout::from_theme(cx).row_height).append(text)
    }

    fn cell(page: &WeakEntity<Self>, inspection: MessageInspection, column: usize, state: &CellState, cx: &mut App) -> CellPainter {
        let shown = page.upgrade().map(|page| page.read(cx).shown.profile.of(inspection));
        let Some(shown) = shown else { return Rc::new(|_, _| div().into_any_element()) };
        let height = TreeLayout::from_theme(cx).row_height;
        let place = |icon: jolt_ui::Icon, left: f32, top: f32| {
            div().relative().size_full().child(div().absolute().left(px(left)).top(px(top)).child(icon)).into_any_element()
        };
        let width = state.width;
        match column {
            TREE_COLUMN => jolt_ui::tree::paint_element(Self::name_cell(inspection, state.foreground, cx)),
            1 => {
                let icon = shown.severity.icon(true).filter(|_| shown.enabled);
                Rc::new(move |_, cx| {
                    let icon = icon.map(|icon| jolt_ui::icon(icon).stroke(shown.severity.icon_color(cx.theme())));
                    // `IconTableCellRenderer` centers it only from top to bottom.
                    icon.map_or_else(|| div().into_any_element(), |icon| place(icon, SEVERITY_BORDER, centered(height, ICON)))
                })
            }
            _ => {
                let icon = if shown.enabled { "dark/checkBoxSelected.svg" } else { "dark/checkBox.svg" };
                let size = jolt_ui::checkbox::ICON_SIZE;
                Rc::new(move |_, _| place(jolt_ui::icon(icon).size(px(size)), centered(width, size), centered(height, size)))
            }
        }
    }

    fn check_box(&self, option: CommitOption, enabled: bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = option_text(option, cx);
        let width = CheckBox::width(&text, window, cx);
        let toggle = cx.weak_entity();
        let check_box = CheckBox::new(("commit-option", option as usize), text.clone(), self.shown.is_on(option)).enabled(enabled);
        let check_box = check_box.on_toggle(move |on, _, cx| {
            toggle.update(cx, |page, cx| page.change(|values| values.set(option, on), cx)).ok();
        });
        Cell::checkbox(check_box, width).searchable(text)
    }

    /// `CommitMessageInspectionDetails`.
    fn details_rows(&self, inspection: MessageInspection, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let state = self.shown.profile.of(inspection);
        let icon = state.severity.icon(true).map(|icon| jolt_ui::icon(icon).stroke(state.severity.icon_color(cx.theme())));
        let page = cx.weak_entity();
        let open = move |button: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| page.choose_severity(inspection, button, window, cx)).ok();
        };
        let severity = ComboBoxButton::new("severity", icon, state.severity.name(), open).with_icon_gap();
        let severity = severity.enabled(state.enabled).cell(window, cx);
        // `InspectionsBundle`'s `inspection.severity`.
        let mut rows = vec![Row::labeled("Severity:", vec![severity]).label_enabled(state.enabled)];
        if inspection.has_margin() {
            let (least, most) = MARGINS.into_inner();
            let spinner = Spinner::new(self.margins[inspection as usize].clone(), least, most).enabled(state.enabled);
            let label = message(VCS, "settings.commit.message.right.margin.label", cx);
            rows.push(Row::labeled(label, vec![Cell::field(spinner, Spinner::width(most, window, cx))]).label_enabled(state.enabled));
        }
        if inspection == MessageInspection::BodyLimit {
            for option in [CommitOption::ShowsMargin, CommitOption::WrapsTyping] {
                rows.push(Row::new(vec![self.check_box(option, state.enabled, window, cx)]));
            }
        }
        rows
    }

    /// `LevelChooserAction.createPopupActionGroup`.
    fn choose_severity(&mut self, inspection: MessageInspection, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries: Vec<_> = Severity::DESCENDING
            .into_iter()
            .map(|severity| {
                let mut item = ListItem::new(severity.id(), severity.name());
                item.icon = severity.icon(true).map(Into::into);
                item.icon_color = Some(severity.icon_color(cx.theme()));
                ListEntry::Item(item)
            })
            .collect();
        entries.push(ListEntry::Separator);
        // `InspectionsBundle`'s `inspection.edit.severities.action`.
        entries.push(ListEntry::Item(ListItem::new(EDIT_SEVERITIES, "Edit Severities…").unported()));
        let choose = move |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(severity) = Severity::of_id(&id) {
                this.change(|values| values.profile.of_mut(inspection).severity = severity, cx);
            }
        };
        let at = ComboBoxButton::popup_point(button, cx);
        ContextMenu::show_list_styled(self, |this| &mut this.menu, entries, at, ListStyle::default(), choose, window, cx);
    }

    /// `CommitMessageInspectionsPanel`.
    fn inspections(&self, window: &mut Window, cx: &mut Context<Self>) -> Cell {
        let proportion = AppProperties::get(PROPORTION_KEY).and_then(|value| value.as_f64()).map_or(PROPORTION, |value| value as f32);
        let (first, divider) = layout_with_divider(self.width, proportion, 0., 0., PLAIN_DIVIDER_WIDTH);
        let selected = self.table.read(cx).selected(cx).first().copied();
        let details = selected.map(|inspection| {
            let (form, width, height) = layout_dialog(self.details_rows(inspection, window, cx), window, cx);
            div().relative().w(px(width.max(self.width - first - divider))).h(px(height)).child(form)
        });
        let (handle, vertical, horizontal) = &self.details;
        let pane = scroll_pane("inspection-details", div().children(details), handle, vertical, horizontal, cx).size_full();
        let table = div().size_full().on_key_down(cx.listener(Self::table_key)).child(self.table.clone());
        let splitter = Splitter::new("commit-inspections", false, proportion, pane_border(table, window, cx), pane)
            .plain_divider()
            .on_moved(|proportion, _| AppProperties::set(PROPORTION_KEY, proportion.into()));
        let element = div().w(px(self.width)).h(px(INSPECTIONS_HEIGHT)).child(splitter);
        let mut cell = Cell::new(element, self.width, INSPECTIONS_HEIGHT, Padding::default(), None);
        cell.is_panel = true;
        cell
    }

    /// A check of a commit with the link after it (`BooleanCommitOptionWithLink`), whose icon between them is never there.
    fn check(&self, option: CommitOption, link: Option<&'static str>, window: &Window, cx: &mut Context<Self>) -> Row {
        let mut cells = vec![self.check_box(option, true, window, cx).unported()];
        if let Some(key) = link {
            let text = message(VCS, key, cx);
            let link = Cell::link_label(("commit-check-link", option as usize), text, |_, _, _| {}, window, cx).unported();
            cells = cells.into_iter().map(|cell| cell.gap(2. * SMALL_GAP)).chain([link]).collect();
        }
        Row::new(cells).indent(1)
    }
}

impl Render for CommitPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let checks = message(VCS, "commit.checks.group", cx).replace("{0}", "Commit");
        let advanced = message(VCS, "commit.checks.group.post", cx).replace("{0}", "Commit");
        let inspections = message(VCS, "settings.commit.message.inspections", cx);
        const CHOOSE_PROFILE: Option<&str> = Some("before.checkin.options.check.smells.choose.profile");
        let rows = vec![
            Row::new(vec![self.check_box(CommitOption::ClearsMessage, true, window, cx)]),
            Row::new(vec![Cell::label(inspections, window, cx)]).top_gap(MEDIUM_ROW_GAP),
            Row::new(vec![self.inspections(window, cx)]),
            Row::group(checks),
            self.check(CommitOption::Reformats, None, window, cx),
            self.check(CommitOption::OptimizesImports, None, window, cx),
            self.check(CommitOption::CleansUp, CHOOSE_PROFILE, window, cx),
            Row::group(advanced),
            self.check(CommitOption::AnalyzesCode, CHOOSE_PROFILE, window, cx),
            self.check(CommitOption::ChecksTodo, Some("settings.filter.configure.link"), window, cx),
            Row::line().indent(1),
            self.check(CommitOption::PostponesChecks, None, window, cx),
            Row::comment(message(VCS, "settings.commit.postpone.slow.checks.description", cx), true).indent(1),
        ];
        let (form, preferred_width, height) = layout(rows, Some(self.width), window, cx);
        self.preferred_width = preferred_width.min(self.width);
        div().relative().w(px(self.width)).h(px(height)).child(form).children(self.menu.render(window))
    }
}
