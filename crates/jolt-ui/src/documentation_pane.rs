// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationEditorPane.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationHtmlUtil.kt
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationManager.java (decorate)
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationPanePreferredWidthProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationScrollPane.java
// - platform/lang-impl/src/com/intellij/lang/documentation/QuickDocHighlightingHelper.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/DocumentationPopupUI.kt
// - platform/lsp-impl/src/impl/features/documentation/LspDocumentationData.kt (toHtml)
// - platform/markdown-utils/src/com/intellij/markdown/utils/doc/DocMarkdownToHtmlConverter.kt
// - platform/platform-impl/src/com/intellij/ide/ui/html/LafCssProvider.kt
// - platform/platform-impl/src/com/intellij/ui/components/impl/JBHtmlPaneStyleSheetRulesProvider.kt
// - platform/util/ui/src/com/intellij/util/ui/UIUtil.java (getCssFontDeclaration)
// - platform/util/ui/src/com/intellij/util/ui/html/utils.kt (paintControlBackgroundAndBorder)

//! Documentation as IntelliJ's quick documentation popup shows it: a definition in code, a line, and
//! a description in Markdown or plain text.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, Entity, Font, FontStyle, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled, Window, bounds, div, point, px, size,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::html::{self, HtmlStyle};
use crate::list_popup::{ListEntry, ListItem};
use crate::popup_menu::{ActionShortcuts, ActionTexts};
use crate::scrollbar::{self, Scrollbar};
use crate::text_metrics::{java_string_width, java_text_width};
use crate::unported::Unported as _;
use crate::wrapped_text::{self, ICON, Line, Run};
use crate::{ActionButton, ActiveTheme, color_util};

/// What to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Documentation {
    /// Where the symbol is defined, shown small above the definition. IntelliJ has no such line.
    pub path: Option<String>,
    /// Code shown above the description, and its language as the server names it.
    pub definition: Option<String>,
    pub language: Option<String>,
    pub description: String,
    /// Whether the description is Markdown rather than plain text.
    pub markdown: bool,
}

impl Documentation {
    pub fn is_empty(&self) -> bool {
        self.definition.is_none() && self.description.trim().is_empty()
    }
}

/// The look of a part of some code, by its bytes.
pub struct CodeSpan {
    pub range: Range<usize>,
    pub color: Option<Hsla>,
    pub bold: bool,
    pub italic: bool,
}

/// Colors code in a language, as a text names it, in the order of the text.
pub type Highlighter<'a> = &'a dyn Fn(Option<&str>, &str) -> Vec<CodeSpan>;

/// `DocumentationHtmlUtil.docPopupMinWidth`, `docPopupMaxWidth` and `docPopupMaxHeight`.
const MIN_WIDTH: f32 = 300.;
const MAX_WIDTH: f32 = 900.;
const MAX_HEIGHT: f32 = 500.;
/// `docPopupPreferredMinWidth` and `docPopupPreferredMaxWidth`: the widths for texts of up to 200 and
/// from 1000 characters (`DocumentationEditorPane.getPreferredContentWidth`).
const PREFERRED_WIDTHS: (f32, f32) = (300., 500.);
const TEXT_LENGTHS: (f32, f32) = (200., 1000.);
/// `DocumentationPanePreferredWidthProvider.MIN_CELL_WIDTH`.
const MIN_CELL_WIDTH: f32 = 75.;

/// A length of the style sheets in pixels. Swing takes a `px` for 1.3 pixels, and lays out whole ones.
const fn css(length: i32) -> f32 {
    (length * 13 / 10) as f32
}

/// `contentOuterPadding`, `spaceBeforeParagraph` and `spaceAfterParagraph`, `contentInnerPadding`.
const OUTER: i32 = 14;
const SPACE: i32 = 4;
const INNER: i32 = 2;
/// The pane's top border (`DocumentationUI.updateSwitcherVisibility`), and the space under the text
/// where there is no location label (`DocumentationScrollPane.getPreferredSize`).
const VERTICAL_BORDER: f32 = (OUTER - SPACE) as f32;
/// `line-height` of paragraphs and code blocks.
const PARAGRAPH_LINE_HEIGHT: f32 = 1.25;
const CODE_LINE_HEIGHT: f32 = 1.2;
/// The margins of a plain HTML pane (`defaultOverridesCss`): above a paragraph, and around headings and lists.
const PLAIN_PARAGRAPH: i32 = 15;
const PLAIN_MARGIN: i32 = 10;
/// Its lists' left margins: with bullets at any depth (`getCssFontDeclaration`), and with numbers.
const PLAIN_BULLETS: i32 = 15;
const PLAIN_NUMBERS: i32 = 22;
/// Its headings' font sizes: Swing's `x-large` to `xx-small`.
const PLAIN_HEADINGS: [f32; 6] = [24., 18., 14., 12., 10., 8.];
/// Around code of its own (`pre`).
const PLAIN_CODE: i32 = 5;
/// `div.code-block`'s padding.
const BLOCK_PADDING: (i32, i32) = (13, 10);
/// `documentation.component.highlighting.saturation.for.rendered.docs`.
const CODE_SATURATION: f32 = 0.65;
/// `AllIcons.Ide.External_link_arrow`.
const LINK_ICON: &str = "expui/ide/externalLink.svg";
const LINK_ICON_SIZE: f32 = 16.;
/// Where a list's marker is: its size, the space right of it, and its top above the baseline.
const MARKER: f32 = 4.;
const MARKER_GAP: f32 = 5.;
const MARKER_ASCENT: f32 = 7.;
/// `ActionToolbar`'s 26x24 button in the corner, and the space at its right and under it: `corner`'s
/// border (`settingsButtonPadding` - 5, `contentOuterPadding` - 3) and `scrollPaneWithCorner`'s 2.
const MORE_BUTTON: (f32, f32) = (26., 24.);
const MORE_BUTTON_MARGIN: (f32, f32) = (4. + 2., 11. + 2.);
/// The space between the button and the scroll bar over it (`CornerAwareScrollPaneLayout`).
const BAR_GAP: f32 = 3.;

