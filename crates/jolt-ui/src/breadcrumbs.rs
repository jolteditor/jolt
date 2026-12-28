// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/breadcrumbs/Breadcrumbs.java
// - platform/platform-api/src/com/intellij/ui/components/breadcrumbs/Crumb.java
// - platform/platform-api/src/com/intellij/ui/paint/RectanglePainter.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/PsiBreadcrumbs.java (isAfterSelected and the keys it chooses by)

//! The places something is in, one in the other (`Breadcrumbs`): a page of the settings in its group, a method in its class. A
//! chevron parts two crumbs, or the end of the first one's background, which is an arrow, where they have different ones.
//!
//! The crumbs keep which one the mouse is over. The chosen one is their owner's, who is told of each press.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _,
    Pixels, Point, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px,
};

use crate::fonts::{font_scale, integer_ui_font};
use crate::help_tooltip::HelpTooltip;
use crate::java2d::{self, Paint, Segment, Stroke, StrokeControl};
use crate::text_effect::{self, Effect};
use crate::text_metrics::{TextSource, java_string_width};
use crate::{ActiveTheme as _, FontMetrics, Theme, icon};

const LEFT_RIGHT: i32 = 5;
const TOP_BOTTOM: i32 = 3;
/// `editor.breadcrumbs.gap.left` and `editor.breadcrumbs.gap.right`: the room for the arrows.
const LEFT_GAP: i32 = 5;
const RIGHT_GAP: i32 = 9;
/// `CrumbView.getLeftGap` with marker lines, but before the first crumb.
const MARKER_GAP: i32 = 10;
/// `editor.breadcrumbs.marker.alpha`.
const MARKER_ALPHA: f32 = 0.6;
const ICON: f32 = 16.;

/// A place (`Crumb`).
#[derive(Clone)]
pub struct Crumb {
    text: SharedString,
    icon: Option<SharedString>,
    tooltip: Option<SharedString>,
    look: Option<Look>,
}

impl Crumb {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), icon: None, tooltip: None, look: None }
    }

    /// Its colors by its state, where they aren't those of the others (`CrumbPresentation`).
    pub fn look(mut self, look: impl Fn(CrumbState) -> CrumbLook + 'static) -> Self {
        self.look = Some(Rc::new(look));
        self
    }

    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }
}

/// What a crumb's colors may depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CrumbState {
    pub hovered: bool,
    pub selected: bool,
    /// It is inside the chosen one.
    pub after_selected: bool,
}

/// A crumb's colors (`TextAttributes`), the breadcrumbs' own foreground and none behind it unless set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CrumbLook {
    pub foreground: Option<Hsla>,
    pub background: Option<Hsla>,
    /// What is drawn at its text, and in which color.
    pub effect: Option<(CrumbEffect, Hsla)>,
    pub bold: bool,
    pub italic: bool,
}

/// `EffectType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrumbEffect {
    /// A line under the text or through it.
    Line(Effect),
    Boxed,
    RoundedBox,
}

impl CrumbEffect {
    /// That of a color scheme's attributes, if it can be drawn here (`getEffectPainter`).
    pub fn of(effect: jolt_theme::EffectType) -> Option<Self> {
        use jolt_theme::EffectType;
        Some(match effect {
            EffectType::Boxed => Self::Boxed,
            EffectType::LineUnderscore => Self::Line(Effect::LineUnderscore),
            EffectType::WaveUnderscore => Self::Line(Effect::WaveUnderscore),
            EffectType::Strikeout => Self::Line(Effect::StrikeThrough),
            EffectType::BoldLineUnderscore => Self::Line(Effect::BoldLineUnderscore),
            EffectType::BoldDottedLine => Self::Line(Effect::BoldDottedUnderscore),
            EffectType::Faded => return None,
        })
    }
}

type Look = Rc<dyn Fn(CrumbState) -> CrumbLook>;
type OnPress = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type OnMenu = Rc<dyn Fn(usize, Point<Pixels>, &mut Window, &mut App) -> bool>;

