// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/fields/ExpandableTextField.java
// - platform/platform-api/src/com/intellij/ui/components/fields/ExpandableSupport.java
// - platform/platform-impl/src/com/intellij/ui/ExpandableActions.java
// - platform/platform-api/src/com/intellij/ui/RawCommandLineEditor.java
// - platform/util/src/com/intellij/util/execution/ParametersListUtil.java

//! A text field of one line for a text of several parts, with a button that opens it in a larger area over the field, a line for
//! each part (`ExpandableTextField`). The area takes the focus; however it closes, the field gets the text back in one line.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Edges, Entity, Font, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Render, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    WindowHandle, canvas, div, px, size,
};

use crate::browse_field::Browse;
use crate::field_extensions::{self, Extension};
use crate::form::{BorderedField, FIELD_INSETS, field_height, field_margins};
use crate::help_tooltip::HelpTooltip;
use crate::list_popup;
use crate::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts};
use crate::popup_window::{self, PopupCornerType};
use crate::text_area::{self, TextArea};
use crate::text_field::{LineWrap, TextField};
use crate::title_panel::TitlePanel;
use crate::{ActiveTheme as _, FontMetrics, icon};

const EXPAND: &str = "ExpandExpandableComponent";
const COLLAPSE: &str = "CollapseExpandableComponent";
/// How large the area is for its text, in heights of a line (`ExpandableTextField`'s `prepare`).
const AREA: (f32, f32) = (32., 16.);
/// How much wider than the field the area would be not to be made as wide (`ExpandableSupport.expand`).
const LEAST_DIFFERENCE: f32 = 50.;
/// The collapse button's border: above, below and after its icon.
const COLLAPSE_BORDER: f32 = 5.;
const ICON: f32 = 16.;

/// What is between the parts of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Parts {
    /// Spaces, which quotes keep in a part (`DEFAULT_LINE_PARSER`, `DEFAULT_LINE_JOINER`).
    #[default]
    Spaces,
    /// `COLON_LINE_PARSER`, `COLON_LINE_JOINER`.
    Semicolons,
}

impl Parts {
    /// The text with a line for each part.
    fn lines(self, text: &str) -> String {
        match self {
            Self::Spaces => parameters(text).join("\n"),
            Self::Semicolons => text.split(';').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"),
        }
    }

    /// The text in one line.
    fn joined(self, text: &str) -> String {
        split_by_lines(text).join(match self {
            Self::Spaces => " ",
            Self::Semicolons => ";",
        })
    }
}

/// `ParametersListUtil.parse`, keeping the quotes: parameters end at white space outside of double quotes, which a backslash escapes.
fn parameters(text: &str) -> Vec<String> {
    let mut parameters = Vec::new();
    let mut parameter = String::new();
    let (mut in_quotes, mut escaped) = (false, false);
    let mut characters = text.trim().chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '"' => {
                in_quotes ^= !escaped;
                escaped = false;
            }
            _ if character.is_whitespace() && !in_quotes => {
                if !parameter.is_empty() {
                    parameters.push(std::mem::take(&mut parameter));
                }
                continue;
            }
            '\\' if characters.peek() == Some(&'"') => escaped = true,
            _ => {}
        }
        parameter.push(character);
    }
    if !parameter.is_empty() {
        parameters.push(parameter);
    }
    parameters
}