#[derive(Clone, Debug, Default, PartialEq)]
struct Span {
    text: String,
    bold: bool,
    italic: bool,
    strikethrough: bool,
    /// Inline code, in its box.
    code: bool,
    color: Option<Hsla>,
    link: Option<SharedString>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TextKind {
    Paragraph,
    /// A paragraph in a list or a table cell, with no space around it.
    Plain,
    /// Text that is in no paragraph.
    Loose,
    Heading(u8),
}

#[derive(Debug, PartialEq)]
enum Block {
    /// The line above the definition.
    Path(Vec<Span>),
    /// The code above the description.
    Definition(Vec<Span>),
    Text(TextKind, Vec<Span>),
    Code(Vec<Span>),
    List {
        first: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Quote(Vec<Block>),
    Rule,
    /// Rows of cells; the first is the header.
    Table(Vec<Vec<Block>>),
}

struct MarkdownReader<'a> {
    events: std::iter::Peekable<Parser<'a>>,
    highlighter: Highlighter<'a>,
    /// The language of code that doesn't name one.
    language: Option<&'a str>,
}

impl MarkdownReader<'_> {
    /// The blocks up to the end of the one they are in.
    fn blocks(&mut self, plain: bool) -> Vec<Block> {
        let text = if plain { TextKind::Plain } else { TextKind::Paragraph };
        let mut blocks = Vec::new();
        while let Some(event) = self.events.peek() {
            let Event::Start(tag) = event else {
                match event {
                    Event::End(_) => {
                        self.events.next();
                        break;
                    }
                    Event::Rule => {
                        self.events.next();
                        blocks.push(Block::Rule);
                    }
                    Event::Html(_) => drop(self.events.next()),
                    // A tight list's items have their text without a paragraph.
                    _ => blocks.push(Block::Text(text, self.spans())),
                }
                continue;
            };
            if is_inline(tag) {
                blocks.push(Block::Text(text, self.spans()));
                continue;
            }
            match self.events.next() {
                Some(Event::Start(Tag::Paragraph)) => {
                    blocks.push(Block::Text(text, self.spans()));
                    self.events.next();
                }
                Some(Event::Start(Tag::Heading { level, .. })) => {
                    blocks.push(Block::Text(TextKind::Heading(level as u8), self.spans()));
                    self.events.next();
                }
                Some(Event::Start(Tag::CodeBlock(kind))) => blocks.push(self.code_block(kind)),
                Some(Event::Start(Tag::List(first))) => {
                    let mut items = Vec::new();
                    while let Some(Event::Start(Tag::Item)) = self.events.next() {
                        items.push(self.blocks(true));
                    }
                    blocks.push(Block::List { first, items });
                }
                Some(Event::Start(Tag::BlockQuote(_))) => blocks.push(Block::Quote(self.blocks(plain))),
                Some(Event::Start(Tag::Table(_))) => blocks.push(self.table()),
                // HTML blocks and the like: what they hold.
                _ => blocks.extend(self.blocks(plain)),
            }
        }
        blocks.retain(|block| !matches!(block, Block::Text(_, spans) if spans.is_empty()));
        blocks
    }

    fn code_block(&mut self, kind: CodeBlockKind) -> Block {
        let mut code = String::new();
        while let Some(Event::Text(text)) = self.events.next() {
            code.push_str(&text);
        }
        let info = match &kind {
            CodeBlockKind::Fenced(info) => info.split([' ', ',']).next().filter(|name| !name.is_empty()),
            CodeBlockKind::Indented => None,
        };
        let spans = code_spans(code.trim_end().trim_start_matches('\n'), info.or(self.language), self.highlighter);
        let faded = |span: Span| Span {
            color: span.color.map(|color| color_util::tune_saturation_especially_grey(color, CODE_SATURATION)),
            ..span
        };
        Block::Code(spans.into_iter().map(faded).collect())
    }

    fn table(&mut self) -> Block {
        let mut rows: Vec<Vec<Block>> = Vec::new();
        while let Some(event) = self.events.next().filter(|event| *event != Event::End(TagEnd::Table)) {
            match event {
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::Start(Tag::TableCell) => {
                    let header = rows.len() == 1;
                    let mut spans = self.spans();
                    spans.iter_mut().for_each(|span| span.bold |= header);
                    let kind = if header { TextKind::Paragraph } else { TextKind::Plain };
                    rows.last_mut().into_iter().for_each(|row| row.push(Block::Text(kind, std::mem::take(&mut spans))));
                }
                _ => {}
            }
        }
        Block::Table(rows)
    }

    fn spans(&mut self) -> Vec<Span> {
        read_spans(&mut self.events)
    }
}

fn is_inline(tag: &Tag) -> bool {
    matches!(tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. })
}

/// The text up to the end of the block it is in, or the start of another.
fn read_spans<'a>(events: &mut std::iter::Peekable<impl Iterator<Item = Event<'a>>>) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let (mut bold, mut italic, mut strikethrough) = (0, 0, 0);
    let mut link: Option<SharedString> = None;
    // Whether this is in the text for a picture that the text itself holds, such as the icons in the documentation of HTML and
    // CSS, which says nothing.
    let mut icon = false;
    while let Some(event) = events.next_if(|event| match event {
        Event::Start(tag) => is_inline(tag),
        Event::End(tag) => matches!(tag, TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image),
        Event::Rule | Event::Html(_) => false,
        _ => true,
    }) {
        let (text, code) = match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                icon = dest_url.starts_with("data:");
                continue;
            }
            Event::End(TagEnd::Image) => {
                icon = false;
                continue;
            }
            _ if icon => continue,
            // What was between an icon and the text.
            Event::Text(text) if spans.is_empty() && text.trim().is_empty() => continue,
            Event::Text(text) => (text.to_string(), false),
            Event::Code(text) => (text.to_string(), true),
            Event::SoftBreak => (" ".into(), false),
            Event::HardBreak => ("\n".into(), false),
            Event::InlineHtml(tag) if tag.starts_with("<br") => ("\n".into(), false),
            Event::TaskListMarker(done) => (if done { "\u{2611} " } else { "\u{2610} " }.into(), false),
            Event::Start(Tag::Strong) => {
                bold += 1;
                continue;
            }
            Event::End(TagEnd::Strong) => {
                bold -= 1;
                continue;
            }
            Event::Start(Tag::Emphasis) => {
                italic += 1;
                continue;
            }
            Event::End(TagEnd::Emphasis) => {
                italic -= 1;
                continue;
            }
            Event::Start(Tag::Strikethrough) => {
                strikethrough += 1;
                continue;
            }
            Event::End(TagEnd::Strikethrough) => {
                strikethrough -= 1;
                continue;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = Some(dest_url.to_string().into());
                continue;
            }
            Event::End(TagEnd::Link) => {
                // `addExternalLinkIcons`.
                let link = link.take();
                if link.as_ref().is_some_and(|link| link.starts_with("http")) {
                    spans.push(Span { text: ICON.into(), link, ..Span::default() });
                }
                continue;
            }
            _ => continue,
        };
        let span =
            Span { text, bold: bold > 0, italic: italic > 0, strikethrough: strikethrough > 0, code, color: None, link: link.clone() };
        match spans.last_mut().filter(|last| !last.code && last.text != ICON) {
            Some(last) if (Span { text: span.text.clone(), ..last.clone() }) == span => last.text.push_str(&span.text),
            _ => spans.push(span),
        }
    }
    spans
}