/// The looks of crumbs above or below an editor, from its color scheme (`PsiBreadcrumbs`).
pub fn editor_look(theme: &Theme) -> impl Fn(CrumbState) -> CrumbLook + Clone + use<> {
    use jolt_theme::FontStyle;
    let look = |key: &str| {
        let attributes = theme.scheme_attributes(key);
        let color = |of: fn(&jolt_theme::TextAttributes) -> Option<jolt_theme::Color>| attributes.and_then(of).map(crate::theme::hsla);
        let style = attributes.map(|attributes| attributes.font_style).unwrap_or_default();
        CrumbLook {
            foreground: color(|attributes| attributes.foreground),
            background: color(|attributes| attributes.background),
            effect: attributes
                .and_then(|attributes| CrumbEffect::of(attributes.effect_type))
                .zip(color(|attributes| attributes.effect_color)),
            bold: matches!(style, FontStyle::Bold | FontStyle::BoldItalic),
            italic: matches!(style, FontStyle::Italic | FontStyle::BoldItalic),
        }
    };
    let [hovered, current, inactive, default] =
        ["BREADCRUMBS_HOVERED", "BREADCRUMBS_CURRENT", "BREADCRUMBS_INACTIVE", "BREADCRUMBS_DEFAULT"].map(look);
    move |state| match state {
        CrumbState { hovered: true, .. } => hovered,
        CrumbState { selected: true, .. } => current,
        CrumbState { after_selected: true, .. } => inactive,
        _ => default,
    }
}

#[derive(IntoElement)]
pub struct Breadcrumbs {
    id: ElementId,
    crumbs: Vec<Crumb>,
    selected: Option<usize>,
    bold: bool,
    font_size: Option<Pixels>,
    foreground: Option<Hsla>,
    look: Option<Look>,
    marker: bool,
    on_select: Option<OnPress>,
    on_menu: Option<OnMenu>,
}

/// Where a crumb goes along the row: its text's and padding's place (`CrumbView.bounds`), inside the room it takes, and what is
/// in it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: i32,
    width: i32,
    icon: i32,
    icon_gap: i32,
}

/// How high a row of crumbs is.
pub fn height(cx: &App) -> Pixels {
    let (size, _, metrics) = Breadcrumbs::new("", Vec::new()).metrics(CrumbLook::default(), cx);
    px(Row::new([], metrics.height, scale_of(size), false).height as f32)
}

/// The row as laid out: its places, its height and the factor of its gaps.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    places: Vec<Place>,
    height: i32,
    scale: i32,
    /// Marker lines tell the crumbs apart, not arrows.
    marker: bool,
}

/// `Breadcrumbs.getScale`: whole steps of the font's size.
fn scale_of(font_size: Pixels) -> i32 {
    (f32::from(font_size) as i32 / 10).max(1)
}

impl Row {
    /// The crumbs one after the other, each by its icon's size, if it has one, and its text's width; the texts `line` high.
    fn new(crumbs: impl IntoIterator<Item = (Option<i32>, i32)>, line: i32, scale: i32, marker: bool) -> Self {
        let mut x = 0;
        let mut height = line;
        let places = crumbs
            .into_iter()
            .enumerate()
            .map(|(index, (icon, text))| {
                let icon = icon.unwrap_or(0);
                let icon_gap = icon / 4;
                height = height.max(icon);
                let left = match (marker, index) {
                    (false, _) => LEFT_GAP,
                    (true, 0) => 0,
                    (true, _) => MARKER_GAP,
                };
                let place = Place { x: x + scale * left, width: 2 * scale * LEFT_RIGHT + icon + icon_gap + text, icon, icon_gap };
                x = place.x + place.width + if marker { 0 } else { scale * RIGHT_GAP };
                place
            })
            .collect();
        Self { places, height: height + 2 * scale * TOP_BOTTOM, scale, marker }
    }

