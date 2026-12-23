// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/TrafficLightPopup.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorMarkupModelImpl.kt (TrafficLightButton, CompactViewAction)
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/TrafficLightRenderer.kt (getStatus, UIController)
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/DaemonEditorPopup.java (createGotoGroup)
// - platform/platform-api/src/com/intellij/ui/components/DropDownLink.kt (popupPoint, calcHorizontalPopupShift)

//! The inspection widget's popup: how many problems the text has, which of them it shows, and the
//! widget's menu.

use std::time::Instant;

use gpui::{Entity, MouseExitEvent, Size, Task, WeakEntity, canvas, size};
use jolt_ui::highlight_hover_popup::is_movement_towards;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupChain};
use jolt_ui::popup_menu::ActionShortcuts;
use jolt_ui::popup_window::{self, PopupHost};
use jolt_ui::{ActionButton, link_label};

use super::diagnostics::Severity;
use super::*;

/// `ide.tooltip.initialReshowDelay`, `ide.tooltip.initialDelay.highlighter` and `ide.tooltip.dismissDelay`.
const SHOW_DELAY: Duration = Duration::from_millis(500);
const HIDE_DELAY: Duration = Duration::from_millis(150);
const DISMISS_DELAY: Duration = Duration::from_millis(4000);
/// `DELTA_X`, `DELTA_Y` and `SAFE_ZONE_SLACK`.
const DELTA: f32 = 6.;
const SAFE_ZONE_SLACK: Pixels = px(4.);
/// `showPopup`'s least width.
const MIN_WIDTH: f32 = 296.;
/// `updateContentPanel`: around the texts and at the menu button's sides.
const PADDING: f32 = 10.;
const MENU_SIDES: f32 = 6.;
/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`.
const MENU_BUTTON: f32 = 22.;
/// `createLowerPanel`'s border above and below.
const LOWER_PADDING: f32 = 4.;
/// `DropDownLink`'s focus insets.
const LINK_INSET: f32 = 1.;
/// `DropDownLink.popupPoint`.
const LIST_GAP: f32 = 4.;

const CHEVRON: &str = "expui/general/chevronDown.svg";
/// The menu's entries.
pub(super) const CONFIGURE: &str = "ConfigureInspectionsAction";
pub(super) const GOES_THROUGH: &str = "goes-through";
pub(super) const ERRORS_FIRST: &str = "errors-first";
pub(super) const ALL_PROBLEMS: &str = "all-problems";
const IMPORT_TOOLTIP: &str = "import-tooltip";
const COMPACT_VIEW: &str = "compact-view";

/// Which problems a text shows (`InspectionsLevel`, `FileHighlightingSetting`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HighlightLevel {
    None,
    /// Errors only.
    Syntax,
    #[default]
    All,
}

impl HighlightLevel {
    pub(super) const LEVELS: [Self; 3] = [Self::None, Self::Syntax, Self::All];

    /// `EditorBundle`'s `iw.level.*.name`.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Syntax => "Syntax",
            Self::All => "All Problems",
        }
    }

    /// `FileHighlightingSetting`'s name, as it is kept.
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "SKIP_HIGHLIGHTING",
            Self::Syntax => "SKIP_INSPECTION",
            Self::All => "FORCE_HIGHLIGHTING",
        }
    }

    pub fn of_id(id: &str) -> Option<Self> {
        Self::LEVELS.into_iter().find(|level| level.id() == id)
    }

    /// Whether problems this bad show.
    pub fn shows(self, severity: Severity) -> bool {
        match self {
            Self::None => false,
            Self::Syntax => severity == Severity::Error,
            Self::All => true,
        }
    }
}

/// The widget's choices, which all editors share.
#[derive(Clone, Copy)]
pub struct InspectionWidget {
    /// Compact View: the icon alone (`isShowInspectionWidget` off).
    pub compact: bool,
    /// `isNextErrorActionGoesToErrorsFirst`.
    pub errors_first: bool,
    /// Keeps the choices.
    pub save: fn(&Self),
}

impl gpui::Global for InspectionWidget {}

impl InspectionWidget {
    pub(super) fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or(Self { compact: false, errors_first: true, save: |_| {} })
    }

    pub(super) fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut setting = Self::get(cx);
        change(&mut setting);
        (setting.save)(&setting);
        cx.set_global(setting);
        cx.refresh_windows();
    }
}

/// `createGotoGroup`: its text, and its choices with whether they are on.
pub(super) fn goes_through_text(cx: &App) -> String {
    let shortcut = ActionShortcuts::text("GotoNextError", cx).map(|text| format!(" ({text})")).unwrap_or_default();
    format!("'Next Error' Action{shortcut} Goes Through")
}

pub(super) fn goes_through(errors_first: bool) -> [(&'static str, &'static str, bool); 2] {
    [(ERRORS_FIRST, "Problems with Highest Priority", errors_first), (ALL_PROBLEMS, "All Problems", !errors_first)]
}

/// Keeps a file's level and shows its problems anew.
pub type LevelHandler = Rc<dyn Fn(HighlightLevel, &mut App)>;

/// The popup shown and the one to come.
#[derive(Default)]
pub(super) struct InspectionPopup {
    shown: Option<Shown>,
    /// Shows it after a while or hides it (`popupAlarm`).
    alarm: Option<Task<()>>,
    /// The widget's place in the window.
    pub(super) anchor: Rc<Cell<Bounds<Pixels>>>,
    /// The mouse is in the popup.
    inside: bool,
}

struct Shown {
    view: Entity<PopupView>,
    host: PopupHost,
    /// The menu, or the levels.
    list: Option<PopupChain>,
    _closing: Vec<gpui::Subscription>,
}

/// What the popup says (`AnalyzerStatus`).
#[derive(Clone, PartialEq)]
struct Status {
    text: SharedString,
    details: Option<SharedString>,
    level: HighlightLevel,
    /// Whether it has a menu (`DefaultUIController`).
    menu: bool,
}

/// `HighlightSeverity.getCountMessage`.
fn count_message(severity: Severity, count: usize) -> String {
    let name = match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::WeakWarning => "weak warning",
    };
    format!("{count} {name}{}", if count == 1 { "" } else { "s" })
}

impl Editor {
    pub fn highlight_level(&self) -> HighlightLevel {
        self.level
    }

    pub fn set_highlight_level(&mut self, level: HighlightLevel, cx: &mut Context<Self>) {
        self.level = level;
        cx.notify();
    }

    /// Tells `handler` when the user chooses which problems the file of this name shows.
    pub fn set_level_handler(&mut self, handler: Option<(SharedString, LevelHandler)>) {
        self.level_handler = handler;
    }

    /// `TrafficLightRenderer.getStatus`.
    fn inspection_status(&self) -> Status {
        let status = |text: SharedString, details| Status { text, details, level: self.level, menu: self.kind != EditorKind::Diff };
        if self.level == HighlightLevel::None {
            return status("No analysis has been performed".into(), Some("Highlighting disabled".into()));
        }
        let counts: Vec<_> = self.severity_counts().into_iter().map(|(severity, count)| count_message(severity, count)).collect();
        status(if counts.is_empty() { "No problems found".into() } else { counts.join(", ").into() }, None)
    }

    /// The mouse came over the widget or left it.
    pub(super) fn on_inspection_hover(&mut self, inside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if inside {
            self.inspection.alarm = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SHOW_DELAY).await;
                this.update_in(cx, |this, window, cx| this.show_inspection_popup(window, cx)).ok();
            }));
        } else {
            self.hide_inspection_popup_later(window, cx);
        }
    }

    /// `scheduleHide`.
    fn hide_inspection_popup_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (apex, asked) = (window.mouse_position(), Instant::now());
        self.inspection.alarm = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(HIDE_DELAY).await;
                let waits = this.update_in(cx, |this, window, cx| {
                    let popup = &this.inspection;
                    if popup.inside || popup.shown.as_ref().is_some_and(|shown| shown.list.as_ref().is_some_and(PopupChain::is_open)) {
                        return false;
                    }
                    let waits = asked.elapsed() < DISMISS_DELAY && this.in_safe_zone(apex, window);
                    if !waits {
                        this.hide_inspection_popup(cx);
                    }
                    waits
                });
                if !waits.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// `isMouseInSafeZone`: over the popup or the widget, or on the way from `apex` to the popup.
    fn in_safe_zone(&self, apex: Point<Pixels>, window: &Window) -> bool {
        let Some(shown) = &self.inspection.shown else { return false };
        let mouse = window.mouse_position();
        let popup = shown.host.bounds() - window.bounds().origin;
        let popup = popup.dilate(SAFE_ZONE_SLACK);
        if popup.contains(&mouse) || self.inspection.anchor.get().dilate(SAFE_ZONE_SLACK).contains(&mouse) {
            return true;
        }
        !popup.contains(&apex) && is_movement_towards(Some(apex.map(f32::from)), mouse.map(f32::from), popup.map(f32::from))
    }

    /// `hidePopup`.
    pub(super) fn hide_inspection_popup(&mut self, cx: &mut Context<Self>) {
        self.inspection.alarm = None;
        self.inspection.inside = false;
        if let Some(shown) = self.inspection.shown.take() {
            if let Some(list) = shown.list {
                list.close(cx);
            }
            shown.host.close(cx);
            cx.notify();
        }
    }

    pub(super) fn shows_inspection_popup(&self) -> bool {
        self.inspection.shown.is_some()
    }

    /// Where a popup of this size goes on the screen (`getPopupPoint`).
    fn inspection_popup_bounds(&self, content: Size<f32>, window: &Window, cx: &App) -> Bounds<Pixels> {
        let border = popup_window::default_content_border(cx);
        let inset = 2. * popup_window::border_inset(border);
        let window_size = size(content.width + inset, content.height + inset);
        let anchor = self.inspection.anchor.get();
        let at = anchor.bottom_right() + point(px(DELTA - content.width), px(DELTA));
        let origin = popup_window::shown_at(window.bounds().origin + at, border);
        Bounds::new(popup_window::fitted(origin, window_size, window, cx), window_size.map(px))
    }

    /// `showPopup`.
    fn show_inspection_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspection.alarm = None;
        if self.inspection.shown.is_some() {
            return;
        }
        let content = Content::new(self.inspection_status(), window, cx);
        let bounds = self.inspection_popup_bounds(content.size, window, cx);
        let owner = window.window_handle();
        let editor = cx.weak_entity();
        let view = cx.new(|_| PopupView { content, editor, owner });
        let host = PopupHost::open(view.clone(), bounds, cx);
        let this = cx.weak_entity();
        // Escape, and any action (`beforeActionPerformed`); typing leaves it.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let typed = event.keystroke.key_char.is_some() && !event.keystroke.modifiers.platform && !event.keystroke.modifiers.control;
            if window.window_handle() != owner || typed && event.keystroke.key != "enter" && event.keystroke.key != "tab" {
                return;
            }
            this.update(cx, |this, cx| this.hide_inspection_popup(cx)).ok();
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
            }
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            let list = this.inspection.shown.as_ref().and_then(|shown| shown.list.as_ref());
            if !window.is_window_active() && !list.is_some_and(PopupChain::is_open) {
                this.hide_inspection_popup(cx);
            }
        });
        let release = cx.on_release(|this, cx| {
            if let Some(shown) = this.inspection.shown.take() {
                shown.host.close(cx);
            }
        });
        self.inspection.shown = Some(Shown { view, host, list: None, _closing: vec![keys, activation, release] });
        cx.notify();
    }

    /// `updateVisiblePopup`: its texts follow the problems.
    pub(super) fn update_inspection_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.inspection.shown else { return };
        let status = self.inspection_status();
        if shown.view.read(cx).content.status == status {
            return;
        }
        let content = Content::new(status, window, cx);
        shown.host.place(self.inspection_popup_bounds(content.size, window, cx), cx);
        shown.view.update(cx, |view, cx| {
            view.content = content;
            cx.notify();
        });
    }

    /// Shows a list with its top left at `at` in the popup.
    fn show_inspection_list(
        &mut self,
        list: Entity<ListPopup>,
        at: Point<Pixels>,
        on_event: impl Fn(&mut Self, &PopupChain, usize, &str, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = &mut self.inspection.shown else { return };
        let list_size = list.read(cx).size_for_window(window, cx);
        let origin = popup_window::fitted(shown.host.bounds().origin + at, list_size, window, cx);
        let (this, owner) = (cx.weak_entity(), window.window_handle());
        let chosen = this.clone();
        let on_event = move |chain: &PopupChain, level: usize, event: &ListPopupEvent, cx: &mut App| {
            if let ListPopupEvent::Chosen(id) = event {
                chosen.update(cx, |this, cx| on_event(this, chain, level, id, cx)).ok();
            }
        };
        let on_closed = move |cx: &mut App| {
            // Once the focus is back in the frame, or in another application.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(HIDE_DELAY).await;
                owner.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if !popup_window::is_active(window, cx) {
                            this.hide_inspection_popup(cx);
                        }
                    })
                })
            })
            .detach();
        };
        shown.list = Some(PopupChain::open(list, origin, window, on_event, on_closed, cx));
    }

    /// `MenuAction`'s popup.
    fn show_inspection_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let setting = InspectionWidget::get(cx);
        let toggle = |id, text, on| ListEntry::Item(ListItem::new(id, text).toggle(on));
        let entries = vec![
            // What a server looks for is its own settings.
            ListEntry::Item(ListItem::new(CONFIGURE, "Configure Inspections\u{2026}").unported()),
            ListEntry::Item(ListItem::new(GOES_THROUGH, goes_through_text(cx)).submenu(true)),
            ListEntry::Separator,
            // There are no import hints (`isAutohintsAvailable`).
            ListEntry::Item(ListItem::new(IMPORT_TOOLTIP, "Show Auto-Import Tooltip").toggle(false).enabled(false)),
            toggle(COMPACT_VIEW, "Compact View", setting.compact),
        ];
        let list = cx.new(|cx| ListPopup::new(None, entries, cx));
        let on_event = move |this: &mut Self, chain: &PopupChain, level: usize, id: &str, cx: &mut Context<Self>| match id {
            GOES_THROUGH => {
                let entries = goes_through(InspectionWidget::get(cx).errors_first).map(|(id, text, on)| toggle(id, text, on));
                let step = cx.new(|cx| ListPopup::new(None, entries.into(), cx));
                chain.open_step(level, step, cx);
            }
            _ => {
                // An action closes the popup too (`beforeActionPerformed`).
                this.hide_inspection_popup(cx);
                match id {
                    ERRORS_FIRST | ALL_PROBLEMS => InspectionWidget::change(cx, |setting| setting.errors_first = id == ERRORS_FIRST),
                    COMPACT_VIEW => InspectionWidget::change(cx, |setting| setting.compact = !setting.compact),
                    _ => {}
                }
            }
        };
        self.show_inspection_list(list, at, on_event, window, cx);
    }

    pub(super) fn choose_level(&mut self, level: HighlightLevel, cx: &mut Context<Self>) {
        if level == self.level {
            return;
        }
        self.set_highlight_level(level, cx);
        if let Some((_, handler)) = self.level_handler.clone() {
            // It changes this editor.
            cx.defer(move |cx| handler(level, cx));
        }
    }

    /// The link's list of levels, its texts under the link's.
    fn show_levels(&mut self, link: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let shift = theme.px("Popup.Selection.leftRightInset", 8)
            + theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8)).left;
        let entries = HighlightLevel::LEVELS.map(|level| ListEntry::Item(ListItem::new(level.id(), level.name())));
        let style = ListStyle { min_width: f32::from(link.size.width) + 2. * f32::from(shift), combo_box: true, ..Default::default() };
        let list = cx.new(|cx| ListPopup::new(None, entries.into(), cx).with_style(style));
        let on_event = |this: &mut Self, chain: &PopupChain, _: usize, id: &str, cx: &mut Context<Self>| {
            chain.close(cx);
            if let Some(level) = HighlightLevel::of_id(id) {
                this.choose_level(level, cx);
            }
        };
        let at = point(link.origin.x - shift, link.bottom() + px(LIST_GAP));
        self.show_inspection_list(list, at, on_event, window, cx);
    }
}

/// The popup's content and where its parts go.
struct Content {
    status: Status,
    link: SharedString,
    link_size: Size<f32>,
    /// The first row's height, and the second's.
    rows: [f32; 2],
    size: Size<f32>,
}

impl Content {
    fn new(status: Status, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, theme.ui_font_size, window));
        let line = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
        let link: SharedString = format!("Highlight: {}", status.level.name()).into();
        let (link_width, link_height) = link_label::LinkLabel::size(&link, true, window, cx);
        let menu = if status.menu { MENU_BUTTON } else { 0. };
        let menu_width = if status.menu { MENU_BUTTON + 2. * MENU_SIDES } else { 0. };
        let rows = [line.max(menu) + 2. * PADDING, if status.details.is_some() { line + PADDING } else { 0. }];
        let details = status.details.as_deref().map_or(0., |details| PADDING + width(details) + MENU_SIDES);
        let widest = (PADDING + width(&status.text) + menu_width).max(details).max(link_width + 2. * (LINK_INSET + PADDING)).max(MIN_WIDTH);
        let height = rows[0] + rows[1] + link_height + 2. * LOWER_PADDING;
        Self { status, link, link_size: size(link_width + 2. * LINK_INSET, link_height), rows, size: size(widest.ceil(), height) }
    }

    fn link_bounds(&self) -> Bounds<Pixels> {
        Bounds::new(point(px(PADDING), px(self.rows[0] + self.rows[1] + LOWER_PADDING)), self.link_size.map(px))
    }
}

struct PopupView {
    content: Content,
    editor: WeakEntity<Editor>,
    owner: gpui::AnyWindowHandle,
}

impl PopupView {
    /// Runs `run` in the editor's window once this one is done with its event.
    fn tell(&self, run: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) + 'static, cx: &mut App) {
        let (editor, owner) = (self.editor.clone(), self.owner);
        cx.defer(move |cx| drop(owner.update(cx, |_, window, cx| editor.update(cx, |editor, cx| run(editor, window, cx)))));
    }

    /// `mouseEntered` and `mouseExited`.
    fn mouse_inside(&self, inside: bool, cx: &mut App) {
        self.tell(
            move |editor, window, cx| {
                if editor.inspection.shown.is_some() && std::mem::replace(&mut editor.inspection.inside, inside) && !inside {
                    editor.hide_inspection_popup_later(window, cx);
                }
            },
            cx,
        );
    }
}

impl gpui::Render for PopupView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let content = &self.content;
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let color = theme.color_or("Label.foreground", if theme.is_dark() { 0xBBBBBB } else { 0x000000 });
        // A label as tall as its font's height, centered in `height`, whole pixels up.
        let label = |text: SharedString, top: f32, height: f32| {
            let top = top + ((height - metrics.height as f32) / 2.).floor();
            div()
                .absolute()
                .left(px(PADDING))
                .top(px(top) + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
                .text_size(theme.ui_font_size)
                .text_color(color)
                .child(text)
        };
        let [first, second] = content.rows;
        let link = content.link_bounds();
        let background =
            theme.color_chain(&["Editor.ToolTip.background", "ToolTip.background"], if theme.is_dark() { 0x3C3F41 } else { 0xF2F2F2 });
        // `UIUtil.getToolTipActionBackground`.
        let lower = theme.color_or("ToolTip.Actions.background", if theme.is_dark() { 0x43474A } else { 0xEBEBEB });
        let menu = content.status.menu.then(|| {
            let this = cx.weak_entity();
            let button = ActionButton::new("inspection-menu", "expui/general/moreVertical.svg").size(px(MENU_BUTTON));
            div().absolute().top(px(PADDING)).right(px(MENU_SIDES)).size(px(MENU_BUTTON)).child(button.on_click_bounds(
                move |bounds, _, cx| {
                    // `AbstractPopup.defaultPointUnderneathOf`.
                    let at = point(bounds.left() + px(2.), bounds.bottom());
                    this.update(cx, |this, cx| this.tell(move |editor, window, cx| editor.show_inspection_menu(at, window, cx), cx)).ok();
                },
            ))
        });
        let level = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            this.tell(move |editor, window, cx| editor.show_levels(link, window, cx), cx);
        });
        let this = cx.weak_entity();
        let leaves = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
                    this.update(cx, |this, cx| this.mouse_inside(false, cx)).ok();
                });
            },
        );
        let body = div()
            .id("inspection-popup")
            .relative()
            .size_full()
            .bg(background)
            .on_hover(cx.listener(|this, inside: &bool, _, cx| this.mouse_inside(*inside, cx)))
            .child(leaves.absolute().size_full())
            .child(label(content.status.text.clone(), 0., first))
            .children(content.status.details.clone().map(|details| label(details, first, second - PADDING)))
            .children(menu)
            .child(div().absolute().left_0().top(px(first + second)).w_full().bottom_0().bg(lower))
            .child(
                div()
                    .absolute()
                    .left(link.origin.x + px(LINK_INSET))
                    .top(link.origin.y)
                    .child(LinkLabel::new("highlight-level", content.link.clone()).icon_after(CHEVRON).on_click(level)),
            );
        div().size_full().child(popup_window::bordered(popup_window::default_content_border(cx), body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_have_their_plural() {
        assert_eq!(count_message(Severity::Error, 1), "1 error");
        assert_eq!(count_message(Severity::WeakWarning, 2), "2 weak warnings");
    }

    #[test]
    fn levels_keep_their_names() {
        assert!(HighlightLevel::LEVELS.iter().all(|level| HighlightLevel::of_id(level.id()) == Some(*level)));
        assert!(HighlightLevel::Syntax.shows(Severity::Error) && !HighlightLevel::Syntax.shows(Severity::Warning));
    }
}
