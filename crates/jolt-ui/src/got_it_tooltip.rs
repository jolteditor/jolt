// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/GotItComponentBuilder.kt
// - platform/platform-impl/src/com/intellij/ui/GotItTextBuilder.kt
// - platform/platform-impl/src/com/intellij/ui/GotItTooltip.kt
// - platform/util/ui/src/com/intellij/util/ui/ExtendableHTMLViewFactory.kt (JBIconView)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.GotItTooltip)

//! A balloon that explains something new in the window, which stays until the user has seen it
//! (`GotItTooltip`): a text, which can have shortcuts, code, icons and links in it, with a header, an
//! icon or a step's number beside them, a picture above and a link below, and the "Got It" button,
//! which can have another action beside it. Escape does what the button does, from anywhere. One
//! with a timeout has no button and goes by itself. A window shows one at a time, the others wait.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, EntityId, FocusHandle, Font, Hsla, InteractiveElement as _, IntoElement, Keystroke,
    ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Task, WeakEntity, Window,
    WindowId, canvas, div, px,
};

use crate::balloon::{self, BalloonStyle, PointerPlace, Position};
use crate::button::{Button, GotItButton};
use crate::html::{self, HtmlStyle};
use crate::java2d::{self, Paint, Stroke, StrokeControl};
use crate::link_label::{ACTION_FOCUS_INSET, LinkLabel, WholeLink};
use crate::notification_balloon::escape_html;
use crate::popup_menu::{ActionKeystrokes, ActionTextKeys, ActionTexts};
use crate::text_metrics::{TextSource, java_string_width};
use crate::wrapped_text::{self, ICON, Line, Run, WrappedText, text_at, underline_at};
use crate::{ActiveTheme as _, FontMetrics, Icon, Theme};

/// `GotItComponentBuilder.MAX_WIDTH`, and `EXTENDED_MAX_WIDTH` for a text of `MAX_LINES_COUNT` lines or more at that.
const MAX_WIDTH: f32 = 280.;
const EXTENDED_MAX_WIDTH: f32 = 328.;
const MAX_LINES_COUNT: usize = 5;
/// `getArrowShift`, without the corners' radius that it adds.
const ARROW_SHIFT: f32 = 15.;
/// `GotItTooltip.insets`: at the top and bottom, and at the sides.
const INSETS: (f32, f32) = (7., 8.);
/// Between the button and the action beside it (`Box.createHorizontalStrut`).
const SECONDARY_GAP: f32 = 16.;
/// `LimitedWidthEditorPane`: the room above the text, for the boxes of code and shortcuts in its first line, and how much
/// wider than its text it is.
const TEXT_TOP: f32 = 1.;
const ADDITIONAL_WIDTH: f32 = 1.;
/// `LineSpacingExtension`: the room under a line as a share of its height, and in a text with code, shortcuts or icons.
const LINE_SPACING: f32 = 0.1;
const LINE_SPACING_WITH_BOXES: f32 = 0.2;
/// Around a shortcut's key (`ShortcutView`) and around code (`InlineCodeView`): beside it, and above and below; and their
/// corners' arc.
const SHORTCUT_INDENT: (f32, f32) = (3., 0.);
const CODE_INDENT: (f32, f32) = (2.5, -0.5);
const BOX_ARC: f32 = 8.;
/// Between a shortcut's keys (`SHORTCUT_PART_SEPARATOR`).
const KEY_SEPARATOR: &str = "\u{A0}\u{A0}\u{A0}";
const NO_BREAK_SPACE: &str = "\u{A0}";
const ICON_SIZE: f32 = 16.;
/// `getUnderlineShift` of the link under the text.
const UNDERLINE_SHIFT: f32 = 4.;
/// `GotItTooltip.DEFAULT_TIMEOUT`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const LINK_ARROW: &str = "expui/ide/externalLink.svg";

/// What a button or a link does.
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;
/// Draws a picture.
type Picture = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// The first of the characters that stand for shortcuts and icons in a text's HTML.
const FIRST_MARK: u32 = 0xE000;

#[derive(Clone)]
enum Mark {
    /// The shortcut of an action, by its id.
    Action(SharedString),
    Keys(Vec<SharedString>),
    Icon(SharedString),
}

/// A tooltip's text, put together from its parts (`GotItTextBuilder`). Plain parts may have HTML's `<b>`, `<br>` and
/// `<code>`, and need `&lt;` for a "<".
#[derive(Clone, Default)]
pub struct GotItText {
    html: String,
    marks: Vec<Mark>,
    links: Vec<Action>,
}

impl<T: Into<String>> From<T> for GotItText {
    fn from(html: T) -> Self {
        Self::new(html)
    }
}

impl GotItText {
    pub fn new(html: impl Into<String>) -> Self {
        Self { html: html.into(), ..Self::default() }
    }

    pub fn text(mut self, html: &str) -> Self {
        self.html.push_str(html);
        self
    }

    /// Code, in the editor's font and with a line around it.
    pub fn code(self, code: &str) -> Self {
        let code = escape_html(code);
        self.text(&format!("<code>{code}</code>"))
    }

    fn mark(mut self, mark: Mark) -> Self {
        self.html.extend(char::from_u32(FIRST_MARK + self.marks.len() as u32));
        self.marks.push(mark);
        self
    }

    /// The shortcut of the action `id`, or how to find the action by its name if it has none.
    pub fn shortcut(self, id: impl Into<SharedString>) -> Self {
        self.mark(Mark::Action(id.into()))
    }

    /// A shortcut without an action, by its keys ([`crate::keymap_text::text_keys`]).
    pub fn keys(self, keys: Vec<SharedString>) -> Self {
        self.mark(Mark::Keys(keys))
    }

    pub fn icon(self, path: impl Into<SharedString>) -> Self {
        self.mark(Mark::Icon(path.into()))
    }

    fn linked(mut self, text: &str, arrow: bool, run: Action) -> Self {
        let index = self.links.len();
        self.links.push(run);
        let start = self.text(&format!("<a href=\"{index}\">{}", escape_html(text)));
        let link = if arrow { start.icon(LINK_ARROW) } else { start };
        link.text("</a>")
    }

    pub fn link(self, text: &str, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.linked(text, false, Rc::new(run))
    }

    /// A link that opens `url` in the browser, with an arrow after it.
    pub fn browser_link(self, text: &str, url: impl Into<SharedString>) -> Self {
        let url = url.into();
        self.linked(text, true, Rc::new(move |_, cx| cx.open_url(&url)))
    }
}

/// What a run of the text is.
#[derive(Clone, PartialEq)]
enum Look {
    Text,
    Code,
    /// A shortcut, and where its keys are in the run's text.
    Keys(Vec<Range<usize>>),
    Icon(SharedString),
}

struct Part {
    run: Run,
    look: Look,
    link: Option<usize>,
}

/// What is above the text.
#[derive(Clone)]
struct Promo {
    size: (f32, f32),
    draw: Picture,
    border: bool,
}

/// What is at the left of the header or the text.
#[derive(Clone)]
enum Beside {
    Icon(SharedString),
    Step(SharedString),
}

#[derive(Clone)]
struct Link {
    text: SharedString,
    /// Whether it leads to the browser, which an arrow after it says.
    external: bool,
    run: Action,
}

/// What a Got It tooltip shows.
#[derive(Clone)]
pub struct GotItTooltip {
    id: SharedString,
    text: GotItText,
    promo: Option<Promo>,
    header: SharedString,
    beside: Option<Beside>,
    link: Option<Link>,
    button: Option<SharedString>,
    button_look: GotItButton,
    contrast: bool,
    show_button: bool,
    on_button: Option<Action>,
    secondary: Option<(SharedString, Action)>,
    on_seen: Option<Action>,
    max_width: Option<f32>,
    timeout: Option<Duration>,
    position: Position,
    focus: bool,
    close_keys: &'static [&'static str],
}

