// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/GoToHashOrRefAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/GoToHashOrRefPopup.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/TextFieldWithProgress.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/VcsRefCompletionProvider.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogNavigationUtil.kt

//! "Go to Hash/Branch/Tag" in the log and in a file's history: a popup over the commits with a field that suggests the
//! branches and tags. Enter goes to what is typed, and choosing a suggestion to its commit.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Subscription, Window, div, px, size,
};
use jolt_editor::text_field::EditorTextField;
use jolt_editor::{EditorEvent, FieldValue, FieldValues, ValuesKind};
use jolt_ui::spinning_icon::BusyIcon;
use jolt_ui::{ActiveTheme as _, FontMetrics, popup_window};

use crate::commit_table::CommitTable;
use crate::filter_popups::FilterOwner;
use crate::log_view::CommitTarget;
use crate::main_menu::log_message;

pub(crate) const GO_TO_REF: &str = "Vcs.Log.GoToRef";

/// The key context of the log and of a file's history.
const LOG_KEY_CONTEXT: &str = "GitLog";
/// Where its shortcut works, which is Find's: anywhere in them but in the comparison's editors, which find in their text.
pub(crate) const KEY_CONTEXT: &str = "GitLog > !DiffPanel";

/// The empty borders around the content and around the field.
const BORDER: f32 = 2.;
const FIELD_BORDER: f32 = 3.;
/// `EditorTextField.getPreferredSize` while it has no editor yet, which is when the popup's place is worked out.
const PREFERRED: (f32, f32) = (100., 10.);
/// `AsyncProcessIcon`'s pictures.
const ICON_SIZE: f32 = 16.;

/// A view of commits with the action.
pub(crate) trait GoToRefOwner: FilterOwner {
    fn commits(&self) -> &Entity<CommitTable>;
    /// The popup while it shows.
    fn go_to_ref_popup(&mut self) -> &mut Option<Shown>;
    /// Goes to a commit, or tells that it isn't there.
    fn go_to_commit(&mut self, target: CommitTarget, cx: &mut Context<Self>);
    /// The commit it will go to once more commits are read.
    fn awaits_commit(&self) -> bool;
    fn forget_awaited(&mut self);
    /// Tells that a text is neither a reference nor a hash.
    fn tell_no_hash(&mut self, text: String, cx: &mut Context<Self>);

    fn show_go_to_ref(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // `showInCenterOf`: of the part of the table that shows.
        let table = self.commits().read(cx).visible_bounds();
        let table = Bounds::new(window.bounds().origin + table.origin, table.size);
        let popup = show(self.refs().all(), table, window, cx);
        let events = cx.subscribe(&popup, |this, _, event, cx| match event {
            GoToRefEvent::Go(Destination::Commit(hash)) => {
                this.go_to_commit(CommitTarget { hash: hash.clone(), path: None, is_text: false }, cx);
                this.settle_go_to_ref(cx);
            }
            GoToRefEvent::Go(Destination::Hash(start)) => {
                this.go_to_commit(CommitTarget { hash: start.clone(), path: None, is_text: true }, cx);
                this.settle_go_to_ref(cx);
            }
            GoToRefEvent::Go(Destination::NotAHash(text)) => {
                this.tell_no_hash(text.clone(), cx);
                this.settle_go_to_ref(cx);
            }
            // Cancelled, and so is the way there.
            GoToRefEvent::Closed => {
                if this.go_to_ref_popup().take().is_some_and(|shown| shown.popup.read(cx).progress.is_shown()) {
                    this.forget_awaited();
                }
            }
        });
        *self.go_to_ref_popup() = Some(Shown { popup, _events: events });
    }

    /// Closes the popup if it has gone where it was told.
    fn settle_go_to_ref(&mut self, cx: &mut Context<Self>) {
        if self.awaits_commit() || !self.go_to_ref_popup().as_ref().is_some_and(|shown| shown.popup.read(cx).progress.is_shown()) {
            return;
        }
        if let Some(shown) = self.go_to_ref_popup().take() {
            shown.popup.update(cx, |_, cx| cx.emit(GoToRefEvent::Closed));
        }
    }

