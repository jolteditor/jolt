// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintManagerImpl.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintUtil.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/LineTooltipRenderer.java (createLayoutingPanel)
// - platform/platform-impl/src/com/intellij/ide/IdeTooltipManager.kt
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java
// - platform/platform-impl/src/com/intellij/ui/HintHint.java
// - platform/platform-impl/src/com/intellij/ui/LightweightHint.java

//! An editor's information hint (`HintManager.showInformationHint`): a balloon in the frame pointing at a place in the
//! text, shown at once and without a fade, until a key, a press outside it or the mouse moving away hides it.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Div, Hsla, InteractiveElement as _, IntoElement, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels,
    SharedString, Styled, Window, canvas, div, px,
};

use crate::FontMetrics;
use crate::balloon::{self, BalloonStyle, Pane, Placement, PointerPlace, Position};
use crate::ide_tooltip::{AUTO_DISMISS_DEAD_ZONE, TooltipLook, contains, is_movement_towards};
use crate::popup_window::{PopupCornerType, corner_radius};
use crate::theme::ActiveTheme;
use crate::wrapped_text::{Run, WrappedText, height, layout, layout_spaced, natural_width, soft_breaks};

/// `LimitedWidthJBHtmlPane.getPreferredSize`: the most of the frame's width the text takes.
const FIT_WIDTH: f32 = 0.8;
/// `AllIcons.General.BalloonError`'s size, and `HintLabel`'s gap after it.
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 6.;

/// A paragraph after the text (`<p style="margin-top:5pt;">`): its margin and the padding and line height of
/// `JBHtmlPaneStyleSheetRulesProvider`'s paragraphs, 4 of whose pixels Swing takes for 5.
const PARAGRAPH_MARGIN: f32 = 5.;
const PARAGRAPH_PADDING: f32 = 5.;
const PARAGRAPH_LINE_HEIGHT: f32 = 1.25;

/// `HintHint.Status`.
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Info,
    Warning,
    Error,
}

/// The balloon of an editor's hint: `insets` are the top, left, bottom and right ones.
pub(crate) fn style(fill: Hsla, border: Hsla, insets: (f32, f32, f32, f32), line_height: f32, cx: &App) -> BalloonStyle {
    BalloonStyle {
        fill,
        border,
        arc: corner_radius(PopupCornerType::RoundedMultilineTooltip, cx),
        insets,
        // `LightweightHint.showAwtTooltip`.
        pointer: Some((16., 8.)),
        pointer_place: PointerPlace::Start,
        // `HintManagerImpl.createHintHint`.
        callout_shift: (line_height * 0.1).trunc(),
        position_change_shift: line_height,
        pointer_fill: None,
        ..BalloonStyle::tooltip(cx.theme())
    }
}

/// `HintHint.Status.Info`: `JBUI.CurrentTheme.Editor.Tooltip`'s foreground, background and border.
pub(crate) fn info_colors(cx: &App) -> (Hsla, Hsla, Hsla) {
    let theme = cx.theme();
    let dark = theme.is_dark();
    (
        theme.color_chain(&["Editor.ToolTip.foreground", "ToolTip.foreground"], if dark { 0xBFBFBF } else { 0 }),
        theme.color_chain(&["Editor.ToolTip.background", "ToolTip.background"], if dark { 0x3C3F41 } else { 0xF2F2F2 }),
        theme.color_or("Editor.ToolTip.border", if dark { 0x43454A } else { 0xC9CCD6 }),
    )
}

/// The insets around the text: the top, left, bottom and right ones. `HintHint.applyStatus`'s.
const INSETS: (f32, f32, f32, f32) = (12., 12., 14., 12.);
/// Those of a `HintHint` without a status: the balloon's own and `IdeTooltip.myComponentBorder`'s.
const PLAIN_INSETS: (f32, f32, f32, f32) = (5. + 1., 8. + 3., 5. + 2., 8. + 3.);

/// The balloon of a hint that is a component of its own, with a `HintHint` without a status.
pub(crate) fn plain_style(fill: Hsla, border: Hsla, cx: &App) -> BalloonStyle {
    style(fill, border, PLAIN_INSETS, 0., cx)
}