impl GotItTooltip {
    /// `id` tells the tooltips apart, as in `place.where.used`.
    pub fn new(id: impl Into<SharedString>, text: impl Into<GotItText>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            promo: None,
            header: SharedString::default(),
            beside: None,
            link: None,
            button: None,
            button_look: GotItButton::Usual,
            contrast: false,
            show_button: true,
            on_button: None,
            secondary: None,
            on_seen: None,
            max_width: None,
            timeout: None,
            position: Position::Below,
            focus: false,
            close_keys: &[],
        }
    }

    /// Keys that close it as Escape does, typed in its window without another one held.
    pub fn close_keys(mut self, keys: &'static [&'static str]) -> Self {
        self.close_keys = keys;
        self
    }

    pub fn header(mut self, header: impl Into<SharedString>) -> Self {
        self.header = header.into();
        self
    }

    /// An icon at the left of the header, or of the text without one. It can't have a step too.
    pub fn icon(mut self, path: impl Into<SharedString>) -> Self {
        self.beside = Some(Beside::Icon(path.into()));
        self
    }

    /// The number of a step there, from 1 to 99, with two digits.
    pub fn step(self, number: u32) -> Self {
        self.step_text(format!("{number:02}"))
    }

    pub fn step_text(mut self, text: impl Into<SharedString>) -> Self {
        self.beside = Some(Beside::Step(text.into()));
        self
    }

    /// What `draw` draws above the rest, `width` by `height` large, its corners cut round. The text is no wider than it.
    pub fn picture(mut self, (width, height): (f32, f32), draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.promo = Some(Promo { size: (width, height), draw: Rc::new(draw), border: true });
        self
    }

    /// Leaves out the line around the picture.
    pub fn without_picture_border(mut self) -> Self {
        self.promo = self.promo.map(|promo| Promo { border: false, ..promo });
        self
    }

    /// A link under the text. It leaves the tooltip open.
    pub fn link(mut self, text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.link = Some(Link { text: text.into(), external: false, run: Rc::new(run) });
        self
    }

    /// A link there that opens `url` in the browser.
    pub fn browser_link(mut self, text: impl Into<SharedString>, url: impl Into<SharedString>) -> Self {
        let url = url.into();
        self.link = Some(Link { text: text.into(), external: true, run: Rc::new(move |_, cx| cx.open_url(&url)) });
        self
    }

    /// Another text for the button than "Got It".
    pub fn button_label(mut self, label: impl Into<SharedString>) -> Self {
        self.button = Some(label.into());
        self
    }

    /// Makes the button stand out.
    pub fn contrast_button(mut self) -> Self {
        self.button_look = GotItButton::ContrastButton;
        self
    }

    /// Does more at the button than close the tooltip.
    /// The colors for a background that stands out more (`withContrastColors`), those the tooltips of lessons have.
    pub fn contrast_colors(mut self) -> Self {
        self.contrast = true;
        self
    }

    pub fn on_button(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_button = Some(Rc::new(run));
        self
    }

    /// Another action beside the button, which closes the tooltip too.
    pub fn secondary_button(mut self, label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.secondary = Some((label.into(), Rc::new(run)));
        self
    }

    /// Runs once the tooltip closes, however the user closed it: from then on they have seen it.
    pub fn on_seen(mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_seen = Some(Rc::new(run));
        self
    }

    /// Another width than 280 for lines to break at. A picture's goes before it.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Closes the tooltip after a time ([`DEFAULT_TIMEOUT`]). It has no button.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        (self.timeout, self.show_button) = (Some(timeout), false);
        self
    }

    /// The side of what it points at that it is on, where it fits there; below it by default.
    pub fn position(mut self, position: Position) -> Self {
        self.position = position;
        self
    }

    /// Gives the button the focus while the tooltip shows (`withFocus`).
    pub fn focused(mut self) -> Self {
        self.focus = true;
        self
    }
}

/// A color as HTML and CSS have it in a tooltip's text (`ColorUtil.toHtmlColor`): opaque.
fn opaque(color: Hsla) -> Hsla {
    Hsla { a: 1., ..color }
}

/// `JBUI.CurrentTheme.GotItTooltip`'s colors.
struct Colors {
    foreground: Hsla,
    background: Hsla,
    border: Hsla,
    /// The border outside of the simplified look.
    usual_border: Hsla,
    header: Hsla,
    step: Hsla,
    link: Hsla,
    link_line: Hsla,
    hovered_link_line: Hsla,
    secondary: Hsla,
    shortcut: (Hsla, Hsla, Hsla),
    shortcut_background: Hsla,
    code: (Hsla, Hsla, Hsla),
    picture_border: Hsla,
    icon: IconLook,
}

/// How icons are made to go with the tooltip's background (`GotItComponentBuilder.adjustIcon`).
#[derive(Clone, Copy)]
enum IconLook {
    Usual,
    Dark,
    Colors { fill: Hsla, stroke: Hsla },
}

impl IconLook {
    fn on(background: Hsla, fill: Option<Hsla>, stroke: Option<Hsla>) -> Self {
        let there = |color: Option<Hsla>| color.filter(|color| color.a > 0.);
        match (there(fill), there(stroke)) {
            (Some(fill), Some(stroke)) => Self::Colors { fill, stroke },
            _ if crate::color_util::is_dark(background) => Self::Dark,
            _ => Self::Usual,
        }
    }

    fn of(self, path: SharedString) -> Icon {
        let icon = crate::icon(path);
        match self {
            Self::Usual => icon,
            Self::Dark => icon.dark(),
            Self::Colors { fill, stroke } => icon.fill_and_stroke(fill, stroke),
        }
    }
}

impl Colors {
    fn new(contrast: bool, cx: &App) -> Self {
        let usual = Self::usual(cx);
        if contrast { usual.contrasting(cx) } else { usual }
    }

    /// These with `useContrastColors`.
    fn contrasting(self, cx: &App) -> Self {
        let theme = cx.theme();
        let color = |key: &str| theme.color_opt(&format!("Tooltip.Learning.{key}"));
        let own = |key: &str, usual: Hsla| color(key).unwrap_or(usual);
        let got_it = |key: &str, usual: Hsla| theme.color_opt(&format!("GotItTooltip.{key}")).unwrap_or(usual);
        let (foreground, background) = (own("foreground", self.foreground), own("background", self.background));
        let link = own("linkForeground", theme.color_or("Link.activeForeground", 0x548AF7));
        let shortcut_background = own("spanBackground", self.shortcut_background);
        Self {
            foreground,
            background,
            border: own("borderColor", self.usual_border),
            usual_border: self.usual_border,
            header: opaque(own("Header.foreground", self.header)),
            step: own("stepNumberForeground", self.step),
            link,
            link_line: own("linkUnderlineDefaultColor", gpui::transparent_black()),
            hovered_link_line: own("linkUnderlineHoveredColor", link),
            secondary: own("secondaryActionForeground", self.secondary),
            shortcut: (opaque(own("spanForeground", self.shortcut.0)), opaque(shortcut_background), shortcut_background),
            shortcut_background,
            code: (
                opaque(own("codeForeground", got_it("codeForeground", foreground))),
                opaque(background),
                own("codeBorderColor", got_it("codeBorderColor", shortcut_background)),
            ),
            picture_border: got_it("imageBorderColor", background),
            icon: IconLook::on(background, color("iconFillColor"), color("iconBorderColor")),
        }
    }

