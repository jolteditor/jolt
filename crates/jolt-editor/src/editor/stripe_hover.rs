// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorMarkupModelImpl.kt (MyErrorPanel, showToolTipByMouseMove, doClick)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorFragmentRenderer.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/DaemonEditorPopup.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/DaemonTooltipRendererProvider.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/ConfigureHighlightingLevel.kt

//! What the error stripe does under the mouse: the problems of the marks there, a preview of the
//! lines when they are out of view, going to a mark, and its menu.

use std::ops::Range;

use gpui::AnyElement;
use jolt_ui::balloon::{self, BalloonStyle, PointerPlace};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::popup_window::{PopupCornerType, corner_radius};
use jolt_ui::text_metrics::java_string_width;

use super::inspection_popup::{ALL_PROBLEMS, CONFIGURE, ERRORS_FIRST, HighlightLevel, InspectionWidget, goes_through};
use super::*;
use crate::error_stripe::StripeMark;

/// `PREVIEW_LINES`: the preview shows this many lines above the one under the mouse and below.
const PREVIEW_LINES: usize = 5;
/// `EDITOR_FRAGMENT_POPUP_BORDER` and `myContentInsets`.
const PREVIEW_BORDER: f32 = 1.;
const CONTENT_INSETS: f32 = 2.;
/// `LightweightHint.showAwtTooltip`'s pointer, and `BalloonImpl.POINTER_LENGTH`.
const POINTER: (f32, f32) = (16., 8.);
const POINTER_LENGTH: f32 = 8.;
/// `HintHint.applyStatus`.
const PREVIEW_INSETS: (f32, f32, f32, f32) = (12., 12., 14., 12.);
const PREVIEW_DELAY: Duration = Duration::from_millis(300);
/// `EditorFragmentPreviewPanel.R`: the messages' arc and what is around their texts.
const R: f32 = 6.;
const MESSAGE_FONT_SCALE: f32 = 0.8;

const CUSTOMIZE_LEVEL: &str = "customize-level";
const CODE_LENS: &str = "code-lens";

/// `HighlightInfo.getSeverity`: `ELEMENT_UNDER_CARET_SEVERITY` is above the errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    Problem(diagnostics::Severity),
    Usage,
}

/// A range with a mark in the stripe (`RangeHighlighter` with an error stripe color).
pub(super) struct StripeHighlighter {
    pub(super) range: Range<usize>,
    pub(super) mark: StripeMark,
    /// `getErrorStripeTooltip`: how bad the problem is, and its tooltip.
    pub(super) problem: Option<(Rank, SharedString)>,
}

#[derive(Default)]
pub(super) struct StripeHover {
    pub(super) highlighters: Vec<StripeHighlighter>,
    /// The mouse is over something to go to.
    pub(super) hand: bool,
    /// Where in the stripe the tooltip shown, or to come, points to (`myCurrentHintAnchorY`).
    anchor: Option<i32>,
    preview: Option<Preview>,
    /// `myWheelAccumulator`, and the part of a turn left.
    wheel: i32,
    turned: jolt_ui::wheel::Wheel,
    pub(super) menu: ContextMenu,
}

/// `EditorFragmentRenderer` with its hint.
struct Preview {
    /// The visual line in its middle.
    line: usize,
    /// Where in the stripe it points to.
    y: f32,
    shown: bool,
    /// Shows it after a while (`myDelayed`).
    delay: Option<gpui::Task<()>>,
    /// The view when it showed: scrolling hides it.
    scroll: Point<Pixels>,
    /// How far under the editor's top its first line is (`myRelativeY`).
    relative_y: Rc<Cell<f32>>,
    _keys: gpui::Subscription,
}