/// `StringUtil.splitByLines`: apart at line breaks with the spaces around them, without empty lines at the end.
fn split_by_lines(text: &str) -> Vec<&str> {
    let breaks = |character: char| matches!(character, '\r' | '\n');
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(breaks) {
        lines.push(rest[..at].trim_end_matches(' '));
        rest = rest[at..].trim_start_matches(breaks).trim_start_matches(' ');
    }
    lines.push(rest);
    while lines.len() > 1 && lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

/// `KeymapUtil.createTooltipText`.
fn tooltip(key: &str, fallback: &str, action: &str, cx: &App) -> HelpTooltip {
    let text = ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_else(|| SharedString::from(fallback.to_owned()));
    match ActionShortcuts::text(action, cx) {
        Some(shortcut) => HelpTooltip::new(format!("{text} ({shortcut})")),
        None => HelpTooltip::new(text),
    }
}

/// Shows a [`TextField`] of one line.
#[derive(IntoElement)]
pub struct ExpandableField {
    field: Entity<TextField>,
    width: f32,
    parts: Parts,
    font: Option<Font>,
    inserts: Option<Browse>,
    title: Option<SharedString>,
    footer: Option<SharedString>,
}

impl ExpandableField {
    pub fn new(field: Entity<TextField>, width: f32, parts: Parts) -> Self {
        Self { field, width, parts, font: None, inserts: None, title: None, footer: None }
    }

    /// In place of the editor's (`setMonospaced(false)`).
    pub fn font(mut self, font: Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Above the area (`setTitle`).
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Below the area (`ExpandableSupport.setComment`).
    pub fn footer(mut self, footer: impl Into<SharedString>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    /// A field for a program's arguments (`RawCommandLineEditor`): its context menu has a path chosen and puts it into the text.
    pub fn inserts_paths(mut self, what: Browse) -> Self {
        self.inserts = Some(what);
        self
    }
}

impl RenderOnce for ExpandableField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = gpui::ElementId::from(("expandable-field", self.field.entity_id()));
        let expansion = window.use_keyed_state(id, cx, |_, cx| {
            // `ancestorRemoved`.
            cx.on_release(|expansion: &mut Expansion, cx| expansion.collapse(cx)).detach();
            Expansion::default()
        });
        let enabled = self.field.read(cx).is_enabled();
        if !enabled {
            // `ExpandableTextField.setEnabled`.
            expansion.update(cx, |expansion, cx| expansion.collapse(cx));
        }
        let font = self.font.unwrap_or_else(|| cx.theme().editor_font());
        let (title, footer) = (self.title, self.footer);
        let source = Source { field: self.field.clone(), width: self.width, parts: self.parts, font: font.clone(), title, footer };
        let expand = {
            let expansion = expansion.clone();
            move |window: &mut Window, cx: &mut App| Expansion::expand(&expansion, &source, window, cx)
        };
        let source_field = self.field.clone();
        let field = BorderedField::new(self.field, self.width)
            .font(font)
            .enabled(enabled)
            .with_extension(button(enabled.then(|| expand.clone()), cx));
        div()
            .relative()
            .flex_none()
            .child(
                canvas(move |bounds, _, cx| expansion.update(cx, |it, cx| it.placed(bounds, cx)), |_, _, _, _| {}).absolute().size_full(),
            )
            .capture_key_down(move |event, window, cx| {
                if enabled && ActionKeystrokes::matches(EXPAND, &event.keystroke, cx) {
                    expand(window, cx);
                    cx.stop_propagation();
                }
            })
            .child(field)
            .map(|element| match self.inserts {
                Some(what) => crate::path_insertion::install(element, &source_field, what, window, cx),
                None => element,
            })
    }
}

/// `ExpandableSupport.createExpandExtension`, which does nothing without `expand`.
fn button(expand: Option<impl Fn(&mut Window, &mut App) + 'static>, cx: &App) -> Extension {
    let tooltip = tooltip("action.expand", "Expand", EXPAND, cx);
    let on_click = expand.map(|expand| Rc::new(expand) as field_extensions::ClickHandler);
    Extension { on_click, tooltip: Some(tooltip), ..Extension::button("expui/inline/expand.svg") }
}

#[derive(Clone)]
struct Source {
    field: Entity<TextField>,
    width: f32,
    parts: Parts,
    font: Font,
    title: Option<SharedString>,
    footer: Option<SharedString>,
}

/// Whether a field is expanded, and where it is in its window.
#[derive(Default)]
struct Expansion {
    popup: Option<(Entity<Expanded>, Rc<Cell<Option<WindowHandle<Expanded>>>>)>,
    bounds: Bounds<Pixels>,
}

impl Expansion {
    /// The field was laid out: `componentMoved`, `componentResized`.
    fn placed(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.bounds, bounds) != bounds && self.popup.is_some() {
            cx.defer(|cx| cx.refresh_windows());
            self.collapse(cx);
        }
    }

    /// The text goes back to the field and the popup away.
    fn collapse(&mut self, cx: &mut App) {
        let Some((expanded, window)) = self.popup.take() else { return };
        cx.defer(move |cx| {
            expanded.update(cx, |expanded, cx| expanded.give_back(cx));
            if let Some(window) = window.take() {
                window.update(cx, |_, window, _| window.remove_window()).ok();
            }
        });
    }

    fn expand(this: &Entity<Self>, source: &Source, window: &mut Window, cx: &mut App) {
        if this.read(cx).popup.is_some() {
            return;
        }
        let bounds = this.read(cx).bounds;
        let theme = cx.theme();
        let line = FontMetrics::new(&source.font.family, theme.ui_font_size, source.font.weight, cx).height as f32;
        // The field's insets with its margin, which has the button's room.
        let layout = field_extensions::layout(
            source.width,
            field_height(cx),
            FIELD_INSETS,
            field_margins(),
            &[button(None::<fn(&mut Window, &mut App)>, cx)],
        );
        let margins = field_margins();
        let insets = Edges {
            top: px(FIELD_INSETS) + margins.top,
            right: px(layout.text_right),
            bottom: px(FIELD_INSETS) + margins.bottom,
            left: px(layout.text_left),
        };
        let mut width = AREA.0 * line + f32::from(insets.left + insets.right) + 2. * text_area::BORDER;
        let mut height = AREA.1 * line + f32::from(insets.top + insets.bottom) + 2. * text_area::BORDER;
        let (field_width, field_height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if width - LEAST_DIFFERENCE < field_width {
            width = field_width;
        }
        height = height.max(2. * field_height);
        let mut origin = window.bounds().origin + bounds.origin;
        if let Some(screen) = popup_window::allowed_bounds(window, cx) {
            let below = f32::from(screen.bottom() - origin.y);
            if below < height {
                let above = f32::from(origin.y - screen.top()) + field_height;
                if above < below {
                    height = below;
                } else {
                    height = height.min(above);
                    origin.y -= px(height - field_height);
                }
            }
        }

        // `AbstractPopup`: the popup is as wide as its widest part, and the title goes above the place for the area
        // (`fixLocateByContent`).
        let area_height = height;
        if let Some(title) = &source.title {
            width = width.max(TitlePanel::new(title.clone(), true).preferred_width(window, cx));
            height += TitlePanel::height(cx);
            origin.y -= px(TitlePanel::height(cx));
        }
        if let Some(footer) = &source.footer {
            width = list_popup::ad_width(footer, width, window, cx);
            height += list_popup::ad_height(footer, width, window, cx);
        }

        let area = area(source, cx);
        let border = popup_window::default_content_border(cx);
        let room = 2. * popup_window::border_inset(border);
        let size_ = size(px(width + room), px(height + room));
        let origin = popup_window::fitted(popup_window::shown_at(origin, border), size_.map(f32::from), window, cx);
        let expanded = cx.new(|_| Expanded {
            area: area.clone(),
            field: source.field.clone(),
            parts: source.parts,
            insets,
            area_height,
            title: source.title.clone(),
            footer: source.footer.clone(),
            expansion: this.downgrade(),
            owner: window.window_handle(),
        });
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size_))),
            titlebar: None,
            focus: true,
            kind: popup_window::kind(window),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let owned = popup_window::Owned::by(window);
        let root = expanded.clone();
        let task = cx.open_window(options, move |window, cx| {
            popup_window::configure(window, PopupCornerType::RoundedWindow, popup_window::root_border(cx), cx);
            TextField::focus(&area, window, cx);
            root.update(cx, |_, cx| {
                // `cancelOnWindowDeactivation(false)`: it stays as another program comes to the front.
                let stays = |_: &Expanded, cx: &App| cx.active_window().is_none();
                popup_window::close_on_focus_lost(owned, window, cx, stays, |expanded, cx| expanded.collapse(cx));
            });
            root
        });
        let handle: Rc<Cell<Option<WindowHandle<Expanded>>>> = Rc::default();
        let opened = handle.clone();
        cx.spawn(async move |_| {
            if let Ok(window) = task.await {
                opened.set(Some(window));
            }
        })
        .detach();
        this.update(cx, |this, _| this.popup = Some((expanded, handle)));
    }
}