    fn usual(cx: &App) -> Self {
        let (theme, simplified) = (cx.theme(), crate::UiSettings::get(cx).simplified);
        let color = |key: &str| theme.color_opt(&format!("GotItTooltip.{key}"));
        let own = |key: &str, usual: Hsla| color(key).unwrap_or(usual);
        let dark = theme.is_dark();
        let foreground = own("foreground", theme.color_or("ToolTip.foreground", if dark { 0xBFBFBF } else { 0x000000 }));
        let background = own("background", theme.color_or("ToolTip.background", if dark { 0x3C3F41 } else { 0xF2F2F2 }));
        let link = own("linkForeground", theme.color_or("Link.activeForeground", 0x548AF7));
        let shortcut_background =
            own("shortcutBackground", theme.color_or("Lesson.shortcutBackground", if dark { 0x333638 } else { 0xE6EEF7 }));
        let border = own("borderColor", theme.color_or("ToolTip.borderColor", if dark { 0x636569 } else { 0xADADAD }));
        Self {
            foreground,
            background,
            border: if simplified { own("borderSimplifiedColor", border) } else { border },
            usual_border: border,
            header: opaque(own("Header.foreground", foreground)),
            step: own("stepForeground", foreground),
            link,
            link_line: own("linkUnderlineDefaultColor", gpui::transparent_black()),
            hovered_link_line: own("linkUnderlineHoveredColor", link),
            secondary: own("secondaryActionForeground", foreground),
            shortcut: (
                opaque(own("shortcutForeground", foreground)),
                opaque(shortcut_background),
                own("shortcutBorderColor", shortcut_background),
            ),
            shortcut_background,
            code: (
                opaque(own("codeForeground", foreground)),
                opaque(own("codeBackground", background)),
                own("codeBorderColor", shortcut_background),
            ),
            picture_border: own("imageBorderColor", background),
            icon: IconLook::on(background, color("iconFillColor"), color("iconBorderColor")),
        }
    }
}

/// The text in the look it gets, laid out (`LimitedWidthEditorPane`).
struct Description {
    parts: Vec<Part>,
    lines: Vec<Line>,
    width: f32,
    height: f32,
}

/// Where a shortcut's keys are in the text that stands for it.
fn joined_keys(keys: &[SharedString]) -> (String, Vec<Range<usize>>) {
    let (mut text, mut places) = (String::new(), Vec::new());
    for key in keys {
        if !text.is_empty() {
            text.push_str(KEY_SEPARATOR);
        }
        places.push(text.len()..text.len() + key.len());
        text.push_str(key);
    }
    (text, places)
}

/// `ShortcutExtension.getShortcutText` for an action: its shortcut, or Find Action's and the action's name.
fn action_keys(id: &str, cx: &App) -> Vec<SharedString> {
    ActionTextKeys::keys(id, cx).unwrap_or_else(|| {
        let Some(name) = ActionTexts::text(id, None, cx) else { return vec![id.to_owned().into()] };
        let mut keys = ActionTextKeys::keys("GotoAction", cx).unwrap_or_default();
        let name = name.replace(' ', NO_BREAK_SPACE);
        let last = keys.pop().map_or(name.clone(), |last| format!("{last} \u{2192} {name}"));
        keys.push(last.into());
        keys
    })
}

impl Description {
    /// The runs of `text`. Code and shortcuts have a space at each side that lines don't break at (`patchCodeTags`,
    /// `patchShortcutTags`).
    fn parts(text: &GotItText, colors: &Colors, cx: &App) -> Vec<Part> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let style = HtmlStyle { font: font.clone(), bold: font.clone().bold(), color: colors.foreground, link: opaque(colors.link) };
        let mut parts: Vec<Part> = Vec::new();
        let mut add = |text: &str, look: Look, font: &Font, color: Hsla, link: Option<usize>| {
            // Text that goes on in the same look is measured as one.
            if let Some(last) = parts.last_mut().filter(|last| {
                look == Look::Text && last.look == look && (&last.run.font, last.run.color, last.link) == (font, color, link)
            }) {
                last.run.text = format!("{}{text}", last.run.text).into();
                return;
            }
            let mut run = Run::new(text.to_owned(), font.clone(), color);
            run.icon = matches!(look, Look::Icon(_)).then_some(ICON_SIZE);
            parts.push(Part { run, look, link });
        };
        for part in html::runs(&text.html, &style) {
            let link = part.link.and_then(|link| link.parse().ok());
            let (run, color) = (&part.run, part.run.color);
            if part.code {
                add(NO_BREAK_SPACE, Look::Text, &font, colors.foreground, None);
                add(&run.text.replace(' ', NO_BREAK_SPACE), Look::Code, &theme.editor_font(), colors.code.0, None);
                add(NO_BREAK_SPACE, Look::Text, &font, colors.foreground, None);
                continue;
            }
            let mut rest: &str = &run.text;
            while !rest.is_empty() {
                let mark = |c: char| (c as u32).checked_sub(FIRST_MARK).and_then(|index| text.marks.get(index as usize));
                let end = rest.find(|c| mark(c).is_some()).unwrap_or(rest.len());
                if end > 0 {
                    add(&rest[..end], Look::Text, &run.font, color, link);
                }
                rest = &rest[end..];
                let Some((c, mark)) = rest.chars().next().and_then(|c| Some((c, mark(c)?))) else { continue };
                rest = &rest[c.len_utf8()..];
                let keys = match mark {
                    Mark::Icon(path) => {
                        add(ICON, Look::Icon(path.clone()), &run.font, color, link);
                        continue;
                    }
                    Mark::Action(id) => action_keys(id, cx),
                    Mark::Keys(keys) => keys.clone(),
                };
                let (keys, places) = joined_keys(&keys);
                add(NO_BREAK_SPACE, Look::Text, &run.font, color, link);
                add(&keys, Look::Keys(places), &style.bold, colors.shortcut.0, None);
                add(NO_BREAK_SPACE, Look::Text, &run.font, color, link);
            }
        }
        parts
    }

    fn new(text: &GotItText, max_width: f32, extends: bool, colors: &Colors, window: &impl TextSource, cx: &App) -> Self {
        let size = cx.theme().ui_font_size;
        let parts = Self::parts(text, colors, cx);
        let runs: Vec<Run> = parts.iter().map(|part| part.run.clone()).collect();
        let layout = |width: f32| wrapped_text::layout(&runs, width, size, false, window, cx);
        let widest = |lines: &[Line]| lines.iter().map(Line::width).fold(0., f32::max);
        let mut lines = layout(f32::MAX);
        let mut width = widest(&lines).trunc() + ADDITIONAL_WIDTH;
        if widest(&lines) > max_width {
            lines = layout(max_width);
            if lines.len() >= MAX_LINES_COUNT && extends {
                lines = layout(EXTENDED_MAX_WIDTH);
            }
            width = (widest(&lines) + ADDITIONAL_WIDTH).trunc();
            lines = layout(width);
        }
        let boxes = parts.iter().any(|part| part.look != Look::Text);
        let spacing = if boxes { LINE_SPACING_WITH_BOXES } else { LINE_SPACING };
        let mut height = 0.;
        for line in &mut lines {
            line.top = height;
            height += line.height + (line.height * spacing).trunc();
        }
        Self { parts, lines, width, height }
    }

    fn render(self, links: Vec<Action>, colors: &Colors, window: &mut Window, cx: &mut App) -> AnyElement {
        let size = cx.theme().ui_font_size;
        let mut pane = div().relative().w(px(self.width)).h(px(self.height));
        let whole: Vec<_> = links.iter().map(|_| WholeLink::default()).collect();
        for (index, line) in self.lines.iter().enumerate() {
            let baseline = TEXT_TOP + line.top + line.ascent;
            for (place, piece) in line.pieces.iter().enumerate() {
                let part = &self.parts[piece.run];
                let metrics = FontMetrics::new(&piece.font.family, size, piece.font.weight, cx);
                let top = baseline - metrics.ascent as f32;
                let mut boxes = Vec::new();
                match &part.look {
                    Look::Text | Look::Icon(_) => {}
                    Look::Code => boxes.push((piece.x, piece.width, CODE_INDENT, colors.code)),
                    Look::Keys(places) => {
                        let width = |text: &str| f32::from(java_string_width(text, &piece.font, size, window));
                        for key in places {
                            let (left, right) = (width(&piece.text[..key.start]), width(&piece.text[..key.end]));
                            boxes.push((piece.x + left, right - left, SHORTCUT_INDENT, colors.shortcut));
                        }
                    }
                }
                let height = metrics.height as f32;
                pane = pane.children(boxes.into_iter().map(|(x, width, (beside, above), (_, fill, border))| {
                    text_box((x - beside, top - above, width + 2. * beside, height + 2. * above), fill, border)
                }));
                let content = match &part.look {
                    // As far above the baseline as the font's size (`JBIconView.getAlignment`).
                    Look::Icon(path) => div()
                        .absolute()
                        .left(px(piece.x))
                        .top(px(baseline - f32::from(size).trunc()))
                        .size(px(ICON_SIZE))
                        .child(colors.icon.of(path.clone())),
                    _ => text_at(piece.text.clone(), piece.font.clone(), piece.color, size, piece.x, baseline as i32, cx),
                };
                let Some(run) = part.link.and_then(|link| links.get(link).cloned()) else {
                    pane = pane.child(content);
                    continue;
                };
                // All pieces of a link are underlined at once, but for its arrow.
                let whole = part.link.and_then(|link| whole.get(link));
                let whole = whole.filter(|_| part.look == Look::Text);
                let line = whole.map(|link| underline_at(link, &piece.font, piece.color, size, line.underlined(place, size, window), cx));
                let link = content.id(("link", index * 1000 + place)).cursor_pointer().on_click(move |_, window, cx| run(window, cx));
                pane = pane.child(link.children(line));
            }
        }
        pane.into_any_element()
    }
}