/// `EditorGutterComponentImpl.showToolTip`'s border insets, and those of the panel inside
/// (`LineTooltipRenderer.createLayoutingPanel`): the top, left, bottom and right ones.
const GUTTER_INSETS: (f32, f32, f32, f32) = (0., 2., 4., 0.);
const GUTTER_PADDING: (f32, f32, f32, f32) = (10., 20., 10., 12.);
/// The margin over a tooltip's second line (`DiffUtil.createTooltipText`): 5 px, which Swing's style sheets take as 1.3 points
/// each. The line's `font-size:small` has no effect there.
const APPENDIX_MARGIN: f32 = 5. * 1.3;

fn gutter_tooltip(position: Position, cx: &App) -> TooltipLook {
    let (_, fill, border) = info_colors(cx);
    // `HintHint` without a callout shift and a shift for another side.
    TooltipLook { style: style(fill, border, GUTTER_INSETS, 0., cx), position }
}

/// The balloon with a gutter icon's tooltip (`EditorGutterComponentImpl.computeTooltipInBackground`), at the icon's right.
pub fn gutter_tooltip_at_right(cx: &App) -> TooltipLook {
    gutter_tooltip(Position::AtRight, cx)
}

/// The same below it.
pub fn gutter_tooltip_below(cx: &App) -> TooltipLook {
    gutter_tooltip(Position::Below, cx)
}

/// A gutter icon's tooltip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GutterTooltip {
    pub text: SharedString,
    /// The links in it: where in the text they are, and what they lead to.
    pub links: Vec<(Range<usize>, SharedString)>,
    /// A line under it, as a shortcut (`DiffUtil.createTooltipText`'s appendix).
    pub appendix: Option<SharedString>,
}

impl From<SharedString> for GutterTooltip {
    fn from(text: SharedString) -> Self {
        Self { text, ..Self::default() }
    }
}

/// What a click on a link in a tooltip does.
pub type OpenTooltipLink = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// Text as HTML shows it with its lines kept (`UIUtil.getHtmlBody`): one space for several, and none around a line break. It
/// follows `before`.
fn collapse_spaces(before: &str, text: &str) -> String {
    let mut collapsed = String::new();
    for ch in text.chars() {
        let last = collapsed.chars().last().or_else(|| before.chars().last());
        match ch {
            '\n' => {
                if collapsed.ends_with(' ') {
                    collapsed.pop();
                }
                collapsed.push(ch);
            }
            _ if !matches!(ch, ' ' | '\t' | '\r' | '\u{c}') => collapsed.push(ch),
            _ if last.is_some_and(|last| last != ' ' && last != '\n') => collapsed.push(' '),
            _ => {}
        }
    }
    collapsed
}

/// The lines of a gutter icon's tooltip, as wide as they are or fit the frame.
fn gutter_tooltip_lines(tooltip: &GutterTooltip, open: Option<OpenTooltipLink>, window: &Window, cx: &App) -> Lines {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let (color, link_color) = (info_colors(cx).0, theme.color_or("Link.activeForeground", 0x548AF7));
    // The text and its links, each with the text before it.
    let (mut runs, mut links, mut shown) = (Vec::new(), Vec::new(), String::new());
    let mut add = |text: &str, link: Option<SharedString>| {
        let text = collapse_spaces(&shown, text);
        if !text.is_empty() {
            runs.push(Run::new(soft_breaks(&text), font.clone(), if link.is_some() { link_color } else { color }));
            links.push(link);
            shown.push_str(&text);
        }
    };
    let mut from = 0;
    for (range, link) in &tooltip.links {
        add(&tooltip.text[from..range.start], None);
        add(&tooltip.text[range.clone()], Some(link.clone()));
        from = range.end;
    }
    add(&tooltip.text[from..], None);
    let mut lines = Lines::new(window, cx);
    match open.filter(|_| !tooltip.links.is_empty()) {
        Some(open) => lines.add_links(runs, links, open, window, cx),
        None => lines.add(runs, None, window, cx),
    }
    if let Some(appendix) = &tooltip.appendix {
        lines.height = (lines.height + APPENDIX_MARGIN).floor();
        lines.add(vec![Run::new(soft_breaks(&collapse_spaces("", appendix)), font.clone(), color)], None, window, cx);
    }
    lines
}