    fn width(&self) -> i32 {
        let gap = if self.marker { 0 } else { self.scale * RIGHT_GAP };
        self.places.last().map_or(0, |last| last.x + last.width + gap)
    }

    /// `CrumbView.createPath`: a crumb with its arrow, and the notch the one before leaves.
    fn outline(&self, index: usize, at: Point<f32>) -> Vec<Segment> {
        let mut path = self.chevron(index, at);
        let place = self.places[index];
        let end = at.x + (place.x + place.width) as f32;
        let height = self.height as f32;
        path.push(Segment::Line(end, at.y + height));
        path.push(Segment::Line(end + (self.scale * RIGHT_GAP) as f32, at.y + height / 2.));
        path.push(Segment::Line(end, at.y));
        path.push(Segment::Close);
        path
    }

    /// The left side of a crumb: a chevron, or a line in the first one.
    fn chevron(&self, index: usize, at: Point<f32>) -> Vec<Segment> {
        let (left, right) = ((self.scale * LEFT_GAP) as f32, (self.scale * RIGHT_GAP) as f32);
        let x = at.x + self.places[index].x as f32 - left;
        let height = self.height as f32;
        if index == 0 {
            return vec![Segment::Move(x, at.y), Segment::Line(x, at.y + height)];
        }
        vec![Segment::Move(x - right, at.y), Segment::Line(x, at.y + height / 2.), Segment::Line(x - right, at.y + height)]
    }

    /// `getCrumbAt`: the crumb whose outline holds a place.
    fn crumb_at(&self, x: f32, y: f32) -> Option<usize> {
        let half = self.height as f32 / 2.;
        if !(0. ..self.height as f32).contains(&y) {
            return None;
        }
        if self.marker {
            return self.places.iter().position(|place| (place.x as f32..(place.x + place.width) as f32).contains(&x));
        }
        let arrow = (1. - (y - half).abs() / half) * (self.scale * RIGHT_GAP) as f32;
        let end = |place: &Place| (place.x + place.width) as f32 + arrow;
        let first = self.places.first()?;
        if x < (first.x - self.scale * LEFT_GAP) as f32 {
            return None;
        }
        self.places.iter().position(|place| x < end(place))
    }
}

/// What the breadcrumbs keep between their frames.
struct State {
    hovered: Option<usize>,
    /// The row laid out last, and where.
    shown: Rc<RefCell<Option<(Row, Point<Pixels>)>>>,
}

impl State {
    fn crumb_at(&self, position: Point<Pixels>) -> Option<usize> {
        let shown = self.shown.borrow();
        let (row, origin) = shown.as_ref()?;
        let at = position - *origin;
        row.crumb_at(f32::from(at.x), f32::from(at.y))
    }
}

impl Breadcrumbs {
    pub fn new(id: impl Into<ElementId>, crumbs: Vec<Crumb>) -> Self {
        Self {
            id: id.into(),
            crumbs,
            selected: None,
            bold: false,
            font_size: None,
            foreground: None,
            look: None,
            marker: false,
            on_select: None,
            on_menu: None,
        }
    }

    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    /// All in bold (`getFontStyle`).
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    /// `setFont`, by its size: the gaps and icons grow with it.
    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    /// The texts and chevrons, unless [`look`](Self::look) gives a crumb's (`getForeground`).
    pub fn foreground(mut self, color: Hsla) -> Self {
        self.foreground = Some(color);
        self
    }

    /// Each crumb's colors by its state (`getAttributes`).
    pub fn look(mut self, look: impl Fn(CrumbState) -> CrumbLook + 'static) -> Self {
        self.look = Some(Rc::new(look));
        self
    }

    /// The colors those above or below an editor have, from its scheme (`PsiBreadcrumbs`).
    pub fn editor_colors(mut self, theme: &Theme) -> Self {
        self.foreground = theme.scheme_color("LINE_NUMBERS_COLOR").or(self.foreground);
        self.look(editor_look(theme))
    }