fn code_spans(code: &str, language: Option<&str>, highlighter: Highlighter) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut done = 0;
    let plain = |range: Range<usize>| Span { text: code[range].into(), ..Span::default() };
    for span in highlighter(language, code) {
        let range = span.range.start.max(done)..span.range.end.min(code.len());
        if range.is_empty() || !code.is_char_boundary(range.start) || !code.is_char_boundary(range.end) {
            continue;
        }
        if range.start > done {
            spans.push(plain(done..range.start));
        }
        done = range.end;
        spans.push(Span { color: span.color, bold: span.bold, italic: span.italic, ..plain(range) });
    }
    if done < code.len() {
        spans.push(plain(done..code.len()));
    }
    spans
}

/// `LspDocumentationData.toHtml`, with `decorate`'s line after the definition.
fn read(documentation: &Documentation, highlighter: Highlighter) -> Vec<Block> {
    let language = documentation.language.as_deref();
    let mut blocks = Vec::new();
    if let Some(path) = &documentation.path {
        blocks.push(Block::Path(vec![Span { text: path.clone(), ..Span::default() }]));
    }
    if let Some(definition) = &documentation.definition {
        blocks.push(Block::Definition(code_spans(definition, language, highlighter)));
    }
    let mut description = if documentation.markdown {
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        let events = Parser::new_ext(&documentation.description, options).peekable();
        MarkdownReader { events, highlighter, language }.blocks(false)
    } else {
        // HTML takes a line break for a space.
        let text = documentation.description.split_whitespace().collect::<Vec<_>>().join(" ");
        let paragraph = Block::Text(TextKind::Paragraph, vec![Span { text, ..Span::default() }]);
        Vec::from_iter((!documentation.description.trim().is_empty()).then_some(paragraph))
    };
    if description.first() == Some(&Block::Rule) {
        description.remove(0);
    }
    if !blocks.is_empty() && !description.is_empty() {
        blocks.push(Block::Rule);
    }
    blocks.extend(description);
    blocks
}

struct Style {
    /// Whether the text looks as in a plain HTML pane rather than as documentation.
    plain: bool,
    font: Font,
    bold: Font,
    code_font: Font,
    size: Pixels,
    code_size: Pixels,
    text: Hsla,
    link: Hsla,
    code_text: Hsla,
    code_background: Hsla,
    block_background: Hsla,
    block_border: Hsla,
    /// A box's corner: `border-radius` is a corner's whole width.
    radius: f32,
    separator: Hsla,
    grayed: Hsla,
}

impl Style {
    fn new(background: Hsla, cx: &App) -> Self {
        let theme = cx.theme();
        let dark = theme.is_dark();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let fade = |color, opacity: &str, default| color_util::mix_percent(background, color, theme.int(opacity, default));
        // `getMonospaceFontSizeCorrection(true)`.
        let correction = if cfg!(target_os = "windows") { 0.9 } else { 0.96 };
        Self {
            plain: false,
            bold: font.clone().bold(),
            font,
            code_font: crate::theme::editor_font(&theme.editor_font_family, false),
            size,
            code_size: px((f32::from(size) * correction).floor()),
            text: theme.color_or("EditorPane.foreground", if dark { 0xBFBFBF } else { 0x000000 }),
            link: theme.color_or("Link.activeForeground", 0x548AF7),
            code_text: crate::hsla(theme.popup_scheme().default_foreground()),
            code_background: fade(theme.color_or("Code.Inline.backgroundColor", 0x5A5D6B), "Code.Inline.backgroundOpacity", 10),
            block_background: fade(
                theme.color_opt("Code.Block.backgroundColor").unwrap_or_else(|| crate::hsla(theme.popup_scheme().default_background())),
                "Code.Block.backgroundOpacity",
                100,
            ),
            block_border: theme.color_or("Code.Block.borderColor", 0xEBECF0),
            radius: 1.3 * theme.int("Code.Block.borderRadius", 10) as f32 / 2.,
            separator: theme.color_or("ToolTip.separatorColor", if dark { 0x545658 } else { 0xD1D1D1 }),
            grayed: theme
                .color_chain(&["ToolTip.grayedForeground", if dark { "ColorPalette.Gray8" } else { "ColorPalette.Gray7" }], 0x909090),
        }
    }
}

enum Paint {
    Text { text: SharedString, font: Font, color: Hsla, size: Pixels, baseline: i32, strikethrough: bool, link: Option<SharedString> },
    Icon { link: Option<SharedString> },
    Box { background: Option<Hsla>, border: Option<Hsla>, radius: f32 },
}

impl Paint {
    fn render(&self, index: usize, area: &Bounds<f32>, open: &OpenLink, window: &Window, cx: &App) -> gpui::AnyElement {
        let place = |element: gpui::Div| {
            element.absolute().left(px(area.left())).top(px(area.top())).w(px(area.size.width)).h(px(area.size.height))
        };
        let group = |index: usize| SharedString::from(format!("link-{index}"));
        let linked = |element: gpui::Div, link: &Option<SharedString>| match link.clone().zip(Some(open.clone())) {
            None => element.into_any_element(),
            Some((link, open)) => element
                .id(("link", index))
                .group(group(index))
                .cursor_pointer()
                .on_click(move |_, window, cx| open(&link, window, cx))
                .into_any_element(),
        };
        match self {
            Paint::Box { background, border, radius } => place(div())
                .rounded(px(*radius))
                .when_some(*background, |element, color| element.bg(color))
                .when_some(*border, |element, color| element.border_1().border_color(color))
                .into_any_element(),
            Paint::Icon { link } => linked(place(div()).child(crate::icon::icon(LINK_ICON).size(px(LINK_ICON_SIZE))), link),
            Paint::Text { text, font, color, size, baseline, strikethrough, link } => {
                let text = wrapped_text::text_at(text.clone(), font.clone(), *color, *size, area.left(), *baseline, cx);
                // `DocumentationWindowMoveListener`: a drag from the text doesn't move the window.
                let text = text.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
                let line = link.as_ref().map(|_| wrapped_text::underline_at(font, *color, *size, area.size.width, window, cx));
                linked(text.when(*strikethrough, |text| text.line_through()).children(line.map(|line| line(group(index)))), link)
            }
        }
    }
}

/// The text of a block as the wrapping takes it.
struct Text {
    runs: Vec<Run>,
    line_height: Option<f32>,
    size: Pixels,
}

struct Layout<'a> {
    style: &'a Style,
    window: &'a Window,
    cx: &'a App,
    /// Whether the document has characters beyond Latin-1.
    wide: bool,
    paints: Vec<(Bounds<f32>, Paint)>,
}