/// The box behind code or a key (`InlineCodeView.paint`, `ShortcutView.paint`): `RoundRectangle2D`, filled and drawn.
fn text_box((x, y, width, height): (f32, f32, f32, f32), fill: Hsla, border: Hsla) -> impl IntoElement {
    // The canvas a pixel larger all round, for the line.
    let paint = move |bounds: gpui::Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let (left, top) = (f32::from(bounds.origin.x) + 1., f32::from(bounds.origin.y) + 1.);
        let shape = java2d::round_rectangle(left, top, width, height, BOX_ARC, BOX_ARC);
        let paint = Paint { fill: Some(fill), stroke: Some(Stroke::new(border, 1.)), normalize: StrokeControl::Normalize };
        java2d::paint_path(&shape, paint, bounds, window, cx);
    };
    canvas(|_, _, _| {}, paint).absolute().left(px(x - 1.)).top(px(y - 1.)).w(px(width + 2.)).h(px(height + 2.))
}

/// What cuts the corners of a picture and draws the line around it (`GotItComponentBuilder.createContent`'s border), over it.
fn picture_frame(background: Hsla, border: Option<Hsla>, arc: f32) -> impl IntoElement {
    let paint = move |bounds: gpui::Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let area = bounds.map(f32::from);
        let rectangle = |inset: f32, arc: f32| {
            let (x, y, width, height) = (area.origin.x, area.origin.y, area.size.width, area.size.height);
            java2d::round_rectangle(x + inset, y + inset, width - 2. * inset, height - 2. * inset, arc, arc)
        };
        java2d::fill_even_odd(&[rectangle(0.5, arc), rectangle(0., 0.)].concat(), background, bounds, window, cx);
        if let Some(border) = border {
            // `RectanglePainter2D.DRAW` with a centered line: one a pixel wide has no part outside (`getStrokeSplit`), but the arc of one.
            let line = [rectangle(0., arc + 1.), rectangle(1., arc - 2.)].concat();
            java2d::fill_even_odd(&line, border, bounds, window, cx);
        }
    };
    canvas(|_, _, _| {}, paint).absolute().size_full()
}

/// The focus handles of the button and the action beside it.
#[derive(Clone)]
struct Handles {
    button: FocusHandle,
    secondary: FocusHandle,
}

impl GotItTooltip {
    fn style(&self, colors: &Colors, theme: &Theme) -> BalloonStyle {
        let arc = theme.int("GotItTooltip.arc", 8) as f32;
        BalloonStyle {
            fill: colors.background,
            border: colors.border,
            arc,
            pointer: Some((16., 8.)),
            callout_shift: 0.,
            pointer_place: PointerPlace::FromCorner(ARROW_SHIFT + arc),
            blocks_clicks: true,
            ..BalloonStyle::tooltip(theme)
        }
    }

