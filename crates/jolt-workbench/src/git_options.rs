// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/merge/dialog/CmdLabel.kt
// - plugins/git4idea/backend/src/merge/dialog/GitOptionsPanel.kt
// - plugins/git4idea/backend/src/merge/dialog/OptionButton.kt
// - plugins/git4idea/backend/src/merge/dialog/GitOptionsPopupBuilder.kt
// - plugins/git4idea/backend/src/merge/dialog/OptionListCellRenderer.kt
// - plugins/git4idea/backend/src/merge/GitMergeDialog.kt (createSouthPanelWithOptionsDropDown)
// - platform/platform-api/src/com/intellij/execution/ui/TagButton.java

//! The parts Git's command dialogs share (`git4idea.merge.dialog`): the command's label at the
//! start of their field, the "Modify options" link and the popup it opens, and the chosen
//! options as tags under the field.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled, Window, canvas, div, px,
};
use jolt_ui::combo_box::Flat;
use jolt_ui::list_popup::{ColoredRenderer, ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupWindow};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme, FontMetrics};

/// MigLayout's default gap on macOS, between the dialogs' rows and between the tags
/// (`PlatformDefaults`).
pub(crate) const GAP: f32 = 7.;
/// The field's row: a flat combo box's height.
pub(crate) fn row_height(cx: &App) -> f32 {
    LAST_FIELD.height(cx)
}
/// `CmdLabel`'s gap before its text.
const CMD_TEXT_X: f32 = 6.;
/// `TagButton`: its close button 16 wide, 9 from the right, a pixel below center; the text
/// centered in the room `margin.right` (16) leaves.
const TAG_CLOSE_SIZE: f32 = 16.;
const TAG_CLOSE_RIGHT: f32 = 9.;
const TAG_MARGIN_RIGHT: f32 = 16.;
/// `createSouthPanelWithOptionsDropDown`: the left panel's gap (`hgap = 5`) on both sides of its
/// empty center, between the help button and the link.
const LINK_GAP: f32 = 2. * 5.;
/// `DropDownLink`: its icon a pixel after the text, and its focus insets (0, 1).
const LINK_ICON_GAP: f32 = 1.;
const LINK_FOCUS_INSET: f32 = 1.;
const LINK_TEXT: &str = "Modify options";
/// The popup below the link (`DropDownLink.showPopup`: at its height and 4 more).
const LINK_POPUP_GAP: f32 = 4.;
/// `OptionListCellRenderer`: the options' column 50 past the longest description.
const OPTION_COLUMN_GAP: f32 = 50.;

/// An option of a command (`GitPullOption`, `GitMergeOption`).
pub(crate) trait GitOption: Copy + PartialEq + 'static {
    const ALL: &'static [Self];
    fn flag(self) -> &'static str;
    fn description(self) -> &'static str;
    /// `isOptionSuitable`: whether `other` goes with this option.
    fn allows(self, other: Self) -> bool;
    /// `hasSeparatorAbove`: a separator before it in the popup.
    fn separator_above(self) -> bool {
        false
    }
    /// Whether it shows as a tag once chosen (`GitRebaseDialog` tags only `REBASE_FLAGS`).
    fn tagged(self) -> bool {
        true
    }
    /// Whether the popup offers it at all (`isOptionEnabled`), whatever is chosen.
    fn available(self) -> bool {
        true
    }
}

/// The least size of the Merge and Pull dialogs (`window.minimumSize`).
pub const DIALOG_MIN_SIZE: gpui::Size<f32> = gpui::Size { width: 200., height: 60. };