/// `createTextArea`, with the field's text and caret.
fn area(source: &Source, cx: &mut App) -> Entity<TextField> {
    let (text, caret, read_only) = {
        let field = source.field.read(cx);
        (source.parts.lines(field.text()), field.caret(), field.is_read_only())
    };
    let theme = cx.theme();
    let style = crate::text_field::TextFieldStyle { font: source.font.clone(), top_aligned: true, ..crate::form::field_style(cx) };
    let disabled = theme.color_or("TextField.inactiveForeground", 0x6F737A);
    let area = TextArea::form_field(cx);
    area.update(cx, |area, cx| {
        area.set_style(style);
        area.set_disabled_color(Some(disabled));
        area.set_line_wrap(LineWrap::Words, cx);
        area.set_text(&text, cx);
        area.select_range(caret, caret, cx);
        area.set_read_only(read_only);
    });
    area
}

/// The popup.
struct Expanded {
    area: Entity<TextField>,
    field: Entity<TextField>,
    parts: Parts,
    /// `setViewportBorder`.
    insets: Edges<Pixels>,
    area_height: f32,
    title: Option<SharedString>,
    footer: Option<SharedString>,
    expansion: WeakEntity<Expansion>,
    owner: AnyWindowHandle,
}

impl Expanded {
    /// `Content.cancel`: puts the text and the caret into the field, unless that is only read.
    fn give_back(&mut self, cx: &mut Context<Self>) {
        let (text, caret) = (self.parts.joined(self.area.read(cx).text()), self.area.read(cx).caret());
        self.field.update(cx, |field, cx| {
            if !field.is_read_only() {
                field.replace_range(0, usize::MAX, &text, cx);
                field.select_range(caret, caret, cx);
            }
        });
    }