    /// `createContent`: the rows of its `GridBagLayout`, all at the left, those under an icon or a step beside it; with its size.
    /// `close` closes the tooltip.
    fn content(&self, colors: &Colors, handles: &Handles, close: Action, window: &mut Window, cx: &mut App) -> (AnyElement, (f32, f32)) {
        let theme = cx.theme();
        let inset = |key: &str, default| theme.int(&format!("GotItTooltip.{key}"), default) as f32;
        let (text_inset, icon_inset) = (inset("textInset", 4), inset("iconInset", 6));
        let (button_top, button_bottom) = (inset("buttonTopInset", 12), inset("buttonBottomInset", 6));
        let (picture_top, picture_bottom) = (inset("imageTopInset", 4), inset("imageBottomInset", 12));
        let arc = inset("arc", 8);
        let size = theme.ui_font_size;
        let mono = theme.editor_font();
        let mono_metrics = FontMetrics::new(&mono.family, size, mono.weight, cx);

        // The icon or the step, and its size.
        let beside_size = self.beside.as_ref().map(|beside| match beside {
            Beside::Icon(_) => (ICON_SIZE, ICON_SIZE),
            Beside::Step(text) => (f32::from(java_string_width(text, &mono, size, window)), mono_metrics.height as f32),
        });
        let indent = beside_size.map_or(0., |(width, _)| width + icon_inset);
        let extends = self.promo.is_none() && self.max_width.is_none();
        let max_width = self.promo.as_ref().map(|promo| promo.size.0 - indent).or(self.max_width).unwrap_or(MAX_WIDTH);
        let description = Description::new(&self.text, max_width, extends, colors, window, cx);

        let (top, left) = INSETS;
        let mut pane = div().relative();
        let mut y = top;
        let mut width: f32 = 0.;
        if let Some(promo) = &self.promo {
            let (picture_width, picture_height) = promo.size;
            // The line is a pixel around it.
            let (outer_width, outer_height) = (picture_width + 2., picture_height + 2.);
            y += picture_top;
            let picture = div().absolute().left(px(1.)).top(px(1.)).w(px(picture_width)).h(px(picture_height)).overflow_hidden();
            pane = pane.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(y))
                    .w(px(outer_width))
                    .h(px(outer_height))
                    .child(picture.child((promo.draw)(window, cx)))
                    .child(picture_frame(colors.background, promo.border.then_some(colors.picture_border), arc)),
            );
            y += outer_height + picture_bottom;
            width = outer_width;
        }
        // An icon is centered in its row, a step is at the row's top: only a label with a text has a baseline.
        let place_beside = |row_height: f32, y: f32| {
            let (beside, (_, height)) = self.beside.clone().zip(beside_size)?;
            let element = match beside {
                Beside::Icon(path) => {
                    let top = y + ((row_height - height) / 2.).trunc();
                    div().absolute().left(px(left)).top(px(top)).child(colors.icon.of(path)).into_any_element()
                }
                Beside::Step(text) => {
                    let baseline = y as i32 + mono_metrics.label_baseline(0, height as i32);
                    text_at(text, mono.clone(), colors.step, size, left, baseline, cx).into_any_element()
                }
            };
            Some(element)
        };
        let least = beside_size.map_or(0., |(_, height)| height);
        let centered = |y: f32, room: f32, height: f32| px(y + ((room - height) / 2.).trunc());
        if !self.header.is_empty() {
            let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
            let bold = font.clone().bold();
            let style = HtmlStyle { font: bold.clone(), bold, color: colors.header, link: opaque(colors.link) };
            let runs: Vec<Run> = html::runs(&self.header, &style).into_iter().map(|part| part.run).collect();
            let lines = wrapped_text::layout(&runs, f32::MAX, size, false, window, cx);
            let header_width = lines.iter().map(Line::width).fold(0., f32::max).ceil();
            let header_height = wrapped_text::height(&lines);
            let row = (header_height + 1.).max(least);
            pane = pane.children(place_beside(row, y));
            let header = WrappedText::new(runs, header_width, size);
            pane = pane.child(div().absolute().left(px(left + indent)).top(centered(y + 1., row - 1., header_height)).child(header));
            width = width.max(indent + header_width);
            y += row + text_inset;
        }
        let row = if self.header.is_empty() { description.height.max(least) } else { description.height };
        if self.header.is_empty() {
            pane = pane.children(place_beside(row, y));
        }
        let (text_width, text_height) = (description.width, description.height);
        let text = description.render(self.text.links.clone(), colors, window, cx);
        pane = pane.child(div().absolute().left(px(left + indent)).top(centered(y, row, text_height)).child(text));
        width = width.max(indent + text_width);
        y += row;
        if let Some(link) = &self.link {
            y += text_inset;
            let (link_width, link_height) = if link.external {
                LinkLabel::size_with_icon(&link.text, window, cx)
            } else {
                LinkLabel::size(&link.text, false, window, cx)
            };
            let run = link.run.clone();
            let mut label = LinkLabel::new("got-it-link", link.text.clone())
                .color(colors.link)
                .underline(UNDERLINE_SHIFT, colors.link_line, colors.hovered_link_line)
                .on_click(move |_, window, cx| run(window, cx));
            if link.external {
                label = label.icon(crate::icon(LINK_ARROW).fill_and_stroke(colors.link, colors.link));
            }
            pane = pane.child(div().absolute().left(px(left + indent)).top(px(y)).child(label));
            width = width.max(indent + link_width);
            y += link_height;
        }
        if self.show_button {
            y += button_top;
            let label = self.button.clone().or_else(|| ActionTexts::message("messages.IdeBundle", "got.it.button.name", &[], cx));
            let label = label.unwrap_or_else(|| "Got It".into());
            let (button_width, button_height) = Button::got_it_size(&label, window, cx);
            let mut row_width = button_width;
            let press = self.press_button(close.clone());
            let button = Button::new("got-it", label)
                .got_it(if self.contrast { GotItButton::Contrast } else { self.button_look }, cx)
                .focusable(self.focus)
                .focus_handle(handles.button.clone())
                .on_click(move |_, window, cx| press(window, cx));
            pane = pane.child(div().absolute().left(px(left + indent)).top(px(y)).child(button));
            if let (Some((label, _)), Some(press)) = (&self.secondary, self.press_secondary(close)) {
                let (link_width, link_height) = LinkLabel::size(label, false, window, cx);
                let x = button_width + SECONDARY_GAP + ACTION_FOCUS_INSET;
                // `BoxLayout` lines their middles up, each height halved to whole pixels.
                let link_y = y + ((button_height as i32) / 2 - (link_height as i32) / 2) as f32;
                let link = LinkLabel::new("got-it-secondary", label.clone())
                    .action()
                    .color(colors.secondary)
                    .focusable(self.focus)
                    .focus_handle(handles.secondary.clone())
                    .on_click(move |_, window, cx| press(window, cx));
                pane = pane.child(div().absolute().left(px(left + indent + x)).top(px(link_y)).child(link));
                row_width = x + link_width + ACTION_FOCUS_INSET;
            }
            width = width.max(indent + row_width);
            y += button_height + button_bottom;
        }
        let size = (left + width + left, y + top);
        (pane.w(px(size.0)).h(px(size.1)).into_any_element(), size)
    }

    /// What the button does: its action, and closing the tooltip.
    fn press_button(&self, close: Action) -> Action {
        let run = self.on_button.clone();
        Rc::new(move |window, cx| {
            if let Some(run) = &run {
                run(window, cx);
            }
            close(window, cx);
        })
    }

    fn press_secondary(&self, close: Action) -> Option<Action> {
        let (_, run) = self.secondary.clone()?;
        Some(Rc::new(move |window, cx| {
            run(window, cx);
            close(window, cx);
        }))
    }
}

/// The point in the window that a tooltip points at, asked for each time it is drawn; none while what it is about doesn't
/// show, such as when it is scrolled out of sight.
pub type GotItTarget = Rc<dyn Fn(&Window, &App) -> Option<Point<Pixels>>>;

/// How often the user has seen each tooltip, by its property's name (`PropertiesComponent`), and what keeps that.
pub struct SeenGotIts {
    pub count: fn(&str) -> u64,
    pub set: fn(&str, u64),
}

impl gpui::Global for SeenGotIts {}

/// The tooltips of each window that can show them.
#[derive(Default)]
struct OfWindows(HashMap<WindowId, WeakEntity<GotItTooltips>>);

impl gpui::Global for OfWindows {}

/// Shows a tooltip in `window` unless the user has seen it before (`GotItTooltip.show`, `canShow`).
pub fn show_once(tooltip: GotItTooltip, target: GotItTarget, window: &Window, cx: &mut App) {
    let property = format!("got.it.tooltip.{}", tooltip.id);
    if cx.try_global::<SeenGotIts>().is_some_and(|seen| (seen.count)(&property) > 0) {
        return;
    }
    let of_window = cx.try_global::<OfWindows>().and_then(|windows| windows.0.get(&window.window_handle().window_id()));
    let Some(tooltips) = of_window.and_then(WeakEntity::upgrade) else { return };
    let seen = tooltip.on_seen.clone();
    let tooltip = tooltip.on_seen(move |window, cx| {
        if let Some(seen) = cx.try_global::<SeenGotIts>() {
            (seen.set)(&property, 1);
        }
        if let Some(seen) = &seen {
            seen(window, cx);
        }
    });
    tooltips.update(cx, |tooltips, cx| tooltips.show(tooltip, target, cx));
}

/// The tooltips of all windows: one shows at a time (`currentlyShown`, `nextToShow`).
#[derive(Default)]
struct Queue {
    /// The window's tooltips that show one, or are about to show the next.
    showing: Option<EntityId>,
    waiting: VecDeque<Waiting>,
}

impl gpui::Global for Queue {}

struct Waiting {
    tooltip: GotItTooltip,
    target: GotItTarget,
    tooltips: WeakEntity<GotItTooltips>,
    window: AnyWindowHandle,
}

impl Queue {
    /// Shows the next one whose target is there, in its window, now that none shows.
    fn go_on(cx: &mut App) {
        cx.default_global::<Self>().showing = None;
        while let Some(Waiting { tooltip, target, tooltips, window }) = cx.global_mut::<Self>().waiting.pop_front() {
            let shows = window.update(cx, |_, window, cx| {
                target(window, cx).is_some() && tooltips.update(cx, |tooltips, cx| tooltips.present(tooltip, target, cx)).is_ok()
            });
            if shows.unwrap_or(false) {
                break;
            }
        }
    }
}

/// Where the shown tooltip points to, and in which window.
#[derive(Default)]
struct PointsAt(Option<(WindowId, Point<Pixels>)>);

impl gpui::Global for PointsAt {}