    /// A line marks the chosen crumb and the hovered one, in place of the arrows between them (`editor.breadcrumbs.marker`).
    pub fn marker(mut self) -> Self {
        self.marker = true;
        self
    }

    /// `onSelect`: the left button was pressed or released over a crumb.
    pub fn on_select(mut self, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(on_select));
        self
    }

    /// A crumb's context menu was asked for (`Crumb.getContextActions`), to show at a place below the pointer. The answer is
    /// whether it has one.
    pub fn on_context_menu(mut self, on_menu: impl Fn(usize, Point<Pixels>, &mut Window, &mut App) -> bool + 'static) -> Self {
        self.on_menu = Some(Rc::new(on_menu));
        self
    }

    /// The font of a crumb with this look (`getFont`).
    fn metrics(&self, look: CrumbLook, cx: &App) -> (Pixels, gpui::Font, FontMetrics) {
        let theme = cx.theme();
        let size = self.font_size.unwrap_or(theme.ui_font_size);
        let weight = if self.bold || look.bold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
        // It draws its texts itself, without setting up the graphics.
        let style = if look.italic { gpui::FontStyle::Italic } else { gpui::FontStyle::Normal };
        let font = gpui::Font { weight, style, ..integer_ui_font(&theme.ui_font_family) };
        (size, font, FontMetrics::new(&theme.ui_font_family, size, weight, cx))
    }

    /// How each crumb looks while the mouse is over `hovered`.
    fn looks(&self, hovered: Option<usize>) -> Vec<CrumbLook> {
        let look = |(index, crumb): (usize, &Crumb)| {
            let after_selected = self.selected.is_some_and(|selected| index > selected);
            let state = CrumbState { hovered: hovered == Some(index), selected: self.selected == Some(index), after_selected };
            crumb.look.as_ref().or(self.look.as_ref()).map(|look| look(state)).unwrap_or_default()
        };
        self.crumbs.iter().enumerate().map(look).collect()
    }

    fn row(&self, looks: &[CrumbLook], window: &impl TextSource, cx: &App) -> Row {
        let (size, _, metrics) = self.metrics(CrumbLook::default(), cx);
        let icon = (ICON * font_scale(size)).round() as i32;
        let crumbs = self.crumbs.iter().zip(looks).map(|(crumb, look)| {
            let font = self.metrics(*look, cx).1;
            let text = f32::from(java_string_width(&crumb.text, &font, size, window)) as i32;
            (crumb.icon.as_ref().map(|_| icon), text)
        });
        Row::new(crumbs, metrics.height, scale_of(size), self.marker)
    }

    /// The width they all fit in.
    pub fn width(&self, window: &impl TextSource, cx: &App) -> f32 {
        self.row(&self.looks(None), window, cx).width() as f32
    }
}