    /// The view with the action's shortcut.
    fn with_go_to_ref(&self, view: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        view.key_context(LOG_KEY_CONTEXT).on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
            if action.id == GO_TO_REF {
                this.show_go_to_ref(window, cx);
            } else {
                cx.propagate();
            }
        }))
    }
}

/// The popup, and what its owner does for it.
pub(crate) struct Shown {
    popup: Entity<GoToRefPopup>,
    _events: Subscription,
}

impl Shown {
    /// Shows the popup as on its way, or not, for the debug port.
    pub(crate) fn show_busy(&self, on: bool, cx: &mut App) {
        self.popup.update(cx, |popup, cx| popup.set_busy(on, cx));
    }
}

/// Where to go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    /// A commit, by its whole hash.
    Commit(String),
    /// A commit whose hash starts so.
    Hash(String),
    NotAHash(String),
}

/// `VcsLogNavigationUtil.jumpToRefOrHash` and `jumpToHash`: the commit of the first of the references, each with its commit, that
/// starts as `text`, or else one by its hash. None for no text.
fn destination(text: &str, refs: &[(String, String)]) -> Option<Destination> {
    if text.trim().is_empty() {
        return None;
    }
    if let Some((_, commit)) = refs.iter().find(|(name, _)| name.starts_with(text)) {
        return Some(Destination::Commit(commit.clone()));
    }
    let hash = text.trim_matches(|c| "()'\"`".contains(c));
    // `VcsLogUtil.GIT_HASH_PREFIX_REGEX`.
    let is_hash = (4..=64).contains(&hash.len()) && hash.chars().all(|c| c.is_ascii_hexdigit());
    Some(if is_hash { Destination::Hash(hash.to_owned()) } else { Destination::NotAHash(text.to_owned()) })
}

pub(crate) enum GoToRefEvent {
    Go(Destination),
    Closed,
}

pub(crate) struct GoToRefPopup {
    /// The references by name, each with its commit.
    refs: Rc<Vec<(String, String)>>,
    /// The one last chosen from the suggestions (`mySelectedRef`).
    chosen: Option<usize>,
    label: SharedString,
    field: Entity<EditorTextField>,
    /// It turns until the commit is there.
    progress: BusyIcon,
    _events: Subscription,
}

impl EventEmitter<GoToRefEvent> for GoToRefPopup {}

impl Focusable for GoToRefPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

/// Shows the popup in the middle of `table`, a place on the screen.
fn show(refs: Vec<(String, String)>, table: Bounds<Pixels>, parent: &mut Window, cx: &mut App) -> Entity<GoToRefPopup> {
    let popup = cx.new(|cx| GoToRefPopup::new(refs, parent, cx));
    let label = popup.read(cx).label_size(parent, cx);
    let content = |(width, height): (f32, f32)| {
        size(label.0.max(width + 2. * FIELD_BORDER) + 2. * BORDER, label.1 + height + 2. * FIELD_BORDER + 2. * BORDER)
    };
    let border = popup_window::default_content_border(cx);
    let inset = 2. * popup_window::border_inset(border);
    let with_border = |size: gpui::Size<f32>| size.map(|side| side + inset);
    let origin = popup_window::centered(table, with_border(content(PREFERRED)), cx);
    let shown = with_border(content((PREFERRED.0, EditorTextField::height(cx))));
    let shown = jolt_ui::component_popup::ComponentPopup {
        bounds: Bounds::new(popup_window::fitted(origin, shown, parent, cx), shown.map(px)),
        stays_when_inactive: false,
        dismissed: || GoToRefEvent::Closed,
        closes: |event| matches!(event, GoToRefEvent::Closed),
    };
    jolt_ui::component_popup::show(popup.clone(), shown, parent, cx);
    popup
}