fn is_wide(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Path(spans) | Block::Definition(spans) | Block::Text(_, spans) | Block::Code(spans) => {
            spans.iter().any(|span| wrapped_text::is_wide(&span.text))
        }
        Block::List { items, .. } => items.iter().any(|item| is_wide(item)),
        Block::Quote(blocks) => is_wide(blocks),
        Block::Table(rows) => rows.iter().any(|row| is_wide(row)),
        Block::Rule => false,
    })
}

impl Layout<'_> {
    fn text<'b>(&self, block: &'b Block) -> Option<(Text, &'b [Span])> {
        let style = self.style;
        let (spans, is_code) = match block {
            Block::Definition(spans) | Block::Code(spans) => (spans.as_slice(), true),
            Block::Path(spans) | Block::Text(_, spans) => (spans.as_slice(), false),
            _ => return None,
        };
        let (size, line_height, heading) = match block {
            Block::Text(TextKind::Heading(level), _) => {
                let level = usize::from(*level).clamp(1, 6) - 1;
                let documentation = style.size + px([8., 6., 4., 3., 2., 1.][level]);
                (if style.plain { px(PLAIN_HEADINGS[level]) } else { documentation }, None, true)
            }
            Block::Text(..) if style.plain => (style.size, None, false),
            Block::Text(TextKind::Loose, _) => (style.size, None, false),
            Block::Text(..) => (style.size, Some(PARAGRAPH_LINE_HEIGHT), false),
            Block::Code(_) if style.plain => (style.code_size, None, false),
            Block::Code(_) => (style.size, Some(CODE_LINE_HEIGHT), false),
            Block::Path(_) => (crate::fonts::small_font_size(style.size), None, false),
            _ => (style.size, None, false),
        };
        let runs = spans.iter().map(|span| {
            let mut font = match span.code || is_code {
                true => style.code_font.clone(),
                false => style.font.clone(),
            };
            if span.bold || heading {
                font.weight = style.bold.weight;
            }
            if span.italic {
                font.style = FontStyle::Italic;
            }
            let default = match (&span.link, block) {
                (Some(_), _) => style.link,
                (None, Block::Code(_)) => style.code_text,
                (None, Block::Path(_)) => style.grayed,
                (None, _) if span.code => style.code_text,
                _ => style.text,
            };
            Run {
                size: span.code.then_some(style.code_size),
                // `padding: 1px 4px; margin: 1px 0`.
                padding: if span.code && !style.plain { (css(4), css(1) + css(1)) } else { (0., 0.) },
                icon: (span.text == ICON).then_some(LINK_ICON_SIZE),
                wide: self.wide,
                ..Run::new(wrapped_text::soft_breaks(&span.text), font, span.color.unwrap_or(default))
            }
        });
        Some((Text { runs: runs.collect(), line_height, size }, spans))
    }

    fn lines(&self, text: &Text, width: f32) -> Vec<Line> {
        wrapped_text::layout_spaced(&text.runs, width, text.size, true, text.line_height, self.window, self.cx)
    }

    /// Lays out a block's text with its left top at `x`, `y`, and returns its bottom.
    fn place_text(&mut self, block: &Block, x: f32, y: f32, width: f32) -> f32 {
        let Some((text, spans)) = self.text(block) else { return y };
        let lines = self.lines(&text, width);
        for line in &lines {
            let baseline = y + line.top + line.ascent;
            for piece in line.pieces.iter().filter(|piece| piece.text != "\t") {
                let (run, span) = (&text.runs[piece.run], &spans[piece.run]);
                let size = run.size.unwrap_or(text.size);
                let metrics = crate::FontMetrics::new(&piece.font.family, size, piece.font.weight, self.cx);
                let left = x + piece.x;
                let top = baseline - metrics.ascent as f32;
                let area = bounds(point(left, top), gpui::size(piece.width, metrics.height as f32));
                if run.icon.is_some() {
                    let area = bounds(area.origin, size_of(LINK_ICON_SIZE));
                    self.paints.push((area, Paint::Icon { link: span.link.clone() }));
                    continue;
                }
                if span.code && !self.style.plain {
                    let padded = bounds(point(left, top - css(1)), gpui::size(piece.width, area.size.height + 2. * css(1)));
                    let (background, radius) = (Some(self.style.code_background), self.style.radius);
                    self.paints.push((padded, Paint::Box { background, border: None, radius }));
                }
                let text = Paint::Text {
                    text: piece.text.clone(),
                    font: piece.font.clone(),
                    color: piece.color,
                    size,
                    baseline: baseline as i32,
                    strikethrough: span.strikethrough,
                    link: span.link.clone(),
                };
                self.paints.push((bounds(point(left + run.padding.0, top), area.size), text));
            }
        }
        y + wrapped_text::height(&lines)
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Hsla) {
        let area = bounds(point(x, y), size(width, height));
        self.paints.push((area, Paint::Box { background: Some(color), border: None, radius: 0. }));
    }

    /// Lays out blocks from `y` on, and returns their bottom. `depth` is how many lists with bullets
    /// they are in.
    fn place(&mut self, blocks: &[Block], x: f32, mut y: f32, width: f32, depth: usize) -> f32 {
        for block in blocks {
            y = match block {
                // The definition's own space is under it.
                Block::Path(_) => self.place_text(block, x, y + css(SPACE), width),
                Block::Definition(_) => self.place_text(block, x, y + css(SPACE), width) + css(SPACE),
                Block::Text(TextKind::Plain | TextKind::Loose, _) => self.place_text(block, x, y, width),
                Block::Text(TextKind::Paragraph, _) if self.style.plain => {
                    // `textPaneContent` leaves out the space above the first one.
                    let above = if y == 0. { 0. } else { css(PLAIN_PARAGRAPH) };
                    self.place_text(block, x, y + above, width)
                }
                Block::Text(TextKind::Heading(_), _) if self.style.plain => {
                    self.place_text(block, x, y + css(PLAIN_MARGIN), width) + css(PLAIN_MARGIN)
                }
                Block::Text(TextKind::Paragraph, _) => self.place_text(block, x, y + css(SPACE), width) + css(SPACE),
                Block::Text(TextKind::Heading(_), _) => self.place_text(block, x, y + css(4) + css(SPACE), width) + css(SPACE),
                Block::Code(_) if self.style.plain => self.place_text(block, x, y + css(PLAIN_CODE), width) + css(PLAIN_CODE),
                Block::Code(_) => {
                    let index = self.paints.len();
                    let top = y + css(SPACE);
                    let (left, above) = (css(BLOCK_PADDING.0), css(BLOCK_PADDING.1));
                    let bottom = self.place_text(block, x + left, top + above, width - 2. * left) + above;
                    let (background, border) = (Some(self.style.block_background), Some(self.style.block_border));
                    // The border's middle has the radius.
                    let paint = Paint::Box { background, border, radius: self.style.radius + 0.5 };
                    self.paints.insert(index, (bounds(point(x, top), size(width, bottom - top)), paint));
                    bottom + css(SPACE)
                }
                // The space above it is a number without a unit in the style sheet.
                Block::Rule => {
                    self.rule(x, y, width);
                    y + SPACE as f32 + 2. * css(1) + css(SPACE)
                }
                Block::Quote(blocks) => {
                    let (index, top) = (self.paints.len(), y + css(SPACE));
                    let left = css(2) + css(10);
                    let bottom = self.place(blocks, x + left, top, width - left, depth);
                    self.rect(x, top, css(2), above_margin(bottom + css(SPACE)) - top, self.style.grayed);
                    self.paints[index..].rotate_right(1);
                    bottom + css(SPACE)
                }
                Block::List { first, items } => {
                    let plain = self.style.plain;
                    let (bullets, numbers) = if plain { (PLAIN_BULLETS, PLAIN_NUMBERS) } else { (10, 20) };
                    let margin = css(if plain { PLAIN_MARGIN } else { SPACE });
                    // `li`'s padding.
                    let (above, below) = if plain { (0., 0.) } else { (css(4), css(2)) };
                    let indent = css(if first.is_some() { numbers } else { bullets });
                    let depth = if first.is_some() { depth } else { depth + 1 };
                    y += margin;
                    for (index, item) in items.iter().enumerate() {
                        let paints = self.paints.len();
                        y += above;
                        let bottom = self.place(item, x + indent, y, width - indent, depth).max(y);
                        let baseline = self.paints[paints..].iter().find_map(|(_, paint)| match paint {
                            Paint::Text { baseline, .. } => Some(*baseline),
                            _ => None,
                        });
                        if let Some(baseline) = baseline {
                            self.marker(x + indent, baseline, first.map(|first| first + index as u64), depth);
                        }
                        y = bottom + below;
                    }
                    y + margin
                }
                Block::Table(rows) => self.table(rows, x, y, width),
            };
        }
        y
    }

    fn rule(&mut self, x: f32, y: f32, width: f32) {
        let bottom = above_margin(y + SPACE as f32 + 2. * css(1) + css(SPACE));
        self.rect(x, bottom - css(1), width, css(1), self.style.separator);
    }

    /// The bullet or number of a list item whose text starts at `x`.
    fn marker(&mut self, x: f32, baseline: i32, number: Option<u64>, depth: usize) {
        let (font, color, size) = (self.style.font.clone(), self.style.text, self.style.size);
        if let Some(number) = number {
            let text = SharedString::from(format!("{number}."));
            let width = java_text_width(&text, &font, size, self.window).ceil();
            let area = bounds(point(x - MARKER_GAP - width, baseline as f32 - f32::from(size)), gpui::size(width, f32::from(size)));
            self.paints.push((area, Paint::Text { text, font, color, size, baseline, strikethrough: false, link: None }));
            return;
        }
        let area = bounds(point(x - MARKER_GAP - MARKER, baseline as f32 - MARKER_ASCENT), size_of(MARKER));
        // A disc, a circle, then squares; a line is drawn along the middle of its width.
        let paint = match depth {
            ..=1 => (area, Paint::Box { background: Some(color), border: None, radius: MARKER / 2. }),
            depth => (area.dilate(0.5), Paint::Box { background: None, border: Some(color), radius: if depth == 2 { MARKER } else { 0. } }),
        };
        self.paints.push(paint);
    }

    /// The space a cell keeps around its text, with its border.
    fn cell_insets(header: bool) -> gpui::Edges<f32> {
        if header {
            // Swing's own for a `th`.
            return gpui::Edges::all(1. + 3.);
        }
        gpui::Edges { left: 1., top: 1. + css(SPACE), right: 1. + css(2 * SPACE), bottom: 1. + css(SPACE) }
    }

    fn table(&mut self, rows: &[Vec<Block>], x: f32, y: f32, width: f32) -> f32 {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0f32; columns];
        let mut least = vec![0f32; columns];
        for (index, row) in rows.iter().enumerate() {
            let insets = Self::cell_insets(index == 0);
            for (column, cell) in row.iter().enumerate() {
                let sides = insets.left + insets.right;
                widths[column] = widths[column].max(self.natural_width(cell) + sides);
                least[column] = least[column].max(sides);
            }
        }
        // A table wider than the text takes from its columns by what they can give.
        let (wanted, least_width) = (widths.iter().sum::<f32>(), least.iter().sum::<f32>());
        if wanted > width {
            let share = ((wanted - width) / (wanted - least_width).max(1.)).min(1.);
            let shrunk: Vec<f32> = widths.iter().zip(&least).map(|(wanted, least)| wanted - share * (wanted - least)).collect();
            let mut right = 0.;
            for (width, shrunk) in widths.iter_mut().zip(shrunk) {
                let left = f32::round(right);
                right += shrunk;
                *width = right.round() - left;
            }
        }
        let mut top = y;
        for (index, row) in rows.iter().enumerate() {
            let insets = Self::cell_insets(index == 0);
            let mut placed = Vec::new();
            let mut left = x;
            for (cell, width) in row.iter().zip(&widths) {
                let paints = self.paints.len();
                let inner = width - insets.left - insets.right;
                let bottom = self.place(std::slice::from_ref(cell), left + insets.left, top + insets.top, inner, 0);
                placed.push((paints..self.paints.len(), bottom, left, *width));
                left += width;
            }
            let bottom = placed.iter().map(|cell| cell.1).fold(top, f32::max);
            for (paints, cell_bottom, left, width) in placed {
                // Cells are centered in their row.
                let down = ((bottom - cell_bottom) / 2.).floor();
                for (area, paint) in &mut self.paints[paints] {
                    area.origin.y += down;
                    if let Paint::Text { baseline, .. } = paint {
                        *baseline += down as i32;
                    }
                }
                let area = bounds(point(left, top), size(width, bottom + insets.bottom - top));
                self.paints.push((area, Paint::Box { background: None, border: Some(self.style.separator), radius: 0. }));
            }
            top = bottom + insets.bottom;
        }
        top
    }

    /// The width of a block's text with no line wrapped.
    fn natural_width(&self, block: &Block) -> f32 {
        let Some((text, _)) = self.text(block) else { return 0. };
        let width = |line: Line| line.width();
        self.lines(&text, f32::MAX).into_iter().map(width).fold(0., f32::max)
    }

    /// `DocumentationPanePreferredWidthProvider`: the width that code and tables want, `sides` being
    /// the space at both sides of the blocks.
    fn preferred_width(&self, blocks: &[Block], sides: f32) -> f32 {
        let width = |block: &Block| match block {
            Block::Path(_) | Block::Definition(_) => sides + self.natural_width(block),
            Block::Code(_) => sides + 2. * css(BLOCK_PADDING.0) + self.natural_width(block),
            Block::Text(..) => self.widest_code(block).map_or(0., |width| sides + width),
            Block::Quote(blocks) => self.preferred_width(blocks, sides + css(2) + css(10)),
            Block::List { first, items } => {
                let sides = sides + css(if first.is_some() { 20 } else { 10 });
                items.iter().map(|item| self.preferred_width(item, sides)).fold(0., f32::max)
            }
            Block::Rule => 0.,
            Block::Table(rows) => {
                let cell = |cell: &Block| {
                    let insets = Self::cell_insets(false);
                    let insets = insets.left + insets.right;
                    let text = (self.natural_width(cell) + insets).min(MIN_CELL_WIDTH);
                    self.widest_code(cell).map_or(text, |code| text.max(code + insets))
                };
                let row = |row: &Vec<Block>| sides + row.iter().map(cell).sum::<f32>();
                rows.iter().skip(1).map(row).fold(0., f32::max)
            }
        };
        blocks.iter().map(width).fold(0., f32::max)
    }

    fn widest_code(&self, block: &Block) -> Option<f32> {
        let (text, spans) = self.text(block)?;
        let code = text.runs.iter().zip(spans).filter(|(_, span)| span.code);
        let width =
            |run: &Run| f32::from(java_string_width(&run.text, &run.font, run.size.unwrap_or(text.size), self.window)) + 2. * run.padding.0;
        code.map(|(run, _)| width(run)).reduce(f32::max)
    }
}

