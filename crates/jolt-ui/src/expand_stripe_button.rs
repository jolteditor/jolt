// Copyright 2000-2021 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/ui/branch/dashboard/ExpandStripeButton.kt.

//! The button that a folded side panel leaves (`ExpandStripeButton`): as tall as the panel was, with an icon at the top and its
//! text under that, turned to read upwards.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use ttf_parser::OutlineBuilder;

use crate::text_metrics::{FontMetrics, java_string_width};
use crate::{ActiveTheme as _, Icon, icon};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ExpandStripeButton {
    id: ElementId,
    icon: &'static str,
    text: SharedString,
    width: f32,
    on_click: Option<OnClick>,
}

impl ExpandStripeButton {
    /// One as wide as the toolbar of the open panel that it is in the place of.
    pub fn new(id: impl Into<ElementId>, icon: &'static str, text: impl Into<SharedString>, width: f32) -> Self {
        Self { id: id.into(), icon, text: text.into(), width, on_click: None }
    }

    pub fn on_click(self, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { on_click: Some(Box::new(on_click)), ..self }
    }
}

impl RenderOnce for ExpandStripeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const ICON_SIZE: f32 = 16.;
        /// `AbstractButton.iconTextGap`.
        const ICON_TEXT_GAP: f32 = 4.;
        /// What `update` moves the icon and the text by, along the button.
        const SHIFT: f32 = 2.;
        /// The border at the right (`SideBorder.RIGHT`).
        const BORDER: f32 = 1.;
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = crate::fonts::small_font_size(theme.ui_font_size);
        let color = theme.color_or("Button.foreground", 0xD1D3D9);
        let hover = theme.color_or("ToolWindow.Button.hoverBackground", 0x393B41);
        let border = theme.color_or("Borders.color", 0x393B40);
        let metrics = FontMetrics::new(&font.family, size, font.weight, cx);
        let length = f32::from(java_string_width(&self.text, &font, size, window));
        // `SwingUtilities.layoutCompoundLabel` along the button's height: across it, each is in the middle of the higher one,
        // and that in the middle of the button.
        let (room, height) = ((self.width - BORDER) as i32, metrics.height);
        let icon_size = ICON_SIZE as i32;
        let text_at = icon_size / 2 - height / 2;
        let (first, last) = (text_at.min(0), (text_at + height).max(icon_size));
        let start = room / 2 - (first + (last - first) / 2);
        // The text ends where its translation has it: two icons and the shift from the top.
        let end = 2. * ICON_SIZE + SHIFT;
        let text = turned(&self.text, &font, size, color, length, window, cx);
        div()
            .id(self.id)
            .relative()
            .w(px(self.width))
            .h_full()
            .overflow_hidden()
            .border_r_1()
            .border_color(border)
            .hover(|button| button.bg(hover))
            .child(div().absolute().left(px(start as f32)).top(px(2. * ICON_TEXT_GAP)).child(icon(self.icon).size(px(ICON_SIZE))))
            .child(div().absolute().left(px((start + text_at) as f32)).top(px(end)).child(text))
            .when_some(self.on_click, |button, on_click| button.on_click(on_click))
    }
}

/// `text` turned to read upwards, `length` long, in the height of its font's line.
fn turned(text: &str, font: &gpui::Font, size: Pixels, color: gpui::Hsla, length: f32, window: &Window, cx: &App) -> Icon {
    let metrics = FontMetrics::new(&font.family, size, font.weight, cx);
    let run = gpui::TextRun { len: text.len(), font: font.clone(), ..Default::default() };
    let line = window.text_system().layout_line(text, size, &[run], None);
    let mut outline = Outline { path: String::new(), scale: 1., pen: 0., baseline: metrics.ascent as f32, length };
    if let Ok(face) = ttf_parser::Face::parse(crate::fonts::outlines(&font.family, font.weight), 0) {
        outline.scale = f32::from(size) / f32::from(face.units_per_em());
        for glyph in line.runs.iter().flat_map(|run| &run.glyphs) {
            outline.pen = f32::from(glyph.position.x);
            let glyph = text[glyph.index..].chars().next().and_then(|ch| face.glyph_index(ch));
            glyph.and_then(|glyph| face.outline_glyph(glyph, &mut outline));
        }
    }
    let color = color.to_rgb();
    let channel = |channel: f32| (channel * 255.).round() as u8;
    let (width, path) = (metrics.height, outline.path);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{length}"><path fill="#{:02x}{:02x}{:02x}" fill-opacity="{}" d="{path}"/></svg>"##,
        channel(color.r),
        channel(color.g),
        channel(color.b),
        color.a,
    );
    crate::icon::drawn(svg).area(px(width as f32), px(length))
}

/// The outlines of glyphs as the path of an SVG, each point turned.
struct Outline {
    path: String,
    scale: f32,
    /// Where the glyph is along the line.
    pen: f32,
    baseline: f32,
    length: f32,
}

impl Outline {
    fn command(&mut self, command: char, points: &[(f32, f32)]) {
        self.path.push(command);
        for (x, y) in points {
            let across = self.baseline - y * self.scale;
            let along = self.length - (self.pen + x * self.scale);
            self.path.push_str(&format!("{across:.3} {along:.3} "));
        }
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.command('M', &[(x, y)]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.command('L', &[(x, y)]);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.command('Q', &[(x1, y1), (x, y)]);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.command('C', &[(x1, y1), (x2, y2), (x, y)]);
    }

    fn close(&mut self) {
        self.path.push('Z');
    }
}