impl RenderOnce for Breadcrumbs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State { hovered: None, shown: Default::default() });
        let hovered = state.read(cx).hovered.filter(|hovered| *hovered < self.crumbs.len());
        let foreground = self.foreground.unwrap_or_else(|| cx.theme().color_or("Label.foreground", 0xD1D3D9));
        let looks = self.looks(hovered);
        let row = self.row(&looks, window, cx);
        let font_size = self.metrics(CrumbLook::default(), cx).0;
        let height = row.height as f32;

        let mut texts = Vec::new();
        let mut lines = Vec::new();
        for ((crumb, place), look) in self.crumbs.iter().zip(&row.places).zip(&looks) {
            let (_, font, metrics) = self.metrics(*look, cx);
            let mut x = (place.x + row.scale * LEFT_RIGHT) as f32;
            // `layoutCompoundLabel` centers the taller of the two in the room, and the other one on it, by halves rounded down.
            let line = metrics.height;
            let tallest = place.icon.max(line);
            let top = row.scale * TOP_BOTTOM + (row.height - 2 * row.scale * TOP_BOTTOM) / 2 - tallest / 2;
            if let Some(path) = &crumb.icon {
                let icon_top = top + if place.icon < line { line / 2 - place.icon / 2 } else { 0 };
                let icon = icon(path.clone()).size(px(place.icon as f32));
                texts.push(div().absolute().left(px(x)).top(px(icon_top as f32)).child(icon));
                x += (place.icon + place.icon_gap) as f32;
            }
            let text_top = top + if line < place.icon { place.icon / 2 - line / 2 } else { 0 };
            if let Some((CrumbEffect::Line(effect), color)) = look.effect {
                let width = (place.x + place.width - row.scale * LEFT_RIGHT) as f32 - x;
                lines.push((effect, color, x, width, (text_top + metrics.ascent) as f32, metrics));
            }
            texts.push(
                div()
                    .absolute()
                    .left(px(x))
                    .top(metrics.top_for_baseline(text_top + metrics.ascent))
                    .h(metrics.line_height())
                    .line_height(metrics.line_height())
                    .font(font.clone())
                    .text_size(font_size)
                    .text_color(look.foreground.unwrap_or(foreground))
                    .whitespace_nowrap()
                    .child(crumb.text.clone()),
            );
        }

        let shown = state.read(cx).shown.clone();
        let painted = row.clone();
        let marked = (hovered, self.selected);
        let stroke = font_scale(font_size).max(1.);
        let shapes = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                shown.replace(Some((painted.clone(), bounds.origin)));
                let at = bounds.origin.map(f32::from);
                for (index, look) in looks.iter().enumerate() {
                    if let Some(background) = look.background.filter(|_| !painted.marker) {
                        let paint = Paint { fill: Some(background), stroke: None, normalize: StrokeControl::Pure };
                        java2d::paint_path(&painted.outline(index, at), paint, bounds, window, cx);
                    }
                    if !painted.marker && index > 0 && looks[index - 1].background == look.background {
                        // What shows of the chevron is its end, by a part of the gaps.
                        let scale = painted.scale as f32;
                        let shown = (scale * (0.3 * RIGHT_GAP as f32 + LEFT_GAP as f32)).trunc();
                        let x = at.x + painted.places[index].x as f32;
                        let right = x - scale * LEFT_GAP as f32 + 2. * stroke;
                        let clip = Bounds::from_corners(point(px(x - shown), px(at.y)), point(px(right), px(at.y + height)));
                        let stroke = Some(Stroke::new(foreground, stroke));
                        let paint = Paint { fill: None, stroke, normalize: StrokeControl::Normalize };
                        java2d::paint_path(&painted.chevron(index, at), paint, clip, window, cx);
                    }
                    let place = painted.places[index];
                    let area = [at.x + place.x as f32, at.y, place.width as f32, height];
                    match (look.effect, look.background) {
                        (Some((effect @ (CrumbEffect::Boxed | CrumbEffect::RoundedBox), color)), background) => {
                            let scale = painted.scale as f32;
                            let [x, y, width, height] = area;
                            let area = [x + scale, y + scale, width - 2. * scale, height - 2. * scale];
                            let arc = if effect == CrumbEffect::RoundedBox { (area[3] / 2.).trunc() } else { 0. };
                            paint_box(area, arc, background, color, bounds, window, cx);
                        }
                        (_, background) => {
                            let fill = |[x, y, width, height]: [f32; 4], color, window: &mut Window| {
                                let area = Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(height)));
                                window.paint_quad(gpui::fill(area, color));
                            };
                            if let Some(background) = background {
                                fill(area, background, window);
                            }
                            let thickness = match marked {
                                _ if !painted.marker => 0,
                                (_, Some(selected)) if selected == index => 2 * painted.scale,
                                (Some(hovered), _) if hovered == index && background.is_none() => painted.scale,
                                _ => 0,
                            } as f32;
                            if thickness > 0. {
                                let color = look.foreground.unwrap_or(foreground);
                                let [x, y, width, height] = area;
                                fill([x, y + height - thickness, width, thickness], color.opacity(MARKER_ALPHA), window);
                            }
                        }
                    }
                }
            },
        );
        let family = cx.theme().ui_font_family.clone();
        let lines = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                for (effect, color, x, width, baseline, font) in lines {
                    let metrics = text_effect::Metrics { family: &family, font_size, font, descent: font.descent as f32 };
                    let at = bounds.origin.map(f32::from);
                    text_effect::paint(effect, at.x, x, x + width, at.y + baseline, color, metrics, window, cx);
                }
            },
        );

        let set_hovered = {
            let state = state.downgrade();
            move |at: Option<Point<Pixels>>, cx: &mut App| {
                _ = state.update(cx, |state, cx| {
                    let hovered = at.and_then(|at| state.crumb_at(at));
                    if state.hovered != hovered {
                        state.hovered = hovered;
                        cx.notify();
                    }
                });
            }
        };
        let (moved, left) = (set_hovered.clone(), set_hovered);
        let element = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .w(px(row.width() as f32))
            .h(px(height))
            .child(shapes.absolute().size_full())
            .children(texts)
            .child(lines.absolute().size_full())
            .on_mouse_move(move |event, _, cx| moved(Some(event.position), cx))
            .on_hover(move |hovered, _, cx| {
                if !hovered {
                    left(None, cx);
                }
            })
            .when_some(self.on_select, |row, on_select| {
                let select = {
                    let state = state.clone();
                    move |at: Point<Pixels>, window: &mut Window, cx: &mut App| {
                        if let Some(crumb) = state.read(cx).crumb_at(at) {
                            cx.stop_propagation();
                            on_select(crumb, window, cx);
                        }
                    }
                };
                let released = select.clone();
                row.on_mouse_down(MouseButton::Left, move |event, window, cx| select(event.position, window, cx))
                    .on_mouse_up(MouseButton::Left, move |event, window, cx| released(event.position, window, cx))
            })
            .when_some(self.on_menu, |row, on_menu| {
                let state = state.clone();
                row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
                    let found = {
                        let state = state.read(cx);
                        let top = state.shown.borrow().as_ref().map(|(_, origin)| origin.y);
                        state.crumb_at(event.position).zip(top)
                    };
                    if let Some((crumb, top)) = found
                        && on_menu(crumb, point(event.position.x, top + px(height)), window, cx)
                    {
                        cx.stop_propagation();
                    }
                })
            });
        // The tooltip listens for the mouse itself, so it is another element's. IntelliJ's knows its text from what is hovered,
        // which it hasn't heard of when the mouse enters.
        let id = ElementId::NamedChild(std::sync::Arc::new(self.id), "tooltip".into());
        let element = div().id(id.clone()).flex_none().child(element);
        let tooltips: Vec<_> = self.crumbs.into_iter().map(|crumb| crumb.tooltip).collect();
        let tooltip = HelpTooltip::by_place(move |at, _| tooltips[row.crumb_at(at.x.into(), at.y.into())?].clone());
        tooltip.known_after_entering().not_html().install_on(element, id, window, cx)
    }
}