impl GoToRefPopup {
    fn new(refs: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| EditorTextField::new("", window, cx));
        let values: Vec<FieldValue> = refs.iter().map(|(name, _)| SharedString::from(name).into()).collect();
        let editor = field.read(cx).editor().clone();
        editor.update(cx, |editor, _| {
            editor.set_completion_values(Some(Rc::new(FieldValues {
                values: Rc::new(move |_| values.clone()),
                typed: |before| before,
                kind: ValuesKind::Several { separators: &[], tip: SharedString::default(), keeps_order: false, always_suggested: false },
            })));
        });
        let events = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| match event {
            // `VcsRefDescriptor.createInsertHandler`: it goes there at once.
            EditorEvent::ValueChosen(index) => {
                this.chosen = Some(*index);
                this.go(cx);
            }
            EditorEvent::OpenSettings(page) => jolt_settings::open_at(None, page, cx),
            _ => {}
        });
        let label = log_message("vcs.log.go.to.hash.popup.label", &[], cx).into();
        Self { refs: Rc::new(refs), chosen: None, label, field, progress: BusyIcon::default(), _events: events }
    }

    fn label_font(cx: &App) -> gpui::Font {
        gpui::Font { weight: gpui::FontWeight::BOLD, ..jolt_ui::fonts::ui_font(&cx.theme().ui_font_family) }
    }

    fn label_size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::BOLD, cx);
        let width = jolt_ui::text_metrics::java_string_width(&self.label, &Self::label_font(cx), theme.ui_font_size, window);
        (width.into(), metrics.height as f32)
    }

    /// `TextFieldWithProgress.onOk`: goes to what the field says, unless it is on the way already.
    fn go(&mut self, cx: &mut Context<Self>) {
        if self.progress.is_shown() {
            return;
        }
        // `HashSeparatorCharFilter`.
        let text = self.field.read(cx).text(cx);
        let text = text.trim_matches(|c: char| c == ',' || c == ';' || c.is_whitespace());
        let chosen = self.chosen.and_then(|index| self.refs.get(index)).filter(|(name, _)| name == text);
        let to = chosen.map(|(_, commit)| Destination::Commit(commit.clone())).or_else(|| destination(text, &self.refs));
        self.set_busy(true, cx);
        cx.emit(to.map_or(GoToRefEvent::Closed, GoToRefEvent::Go));
    }

    /// `showProgress` and `hideProgress`.
    fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.progress.set(busy, cx);
        self.field.update(cx, |field, cx| field.set_enabled(!busy, cx));
        cx.notify();
    }
}