/// Where a border ends in a block that ends at `bottom`: Swing takes off the margin's exact length.
fn above_margin(bottom: f32) -> f32 {
    (bottom - 1.3 * SPACE as f32).floor()
}

fn size_of(side: f32) -> gpui::Size<f32> {
    size(side, side)
}

/// The length of the text as Swing's document has it: each paragraph ends with a line break.
fn text_length(blocks: &[Block]) -> usize {
    let length = |block: &Block| match block {
        Block::Path(spans) | Block::Definition(spans) | Block::Code(spans) | Block::Text(_, spans) => {
            spans.iter().map(|span| span.text.encode_utf16().count()).sum::<usize>() + 1
        }
        Block::Quote(blocks) => text_length(blocks),
        Block::List { items, .. } => items.iter().map(|item| text_length(item)).sum(),
        Block::Table(rows) => rows.iter().map(|row| text_length(row)).sum(),
        Block::Rule => 2,
    };
    blocks.iter().map(length).sum()
}

/// `getPreferredContentWidth`.
fn width_for_length(length: usize) -> f32 {
    let (shortest, longest) = TEXT_LENGTHS;
    let part = (length as f32 - shortest).clamp(0., longest - shortest);
    (PREFERRED_WIDTHS.0 + part * (PREFERRED_WIDTHS.1 - PREFERRED_WIDTHS.0) / (longest - shortest)).floor()
}