    fn collapse(&mut self, cx: &mut Context<Self>) {
        self.expansion.update(cx, |expansion, cx| expansion.collapse(cx)).ok();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let submits = key == "enter" && modifiers == gpui::Modifiers::control();
        // `cancelKeyEnabled`.
        let cancels = key == "escape" && !modifiers.modified();
        if !submits && !cancels && !ActionKeystrokes::matches(COLLAPSE, &event.keystroke, cx) {
            return;
        }
        cx.stop_propagation();
        self.collapse(cx);
        if submits {
            // For the dialog around the field.
            let (owner, keystroke) = (self.owner, event.keystroke.clone());
            cx.defer(move |cx| {
                cx.defer(move |cx| drop(owner.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))));
            });
        }
    }
}

impl Render for Expanded {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `ExpandableSupport.createLabel`.
        let tooltip = tooltip("action.collapse", "Collapse", COLLAPSE, cx);
        let label = div()
            .id("collapse")
            .w(px(ICON + COLLAPSE_BORDER))
            .py(px(COLLAPSE_BORDER))
            .cursor(gpui::CursorStyle::PointingHand)
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|this, _, _, cx| this.collapse(cx)))
            .child(icon("expui/inline/collapse.svg"));
        let label = tooltip.install_on(label, "collapse-tooltip", window, cx);
        let pane = TextArea::new(self.area.clone()).viewport_border(self.insets).above_bar(
            label,
            ICON + COLLAPSE_BORDER,
            ICON + 2. * COLLAPSE_BORDER,
        );
        let border = popup_window::default_content_border(cx);
        let background = cx.theme().color_or("Panel.background", 0x191A1C);
        let width = f32::from(window.viewport_size().width) - 2. * popup_window::border_inset(border);
        let active = popup_window::is_active(window, cx);
        let title = self.title.clone().map(|title| TitlePanel::new(title, true).active(active).render(width, window, cx));
        let footer = self.footer.clone().map(|footer| list_popup::render_ad(footer, width, window, cx));
        let content = div().size_full().children(title).child(div().h(px(self.area_height)).child(pane)).children(footer);
        div().size_full().bg(background).capture_key_down(cx.listener(Self::key)).child(popup_window::bordered(border, content))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Focusable as _, Modifiers, TestAppContext, VisualTestContext, point};

    use super::*;

    /// The texts and results are the reference build's.
    #[test]
    fn a_text_in_lines() {
        let spaces = [
            ("-Xmx2048m  -ea ", "-Xmx2048m\n-ea"),
            ("-Da=\"x y\" -b", "-Da=\"x y\"\n-b"),
            ("a \\\"b c\\\" d", "a\n\\\"b\nc\\\"\nd"),
            ("\"a \\\" b\" c", "\"a \\\" b\"\nc"),
            ("\"open a b", "\"open a b"),
            ("", ""),
            ("a\tb\nc", "a\nb\nc"),
            ("\"\" x", "\"\"\nx"),
            ("a\\ b", "a\\\nb"),
        ];
        for (text, lines) in spaces {
            assert_eq!(Parts::Spaces.lines(text), lines, "{text:?}");
        }
        for (text, lines) in [("master;main", "master\nmain"), (";a;;b;", "a\nb"), ("a b; c", "a b\n c"), ("", "")] {
            assert_eq!(Parts::Semicolons.lines(text), lines, "{text:?}");
        }
    }

    #[test]
    fn lines_in_a_text() {
        let texts = [
            ("a\nb", "a b", "a;b"),
            ("a\n\n\nb\n", "a b", "a;b"),
            ("\na", " a", ";a"),
            (" a \n b ", " a b ", " a;b "),
            ("", "", ""),
            ("\n", "", ""),
            ("a \n \n b", "a  b", "a;;b"),
            ("a\t\nb", "a\t b", "a\t;b"),
        ];
        for (text, spaces, semicolons) in texts {
            assert_eq!((Parts::Spaces.joined(text), Parts::Semicolons.joined(text)), (spaces.into(), semicolons.into()), "{text:?}");
        }
    }

    struct Form(Entity<TextField>);

    impl Render for Form {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(ExpandableField::new(self.0.clone(), 200., Parts::Spaces))
        }
    }

    fn opened(cx: &mut VisualTestContext) -> WindowHandle<Expanded> {
        cx.run_until_parked_with_frame();
        cx.windows().iter().find_map(|window| window.downcast::<Expanded>()).expect("the popup")
    }

    #[gpui::test]
    fn the_area_is_over_the_field_with_a_title_too(cx: &mut TestAppContext) {
        struct Titled(Entity<TextField>, bool);
        impl Render for Titled {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let field = ExpandableField::new(self.0.clone(), 200., Parts::Spaces);
                div().pt(px(100.)).child(if self.1 { field.title("Options").footer("One in each line") } else { field })
            }
        }
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let (form, mut cx) = cx.add_window_view(|_, cx| Titled(cx.new(TextField::new), false));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let mut place = |titled: bool| {
            form.update(cx, |form, cx| {
                form.1 = titled;
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            cx.simulate_click(point(px(180.), px(117.)), Modifiers::default());
            let mut popup = VisualTestContext::from_window(opened(cx).into(), cx);
            let bounds = popup.update(|window, _| window.bounds());
            popup.simulate_keystrokes("escape");
            cx.run_until_parked_with_frame();
            bounds
        };
        let (plain, titled) = (place(false), place(true));
        let (title, footer) = cx.update(|window, cx| {
            let footer = list_popup::ad_height(&"One in each line".into(), f32::from(titled.size.width), window, cx);
            (px(TitlePanel::height(cx)), px(footer))
        });
        assert_eq!(titled.origin, point(plain.origin.x, plain.origin.y - title));
        assert_eq!(titled.size, size(plain.size.width, plain.size.height + title + footer));
    }

    #[gpui::test]
    fn expands_and_collapses(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
            cx.set_global(ActionKeystrokes(Rc::new(|_| vec!["shift-enter".into()])));
        });
        let (form, mut cx) = cx.add_window_view(|_, cx| Form(cx.new(TextField::new)));
        let cx = &mut cx;
        let field = form.read_with(cx, |form, _| form.0.clone());
        field.update(cx, |field, cx| {
            field.set_text("-a -b", cx);
            field.select_range(2, 2, cx);
        });
        cx.run_until_parked_with_frame();
        let owner = cx.update(|window, _| window.window_handle());

        // The button.
        cx.simulate_click(point(px(180.), px(17.)), Modifiers::default());
        let popup = opened(cx);
        let area = popup.read_with(cx, |expanded, _| expanded.area.clone()).expect("the area");
        area.update(cx, |area, cx| {
            assert_eq!((area.text(), area.caret()), ("-a\n-b", 2));
            area.set_text("-a\n\n-b\n-c", cx);
            area.select_range(5, 5, cx);
        });
        let mut inner = VisualTestContext::from_window(popup.into(), cx);
        inner.simulate_keystrokes("enter");
        area.read_with(&inner, |area, _| assert_eq!((area.text(), area.caret()), ("-a\n\n-\nb\n-c", 6)));
        inner.simulate_keystrokes("backspace escape");
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows(), [owner]);
        field.read_with(cx, |field, _| assert_eq!((field.text(), field.caret()), ("-a -b -c", 5)));

        // The keys; a text only read stays as it is.
        field.update(cx, |field, _| field.set_read_only(true));
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.simulate_keystrokes("shift-enter");
        let popup = opened(cx);
        let area = popup.read_with(cx, |expanded, _| expanded.area.clone()).expect("the area");
        area.update(cx, |area, cx| area.set_text("other", cx));
        VisualTestContext::from_window(popup.into(), cx).simulate_keystrokes("shift-enter");
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows(), [owner]);
        field.read_with(cx, |field, _| assert_eq!(field.text(), "-a -b -c"));

        // Neither does a disabled one open.
        field.update(cx, |field, cx| field.set_enabled(false, cx));
        cx.run_until_parked_with_frame();
        cx.simulate_click(point(px(180.), px(17.)), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows(), [owner]);
    }
}