/// `RectanglePainter.paint`: a box with a line of its own color inside of its edge, its corners' arcs `arc` wide.
fn paint_box(
    [x, y, width, height]: [f32; 4],
    arc: f32,
    background: Option<Hsla>,
    line: Hsla,
    clip: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let shape = |inset: f32, arc: f32| {
        java2d::round_rectangle(x + inset, y + inset, width - 2. * inset, height - 2. * inset, arc.max(0.), arc.max(0.))
    };
    if let Some(background) = background {
        java2d::fill_even_odd(&shape(1., if arc > 2. { arc - 2. } else { 0. }), background, clip, window, cx);
    }
    java2d::fill_even_odd(&[shape(0., arc), shape(1., arc - 2.)].concat(), line, clip, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The crumbs from left to right at `y`, each with the first whole x it is at.
    fn along(row: &Row, y: f32) -> Vec<(i32, Option<usize>)> {
        let mut found: Vec<(i32, Option<usize>)> = Vec::new();
        for x in 0..row.width() {
            let crumb = row.crumb_at(x as f32, y);
            if found.last().is_none_or(|(_, last)| *last != crumb) {
                found.push((x, crumb));
            }
        }
        found
    }

    /// Three crumbs with texts of these widths, as the reference build puts them and finds them under the mouse.
    #[test]
    fn crumbs_are_found_by_their_arrows() {
        let row = Row::new([(None, 73), (None, 76), (None, 87)], 17, 1, false);
        assert_eq!((row.width(), row.height), (308, 23));
        assert_eq!(along(&row, 11.), [(0, Some(0)), (97, Some(1)), (197, Some(2))]);
        assert_eq!(along(&row, 0.), [(0, Some(0)), (88, Some(1)), (188, Some(2)), (299, None)]);

        let row = Row::new([(Some(16), 65), (Some(16), 69), (Some(16), 91)], 17, 1, false);
        assert_eq!(row.places[0], Place { x: 5, width: 95, icon: 16, icon_gap: 4 });
    }

    /// With `editor.breadcrumbs.marker`, as the reference build puts them.
    #[test]
    fn marker_lines_take_the_arrows_room() {
        let row = Row::new([(None, 70), (None, 73), (None, 86)], 17, 1, true);
        assert_eq!((row.width(), row.height), (279, 23));
        assert_eq!(along(&row, 11.), [(0, Some(0)), (80, None), (90, Some(1)), (173, None), (183, Some(2))]);
        assert_eq!(along(&row, 0.), along(&row, 11.));
    }

    struct Shown(Vec<String>);

    impl gpui::Render for Shown {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let (pressed, asked) = (cx.weak_entity(), cx.weak_entity());
            let crumbs = ["Editor", "General", "Appearance"].map(|name| Crumb::new(name).tooltip(name)).into();
            Breadcrumbs::new("crumbs", crumbs)
                .on_select(move |crumb, _, cx| _ = pressed.update(cx, |shown, _| shown.0.push(format!("chose {crumb}"))))
                .on_context_menu(move |crumb, at, _, cx| {
                    asked.update(cx, |shown, _| shown.0.push(format!("menu of {crumb} at {}", f32::from(at.y)))).is_ok()
                })
        }
    }

    #[gpui::test]
    fn a_press_tells_its_crumb(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (shown, mut cx) = cx.add_window_view(|_, _| Shown(Vec::new()));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let none = gpui::Modifiers::none();
        for x in [20., 90.] {
            cx.simulate_mouse_move(point(px(x), px(10.)), None, none);
            cx.simulate_mouse_down(point(px(x), px(10.)), MouseButton::Left, none);
            cx.simulate_mouse_up(point(px(x), px(10.)), MouseButton::Left, none);
        }
        cx.simulate_mouse_down(point(px(20.), px(10.)), MouseButton::Right, none);
        cx.simulate_mouse_down(point(px(900.), px(10.)), MouseButton::Left, none);
        cx.run_until_parked_with_frame();
        let bottom = cx.update(|_, cx| Breadcrumbs::new("", Vec::new()).metrics(CrumbLook::default(), cx).2.height + 2 * TOP_BOTTOM);
        assert_eq!(
            shown.read_with(cx, |shown, _| shown.0.clone()),
            ["chose 0", "chose 0", "chose 1", "chose 1", &format!("menu of 0 at {bottom}")]
        );
    }

    #[test]
    fn a_larger_font_scales_the_gaps() {
        assert_eq!([13., 19.9, 20., 31.].map(|size| scale_of(px(size))), [1, 1, 2, 3]);
        assert_eq!(scale_of(px(8.)), 1);
    }
}