/// Documentation read and measured, to be laid out at the width it gets.
pub struct DocumentationPane {
    blocks: Vec<Block>,
    style: Style,
    background: Hsla,
    preferred_width: f32,
}

/// The pane laid out at a width.
pub struct PlacedPane {
    paints: Vec<(Bounds<f32>, Paint)>,
    background: Hsla,
    width: f32,
    /// The height it takes, scrolled if its text is taller.
    pub height: f32,
    text_height: f32,
}

/// A line or two of HTML in a `JBHtmlPane`, as `DescriptionEditorPane` has it: text with code and line breaks in it.
#[derive(IntoElement)]
pub struct HtmlText {
    html: SharedString,
    width: f32,
    background: Hsla,
}

impl HtmlText {
    /// The code's boxes are mixed with the background, that of what the text is on.
    pub fn new(html: impl Into<SharedString>, width: f32, background: Hsla) -> Self {
        Self { html: html.into(), width, background }
    }
}

impl RenderOnce for HtmlText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = Style::new(self.background, cx);
        let html = HtmlStyle { font: style.font.clone(), bold: style.bold.clone(), color: style.text, link: style.link };
        let spans = html::runs(&self.html, &html).into_iter().map(|part| Span {
            bold: part.run.font.weight == style.bold.weight,
            text: part.run.text.to_string(),
            code: part.code,
            link: part.link,
            ..Span::default()
        });
        let block = Block::Text(TextKind::Loose, spans.collect());
        let wide = is_wide(std::slice::from_ref(&block));
        let mut layout = Layout { style: &style, window, cx, wide, paints: Vec::new() };
        let height = layout.place_text(&block, 0., 0., self.width);
        let paints = layout.paints;
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let paints = paints.iter().enumerate().map(|(index, (area, paint))| paint.render(index, area, &open, window, cx));
        div().relative().w(px(self.width)).h(px(height)).children(paints)
    }
}

/// Markdown in a pane of its own (`JEditorPane` with HTML), such as release notes; as high as its text.
#[derive(IntoElement)]
pub struct MarkdownText {
    markdown: String,
    width: f32,
    background: Hsla,
}

impl MarkdownText {
    pub fn new(markdown: impl Into<String>, width: f32, background: Hsla) -> Self {
        Self { markdown: markdown.into(), width, background }
    }
}

/// Only documentation marks the links that open in the browser.
fn remove_link_icons(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Path(spans) | Block::Definition(spans) | Block::Text(_, spans) | Block::Code(spans) => {
                spans.retain(|span| span.text != ICON);
            }
            Block::List { items, .. } => items.iter_mut().for_each(|item| remove_link_icons(item)),
            Block::Quote(blocks) => remove_link_icons(blocks),
            Block::Table(rows) => rows.iter_mut().for_each(|row| remove_link_icons(row)),
            Block::Rule => {}
        }
    }
}

impl RenderOnce for MarkdownText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let documentation = Documentation { description: self.markdown, markdown: true, ..Documentation::default() };
        let mut blocks = read(&documentation, &|_, _| Vec::new());
        remove_link_icons(&mut blocks);
        let text = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        // Code has the text's size (`getCssFontDeclaration`).
        let code_size = cx.theme().ui_font_size;
        let style = Style { plain: true, text, code_text: text, code_size, ..Style::new(self.background, cx) };
        let mut layout = Layout { style: &style, window, cx, wide: is_wide(&blocks), paints: Vec::new() };
        let height = layout.place(&blocks, 0., 0., self.width, 0);
        let paints = layout.paints;
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let paints = paints.iter().enumerate().map(|(index, (area, paint))| paint.render(index, area, &open, window, cx));
        div().relative().flex_none().w(px(self.width)).h(px(height)).children(paints)
    }
}