/// The chosen options, and the popup choosing them while it shows.
pub(crate) struct Options<T> {
    pub chosen: Vec<T>,
    /// How often one was chosen or taken away, each time packing the dialog.
    pub changes: usize,
    popup: Option<(Entity<ListPopup>, PopupWindow)>,
    link_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl<T: GitOption> Options<T> {
    pub fn new(chosen: Vec<T>) -> Self {
        Self { chosen, changes: 0, popup: None, link_bounds: Rc::default() }
    }

    /// The flags as the settings keep them.
    pub fn saved(chosen: &[T]) -> serde_json::Value {
        chosen.iter().map(|option| serde_json::Value::from(option.flag())).collect::<Vec<_>>().into()
    }

    /// The options of saved flags.
    pub fn restore(saved: Option<serde_json::Value>) -> Vec<T> {
        saved
            .and_then(|value| value.as_array().cloned())
            .map(|flags| {
                flags.iter().filter_map(|flag| flag.as_str()).filter_map(|flag| T::ALL.iter().copied().find(|o| o.flag() == flag)).collect()
            })
            .unwrap_or_default()
    }

    pub fn contains(&self, option: T) -> bool {
        self.chosen.contains(&option)
    }

    /// `optionChosen`: a chosen option toggles off; one the chosen ones don't allow can't be
    /// chosen.
    pub fn toggle(&mut self, option: T, cx: &mut App) {
        if let Some(index) = self.chosen.iter().position(|chosen| *chosen == option) {
            self.chosen.remove(index);
        } else if self.chosen.iter().all(|chosen| chosen.allows(option)) {
            self.chosen.push(option);
        } else {
            return;
        }
        self.changes += 1;
        if let Some((popup, _)) = &self.popup {
            popup.update(cx, |popup, cx| popup.set_entries(self.entries(), cx));
        }
    }

    /// `GitOptionsPopupBuilder`'s rows: a check mark on the chosen ones, each option's
    /// description and its flag.
    fn entries(&self) -> Vec<ListEntry> {
        let mut entries = Vec::new();
        for &option in T::ALL {
            if option.separator_above() {
                entries.push(ListEntry::Separator);
            }
            let chosen = self.chosen.contains(&option);
            let enabled = option.available() && (chosen || self.chosen.iter().all(|other| other.allows(option)));
            let mut item = ListItem::new(option.flag(), option.description()).enabled(enabled).column(option.flag());
            if chosen {
                item = item.checked();
            }
            entries.push(ListEntry::Item(item));
        }
        entries
    }

    /// The popup (`GitOptionsPopupBuilder.createPopup`), in a window of its own under the link;
    /// choosing an option toggles it and leaves the popup open, which closes when another window
    /// takes the focus (`cancelOnWindowDeactivation`) or on Escape.
    pub fn show_popup<V: 'static>(
        view: &mut V,
        state: fn(&mut V) -> &mut Self,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let options = state(view);
        if options.popup.is_some() {
            return;
        }
        let bounds = options.link_bounds.get();
        let style = ListStyle {
            colored_renderer: Some(ColoredRenderer {
                icon_gap: jolt_ui::colored_text::ICON_TEXT_GAP,
                column_gap: OPTION_COLUMN_GAP,
                icon_when_any: false,
            }),
            keep_open: true,
            ..Default::default()
        };
        let entries = options.entries();
        let popup = cx.new(|cx| ListPopup::new(Some(title.into()), entries, cx).with_style(style));
        cx.subscribe(&popup, move |view, _, event: &ListPopupEvent, cx| {
            if let ListPopupEvent::Chosen(flag) = event
                && let Some(&option) = T::ALL.iter().find(|option| option.flag() == flag.as_ref())
            {
                state(view).toggle(option, cx);
                cx.notify();
            }
        })
        .detach();
        let origin = window.bounds().origin + gpui::point(bounds.origin.x, bounds.origin.y + bounds.size.height + px(LINK_POPUP_GAP));
        let owner = cx.weak_entity();
        let on_close = move |_, cx: &mut App| {
            let closed = |view: &mut V, cx: &mut Context<V>| {
                state(view).popup = None;
                cx.notify();
            };
            owner.update(cx, closed).ok();
        };
        let shown = PopupWindow::open_popup(popup.clone(), origin, window, on_close, cx);
        state(view).popup = Some((popup, shown));
    }