/// The size of a gutter icon's tooltip inside its balloon.
pub fn gutter_tooltip_size(tooltip: &GutterTooltip, window: &Window, cx: &App) -> (f32, f32) {
    let Lines { width, height, .. } = gutter_tooltip_lines(tooltip, None, window, cx);
    let (top, left, bottom, right) = GUTTER_PADDING;
    (left + width + right, top + height + bottom)
}

/// What a gutter icon's tooltip shows in its balloon.
pub fn gutter_tooltip_content(tooltip: &GutterTooltip, open: OpenTooltipLink, window: &Window, cx: &App) -> AnyElement {
    let Lines { width, height, element, .. } = gutter_tooltip_lines(tooltip, Some(open), window, cx);
    let (top, left, ..) = GUTTER_PADDING;
    div().pt(px(top)).pl(px(left)).child(element.w(px(width)).h(px(height))).into_any_element()
}

/// `HintManagerImpl.getHintPosition`: over or under the line at `line`, on its other side when the content doesn't fit there.
pub(crate) fn place(
    style: &BalloonStyle,
    content: (f32, f32),
    line: (f32, f32),
    line_height: f32,
    position: Position,
    pane: Pane,
) -> Placement {
    let (above, under) = (line.1, line.1 + line_height);
    let bottom = pane.top + pane.height;
    let (y, position) = match position {
        Position::Above if above < pane.top && under + content.1 <= bottom => (under, position),
        Position::Above => (above, position),
        Position::Below if under + content.1 > bottom && above >= pane.top => (above, position),
        Position::Below | Position::AtLeft | Position::AtRight => (under, position),
    };
    balloon::place(style, content, (line.0, y), position, pane)
}

/// The size of `font-size: small` in an HTML text of `size`, as Swing has it.
fn small_html_size(size: f32) -> f32 {
    (size * 12. / 14.).floor()
}

/// A link on a line of its own under a hint's text.
#[derive(Clone)]
pub struct HintLink {
    pub text: SharedString,
    /// Plain text after it, as its shortcut.
    pub suffix: SharedString,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
    pub colors: HintLinkColors,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HintLinkColors {
    #[default]
    Link,
    /// Link and suffix are in `JBColor.GRAY`.
    Gray,
    /// The suffix is in `Tooltip.shortcutForeground`.
    Shortcut,
}

/// The lines of a hint, one part under the other, and how large they are.
struct Lines {
    width: f32,
    height: f32,
    fit_width: f32,
    size: Pixels,
    element: Div,
}

impl Lines {
    fn new(window: &Window, cx: &App) -> Self {
        let fit_width = (f32::from(window.viewport_size().width) * FIT_WIDTH).trunc();
        Self { width: 0., height: 0., fit_width, size: cx.theme().ui_font_size, element: div().relative() }
    }

    /// Adds `runs`, whose lines are `line_height` times as tall as the font.
    fn add(&mut self, runs: Vec<Run>, line_height: Option<f32>, window: &Window, cx: &App) {
        let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
        let lines = layout_spaced(&runs, self.fit_width, self.size, false, line_height.map(|factor| (factor, &font)), window, cx);
        // Laid out in the most it may take: at its own width, rounding could wrap a text that fits.
        let text = WrappedText::new(runs.clone(), self.fit_width, self.size).line_height(line_height);
        self.put(&runs, height(&lines), text, window, cx);
    }

    /// Adds a line whose first run is a link.
    fn add_link(&mut self, runs: Vec<Run>, open: OpenTooltipLink, window: &Window, cx: &App) {
        self.add_links(runs, vec![Some(SharedString::default()), None], open, window, cx);
    }

    /// Adds `runs`, of which some are links.
    fn add_links(&mut self, runs: Vec<Run>, links: Vec<Option<SharedString>>, open: OpenTooltipLink, window: &Window, cx: &App) {
        let tall = height(&layout(&runs, self.fit_width, self.size, false, window, cx));
        let text = WrappedText::new(runs.clone(), self.fit_width, self.size).links(links, open);
        self.put(&runs, tall, text, window, cx);
    }