/// Whether a tooltip shows that points at what is at `bounds` in the window: that one's own tooltip doesn't show then
/// (`HelpTooltip.setMasterPopupOpenCondition`).
pub(crate) fn points_at(bounds: Bounds<Pixels>, window: &Window, cx: &App) -> bool {
    let shown = cx.try_global::<PointsAt>().and_then(|at| at.0);
    // The point may be on the right or bottom edge, or just outside: a pixel more, as `recalculateLocation` has it.
    shown.is_some_and(|(shown_in, at)| shown_in == window.window_handle().window_id() && bounds.dilate(px(1.)).contains(&at))
}

struct Shown {
    tooltip: GotItTooltip,
    target: GotItTarget,
    handles: Handles,
    /// Whether what it points at was there yet.
    visible: bool,
    /// What had the focus before it.
    before: Option<FocusHandle>,
    _timeout: Option<Task<()>>,
}

/// The Got It tooltips of a window, to be laid over all else in it.
pub struct GotItTooltips {
    shown: Option<Shown>,
    window: AnyWindowHandle,
    _keys: Subscription,
}

impl GotItTooltips {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (this, own) = (cx.weak_entity(), window.window_handle());
        let windows = &mut cx.default_global::<OfWindows>().0;
        windows.retain(|_, tooltips| tooltips.upgrade().is_some());
        windows.entry(own.window_id()).or_insert_with(|| this.clone());
        // `IdeEventQueue.addDispatcher`: before all else, and in every window. Behind a dialog, a tooltip leaves the keys to that,
        // where IntelliJ's takes the first Escape.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let is_own = window.window_handle() == own;
            if !is_own && crate::dialog::blocker_of(own, cx).is_some() {
                return;
            }
            let Some(run) = this.update(cx, |this, cx| this.key(&event.keystroke, is_own, window, cx)).ok().flatten() else { return };
            cx.stop_propagation();
            if is_own {
                run(window, cx);
            } else {
                own.update(cx, |_, window, cx| run(window, cx)).ok();
            }
        });
        cx.on_release(|this, cx| {
            if this.shown.is_some() {
                cx.default_global::<PointsAt>().0 = None;
                cx.defer(Queue::go_on);
            }
        })
        .detach();
        Self { shown: None, window: own, _keys: keys }
    }

    /// Shows a tooltip once `target` is there, after the ones shown before it in any window. One whose id is among this window's
    /// doesn't show again.
    /// What is to show in `window` shows in `tooltips` from now on: a window's content can change to another one with its own.
    pub fn show_in_window(tooltips: &gpui::Entity<Self>, window: &Window, cx: &mut App) {
        cx.default_global::<OfWindows>().0.insert(window.window_handle().window_id(), tooltips.downgrade());
    }

    pub fn show(&mut self, tooltip: GotItTooltip, target: GotItTarget, cx: &mut Context<Self>) {
        let (own, tooltips, window) = (cx.entity_id(), cx.weak_entity(), self.window);
        let is_showing = self.is_showing(&tooltip.id);
        let queue = cx.default_global::<Queue>();
        let waits = |waiting: &Waiting| waiting.tooltips.entity_id() == own && waiting.tooltip.id == tooltip.id;
        if is_showing || queue.waiting.iter().any(waits) {
            return;
        }
        if queue.showing.is_some() {
            queue.waiting.push_back(Waiting { tooltip, target, tooltips, window });
        } else {
            self.present(tooltip, target, cx);
        }
    }

    pub fn is_showing(&self, id: &str) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.tooltip.id == id)
    }

    /// Takes a tooltip away without the user having seen it (`Disposer.dispose`).
    pub fn hide(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let own = cx.entity_id();
        cx.default_global::<Queue>().waiting.retain(|waiting| waiting.tooltips.entity_id() != own || waiting.tooltip.id != id);
        if self.is_showing(id) {
            self.take(window, cx);
        }
    }

    fn present(&mut self, tooltip: GotItTooltip, target: GotItTarget, cx: &mut Context<Self>) {
        cx.default_global::<Queue>().showing = Some(cx.entity_id());
        let handles = Handles { button: cx.focus_handle(), secondary: cx.focus_handle() };
        self.shown = Some(Shown { tooltip, target, handles, visible: false, before: None, _timeout: None });
        cx.notify();
    }

    /// The tooltip shows for the first time: its time starts, and it takes the focus.
    fn became_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.shown else { return };
        if let Some(timeout) = shown.tooltip.timeout {
            shown._timeout = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(timeout).await;
                this.update_in(cx, |this, window, cx| this.close(window, cx)).ok();
            }));
        }
        if shown.tooltip.focus {
            shown.before = window.focused(cx);
            window.focus(&shown.handles.button, cx);
        }
    }

    /// Takes the shown one away, and shows the next whose target is there.
    fn take(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Shown> {
        let shown = self.take_alone(window, cx)?;
        // Until then none that is shown now comes before those that wait.
        cx.default_global::<Queue>().showing = Some(cx.entity_id());
        cx.defer(Queue::go_on);
        Some(shown)
    }

    /// Takes the shown one away. The next waits for another to be shown (`pendingRefresh`).
    fn take_alone(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Shown> {
        let shown = self.shown.take()?;
        cx.default_global::<Queue>().showing = None;
        cx.default_global::<PointsAt>().0 = None;
        let focused = [&shown.handles.button, &shown.handles.secondary].iter().any(|handle| handle.is_focused(window));
        if let Some(before) = shown.before.as_ref().filter(|_| focused) {
            window.focus(before, cx);
        }
        cx.notify();
        Some(shown)
    }

    /// The user has seen the shown one (`Balloon.hide(true)`).
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.take(window, cx) else { return };
        if let Some(seen) = shown.tooltip.on_seen {
            window.defer(cx, move |window, cx| seen(window, cx));
        }
    }

    /// Closes the shown one, from outside of an update.
    fn closing(cx: &Context<Self>) -> Action {
        let this = cx.weak_entity();
        Rc::new(move |window, cx| {
            this.update(cx, |this, cx| this.close(window, cx)).ok();
        })
    }

    /// What a key does while a tooltip shows: Escape closes it wherever it is typed. In it, Tab goes between the button and the action
    /// beside it, and Enter presses them (`pressOnEnter`).
    fn key(&self, key: &Keystroke, is_own_window: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<Action> {
        let shown = self.shown.as_ref().filter(|shown| shown.visible)?;
        let close = Self::closing(cx);
        let bound = cx.try_global::<ActionKeystrokes>().is_some();
        let closes =
            if bound { ActionKeystrokes::matches("CloseGotItTooltip", key, cx) } else { key.key == "escape" && !key.modifiers.modified() };
        if closes || is_own_window && !key.modifiers.modified() && shown.tooltip.close_keys.contains(&key.key.as_str()) {
            return Some(close);
        }
        let Handles { button, secondary } = &shown.handles;
        let on_button = button.is_focused(window);
        if !is_own_window || !on_button && !secondary.is_focused(window) {
            return None;
        }
        let modifiers = key.modifiers;
        match key.key.as_str() {
            "tab" if !modifiers.control && !modifiers.alt && !modifiers.platform => {
                let next = if on_button && shown.tooltip.secondary.is_some() { secondary } else { button }.clone();
                Some(Rc::new(move |window, cx| window.focus(&next, cx)))
            }
            "enter" if !modifiers.modified() => {
                if on_button {
                    Some(shown.tooltip.press_button(close))
                } else {
                    shown.tooltip.press_secondary(close)
                }
            }
            _ => None,
        }
    }
}

impl Render for GotItTooltips {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &mut self.shown else { return div().into_any_element() };
        let Some(target) = (shown.target)(window, cx) else {
            if shown.visible {
                // What it is about is gone, so it goes too, as one that was seen (`recalculateLocation`).
                cx.defer_in(window, |this, window, cx| this.close(window, cx));
            }
            return div().into_any_element();
        };
        if !shown.visible {
            shown.visible = true;
            cx.defer_in(window, Self::became_visible);
        }
        let (tooltip, handles) = (shown.tooltip.clone(), shown.handles.clone());
        let colors = Colors::new(tooltip.contrast, cx);
        let style = tooltip.style(&colors, cx.theme());
        let (content, size) = tooltip.content(&colors, &handles, Self::closing(cx), window, cx);
        cx.default_global::<PointsAt>().0 = Some((window.window_handle().window_id(), target));
        let target = target.map(f32::from);
        let placement = balloon::place(&style, size, (target.x, target.y), tooltip.position, balloon::Pane::of(window, cx));
        let this = cx.weak_entity();
        // `Balloon.hide(false)`: the user hasn't seen it.
        let close = move |window: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.take_alone(window, cx));
        let close = balloon::close_click(placement.component_bounds(&style), close);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_0()
            .child(balloon::render(&style, &placement, 1., content, window, cx))
            .child(close)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{AppContext as _, Entity, FontWeight, TestAppContext, VisualTestContext, point, size};

    use super::*;

    fn open(cx: &mut TestAppContext) -> (Entity<GotItTooltips>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (tooltips, cx) = cx.add_window_view(GotItTooltips::new);
        cx.simulate_resize(size(px(900.), px(700.)));
        (tooltips, cx)
    }

    fn at(x: f32, y: f32) -> GotItTarget {
        Rc::new(move |_, _| Some(point(px(x), px(y))))
    }

    type Log = Rc<RefCell<Vec<&'static str>>>;

    fn logs(log: &Log, what: &'static str) -> impl Fn(&mut Window, &mut App) + 'static {
        let log = log.clone();
        move |_, _| log.borrow_mut().push(what)
    }

    #[gpui::test]
    fn one_shows_at_a_time_until_it_was_seen(cx: &mut TestAppContext) {
        let (tooltips, mut cx) = open(cx);
        let cx = &mut cx;
        let log = Log::default();
        tooltips.update(cx, |tooltips, cx| {
            tooltips.show(GotItTooltip::new("first", "One").on_seen(logs(&log, "first")), at(400., 300.), cx);
            tooltips.show(GotItTooltip::new("first", "One"), at(400., 300.), cx);
            tooltips.show(GotItTooltip::new("gone", "Two").on_seen(logs(&log, "gone")), Rc::new(|_, _| None), cx);
            tooltips.show(GotItTooltip::new("last", "Three").on_seen(logs(&log, "last")), at(100., 100.), cx);
        });
        cx.run_until_parked_with_frame();
        let shown =
            |cx: &mut VisualTestContext| tooltips.read_with(cx, |tooltips, _| tooltips.shown.as_ref().map(|s| s.tooltip.id.clone()));
        assert_eq!(shown(cx).as_deref(), Some("first"));
        cx.simulate_keystrokes("a");
        assert_eq!(shown(cx).as_deref(), Some("first"));
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(cx).as_deref(), Some("last"), "the one that points at nothing is left out");
        tooltips.update_in(cx, |tooltips, window, cx| tooltips.hide("last", window, cx));
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), None);
        assert_eq!(*log.borrow(), ["first"], "one that was hidden wasn't seen");
    }

    #[gpui::test]
    fn windows_wait_for_each_other(cx: &mut TestAppContext) {
        let windows = [open(cx).0, open(cx).0, open(cx).0];
        let shown = |cx: &mut TestAppContext| -> Vec<Option<SharedString>> {
            let id = |tooltips: &Entity<GotItTooltips>| tooltips.read_with(cx, |it, _| it.shown.as_ref().map(|s| s.tooltip.id.clone()));
            windows.iter().map(id).collect()
        };
        for (tooltips, id) in windows.iter().zip(["first", "closed", "last"]) {
            tooltips.update(cx, |tooltips, cx| tooltips.show(GotItTooltip::new(id, "Some text"), at(400., 300.), cx));
        }
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), [Some("first".into()), None, None]);
        let handle = |index: usize, cx: &mut TestAppContext| windows[index].read_with(cx, |tooltips, _| tooltips.window);
        handle(1, cx).update(cx, |_, window, _| window.remove_window()).expect("the second window");
        let first = windows[0].clone();
        handle(0, cx).update(cx, |_, window, cx| first.update(cx, |it, cx| it.close(window, cx))).expect("the first window");
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), [None, None, Some("last".into())], "the one of the closed window is left out");
    }

    #[gpui::test]
    fn the_next_shows_when_a_window_closes(cx: &mut TestAppContext) {
        let ((first, first_window), (second, _)) = (open(cx), open(cx));
        first.update(cx, |tooltips, cx| tooltips.show(GotItTooltip::new("first", "One"), at(400., 300.), cx));
        second.update(cx, |tooltips, cx| tooltips.show(GotItTooltip::new("second", "Two"), at(400., 300.), cx));
        cx.run_until_parked_with_frame();
        assert!(!second.read_with(cx, |tooltips, _| tooltips.is_showing("second")));
        drop((first, first_window));
        cx.windows()[0].update(cx, |_, window, _| window.remove_window()).expect("the first window");
        cx.run_until_parked_with_frame();
        assert!(second.read_with(cx, |tooltips, _| tooltips.is_showing("second")));
    }

    /// `HelpTooltip.setMasterPopupOpenCondition`.
    #[gpui::test]
    fn what_it_points_at_shows_no_tooltip_of_its_own(cx: &mut TestAppContext) {
        struct Host(Entity<GotItTooltips>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let button = |id: &'static str, left: f32| {
                    let button = div().id(id).absolute().left(px(left)).top_0().size(px(40.));
                    crate::help_tooltip::HelpTooltip::new(id).wrap(button, id)
                };
                div().relative().size_full().child(button("pointed at", 0.)).child(button("another", 100.)).child(self.0.clone())
            }
        }
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (host, mut cx) = cx.add_window_view(|window, cx| Host(cx.new(|cx| GotItTooltips::new(window, cx))));
        let tooltips = host.read_with(&cx, |host, _| host.0.clone());
        tooltips.update(&mut cx, |tooltips, cx| tooltips.show(GotItTooltip::new("tip", "Some text"), at(20., 40.), cx));
        cx.run_until_parked_with_frame();
        let hover = |x: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(point(px(x), px(20.)), None, gpui::Modifiers::default());
            cx.advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.windows().len() - 1
        };
        assert_eq!((hover(20., &mut cx), hover(120., &mut cx)), (0, 1));
        tooltips.update_in(&mut cx, |tooltips, window, cx| tooltips.close(window, cx));
        cx.run_until_parked_with_frame();
        hover(300., &mut cx);
        assert_eq!(hover(20., &mut cx), 1);
    }

    /// `BalloonImpl.myHideOnCloseClick` hides it without having been seen, and the next waits (`pendingRefresh`).
    #[gpui::test]
    fn a_middle_or_shift_click_puts_it_off(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton};
        let (tooltips, mut cx) = open(cx);
        let cx = &mut cx;
        let log = Log::default();
        let show = |id: &'static str, cx: &mut VisualTestContext| {
            let tooltip = GotItTooltip::new(id, "Some text").on_seen(logs(&log, id));
            tooltips.update(cx, |tooltips, cx| tooltips.show(tooltip, at(400., 300.), cx));
            cx.run_until_parked_with_frame();
        };
        let shown =
            |cx: &mut VisualTestContext| tooltips.read_with(cx, |tooltips, _| tooltips.shown.as_ref().map(|s| s.tooltip.id.clone()));
        show("first", cx);
        show("second", cx);
        let inside = point(px(400.), px(330.));
        cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_down(point(px(20.), px(20.)), MouseButton::Middle, Modifiers::none());
        assert_eq!(shown(cx).as_deref(), Some("first"));
        cx.simulate_mouse_down(inside, MouseButton::Middle, Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), None);
        show("third", cx);
        assert_eq!(shown(cx).as_deref(), Some("third"));
        cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::shift());
        cx.run_until_parked_with_frame();
        assert_eq!((shown(cx), log.borrow().len()), (None, 0));
    }

    #[gpui::test]
    fn the_buttons_close_it(cx: &mut TestAppContext) {
        let (tooltips, mut cx) = open(cx);
        let cx = &mut cx;
        let log = Log::default();
        let tooltip = || {
            GotItTooltip::new("a", "Text")
                .link("More", logs(&log, "link"))
                .on_button(logs(&log, "button"))
                .secondary_button("Skip", logs(&log, "skip"))
                .on_seen(logs(&log, "seen"))
        };
        tooltips.update(cx, |tooltips, cx| tooltips.show(tooltip(), at(400., 300.), cx));
        cx.run_until_parked_with_frame();
        // The balloon starts 23 before the target, its pointer is 8 high, its insets are 5 and 8 and its content's 7 and 8.
        let (left, top) = (400. - 23. + 8. + 8., 300. + 8. + 5. + 7.);
        let line = cx.update(|_, cx| {
            let theme = cx.theme();
            FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32
        });
        let link_y = top + line + (line * LINE_SPACING).trunc() + 4.;
        let button_y = link_y + line + 12.;
        let press = |cx: &mut VisualTestContext, x: f32, y: f32| cx.simulate_click(point(px(x), px(y)), Default::default());
        press(cx, left + 3., link_y + 3.);
        assert_eq!(*log.borrow(), ["link"], "the link leaves it open");
        press(cx, left + 100., button_y + 24.);
        assert_eq!(*log.borrow(), ["link"]);
        press(cx, left + 72. + 16. + 5., button_y + 14.);
        assert_eq!(log.borrow()[1..], ["skip", "seen"]);
        tooltips.update(cx, |tooltips, cx| tooltips.show(tooltip(), at(400., 300.), cx));
        cx.run_until_parked_with_frame();
        press(cx, left + 2., button_y + 2.);
        assert_eq!(log.borrow()[3..], ["button", "seen"]);
        assert!(!tooltips.read_with(cx, |tooltips, _| tooltips.is_showing("a")));
    }

    #[gpui::test]
    fn a_focused_one_is_used_with_the_keyboard(cx: &mut TestAppContext) {
        let (tooltips, mut cx) = open(cx);
        let cx = &mut cx;
        let log = Log::default();
        let before = cx.update(|window, cx| {
            let before = cx.focus_handle();
            window.focus(&before, cx);
            before
        });
        let tooltip = GotItTooltip::new("a", "Text").secondary_button("Skip", logs(&log, "skip")).on_button(logs(&log, "button")).focused();
        for (keys, pressed) in [("enter", "button"), ("tab enter", "skip"), ("tab shift-tab enter", "button"), ("space", "button")] {
            tooltips.update(cx, |tooltips, cx| tooltips.show(tooltip.clone(), at(400., 300.), cx));
            cx.run_until_parked_with_frame();
            cx.simulate_keystrokes(keys);
            if keys == "space" {
                cx.simulate_event(gpui::KeyUpEvent { keystroke: Keystroke::parse(keys).expect("a key") });
            }
            assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), [pressed], "{keys}");
            assert!(cx.update(|window, _| before.is_focused(window)), "the focus goes back after {keys}");
        }
    }

    #[gpui::test]
    fn one_with_a_timeout_goes_by_itself(cx: &mut TestAppContext) {
        let (tooltips, mut cx) = open(cx);
        let cx = &mut cx;
        let there = Rc::new(std::cell::Cell::new(false));
        let target: GotItTarget = {
            let there = there.clone();
            Rc::new(move |_, _| there.get().then(|| point(px(400.), px(300.))))
        };
        tooltips.update(cx, |tooltips, cx| tooltips.show(GotItTooltip::new("a", "Text").timeout(DEFAULT_TIMEOUT), target, cx));
        cx.run_until_parked_with_frame();
        cx.advance_clock(DEFAULT_TIMEOUT * 2);
        cx.run_until_parked_with_frame();
        assert!(tooltips.read_with(cx, |tooltips, _| tooltips.is_showing("a")), "its time starts when it shows");
        there.set(true);
        tooltips.update(cx, |_, cx| cx.notify());
        cx.run_until_parked_with_frame();
        cx.advance_clock(DEFAULT_TIMEOUT);
        cx.run_until_parked_with_frame();
        assert!(!tooltips.read_with(cx, |tooltips, _| tooltips.is_showing("a")));
    }

    #[gpui::test]
    fn one_goes_with_what_it_points_at(cx: &mut TestAppContext) {
        let (tooltips, mut cx) = open(cx);
        let cx = &mut cx;
        let there = Rc::new(std::cell::Cell::new(true));
        let target: GotItTarget = {
            let there = there.clone();
            Rc::new(move |_, _| there.get().then(|| point(px(400.), px(300.))))
        };
        tooltips.update(cx, |tooltips, cx| tooltips.show(GotItTooltip::new("a", "Text"), target, cx));
        cx.run_until_parked_with_frame();
        assert!(tooltips.read_with(cx, |tooltips, _| tooltips.is_showing("a")));
        there.set(false);
        tooltips.update(cx, |_, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert!(!tooltips.read_with(cx, |tooltips, _| tooltips.is_showing("a")));
    }

    #[gpui::test]
    fn texts_have_boxes_icons_and_links(cx: &mut TestAppContext) {
        let (_, mut cx) = open(cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            let keys = |id: &str| (id == "GotoAction").then(|| vec!["Ctrl".into(), "A".into()]);
            cx.set_global(ActionTextKeys(Rc::new(keys)));
            let colors = Colors::new(false, cx);
            let text = GotItText::new("Press ").shortcut("GotoAction").text(" or <b>use</b> <code>a &lt; b</code>, ");
            let text = text.link("see", |_, _| {}).text(" ").browser_link("more", "https://example.com");
            let parts = Description::parts(&text, &colors, cx);
            let read: Vec<(&str, Option<usize>)> = parts.iter().map(|part| (&*part.run.text, part.link)).collect();
            let expected: [(&str, Option<usize>); 11] = [
                ("Press \u{A0}", None),
                ("Ctrl\u{A0}\u{A0}\u{A0}A", None),
                ("\u{A0} or ", None),
                ("use", None),
                (" \u{A0}", None),
                ("a\u{A0}<\u{A0}b", None),
                ("\u{A0}, ", None),
                ("see", Some(0)),
                (" ", None),
                ("more", Some(1)),
                (ICON, Some(1)),
            ];
            assert_eq!(read, expected);
            let last = "Ctrl\u{A0}\u{A0}\u{A0}".len();
            assert!(parts[1].look == Look::Keys(vec![0..4, last..last + 1]) && parts[1].run.font.weight == FontWeight::BOLD);
            assert!(parts[5].look == Look::Code && parts[3].run.font.weight == FontWeight::BOLD);
            assert_eq!(action_keys("Unknown", cx), ["Unknown"]);

            // A long text gets wider than a short one that breaks too, but not beside a set width.
            let words = "word ".repeat(60);
            let width = |max: f32, extends| Description::new(&words.as_str().into(), max, extends, &colors, window, cx).width;
            assert!(width(MAX_WIDTH, true) > MAX_WIDTH && width(MAX_WIDTH, true) <= EXTENDED_MAX_WIDTH + 1.);
            assert!(width(MAX_WIDTH, false) <= MAX_WIDTH + 1.);
        });
    }
}