/// The background of documentation on its own (`DocumentationEditorPane.BACKGROUND_COLOR`).
pub fn background(cx: &App) -> Hsla {
    let theme = cx.theme();
    let scheme = theme.popup_scheme();
    crate::hsla(scheme.color("DOCUMENTATION_COLOR").unwrap_or_else(|| scheme.default_background()))
}

impl DocumentationPane {
    pub fn new(documentation: &Documentation, background: Hsla, highlighter: Highlighter, window: &Window, cx: &App) -> Self {
        let blocks = read(documentation, highlighter);
        let style = Style::new(background, cx);
        let layout = Layout { style: &style, window, cx, wide: is_wide(&blocks), paints: Vec::new() };
        // The document starts with the head's line break.
        let width = layout.preferred_width(&blocks, 2. * (css(OUTER) + css(INNER))).max(width_for_length(text_length(&blocks) + 1));
        let preferred_width = (width.clamp(MIN_WIDTH, MAX_WIDTH) + f32::from(scrollbar::THICKNESS)).min(MAX_WIDTH);
        Self { blocks, style, background, preferred_width }
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn place(self, width: f32, window: &Window, cx: &App) -> PlacedPane {
        let place = |text_width: f32| {
            let mut layout = Layout { style: &self.style, window, cx, wide: is_wide(&self.blocks), paints: Vec::new() };
            let (mut y, mut blocks) = (VERTICAL_BORDER, self.blocks.as_slice());
            let (left, width) = (css(OUTER), text_width - 2. * css(OUTER));
            if let [path @ Block::Path(_), rest @ ..] = blocks {
                blocks = rest;
                y = layout.place(std::slice::from_ref(path), left + css(INNER), y, width - 2. * css(INNER), 0);
            }
            // The definition and the line after it are beside the description's padding.
            if let [definition @ Block::Definition(_), rest @ ..] = blocks {
                blocks = rest;
                y = layout.place(std::slice::from_ref(definition), left + css(INNER), y, width - 2. * css(INNER), 0);
                if let [rule @ Block::Rule, rest @ ..] = blocks {
                    blocks = rest;
                    y = layout.place(std::slice::from_ref(rule), left, y, width, 0);
                }
            }
            let height = layout.place(blocks, left + css(INNER), y, width - 2. * css(INNER), 0);
            (layout.paints, height)
        };
        let (mut paints, mut text_height) = place(width);
        let height = (text_height + VERTICAL_BORDER).min(MAX_HEIGHT);
        if text_height > height && scrollbar::style(cx) == scrollbar::Style::Legacy {
            (paints, text_height) = place(width - f32::from(scrollbar::THICKNESS));
        }
        PlacedPane { paints, background: self.background, width, height, text_height }
    }
}

/// What a click on a link does.
pub type OpenLink = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// Opens the menu of the button in the corner, which is at a place in the window.
pub type OpenMenu = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

/// Whether a link leads out of the documentation (`BrowserUtil.isAbsoluteURL`, and mail).
pub fn is_absolute(link: &str) -> bool {
    ["http:", "https:", "mailto:", "ftp:"].iter().any(|scheme| link.starts_with(scheme))
}

const SHOW_ON_HOVER: &str = "javadoc.show.on.mouse.move";
const DO_NOT_SHOW_ON_HOVER: &str = "javadoc.show.on.mouse.move.off";
const RESTORE_SIZE: &str = "javadoc.restore.size";

/// What the menu of a popup with documentation can do.
pub enum MenuChoice {
    ShowOnHover(bool),
    RestoreSize,
}

impl MenuChoice {
    pub fn of(id: &str) -> Option<Self> {
        match id {
            SHOW_ON_HOVER => Some(Self::ShowOnHover(true)),
            DO_NOT_SHOW_ON_HOVER => Some(Self::ShowOnHover(false)),
            RESTORE_SIZE => Some(Self::RestoreSize),
            _ => None,
        }
    }
}

/// The menu (`gearActions` of `DocumentationPopupUI`), for a popup that the user may have resized.
pub fn menu(shows_on_hover: bool, resized: bool, cx: &App) -> Vec<ListEntry> {
    let code_insight = |key: &str| ActionTexts::message("messages.CodeInsightBundle", key, &[], cx).unwrap_or_default();
    let action = |id: &'static str, message: &str| {
        let text = ActionTexts::message("messages.ActionsBundle", &format!("action.{message}.text"), &[], cx).unwrap_or_default();
        ListItem::new(id, crate::mnemonic::without_marker(&crate::mnemonic::replace_mnemonic_ampersand(&text)))
    };
    let shortcut = |item: ListItem, id: &str| ListItem { shortcut: ActionShortcuts::text(id, cx), ..item };
    let open = ListItem::new("OpenInToolWindow", code_insight("action.Documentation.OpenInToolWindow.text"));
    let on_hover = if shows_on_hover { DO_NOT_SHOW_ON_HOVER } else { SHOW_ON_HOVER };
    let mut entries = vec![
        ListEntry::Item(shortcut(open, "QuickJavaDoc").unported()),
        ListEntry::Item(action("ToggleShowInPopup", "Documentation.ToggleShowInPopup").toggle(true).unported()),
        ListEntry::Item(ListItem::new(on_hover, code_insight(SHOW_ON_HOVER)).toggle(shows_on_hover)),
        ListEntry::Item(ListItem::new("AdjustFontSize", code_insight("javadoc.adjust.font.size")).unported()),
    ];
    if resized {
        entries.push(ListEntry::Item(ListItem::new(RESTORE_SIZE, code_insight(RESTORE_SIZE))));
    }
    // There is nowhere to go: links open in the browser.
    entries.push(ListEntry::Separator);
    for (id, icon) in [("Back", "AllIcons.Actions.Back"), ("Forward", "AllIcons.Actions.Forward")] {
        let item = shortcut(action(id, &format!("Documentation.{id}")), id).enabled(false);
        entries.push(ListEntry::Item(match jolt_icons::action_icon(icon) {
            Some(icon) => item.icon(icon),
            None => item,
        }));
    }
    crate::list_popup::shown_icons(entries, cx)
}

/// How far a pane is scrolled.
pub struct PaneScroll {
    handle: ScrollHandle,
    bar: Entity<Scrollbar>,
}

impl PaneScroll {
    pub fn new(cx: &mut App) -> Self {
        let handle = ScrollHandle::new();
        let bar = scrollbar::for_handle(&handle, cx);
        Self { handle, bar }
    }