    fn put(&mut self, runs: &[Run], tall: f32, text: WrappedText, window: &Window, cx: &App) {
        self.width = self.width.max(natural_width(runs, self.size, window, cx).min(self.fit_width));
        let element = std::mem::replace(&mut self.element, div());
        self.element = element.child(div().absolute().left_0().top(px(self.height)).child(text));
        self.height += tall;
    }
}

/// A hint's text and where it goes, with what the mouse did since it showed.
#[derive(Clone)]
pub struct EditorHint {
    pub text: SharedString,
    pub position: Position,
    paragraph: Option<SharedString>,
    remark: Option<SharedString>,
    link: Option<HintLink>,
    /// The hint stays while the mouse is over it.
    area: Option<Bounds<Pixels>>,
    status: Status,
    is_plain: bool,
    previous: Rc<Cell<Option<(f32, f32)>>>,
    hide_request: Rc<Cell<u64>>,
}

impl EditorHint {
    pub fn new(text: impl Into<SharedString>, position: Position) -> Self {
        Self {
            text: text.into(),
            position,
            paragraph: None,
            remark: None,
            link: None,
            area: None,
            status: Status::Info,
            is_plain: false,
            previous: Default::default(),
            hide_request: Default::default(),
        }
    }

    /// A paragraph after the text.
    pub fn paragraph(self, text: Option<impl Into<SharedString>>) -> Self {
        Self { paragraph: text.map(Into::into), ..self }
    }

    /// A small gray line under the text (`DiffUtil.createNotificationText`'s appendix).
    pub fn remark(self, text: impl Into<SharedString>) -> Self {
        Self { remark: Some(text.into()), ..self }
    }

    /// A link on the last line, which hides the hint.
    pub fn link(self, link: HintLink) -> Self {
        Self { link: Some(link), ..self }
    }

    /// Keeps the hint while the mouse is over a part of the window, such as the text that it is about.
    pub fn stays_over(self, area: Bounds<Pixels>) -> Self {
        Self { area: Some(area), ..self }
    }

    /// `HintHint.Status.Error`.
    pub fn error(self) -> Self {
        Self { status: Status::Error, ..self }
    }

    /// `HintHint.Status.Warning`.
    pub fn warning(self) -> Self {
        Self { status: Status::Warning, ..self }
    }

    /// With a `HintHint` that takes no style from the hint's label (`initStyleFrom`): closer around its text, and right at its
    /// place, not at a line.
    pub fn plain(self) -> Self {
        Self { is_plain: true, ..self }
    }