/// `HighlightInfo.getDescription` of a tooltip in HTML.
fn description(tooltip: &str) -> String {
    let mut text = String::new();
    let mut tag = false;
    for c in tooltip.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => text.push(c),
            _ => {}
        }
    }
    for (entity, c) in [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")] {
        text = text.replace(entity, c);
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Editor {
    pub fn visual_lines(&self, cx: &App) -> usize {
        self.projection(cx).as_ref().map_or(&self.document, |projection| &projection.doc).line_count()
    }

    /// The first line a preview around `line` shows, and the one after its last (`fitLineToEditor`):
    /// not the empty line after a last line break.
    fn preview_lines(&self, line: usize, cx: &App) -> (usize, usize) {
        let ends_empty = self.document.line_len(self.document.line_count() - 1) == 0;
        let end = self.visual_lines(cx) - usize::from(ends_empty);
        (line.saturating_sub(PREVIEW_LINES), (line + PREVIEW_LINES).min(end))
    }

    /// The visual line at a place in the stripe (`yPositionToOffset`).
    fn line_at_stripe(&self, y: f32, cx: &App) -> usize {
        let content = self.stripe.read(cx).content_y(y);
        ((content / f32::from(self.metrics(cx).line_height_px())) as usize).min(self.visual_lines(cx).saturating_sub(1))
    }

    /// `getNearestHighlighters`.
    fn stripe_highlighters_near(&self, y: f32, cx: &App) -> Vec<&StripeHighlighter> {
        let near_mark = error_stripe::min_mark_height(cx);
        let line_height = f32::from(self.metrics(cx).line_height_px());
        let (first, last) =
            (self.line_at_stripe(y - near_mark, cx) as f32 * line_height, self.line_at_stripe(y + near_mark, cx) as f32 * line_height);
        let stripe = self.stripe.read(cx);
        let near = |highlighter: &&StripeHighlighter| {
            let mark = &highlighter.mark;
            let (start, end) = stripe.mark_range(mark);
            mark.top <= last && mark.bottom >= first && y >= start - near_mark * 2. && y <= end + near_mark * 2.
        };
        self.stripe_hover.highlighters.iter().filter(near).collect()
    }

    /// `getNearestRangeHighlighter`.
    fn nearest_stripe_highlighter(&self, y: f32, cx: &App) -> Option<&StripeHighlighter> {
        let stripe = self.stripe.read(cx);
        let distance = |highlighter: &&StripeHighlighter| (stripe.mark_range(&highlighter.mark).0 - y).abs();
        self.stripe_highlighters_near(y, cx).into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// `mouseMoved` and `mouseDragged`.
    pub(super) fn on_stripe_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let y = f32::from(event.position.y - self.stripe.read(cx).bounds().origin.y);
        let shows = event.pressed_button.is_none() && self.show_for_stripe(y, event.modifiers.alt, window, cx);
        if !shows {
            self.hide_stripe_hints(cx);
        }
        if std::mem::replace(&mut self.stripe_hover.hand, shows) != shows {
            cx.notify();
        }
    }

    /// `mouseExited`.
    pub(super) fn on_stripe_hover(&mut self, inside: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if !*inside {
            self.hide_preview(cx);
            self.stripe_hover.hand = false;
            if self.awaits_popup() {
                self.close_hover(cx);
            }
        }
    }

    /// `mouseWheelMoved`: moves the preview, or scrolls the text when there is none.
    pub(super) fn on_stripe_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.stripe_hover.preview.as_ref().map(|preview| preview.line) else { return };
        cx.stop_propagation();
        let units = self.stripe_hover.turned.turn(&event.delta) * jolt_ui::wheel::SCROLL_AMOUNT;
        if units == 0 {
            return;
        }
        if units > 0 && line + 1 < self.visual_lines(cx) || units < 0 && line > 0 {
            self.stripe_hover.wheel += units;
        }
        let y = f32::from(event.position.y - self.stripe.read(cx).bounds().origin.y);
        self.show_for_stripe(y, event.modifiers.alt, window, cx);
    }

    /// `showToolTipByMouseMove`: whether there is something at `y` in the stripe.
    fn show_for_stripe(&mut self, y: f32, instantly: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(current) = self.stripe_popup() {
            if current.keep || self.is_moving_to_popup(window.bounds().origin + window.mouse_position(), current.bounds) {
                return true;
            }
        }
        let height = f32::from(self.stripe.read(cx).bounds().size.height);
        // The last pixel is the text's end.
        let at = if y as i32 == height as i32 - 1 { y + 1. } else { y };
        let line = self.line_at_stripe(at + self.stripe_hover.wheel as f32, cx);
        let line_height = self.metrics(cx).line_height_px();
        let line_y = line_height * line as f32;
        let view = self.painted.get().size.height;
        let visible = self.stripe_hover.wheel == 0 && line_y >= self.scroll.y && line_y < self.scroll.y + view;
        if !visible && EditorSettings::get(cx).code_lens && self.kind == EditorKind::MainEditor {
            let turned = self.stripe_hover.wheel / f32::from(line_height) as i32 != 0;
            let ratio = line as f32 / (self.visual_lines(cx).max(2) - 1) as f32;
            let y = if turned { (ratio * height).trunc() } else { y + 1. };
            self.show_preview(line, y, instantly, window, cx);
            return true;
        }
        let near = self.stripe_highlighters_near(y + 1., cx);
        if near.is_empty() {
            return false;
        }
        // `DaemonTooltipRendererProvider.calcTooltipRenderer`: the worst first, each once.
        let mut problems: Vec<_> =
            near.iter().filter_map(|near| near.problem.clone().map(|problem| (problem, near.range.clone()))).collect();
        problems.sort_by(|((a, a_text), _), ((b, b_text), _)| b.cmp(a).then_with(|| a_text.cmp(b_text)));
        problems.dedup_by(|(a, _), (b, _)| a.1 == b.1);
        let anchor = self.nearest_stripe_highlighter(y, cx).map_or(y as i32, |nearest| {
            let (start, end) = self.stripe.read(cx).mark_range(&nearest.mark);
            (start + ((end - start) / 2.).trunc()) as i32
        });
        if self.stripe_hover.anchor == Some(anchor) && (self.awaits_popup() || self.stripe_popup().is_some()) {
            return true;
        }
        self.hide_preview(cx);
        // Only problems have fixes.
        let problem = problems.iter().find(|((rank, _), _)| *rank != Rank::Usage).or(problems.first());
        let fixable = problem.is_some_and(|((rank, _), _)| *rank != Rank::Usage);
        let Some((_, range)) = problem.cloned() else {
            self.close_hover(cx);
            return true;
        };
        let texts: Vec<_> = problems.into_iter().map(|((_, text), _)| text).collect();
        self.stripe_hover.anchor = Some(anchor);
        let left_of = self.stripe.read(cx).bounds().origin + point(px(0.), px(anchor as f32 + 1.));
        self.show_stripe_tooltip((range, texts.join(jolt_ui::highlight_hover_popup::BORDER_LINE).into()), fixable, left_of, window, cx);
        true
    }

    /// `cancelMyToolTips`.
    fn hide_stripe_hints(&mut self, cx: &mut Context<Self>) {
        self.hide_preview(cx);
        self.stripe_hover.anchor = None;
        self.close_hover(cx);
    }

    /// `hideMyEditorPreviewHint`.
    fn hide_preview(&mut self, cx: &mut Context<Self>) {
        self.stripe_hover.wheel = 0;
        self.stripe_hover.turned = Default::default();
        if self.stripe_hover.preview.take().is_some() {
            cx.notify();
        }
    }

    /// `EditorFragmentRenderer.show`.
    fn show_preview(&mut self, line: usize, y: f32, instantly: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_hover(cx);
        self.stripe_hover.anchor = None;
        let scroll = self.scroll;
        if let Some(preview) = &mut self.stripe_hover.preview {
            (preview.line, preview.y, preview.scroll) = (line, y, scroll);
            preview.shown |= preview.delay.is_none();
        } else {
            let delay = (!instantly).then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PREVIEW_DELAY).await;
                    this.update(cx, |this, cx| {
                        if let Some(preview) = &mut this.stripe_hover.preview {
                            preview.shown = true;
                            preview.scroll = this.scroll;
                            preview.delay = None;
                            cx.notify();
                        }
                    })
                    .ok();
                })
            });
            let (this, owner) = (cx.weak_entity(), window.window_handle());
            let keys = cx.intercept_keystrokes(move |_, window, cx| {
                if window.window_handle() == owner {
                    this.update(cx, |this, cx| this.hide_preview(cx)).ok();
                }
            });
            self.stripe_hover.preview =
                Some(Preview { line, y, shown: delay.is_none(), delay, scroll, relative_y: Default::default(), _keys: keys });
        }
        cx.notify();
    }

    /// `doMouseClicked`: goes to the mark at `y`, or to the lines of the preview, which stay where
    /// it shows them.
    pub(super) fn on_stripe_click(&mut self, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.scroll_at_once();
        if let Some(offset) = self.nearest_stripe_highlighter(y, cx).map(|nearest| nearest.range.start) {
            return self.move_caret_and_center(offset, cx);
        }
        let Some(preview) = &self.stripe_hover.preview else { return };
        let (line, relative_y) = (self.preview_lines(preview.line, cx).0, preview.relative_y.get());
        let start = Position { line, column: 0 };
        let start = self.projection(cx).map_or(start, |projection| projection.logical(start));
        self.move_caret_to_line(start.line, cx);
        self.scroll.y = self.metrics(cx).line_height_px() * line as f32 - px(relative_y);
        self.clamp_scroll(cx);
    }

    /// The preview while it shows, over the frame (`showEditorHint`).
    pub(super) fn render_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let scroll = self.scroll;
        let preview = self.stripe_hover.preview.as_mut()?;
        preview.shown &= preview.scroll == scroll;
        if !preview.shown {
            return None;
        }
        let (line, y, relative_y) = (preview.line, preview.y, preview.relative_y.clone());
        let (first, last) = self.preview_lines(line, cx);
        let metrics = self.metrics(cx);
        let line_height = metrics.line_height as f32;
        let bounds = self.painted.get();
        // `EditorFragmentPreviewPanel.getPreferredSize`.
        let width = f32::from(bounds.size.width - error_stripe::width(cx)) - (PREVIEW_BORDER * 2. + CONTENT_INSETS) - POINTER_LENGTH;
        let height = (2 * PREVIEW_LINES).min(last - first) as f32 * line_height;
        if width <= 0. || height <= 0. {
            return None;
        }
        // The text from its start, whatever the view shows.
        let gutter = self.gutter(cx);
        self.scroll = point(px(0.), px(first as f32 * line_height));
        let mut frame = self.frame(window, cx);
        let icons = self.gutter_icons(&gutter, cx);
        let messages = self.preview_messages(first, last, window, cx);
        self.scroll = scroll;
        frame.thumbnail = true;
        let shift = PREVIEW_BORDER + CONTENT_INSETS;
        let text_left = f32::from(self.text_left(Bounds::default(), &gutter, cx));

        let theme = cx.theme();
        let background = jolt_ui::current_theme::editor::background(theme);
        let border = theme.scheme_attributes("CODE_LENS_BORDER_COLOR").and_then(|attributes| attributes.effect_color).map(hsla);
        let style = BalloonStyle {
            fill: background,
            border: border.unwrap_or(frame.colors.text),
            arc: corner_radius(PopupCornerType::RoundedMultilineTooltip, cx),
            insets: PREVIEW_INSETS,
            pointer_width: POINTER.0,
            pointer_length: POINTER.1,
            pointer_place: PointerPlace::Start,
            shadow: 0.,
            callout_shift: 0.,
            ..BalloonStyle::tooltip(theme)
        };
        let viewport = window.viewport_size().map(f32::from);
        let stripe = self.stripe.read(cx).bounds().origin.map(f32::from);
        let target = (stripe.x, stripe.y + y);
        let placement = balloon::place(&style, (width, height), target, balloon::Position::AtLeft, (viewport.width, viewport.height));
        relative_y.set(placement.content_origin(&style).1 - f32::from(bounds.origin.y));
        // Unlike the text, they aren't moved by `shift`.
        let messages = messages.into_iter().map(|message| message.render(text_left, line_height, cx));
        let content = div()
            .relative()
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .bg(background)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(-shift))
                    .w(px(width + shift))
                    .h(px(height))
                    .child(frame.canvas(gutter, false))
                    .children(icons),
            )
            .children(messages);
        Some(balloon::render(&style, &placement, 1., content.into_any_element(), window, cx))
    }

    /// The problems of a preview's lines, each after its last line (`collectRangeHighlighters`).
    fn preview_messages(&self, first: usize, last: usize, window: &Window, cx: &App) -> Vec<PreviewMessage> {
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |projection| &projection.doc);
        let (metrics, (font, size)) = (self.metrics(cx), self.font(cx));
        let line_height = metrics.line_height as f32;
        let visual = |offset| {
            let position = self.position_of(offset);
            projection.as_ref().map_or(position, |projection| projection.visual(position))
        };
        let shown = self.stripe_hover.highlighters.iter().filter(|highlighter| {
            let mark = &highlighter.mark;
            mark.top <= last as f32 * line_height && mark.bottom >= first as f32 * line_height
        });
        // A usage has a tooltip but no description.
        let mut problems: Vec<_> = shown
            .filter(|highlighter| highlighter.problem.as_ref().is_some_and(|(rank, _)| *rank != Rank::Usage))
            .filter_map(|highlighter| Some((visual(highlighter.range.start), highlighter.range.end, &highlighter.problem.as_ref()?.1)))
            .collect();
        problems.sort_by_key(|(start, ..)| (start.line, start.column));
        let message_size = size * MESSAGE_FONT_SCALE;
        let mut messages: Vec<PreviewMessage> = Vec::new();
        for (_, end, tooltip) in problems {
            let text = description(tooltip);
            if text.is_empty() {
                continue;
            }
            // Past the end of its line, or past the one before it.
            let line = visual(end).line;
            let x = x_for_column(document, line, document.line_len(line), &metrics, font.clone(), size, self.gaps(line, cx), window);
            let x = f32::from(x).trunc() + R * 3. / 2.;
            let right = messages.iter().filter(|message| message.line == line).map(|message| message.x + message.width + 3. * R);
            let width = f32::from(java_string_width(&text, &font, message_size, window));
            let x = right.fold(x, f32::max);
            messages.push(PreviewMessage {
                line,
                x,
                top: (line as f32 - first as f32) * line_height + 1.,
                width,
                text: text.into(),
                size: message_size,
            });
        }
        messages
    }

    /// `DaemonEditorPopup.invokePopup`.
    pub(super) fn on_stripe_right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.hide_stripe_hints(cx);
        if self.level_handler.is_none() {
            return;
        }
        let entries = self.stripe_menu_entries(cx);
        let at = event.position;
        let on_choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            ERRORS_FIRST | ALL_PROBLEMS => InspectionWidget::change(cx, |setting| setting.errors_first = id.as_ref() == ERRORS_FIRST),
            CUSTOMIZE_LEVEL => this.show_level_popup(at, window, cx),
            CODE_LENS => cx.emit(EditorEvent::ShowCodeLens(!EditorSettings::get(cx).code_lens)),
            _ => {}
        };
        ContextMenu::show(self, |this| &mut this.stripe_hover.menu, entries, at, on_choose, window, cx);
        ContextMenu::keep_for_toggles(self, |this| &mut this.stripe_hover.menu, |this, _, cx| this.stripe_menu_entries(cx), window, cx);
    }

    fn stripe_menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let toggle = |id: &'static str, text: &'static str, on: bool| {
            MenuEntry::Item(MenuItem { icon: if on { MenuIcon::Checked } else { MenuIcon::Unchecked }, ..MenuItem::new(id, text) })
        };
        let first = InspectionWidget::get(cx).errors_first;
        let goto = goes_through(first).map(|(id, text, on)| toggle(id, text, on));
        let title = inspection_popup::goes_through_text(cx);
        let mut entries = vec![
            MenuEntry::Item(MenuItem { submenu: Some(goto.into()), ..MenuItem::new(inspection_popup::GOES_THROUGH, title) }),
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new(CUSTOMIZE_LEVEL, "Customize Highlighting Level")),
        ];
        if self.kind == EditorKind::MainEditor {
            entries.push(MenuEntry::Separator);
            entries.push(toggle(CODE_LENS, "Show code lens on scrollbar hover", EditorSettings::get(cx).code_lens));
        }
        entries
    }

    /// `getConfigureHighlightingLevelPopup`.
    fn show_level_popup(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = |this: &Self| {
            let level = |level: HighlightLevel| ListEntry::Item(ListItem::new(level.id(), level.name()).toggle(level == this.level));
            let mut entries: Vec<_> = HighlightLevel::LEVELS.into_iter().map(level).collect();
            entries.push(ListEntry::Separator);
            entries.push(ListEntry::Item(ListItem::new(CONFIGURE, "Configure Inspections\u{2026}").unported()));
            entries
        };
        let title = self.level_handler.as_ref().map(|(name, _)| format!("Highlighting Level for {name}").into());
        let on_choose = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(level) = HighlightLevel::of_id(&id) {
                this.choose_level(level, cx);
            }
        };
        ContextMenu::show_list(self, |this| &mut this.stripe_hover.menu, title, entries(self), at, on_choose, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.stripe_hover.menu, move |this, _, _| entries(this), window, cx);
    }
}