    /// Scrolls down, or up by less than nothing, no further than there is text.
    pub fn scroll_by(&self, distance: f32) {
        let offset = self.handle.offset();
        let bottom = f32::from(self.handle.max_offset().y);
        let y = (distance - f32::from(offset.y)).clamp(0., bottom.max(0.));
        self.handle.set_offset(point(offset.x, px(-y)));
    }
}

impl PlacedPane {
    /// Without `menu` the button in the corner has nothing to open.
    pub fn render(&self, scroll: &PaneScroll, open: &OpenLink, menu: Option<&OpenMenu>, window: &Window, cx: &App) -> gpui::Div {
        let shown = -f32::from(scroll.handle.offset().y);
        let shown = shown - self.height..shown + 2. * self.height;
        let visible = |(_, (area, _)): &(usize, &(Bounds<f32>, Paint))| area.bottom() > shown.start && area.top() < shown.end;
        let paints = self.paints.iter().enumerate().filter(visible);
        let text = paints.map(|(index, (area, paint))| paint.render(index, area, open, window, cx));
        let text = div().relative().w_full().h(px(self.text_height)).children(text);
        let view =
            div().id("documentation").size_full().overflow_y_scroll().restrict_scroll_to_axis().track_scroll(&scroll.handle).child(text);
        // Its menu: the documentation tool window, the font size and other settings.
        let more = ActionButton::new("documentation-more", "expui/general/moreVertical.svg").size(px(MORE_BUTTON.1));
        let more = match menu.cloned() {
            Some(open) => more.on_click_bounds(move |bounds, window, cx| {
                // The button is wider than what is drawn of it.
                let inset = px((MORE_BUTTON.0 - MORE_BUTTON.1) / 2.);
                let left = point(bounds.left() - inset, bounds.top());
                open(Bounds::new(left, size(px(MORE_BUTTON.0), bounds.size.height)), window, cx)
            }),
            None => more,
        };
        let more = div()
            .absolute()
            .right(px(MORE_BUTTON_MARGIN.0))
            .bottom(px(MORE_BUTTON_MARGIN.1))
            .w(px(MORE_BUTTON.0))
            .h(px(MORE_BUTTON.1))
            .flex()
            .justify_center()
            .bg(self.background)
            .child(more);
        let more = if menu.is_some() { more.into_any_element() } else { more.unported().into_any_element() };
        scrollbar::vertical_pane_over_corner(view, &scroll.handle, &scroll.bar, px(MORE_BUTTON.1 + MORE_BUTTON_MARGIN.1 + BAR_GAP), cx)
            .w(px(self.width))
            .h(px(self.height))
            .bg(self.background)
            .child(more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(markdown: &str) -> Vec<Block> {
        let documentation = Documentation { description: markdown.into(), markdown: true, ..Documentation::default() };
        read(&documentation, &|_, _| Vec::new())
    }

    fn span(text: &str) -> Span {
        Span { text: text.into(), ..Span::default() }
    }

    #[test]
    fn markdown_becomes_blocks() {
        let found = blocks("---\n\nA *b* `c`\nd.\n\n## E\n\n```rust\nf\n```\n> g");
        let expected = vec![
            Block::Text(
                TextKind::Paragraph,
                vec![span("A "), Span { italic: true, ..span("b") }, span(" "), Span { code: true, ..span("c") }, span(" d.")],
            ),
            Block::Text(TextKind::Heading(2), vec![span("E")]),
            Block::Code(vec![span("f")]),
            Block::Quote(vec![Block::Text(TextKind::Paragraph, vec![span("g")])]),
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn lists_nest_and_hold_paragraphs() {
        let plain = |text| Block::Text(TextKind::Plain, vec![span(text)]);
        let inner = Block::List { first: None, items: vec![vec![plain("b")]] };
        assert_eq!(blocks("- a\n  - b\n- c"), vec![Block::List { first: None, items: vec![vec![plain("a"), inner], vec![plain("c")]] }]);
        assert_eq!(blocks("3. a\n\n   b"), vec![Block::List { first: Some(3), items: vec![vec![plain("a"), plain("b")]] }]);
    }

    #[test]
    fn tables_have_a_bold_header() {
        let header = Block::Text(TextKind::Paragraph, vec![Span { bold: true, ..span("a") }]);
        let cell = Block::Text(TextKind::Plain, vec![Span { code: true, ..span("b") }]);
        assert_eq!(blocks("| a |\n|---|\n| `b` |\n\nend").first(), Some(&Block::Table(vec![vec![header], vec![cell]])));
    }

    #[test]
    fn pictures_in_the_text_are_left_out() {
        let expected = vec![Span { italic: true, ..span("New") }, span(" Chart")];
        assert_eq!(blocks("![Icon](data:image/svg+xml;base64,AA) _New_ ![Chart](a.png)"), [Block::Text(TextKind::Paragraph, expected)]);
    }

    #[test]
    fn external_links_get_an_icon() {
        let link = Some(SharedString::from("https://example.org"));
        let expected = vec![Span { link: link.clone(), ..span("a") }, Span { link, ..span(ICON) }, span(" b")];
        assert_eq!(blocks("[a](https://example.org) b"), vec![Block::Text(TextKind::Paragraph, expected)]);
        let local = Some(SharedString::from("Vec"));
        assert_eq!(blocks("[a](Vec)"), vec![Block::Text(TextKind::Paragraph, vec![Span { link: local, ..span("a") }])]);
    }

    #[test]
    fn a_definition_is_apart_from_the_description() {
        let documentation = Documentation { definition: Some("fn a()".into()), description: "b\nc".into(), ..Documentation::default() };
        let highlighter = |_: Option<&str>, _: &str| vec![CodeSpan { range: 0..2, color: None, bold: true, italic: false }];
        let definition = Block::Definition(vec![Span { bold: true, ..span("fn") }, span(" a()")]);
        assert_eq!(read(&documentation, &highlighter), vec![definition, Block::Rule, Block::Text(TextKind::Paragraph, vec![span("b c")])]);
    }

    #[test]
    fn a_path_is_above_the_definition() {
        let documentation = Documentation { path: Some("a::b".into()), definition: Some("c".into()), ..Documentation::default() };
        assert_eq!(read(&documentation, &|_, _| Vec::new()), vec![Block::Path(vec![span("a::b")]), Block::Definition(vec![span("c")])]);
    }

    #[test]
    fn widths_follow_the_length_of_the_text() {
        assert_eq!(width_for_length(10), 300.);
        assert_eq!(width_for_length(340), 335.);
        assert_eq!(width_for_length(5000), 500.);
    }
}