impl Render for GoToRefPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label_height = self.label_size(window, cx).1;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::BOLD, cx);
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let label = jolt_ui::form::text_at(self.label.clone(), 0., metrics.ascent, theme.ui_font_size, color, cx);
        let label = div().relative().flex_none().h(px(label_height)).child(label.font(Self::label_font(cx)));
        // `AnimatedIcon.paintComponent`: in the middle, by whole points.
        let above_icon = ((EditorTextField::height(cx) - ICON_SIZE) / 2.).floor();
        let icon = self.progress.icon().map(|icon| div().flex_none().w(px(ICON_SIZE)).h_full().pt(px(above_icon)).child(icon));
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(BORDER))
            .bg(theme.color_or("Panel.background", 0x191A1C))
            // The popup's cancel key comes before the field's own keys, and Enter after them (`processKeyBinding`).
            .capture_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    cx.emit(GoToRefEvent::Closed);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    cx.stop_propagation();
                    this.go(cx);
                }
            }))
            .child(label)
            .child(
                div()
                    .flex()
                    .p(px(FIELD_BORDER))
                    .h(px(EditorTextField::height(cx) + 2. * FIELD_BORDER))
                    .child(div().flex_1().min_w_0().h_full().child(self.field.clone()))
                    .children(icon),
            );
        popup_window::bordered(popup_window::default_content_border(cx), content)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{TestAppContext, VisualTestContext};

    use jolt_util::machine_path::MachinePath;

    use super::*;
    use crate::file_history_view::{FileHistoryView, HistoryOf, HistoryRequest};
    use crate::log_view::{GitLogView, LogRequest};
    use crate::test_support::{commit, git, load_texts, repository};

    /// Opens the popup, types `text` into it, and Enter after. Whether it is gone then.
    fn go_to<V: GoToRefOwner + Render>(view: &Entity<V>, text: &str, cx: &mut VisualTestContext) -> bool {
        let before = cx.windows();
        cx.update(|window, cx| view.update(cx, |view, cx| view.show_go_to_ref(window, cx)));
        cx.run_until_parked();
        let popup = cx.windows().into_iter().find(|window| !before.contains(window)).expect("the popup");
        let mut within = VisualTestContext::from_window(popup, cx);
        within.update(|window, _| window.activate_window());
        within.run_until_parked_with_frame();
        within.simulate_input(text);
        within.run_until_parked_with_frame();
        within.simulate_keystrokes("enter");
        within.run_until_parked();
        cx.run_until_parked_with_frame();
        !cx.windows().contains(&popup) && view.update(cx, |view, _| view.go_to_ref_popup().is_none())
    }

    fn selected<V: GoToRefOwner>(view: &Entity<V>, cx: &VisualTestContext) -> String {
        view.read_with(cx, |view, cx| {
            let table = view.commits().read(cx);
            table.selection().single_row().map(|row| table.rows().row(row).unwrap().commit.subject.clone()).unwrap_or_default()
        })
    }

    fn start(root: &jolt_util::machine_path::MachinePath, cx: &mut TestAppContext) {
        jolt_settings::ProjectProperties::keep_in_memory(root);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
            cx.set_global(jolt_editor::CompletionSettings::default());
        });
    }

    #[gpui::test]
    fn the_popup_leads_to_the_logs_commits(cx: &mut TestAppContext) {
        let (_folder, repository) = repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        git(MachinePath::new(&root), &["branch", "topic/one"]);
        commit(MachinePath::new(&root), &[("a.txt", "b\n")], "second");
        git(MachinePath::new(&root), &["tag", "v1"]);
        commit(MachinePath::new(&root), &[("a.txt", "c\n")], "third");
        start(MachinePath::new(&root), cx);
        let (view, mut cx) = cx.add_window_view(|_, cx| GitLogView::new(root.clone().into(), cx));
        let cx = &mut cx;
        let told: Rc<RefCell<Vec<String>>> = Rc::default();
        let _events = cx.update(|_, cx| {
            let told = told.clone();
            cx.subscribe(&view, move |_, event: &LogRequest, cx| match event {
                LogRequest::CommitNotShown { target, filtered_out } => {
                    told.borrow_mut().push(format!("{} {filtered_out}", target.presentation(cx)));
                }
                LogRequest::NotAHash(text) => told.borrow_mut().push(text.clone()),
                _ => {}
            })
        });
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked_with_frame();
        // A suggestion, a tag, and a part of a hash in capitals.
        assert!(go_to(&view, "to", cx));
        assert_eq!(selected(&view, cx), "first");
        assert!(go_to(&view, " v1;", cx));
        assert_eq!(selected(&view, cx), "second");
        let first = git(MachinePath::new(&root), &["rev-parse", "topic/one"]).trim().to_owned();
        assert!(go_to(&view, &first[..9].to_uppercase(), cx));
        assert_eq!(selected(&view, cx), "first");
        assert!(cx.update(|window, cx| view.read(cx).commits().focus_handle(cx).is_focused(window)));
        assert!(told.borrow().is_empty());

        // What isn't there is told.
        assert!(go_to(&view, "nothing", cx));
        assert!(go_to(&view, "00000000001", cx));
        assert_eq!(told.take(), ["nothing", "Commit or reference '00000000' false"]);
        view.update(cx, |view, cx| {
            view.filter_mut().set.branch = Some(vec!["topic/one".into()]);
            view.apply_filters(cx);
        });
        cx.run_until_parked_with_frame();
        assert!(go_to(&view, "v1", cx));
        let tag = git(MachinePath::new(&root), &["rev-parse", "v1"]);
        assert!(go_to(&view, &tag[..10], cx));
        assert_eq!(told.take(), [format!("Commit '{}' true", &tag[..8]), format!("Commit or reference '{}' true", &tag[..8])]);
        assert_eq!(selected(&view, cx), "first");
    }

    #[gpui::test]
    fn the_popup_leads_to_a_historys_commits(cx: &mut TestAppContext) {
        let (_folder, repository) = repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        commit(MachinePath::new(&root), &[("b.txt", "b\n")], "another file");
        git(MachinePath::new(&root), &["tag", "v1"]);
        commit(MachinePath::new(&root), &[("a.txt", "c\n")], "third");
        start(MachinePath::new(&root), cx);
        let _files = crate::test_support::know(MachinePath::new(&root), &[""], cx);
        let of = HistoryOf { repository_root: root.clone().into(), path: "a.txt".into(), revision: None };
        let (view, mut cx) = cx.add_window_view(|window, cx| {
            let data = cx.new(|cx| crate::log_data::LogData::new(root.clone().into(), cx));
            FileHistoryView::new(of, MachinePath::new(&root), data, window, cx)
        });
        let cx = &mut cx;
        let told: Rc<RefCell<Vec<String>>> = Rc::default();
        let _events = cx.update(|_, cx| {
            let told = told.clone();
            cx.subscribe(&view, move |_, event: &HistoryRequest, cx| match event {
                HistoryRequest::CommitNotShown(target, hash) => {
                    told.borrow_mut().push(format!("{} {}", target.presentation(cx), hash.is_some()));
                }
                HistoryRequest::NotAHash(text) => told.borrow_mut().push(text.clone()),
                _ => {}
            })
        });
        cx.run_until_parked_with_frame();
        assert_eq!(selected(&view, cx), "third");
        let first = git(MachinePath::new(&root), &["rev-parse", "HEAD~2"]);
        assert!(go_to(&view, &first[..7], cx));
        assert_eq!(selected(&view, cx), "first");
        assert!(go_to(&view, "main", cx));
        assert_eq!(selected(&view, cx), "third");
        assert!(told.borrow().is_empty());
        // One that the history doesn't have, and one that nothing has.
        assert!(go_to(&view, "v1", cx) && go_to(&view, "0000001", cx) && go_to(&view, "x", cx));
        let tag = git(MachinePath::new(&root), &["rev-parse", "v1"]);
        assert_eq!(told.take(), [format!("Commit '{}' true", &tag[..8]), "Commit or reference '0000001' false".into(), "x".into()]);
        assert_eq!(selected(&view, cx), "third");
    }

    #[test]
    fn a_text_leads_to_a_reference_or_a_commit() {
        let refs = [("main", "1"), ("topic/one", "2"), ("abcd", "3"), ("mains", "4")];
        let refs: Vec<(String, String)> = refs.iter().map(|(name, commit)| ((*name).into(), (*commit).into())).collect();
        let to = |text: &str| destination(text, &refs);
        assert_eq!(to("  "), None);
        // The first that starts so, in the case it has.
        assert_eq!(to("mai"), Some(Destination::Commit("1".into())));
        assert_eq!(to("mains"), Some(Destination::Commit("4".into())));
        assert_eq!(to("one"), Some(Destination::NotAHash("one".into())));
        assert_eq!(to("Main"), Some(Destination::NotAHash("Main".into())));
        // A reference comes before a hash.
        assert_eq!(to("abcd"), Some(Destination::Commit("3".into())));
        assert_eq!(to("abcde"), Some(Destination::Hash("abcde".into())));
        assert_eq!(to("('ABcd1')"), Some(Destination::Hash("ABcd1".into())));
        assert_eq!(to("abe"), Some(Destination::NotAHash("abe".into())));
        assert_eq!(to(&"a".repeat(65)), Some(Destination::NotAHash("a".repeat(65))));
    }
}