    /// The balloon in the frame. `line` is the top of the line it is for, at the hint's place in the window; `on_hide`
    /// runs when the mouse hides it.
    pub fn render(
        &self,
        line: (f32, f32),
        line_height: f32,
        on_hide: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme();
        let (foreground, info_fill, info_border) = info_colors(cx);
        let fill = match self.status {
            Status::Error => theme.color_or("Editor.ToolTip.errorBackground", 0),
            Status::Warning => theme.color_or("Editor.ToolTip.warningBackground", 0),
            Status::Info => info_fill,
        };
        let border = match self.status {
            Status::Error => theme.color_or("Editor.ToolTip.errorBorder", 0),
            Status::Warning => theme.color_or("Editor.ToolTip.warningBorder", 0),
            Status::Info => info_border,
        };
        let (insets, line_height) = if self.is_plain { (PLAIN_INSETS, 0.) } else { (INSETS, line_height) };
        let style = style(fill, border, insets, line_height, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let pane = Pane::of(window, cx);
        let on_hide: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_hide);
        let mut text = Lines::new(window, cx);
        if !self.text.is_empty() {
            text.add(vec![Run::new(soft_breaks(&self.text), font.clone(), foreground)], None, window, cx);
        }
        if let Some(remark) = &self.remark {
            let mut run = Run::new(soft_breaks(remark), font.clone(), crate::color_util::gray());
            run.size = Some(px(small_html_size(size.into())));
            text.add(vec![run], None, window, cx);
        }
        if let Some(paragraph) = &self.paragraph {
            text.height += PARAGRAPH_MARGIN + PARAGRAPH_PADDING;
            text.add(vec![Run::new(soft_breaks(paragraph), font.clone(), foreground)], Some(PARAGRAPH_LINE_HEIGHT), window, cx);
            text.height += PARAGRAPH_PADDING;
            if self.link.is_some() {
                // The `<br>` after the paragraph is a line of its own.
                text.height += FontMetrics::new(&cx.theme().ui_font_family, size, gpui::FontWeight::NORMAL, cx).height as f32;
            }
        }
        if let Some(link) = &self.link {
            let color = cx.theme().color_or("Link.activeForeground", 0x548AF7);
            let (color, after) = match link.colors {
                HintLinkColors::Link => (color, foreground),
                HintLinkColors::Gray => (crate::color_util::gray(), crate::color_util::gray()),
                HintLinkColors::Shortcut => (color, crate::help_tooltip::shortcut_foreground(cx.theme())),
            };
            let runs = vec![Run::new(link.text.clone(), font.clone(), color), Run::new(link.suffix.clone(), font, after)];
            let (run, hide) = (link.run.clone(), on_hide.clone());
            let open = move |window: &mut Window, cx: &mut App| {
                hide(window, cx);
                run(window, cx);
            };
            text.add_link(runs, Rc::new(move |_, window, cx| open(window, cx)), window, cx);
        }
        let Lines { width, height: text_height, element: text, .. } = text;
        // `HintLabel`: the status's icon at the top left, a gap from the text.
        let status_icon = match self.status {
            Status::Info => None,
            Status::Warning => Some("expui/status/warning.svg"),
            Status::Error => Some("expui/status/error.svg"),
        };
        let icon = if status_icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
        let content = (icon + width, if status_icon.is_some() { text_height.max(ICON_SIZE) } else { text_height });
        let placement = place(&style, content, line, line_height, self.position, pane);
        let watch = self.watch_mouse(placement, style, on_hide);
        // The text's pane takes the mouse; the balloon around it doesn't (`setBlockClicksThroughBalloon` is off).
        let text = div()
            .relative()
            .child(div().pl(px(icon)).child(text.w(px(width)).h(px(text_height)).occlude()))
            .children(status_icon.map(|path| div().absolute().left_0().top_0().child(crate::icon(path))))
            .child(watch)
            .into_any_element();
        balloon::render(&style, &placement, 1., text, window, cx)
    }

    /// `BalloonImpl`'s activity listener and `IdeTooltipManager.eventDispatched`, whose tooltip belongs to the whole
    /// frame: a press outside the balloon hides it, and a move that is neither over it nor toward it does so soon after.
    fn watch_mouse(
        &self,
        placement: Placement,
        style: BalloonStyle,
        on_hide: Rc<dyn Fn(&mut Window, &mut App)>,
    ) -> impl IntoElement + use<> {
        let bounds = placement.component_bounds(&style);
        let (previous, hide_request, area) = (self.previous.clone(), self.hide_request.clone(), self.area);
        let at = |position: gpui::Point<Pixels>| (f32::from(position.x), f32::from(position.y));
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let hide = on_hide.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.capture() && !contains(bounds, at(event.position)) {
                        hide(window, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let mouse = at(event.position);
                    let is_in_area = area.is_some_and(|area| area.contains(&event.position));
                    let stays = contains(bounds, mouse) || is_in_area || is_movement_towards(previous.get(), mouse, bounds);
                    previous.set(Some(mouse));
                    let request = hide_request.get() + 1;
                    hide_request.set(request);
                    if stays {
                        return;
                    }
                    let (hide, hide_request) = (on_hide.clone(), hide_request.clone());
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(AUTO_DISMISS_DEAD_ZONE).await;
                            cx.update(|window, cx| {
                                if hide_request.get() == request {
                                    hide(window, cx);
                                }
                            })
                            .ok();
                        })
                        .detach();
                });
            },
        )
        .absolute()
        .size(px(0.))
    }
}