    pub fn close_popup(&mut self, cx: &mut App) {
        if let Some(window) = self.popup.take().and_then(|(_, shown)| shown.window()) {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }

    /// The south panel's link's width, with the gaps before it.
    pub fn link_width(window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        LINK_GAP
            + LINK_FOCUS_INSET
            + f32::from(java_string_width(LINK_TEXT, &font, theme.ui_font_size, window))
            + LINK_ICON_GAP
            + 16.
            + LINK_FOCUS_INSET
    }

    /// "Modify options" (`DropDownLink`) after the help button, which opens the popup.
    pub fn render_link<V: 'static>(
        &self,
        state: fn(&mut V) -> &mut Self,
        title: &'static str,
        window: &Window,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let text_width = f32::from(java_string_width(LINK_TEXT, &font, theme.ui_font_size, window));
        let height = jolt_ui::button::height(cx);
        let link = theme.color_or("Link.activeForeground", 0x71A1FE);
        let measured = self.link_bounds.clone();
        let owner = cx.weak_entity();
        div()
            .flex_none()
            .pl(px(LINK_GAP))
            .child(
                div()
                    .id("modify-options")
                    .relative()
                    .w(px(LINK_FOCUS_INSET + text_width + LINK_ICON_GAP + 16. + LINK_FOCUS_INSET))
                    .h(px(height))
                    .cursor_pointer()
                    .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().size_full())
                    .child(
                        div()
                            .absolute()
                            .left(px(LINK_FOCUS_INSET))
                            .top(metrics.top_for_baseline(metrics.label_baseline(0, height as i32)))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .text_color(link)
                            .child(LINK_TEXT),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(LINK_FOCUS_INSET + text_width + LINK_ICON_GAP))
                            .top(px(((height - 16.) / 2.).floor()))
                            .child(jolt_ui::icon("expui/general/chevronDown.svg")),
                    )
                    // The field keeps the focus, which comes back to it as the popup closes.
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        window.prevent_default();
                        owner.update(cx, |view, cx| Self::show_popup(view, state, title, window, cx)).ok();
                    }),
            )
            .into_any_element()
    }

    /// `GitOptionsPanel`: a `TagButton` for each chosen option, in a line at `top`.
    pub fn render_tags<V: 'static>(&self, state: fn(&mut V) -> &mut Self, top: f32, window: &Window, cx: &mut Context<V>) -> AnyElement {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let fill = theme.color_or("Tag.background", 0x26282C);
        let foreground = theme.color_or("Button.foreground", 0xD1D3D9);
        let height = jolt_ui::button::height(cx);
        let insets = jolt_ui::button::INSETS;
        let mut x = 0.;
        let mut tags = div().absolute().left_0().top(px(top)).h(px(height)).w_full();
        for &option in self.chosen.iter().filter(|option| option.tagged()) {
            let text = option.flag();
            let text_width = f32::from(java_string_width(text, &font, theme.ui_font_size, window));
            // `TagButton`: a button's width with `margin.right`'s room for the close button.
            let width = (28. + text_width + 2. * insets).max(78.) + TAG_MARGIN_RIGHT - 2. * insets;
            let text_x = insets + (((width - 2. * insets - TAG_MARGIN_RIGHT) - text_width) / 2.).floor();
            let owner = cx.weak_entity();
            tags = tags.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top_0()
                    .w(px(width))
                    .h(px(height))
                    // A pill: its arc the body's height.
                    .child(
                        div()
                            .absolute()
                            .left(px(insets))
                            .top(px(insets))
                            .w(px(width - 2. * insets))
                            .h(px(height - 2. * insets))
                            .rounded(px((height - 2. * insets) / 2.))
                            .bg(fill),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(text_x))
                            .top(metrics.top_for_baseline(metrics.label_baseline(insets as i32, (height - 2. * insets) as i32)))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .text_color(foreground)
                            .child(text),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tag-close-{text}")))
                            .absolute()
                            .left(px(width - TAG_CLOSE_SIZE - TAG_CLOSE_RIGHT))
                            .top(px(((height - TAG_CLOSE_SIZE) / 2.).floor() + 1.))
                            .child(jolt_ui::icon("expui/general/closeSmall.svg"))
                            .on_click(move |_, _, cx| {
                                owner
                                    .update(cx, |view, cx| {
                                        state(view).toggle(option, cx);
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    ),
            );
            x += width + GAP;
        }
        tags.into_any_element()
    }

    /// The dialog packed around its content of `size` after each change (`optionChosen`). A panel of tags
    /// `width("100%")` keeps the dialog's width.
    pub fn packed(&self, size: gpui::Size<f32>, fills_width: bool) -> jolt_ui::dialog::Packed {
        let tags = self.chosen.iter().any(|option| option.tagged());
        jolt_ui::dialog::Packed { times: self.changes, size, keeps_width: fills_width && tags }
    }

    /// The tags' row's room under the field, while options are chosen.
    pub fn tags_height(&self, cx: &App) -> f32 {
        if self.chosen.iter().any(|option| option.tagged()) { GAP + jolt_ui::button::height(cx) } else { 0. }
    }
}

/// `CmdLabel`: the command in a frame open to the right (an even-odd ring of the field's
/// outline), `width` wide, its label 6 in and centered.
pub(crate) fn render_command(text: &'static str, width: f32, cx: &App) -> AnyElement {
    command_label(text, 0., width, cx).into_any_element()
}

/// A `CmdLabel` at `x`, for the caller to add its components to (`addComponent`).
pub(crate) fn command_label(text: &'static str, x: f32, width: f32, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let border = theme.color_or("Component.borderColor", 0x40434A);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let height = row_height(cx);
    let label_height = metrics.height;
    let label_top = (height as i32 - label_height) / 2;
    div()
        .absolute()
        .left(px(x))
        .top_0()
        .w(px(width))
        .h(px(height))
        .child(div().absolute().left_0().top(px(2.)).w(px(1.)).h(px(height - 4.)).bg(border))
        .child(div().absolute().left_0().top(px(2.)).w(px(width)).h(px(1.)).bg(border))
        .child(div().absolute().left_0().top(px(height - 3.)).w(px(width)).h(px(1.)).bg(border))
        .child(
            div()
                .absolute()
                .left(px(CMD_TEXT_X))
                .top(metrics.top_for_baseline(metrics.label_baseline(label_top, label_height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                .child(text),
        )
}

/// `CmdLabel.addComponent`'s gap before each component after the text.
pub(crate) const CMD_COMPONENT_GAP: f32 = CMD_TEXT_X;

/// The flat combo boxes of a command's field: one with lines all round (a remote's), and the last
/// one, open at the left, with room for its focus at the right (a branch's).
pub(crate) const MIDDLE_FIELD: Flat = Flat { outer: (2., 0., 2., 0.), left: true, right: true };
pub(crate) const LAST_FIELD: Flat = Flat { outer: (2., 0., 2., 2.), left: false, right: true };