/// A problem's message in a preview.
struct PreviewMessage {
    line: usize,
    /// From the text's left and the preview's top.
    x: f32,
    top: f32,
    width: f32,
    text: SharedString,
    size: Pixels,
}

impl PreviewMessage {
    fn render(self, left: f32, line_height: f32, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let height = line_height - 2.;
        let metrics = FontMetrics::new(&theme.editor_font_family, self.size, gpui::FontWeight::NORMAL, cx);
        let baseline = height as i32 - metrics.descent / 2 - 2;
        // `drawRoundRect` paints a pixel past the size; `MessageType.WARNING`'s background.
        div()
            .absolute()
            .left(px(left + self.x))
            .top(px(self.top))
            .w(px(self.width + 2. * R + 1.))
            .h(px(height + 1.))
            .rounded(px(R / 2.))
            .border_1()
            .border_color(gpui::rgb(if theme.is_dark() { 0xC8C8C8 } else { 0x808080 }))
            .bg(theme.color_or("Notification.ToolWindow.warningBackground", if theme.is_dark() { 0x5A5221 } else { 0xF9F78E }))
            .child(
                div()
                    .absolute()
                    .left(px(R - 1.))
                    .top(metrics.top_for_baseline(baseline) - px(1.))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font_family(theme.editor_font_family.clone())
                    .text_size(self.size)
                    .text_color(theme.color_or("Label.foreground", if theme.is_dark() { 0xBBBBBB } else { 0x000000 }))
                    .child(self.text),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::description;

    #[test]
    fn a_description_is_the_tooltip_without_its_html() {
        assert_eq!(
            description("<html>expected <b>`Vec&lt;u8&gt;`</b>,\n  found&nbsp;`&amp;str`</html>"),
            "expected `Vec<u8>`, found `&str`"
        );
    }
}
