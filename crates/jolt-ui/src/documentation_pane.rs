// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationEditorPane.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationHtmlUtil.kt
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationLinkHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationLinkHighlightPainter.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationManager.java (decorate)
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationPanePreferredWidthProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationScrollPane.java
// - platform/lang-impl/src/com/intellij/lang/documentation/QuickDocHighlightingHelper.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/DocumentationPopupUI.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/DocumentationUI.kt (locationLabel)
// - platform/lsp-impl/src/impl/features/documentation/LspDocumentationData.kt (toHtml)
// - platform/markdown-utils/src/com/intellij/markdown/utils/doc/DocMarkdownToHtmlConverter.kt
// - platform/platform-impl/src/com/intellij/ide/ui/html/LafCssProvider.kt
// - platform/platform-impl/src/com/intellij/ui/components/impl/JBHtmlPaneStyleSheetRulesProvider.kt
// - platform/util/ui/src/com/intellij/util/ui/UIUtil.java (getCssFontDeclaration)
// - platform/platform-impl/src/com/intellij/ide/ui/html/LafCssProvider.kt (a label's lists)
// - platform/util/ui/src/com/intellij/util/ui/html/utils.kt (paintControlBackgroundAndBorder)

//! Documentation as IntelliJ's quick documentation popup shows it: a definition in code, a line, and
//! a description in Markdown or plain text.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Bounds, Entity, FocusHandle, Font, FontStyle, HighlightStyle, Hsla, InteractiveElement as _, IntoElement,
    Keystroke, MouseButton, ParentElement as _, Pixels, RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled,
    StyledText, Window, bounds, canvas, div, point, px, size,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::advanced_settings::{CODE_BACKGROUND, HIGHLIGHT_CODE_BLOCKS, INLINE_CODE, NO_HIGHLIGHTING, SEMANTIC_HIGHLIGHTING};
use crate::documentation_font_size::DocumentationFontSize;
use crate::help_tooltip::HelpTooltip;
use crate::html::{self, HtmlStyle};
use crate::java2d::{self, Cap, Segment, Stroke, StrokeControl};
use crate::link_label::WholeLink;
use crate::list_popup::{ListEntry, ListItem};
use crate::popup_menu::{self, ActionShortcuts, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use crate::scrollbar::{self, Scrollbar};
use crate::selectable_text::{LaidOut, Selectable, SelectableKind, SelectableText, Selection};
use crate::size_aware::{height_for_width, size_aware};
use crate::text_metrics::{integer_string_width, java_string_width};
use crate::unported::Unported as _;
use crate::wrapped_text::{self, ICON, Line, Run};
use crate::{ActionButton, ActiveTheme, color_util};

/// A line of what is known of a file, after a gray label (`DocumentationManager.generateFileDoc`).
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub label: String,
    pub value: String,
    pub color: Option<Hsla>,
}

/// What something is in, with its icon (`TargetPresentation.locationText`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub icon: SharedString,
    pub text: SharedString,
}

/// What to show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Documentation {
    /// Where the symbol is defined, shown small above the definition. IntelliJ has no such line.
    pub path: Option<String>,
    /// Code shown above the description, and its language as the server names it.
    pub definition: Option<String>,
    pub language: Option<String>,
    pub description: String,
    /// Whether the description is Markdown rather than plain text.
    pub markdown: bool,
    /// Lines after the description.
    pub details: Vec<Detail>,
    /// Shown under everything else.
    pub location: Option<Location>,
}

impl Documentation {
    pub fn is_empty(&self) -> bool {
        self.definition.is_none() && self.description.trim().is_empty() && self.details.is_empty()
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
pub(crate) const fn css(length: i32) -> f32 {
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
/// A label's list's left margin with bullets (`LafCssProvider`).
const LABEL_BULLETS: i32 = 12;
/// Its headings' font sizes: Swing's `x-large` to `xx-small`.
const PLAIN_HEADINGS: [f32; 6] = [24., 18., 14., 12., 10., 8.];
/// The font size that they are for. In a pane of its own they grow with the text (`StyleSheet.rebaseSizeMap`).
const PLAIN_HEADINGS_FOR: f32 = 14.;
/// A table's border in the style sheet (`medium`), which isn't drawn.
const TABLE_BORDER: f32 = 2.;
/// Around code of its own (`pre`).
const PLAIN_CODE: i32 = 5;
/// `div.code-block`'s padding.
const BLOCK_PADDING: (i32, i32) = (13, 10);
/// `documentation.component.highlighting.saturation.for.rendered.docs`.
const CODE_SATURATION: f32 = 0.65;
/// `AllIcons.Ide.External_link_arrow`.
const LINK_ICON: &str = "expui/ide/externalLink.svg";
const LINK_ICON_SIZE: f32 = 16.;
/// The space right of a list's marker.
const MARKER_GAP: f32 = 5.;
/// `ActionToolbar`'s 26x24 button in the corner, and the space at its right and under it: `corner`'s
/// border (`settingsButtonPadding` - 5, `contentOuterPadding` - 3) and `scrollPaneWithCorner`'s 2.
const MORE_BUTTON: (f32, f32) = (26., 24.);
const MORE_BUTTON_MARGIN: (f32, f32) = (4. + 2., 11. + 2.);
/// The label with the location (`DocumentationUI.locationLabel`, `DocumentationPopupUI.updatePaddings`): the space over it, left of it
/// (`LineTooltipRenderer.CONTENT_PADDING`) and under it, that between it and the buttons, and that after its icon.
const LOCATION_TOP: f32 = 2. + SPACE as f32;
const LOCATION_LEFT: f32 = 20.;
const LOCATION_BOTTOM: f32 = 2. + OUTER as f32;
const LOCATION_RIGHT: f32 = 2.;
const LOCATION_ICON: f32 = 16.;
const LOCATION_ICON_GAP: f32 = 6.;
/// How much of what fits of a location too long is before the dots (`SwingTextTrimmer.createCenterTrimmer`).
const LOCATION_TRIM: f32 = 0.8;
/// The space between the button and the scroll bar over it (`CornerAwareScrollPaneLayout`).
const BAR_GAP: f32 = 3.;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    /// Inline code, in its box.
    pub code: bool,
    pub color: Option<Hsla>,
    pub link: Option<SharedString>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TextKind {
    Paragraph,
    /// A paragraph in a list or a table cell, with no space around it.
    Plain,
    /// Text that is in no paragraph.
    Loose,
    Heading(u8),
}

/// How a table without lines is laid out.
#[derive(Debug, PartialEq)]
pub(crate) struct TableLook {
    /// `cellpadding`, or the padding in the style sheet.
    pub padding: f32,
    /// `cellspacing`: between the cells, and between them and the table's border.
    pub spacing: f32,
    /// The widths of the table and of its columns in the style sheet; without them they are as wide as their texts.
    pub widths: Option<(f32, Vec<f32>)>,
    /// Whether the header's texts are in the middle (`th` without an `align`).
    pub centered_header: bool,
}

/// A row of a table without lines.
#[derive(Debug, PartialEq)]
pub(crate) enum PlainRow {
    /// Bold cells, maybe on another background.
    Header(Vec<Block>, Option<Hsla>),
    Cells(Vec<Block>),
    /// One bold cell over all columns, its text in the middle.
    Title(Block),
    Blank,
}

impl PlainRow {
    fn cells(&self) -> &[Block] {
        match self {
            Self::Header(cells, _) | Self::Cells(cells) => cells,
            Self::Title(title) => std::slice::from_ref(title),
            Self::Blank => &[],
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Block {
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
    /// A table without lines (`border="0"`), as wide as its cells' texts.
    PlainTable(TableLook, Vec<PlainRow>),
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
        let code = code.trim_end().trim_start_matches('\n');
        if !HIGHLIGHT_CODE_BLOCKS.is_on() {
            return Block::Code(vec![Span { text: code.into(), ..Span::default() }]);
        }
        let spans = code_spans(code, info.or(self.language), self.highlighter);
        Block::Code(spans.into_iter().map(|span| Span { color: span.color.map(faded), ..span }).collect())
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
        let spans = read_spans(&mut self.events);
        if INLINE_CODE.choice() != SEMANTIC_HIGHLIGHTING {
            return spans;
        }
        let highlighted = |span: Span| {
            if !span.code {
                return vec![span];
            }
            let parts = code_spans(&span.text, self.language, self.highlighter).into_iter();
            parts
                .map(|part| Span {
                    text: part.text,
                    color: part.color.map(faded),
                    bold: span.bold || part.bold,
                    italic: span.italic || part.italic,
                    ..span.clone()
                })
                .collect()
        };
        spans.into_iter().flat_map(highlighted).collect()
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
        let span = Span {
            text,
            bold: bold > 0,
            italic: italic > 0,
            strikethrough: strikethrough > 0,
            code,
            link: link.clone(),
            ..Span::default()
        };
        match spans.last_mut().filter(|last| !last.code && last.text != ICON) {
            Some(last) if (Span { text: span.text.clone(), ..last.clone() }) == span => last.text.push_str(&span.text),
            _ => spans.push(span),
        }
    }
    spans
}

/// A color of code in documentation (`getHighlightingSaturation`).
fn faded(color: Hsla) -> Hsla {
    color_util::tune_saturation_especially_grey(color, CODE_SATURATION)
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
fn read(documentation: &Documentation, grayed: Hsla, highlighter: Highlighter) -> Vec<Block> {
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
    description.extend(documentation.details.iter().map(|detail| {
        let label = Span { text: detail.label.clone(), color: Some(grayed), ..Span::default() };
        let plain = |text: String| Span { text, ..Span::default() };
        // A color of its own makes the value a view of its own, which is placed at a whole point.
        let value = match detail.color {
            Some(_) => vec![plain("\u{a0}".into()), Span { color: detail.color, ..plain(detail.value.clone()) }],
            None => vec![plain(format!("\u{a0}{}", detail.value))],
        };
        Block::Text(TextKind::Paragraph, [vec![label], value].concat())
    }));
    if !blocks.is_empty() && !description.is_empty() {
        blocks.push(Block::Rule);
    }
    blocks.extend(description);
    blocks
}

struct Style {
    /// Whether the text looks as in a plain HTML pane rather than as documentation.
    plain: bool,
    /// The headings' font sizes in a plain pane.
    headings: [f32; 6],
    /// Whether it looks as in a label (`BasicHTML`), which is as in a plain pane but for the margins: they are whole pixels.
    label: bool,
    /// Whether inline code and blocks of code have a box (`enableInlineCodeBackground`, `enableCodeBlocksBackground`).
    code_boxes: (bool, bool),
    font: Font,
    bold: Font,
    code_font: Font,
    size: Pixels,
    code_size: Pixels,
    /// What the lengths of the style sheets are multiplied by (`getContentsScaleFactor`): the font's size by the usual one.
    scale: f32,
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
        Self::sized(cx.theme().ui_font_size, background, cx)
    }

    /// That of documentation (`DocumentationEditorPane.applyFontProps`).
    fn documentation(background: Hsla, cx: &App) -> Self {
        let size = DocumentationFontSize::get(cx);
        let style = Self::sized(size.scaled(cx), background, cx);
        let scale = size.pixels() / DocumentationFontSize::default().pixels();
        let has_boxes = CODE_BACKGROUND.is_on();
        let code_boxes = (has_boxes && INLINE_CODE.choice() != NO_HIGHLIGHTING, has_boxes && HIGHLIGHT_CODE_BLOCKS.is_on());
        Self { scale, code_boxes, radius: 1.3 * (style.radius / 1.3 * 2. * scale).round() / 2., ..style }
    }

    fn sized(size: Pixels, background: Hsla, cx: &App) -> Self {
        let theme = cx.theme();
        let dark = theme.is_dark();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let fade = |color, opacity: &str, default| color_util::mix_percent(background, color, theme.int(opacity, default));
        // `getMonospaceFontSizeCorrection(true)`.
        let correction = if cfg!(target_os = "windows") { 0.9 } else { 0.96 };
        Self {
            plain: false,
            headings: PLAIN_HEADINGS,
            label: false,
            code_boxes: (true, true),
            bold: font.clone().bold(),
            font,
            code_font: crate::theme::editor_font(&theme.editor_font_family, false),
            size,
            code_size: px((f32::from(size) * correction).round()),
            scale: 1.,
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

impl Style {
    fn has_inline_boxes(&self) -> bool {
        !self.plain && self.code_boxes.0
    }

    /// A margin of the style sheet's.
    fn margin(&self, points: i32) -> f32 {
        if self.label { css(points).trunc() } else { self.css(points) }
    }

    /// A length of the style sheet for all HTML panes at the font's size (`JBHtmlPaneStyleSheetRulesProvider`), without its unit.
    fn scaled(&self, points: i32) -> i32 {
        (points as f32 * self.scale).round() as i32
    }

    fn css(&self, points: i32) -> f32 {
        css(self.scaled(points))
    }

    /// A margin and a padding: they are added up before they are cut off.
    fn css_sum(&self, margin: i32, padding: i32) -> f32 {
        (1.3 * self.scaled(margin) as f32 + 1.3 * self.scaled(padding) as f32).floor()
    }

    /// A border's width, which Swing takes in pixels as it is.
    fn border(&self, points: i32) -> f32 {
        self.scaled(points) as f32
    }

    /// One of the style sheet for documentation, which cuts off what the other one rounds (`DocumentationEditorPane`).
    fn cut(&self, points: i32) -> f32 {
        css((points as f32 * self.scale) as i32)
    }

    /// Where a border ends in a block that ends at `bottom`: Swing takes off the margin's exact length.
    fn above_margin(&self, bottom: f32) -> f32 {
        (bottom - 1.3 * self.scaled(SPACE) as f32).floor()
    }

    /// `JBIconView`: a link's icon grows with the text.
    fn icon_size(&self) -> f32 {
        LINK_ICON_SIZE * self.scale
    }

    /// The left margins of lists with bullets and with numbers.
    fn list_margins(&self) -> (i32, i32) {
        match (self.label, self.plain) {
            (true, _) => (LABEL_BULLETS, PLAIN_NUMBERS),
            (false, true) => (PLAIN_BULLETS, PLAIN_NUMBERS),
            (false, false) => (10, 20),
        }
    }
}

enum Paint {
    Text {
        text: SharedString,
        font: Font,
        color: Hsla,
        size: Pixels,
        baseline: i32,
        strikethrough: bool,
        link: Option<SharedString>,
        /// How far the line under a link goes.
        underlined: f32,
        /// Which piece of the pane's texts it is. A list item's number is none.
        piece: Option<usize>,
    },
    Icon {
        link: Option<SharedString>,
    },
    Box {
        background: Option<Hsla>,
        border: Option<Hsla>,
        border_width: f32,
        radius: f32,
    },
}

impl Paint {
    /// `paints` where nothing can be selected.
    fn render_all(paints: &[(Bounds<f32>, Self)], open: &OpenLink, cx: &App) -> Vec<gpui::AnyElement> {
        let whole = Self::whole_links(paints);
        paints.iter().enumerate().map(|(index, (area, paint))| paint.render(index, area, (open, &whole), None, cx)).collect()
    }

    /// The links that `paints` belong to.
    fn whole_links(paints: &[(Bounds<f32>, Self)]) -> Vec<WholeLink> {
        let link = |(_, paint): &'_ (Bounds<f32>, Self)| match paint {
            Self::Text { link, .. } | Self::Icon { link } => link.clone(),
            Self::Box { .. } => None,
        };
        let links: Vec<_> = paints.iter().map(link).collect();
        wrapped_text::whole_links(links.iter().map(Option::as_ref))
    }

    /// `selection` is that of the pane if its text can be selected.
    fn render(
        &self,
        index: usize,
        area: &Bounds<f32>,
        (open, whole): (&OpenLink, &[WholeLink]),
        selection: Option<&Selection>,
        cx: &App,
    ) -> gpui::AnyElement {
        let place = |element: gpui::Div| {
            element.absolute().left(px(area.left())).top(px(area.top())).w(px(area.size.width)).h(px(area.size.height))
        };
        let linked = |element: gpui::Div, link: &Option<SharedString>| match link.clone().zip(Some(open.clone())) {
            None => element.into_any_element(),
            Some((link, open)) => {
                let follows = selection.map(Selection::follows_links);
                let element = element.id(("link", index)).cursor_pointer();
                let element = element.on_click(move |_, window, cx| {
                    if follows.as_ref().is_none_or(|follows| follows(cx)) {
                        open(&link, window, cx)
                    }
                });
                element.into_any_element()
            }
        };
        match self {
            Paint::Box { background, border, border_width, radius } => place(div())
                .rounded(px(*radius))
                .when_some(*background, |element, color| element.bg(color))
                .when_some(*border, |element, color| element.border(px(*border_width)).border_color(color))
                .into_any_element(),
            Paint::Icon { link } => {
                let icon = crate::icon::icon(LINK_ICON).size(px(area.size.width));
                linked(place(div()).child(icon).children(whole.get(index).map(WholeLink::without_line)), link)
            }
            Paint::Text { text, font, color, size, baseline, strikethrough, link, underlined, piece } => {
                let colored = selection.zip(*piece).and_then(|(selection, piece)| selection.colored(piece, text));
                let highlights = colored.map(|(range, color)| (range, HighlightStyle { color: Some(color), ..Default::default() }));
                let shown = StyledText::new(text.clone()).with_highlights(highlights);
                let text = wrapped_text::text_at(shown, font.clone(), *color, *size, area.left(), *baseline, cx);
                // `DocumentationWindowMoveListener`: a drag from the text doesn't move the window.
                let text =
                    text.when(selection.is_none(), |text| text.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()));
                let whole = whole.get(index).filter(|_| link.is_some());
                let line = whole.map(|link| wrapped_text::underline_at(link, font, *color, *size, *underlined, cx));
                linked(text.when(*strikethrough, |text| text.line_through()).children(line), link)
            }
        }
    }
}

/// The text of a block as the wrapping takes it.
struct Text {
    runs: Vec<Run>,
    /// How high its lines are at least, for the height of its own font (`ParagraphViewEx`).
    line_height: Option<(f32, Font)>,
    size: Pixels,
}

/// A block's text where it was placed.
struct PlacedText {
    lines: Vec<Line>,
    runs: Vec<Run>,
    size: Pixels,
    at: gpui::Point<f32>,
    width: f32,
}

impl PlacedText {
    fn laid_out(&self) -> LaidOut<'_> {
        LaidOut { lines: &self.lines, runs: &self.runs, font_size: self.size, at: self.at, width: self.width }
    }
}

/// A link where it was placed, which goes on until its block ends or another one starts.
struct PlacedLink {
    link: SharedString,
    /// What is outlined once it is chosen by Tab.
    area: Bounds<f32>,
    /// The top and the height of the line that it starts in.
    line: (f32, f32),
}

struct Layout<'a> {
    style: &'a Style,
    window: &'a Window,
    cx: &'a App,
    /// Whether the document has characters beyond Latin-1.
    wide: bool,
    paints: Vec<(Bounds<f32>, Paint)>,
    texts: Vec<PlacedText>,
    /// How many pieces the texts have.
    pieces: usize,
    links: Vec<PlacedLink>,
}

fn is_wide(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Path(spans) | Block::Definition(spans) | Block::Text(_, spans) | Block::Code(spans) => {
            spans.iter().any(|span| wrapped_text::is_wide(&span.text))
        }
        Block::List { items, .. } => items.iter().any(|item| is_wide(item)),
        Block::Quote(blocks) => is_wide(blocks),
        Block::Table(rows) => rows.iter().any(|row| is_wide(row)),
        Block::PlainTable(_, rows) => rows.iter().any(|row| is_wide(row.cells())),
        Block::Rule => false,
    })
}

impl<'a> Layout<'a> {
    fn new(style: &'a Style, blocks: &[Block], window: &'a Window, cx: &'a App) -> Self {
        Self { style, window, cx, wide: is_wide(blocks), paints: Vec::new(), texts: Vec::new(), pieces: 0, links: Vec::new() }
    }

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
                let usual = (f32::from(style.size) / style.scale).round();
                let documentation = px(((usual + [8., 6., 4., 3., 2., 1.][level]) * style.scale).round());
                (if style.plain { px(style.headings[level]) } else { documentation }, None, true)
            }
            Block::Text(..) if style.plain => (style.size, None, false),
            Block::Text(TextKind::Loose, _) => (style.size, None, false),
            Block::Text(..) => (style.size, Some(PARAGRAPH_LINE_HEIGHT), false),
            Block::Code(_) if style.plain => (style.code_size, None, false),
            Block::Code(_) if !style.code_boxes.1 => (style.size, None, false),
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
                (None, Block::Code(_)) if style.code_boxes.1 => style.code_text,
                (None, Block::Path(_)) => style.grayed,
                (None, _) if span.code && style.code_boxes.0 => style.code_text,
                _ => style.text,
            };
            Run {
                size: span.code.then_some(style.code_size),
                // `padding: 1px 4px; margin: 1px 0`.
                padding: if span.code && style.has_inline_boxes() {
                    (self.style.css(4), self.style.css(1) + self.style.css(1))
                } else {
                    (0., 0.)
                },
                icon: (span.text == ICON).then_some(style.icon_size()),
                wide: self.wide,
                ..Run::new(wrapped_text::soft_breaks(&span.text), font, span.color.unwrap_or(default))
            }
        });
        let font = if is_code { &style.code_font } else { &style.font };
        Some((Text { runs: runs.collect(), line_height: line_height.map(|factor| (factor, font.clone())), size }, spans))
    }

    fn lines(&self, text: &Text, width: f32) -> Vec<Line> {
        let line_height = text.line_height.as_ref().map(|(factor, font)| (*factor, font));
        wrapped_text::layout_spaced(&text.runs, width, text.size, true, line_height, self.window, self.cx)
    }

    /// Lays out a block's text with its left top at `x`, `y`, and returns its bottom.
    fn place_text(&mut self, block: &Block, x: f32, y: f32, width: f32) -> f32 {
        let Some((text, spans)) = self.text(block) else { return y };
        let lines = self.lines(&text, width);
        self.place_links(&text, spans, &lines, x, y);
        let first = self.pieces;
        self.pieces += lines.iter().map(|line| line.pieces.len()).sum::<usize>();
        let pieces = lines.iter().flat_map(|line| line.pieces.iter().enumerate().map(move |piece| (line, piece)));
        for (index, (line, (place, piece))) in (first..).zip(pieces) {
            let baseline = y + line.top + line.ascent;
            if piece.text != "\t" {
                let (run, span) = (&text.runs[piece.run], &spans[piece.run]);
                let size = run.size.unwrap_or(text.size);
                let metrics = crate::FontMetrics::new(&piece.font.family, size, piece.font.weight, self.cx);
                let left = x + piece.x;
                let top = baseline - metrics.ascent as f32;
                let area = bounds(point(left, top), gpui::size(piece.width, metrics.height as f32));
                if run.icon.is_some() {
                    // `JBIconView.getAlignment`: the font's size of it is above the baseline.
                    let area = bounds(point(left, baseline - f32::from(text.size)), size_of(self.style.icon_size()));
                    self.paints.push((area, Paint::Icon { link: span.link.clone() }));
                    continue;
                }
                if span.code && piece.padding.0 > 0. {
                    let end = line.pieces[place..].iter().find(|piece| piece.padding.1 > 0.).unwrap_or(piece);
                    let width = end.x + end.width - piece.x;
                    let padded = bounds(point(left, top - self.style.css(1)), gpui::size(width, area.size.height + 2. * self.style.css(1)));
                    let (background, radius) = (Some(self.style.code_background), self.style.radius);
                    self.paints.push((padded, Paint::Box { background, border: None, border_width: 0., radius }));
                }
                let shown = Paint::Text {
                    text: piece.text.clone(),
                    font: piece.font.clone(),
                    color: piece.color,
                    size,
                    baseline: baseline as i32,
                    strikethrough: span.strikethrough,
                    link: span.link.clone(),
                    underlined: line.underlined(place, size, self.window),
                    piece: Some(index),
                };
                self.paints.push((bounds(point(left + piece.padding.0, top), area.size), shown));
            }
        }
        let bottom = y + wrapped_text::height(&lines);
        self.texts.push(PlacedText { lines, runs: text.runs, size: text.size, at: point(x, y), width });
        bottom
    }

    /// The links of a text whose left top is at `x`, `y`. What is outlined of one is what its paragraph's view makes of the range
    /// from its start to its end (`CompositeView.modelToView`): around all of it, a line that it has to itself being as high and as
    /// wide as the line is.
    fn place_links(&mut self, text: &Text, spans: &[Span], lines: &[Line], x: f32, y: f32) {
        let mut next = 0;
        while let Some(start) = (next..spans.len()).find(|index| spans[*index].link.is_some()) {
            let link = &spans[start].link;
            next = start + spans[start..].iter().take_while(|span| span.link == *link).count();
            let is_in = |piece: &&wrapped_text::Piece| (start..next).contains(&piece.run);
            let with_link: Vec<usize> = (0..lines.len()).filter(|line| lines[*line].pieces.iter().any(|piece| is_in(&piece))).collect();
            let (Some(first), Some(last), Some(link)) = (with_link.first(), with_link.last(), link) else { continue };
            let areas = (*first..=*last).flat_map(|index| {
                let line = &lines[index];
                let top = y + line.top;
                let pieces: Vec<_> = line.pieces.iter().filter(is_in).collect();
                // The line break after it is a part of the line.
                let goes_on = index < *last || (!line.breaks && index + 1 < lines.len());
                if pieces.len() == line.pieces.len() && goes_on {
                    return vec![bounds(point(x, top), size(line.width(), line.height))];
                }
                let count = pieces.len();
                let area = |(place, piece): (usize, &wrapped_text::Piece)| {
                    let run = &text.runs[piece.run];
                    let metrics = crate::FontMetrics::new(&piece.font.family, run.size.unwrap_or(text.size), piece.font.weight, self.cx);
                    let (beside, above) = (piece.padding.0, run.padding.1);
                    let area =
                        bounds(point(x + piece.x, top + line.ascent - metrics.ascent as f32), size(piece.width, metrics.height as f32));
                    // At its ends the range has the place of a caret, which is moved by what is around inline code
                    // (`InlineViewEx.modelToView`).
                    match place == 0 || place + 1 == count {
                        true => area + point(beside, 0.),
                        false => bounds(point(area.left(), area.top() - above), size(area.size.width, area.size.height + 2. * above)),
                    }
                };
                pieces.into_iter().enumerate().map(area).collect()
            });
            let Some(area) = areas.reduce(|area, other| area.union(&other)) else { continue };
            let line = (y + lines[*first].top, lines[*first].height);
            self.links.push(PlacedLink { link: link.clone(), area, line });
        }
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Hsla) {
        let area = bounds(point(x, y), size(width, height));
        self.paints.push((area, Paint::Box { background: Some(color), border: None, border_width: 0., radius: 0. }));
    }

    /// Lays out blocks from `y` on, and returns their bottom. `depth` is how many lists with bullets
    /// they are in.
    fn place(&mut self, blocks: &[Block], x: f32, mut y: f32, width: f32, depth: usize) -> f32 {
        for block in blocks {
            y = match block {
                // The definition's own space is under it.
                Block::Path(_) => self.place_text(block, x, y + self.style.cut(SPACE), width),
                Block::Definition(_) => self.place_text(block, x, y + self.style.cut(SPACE), width) + self.style.cut(SPACE),
                Block::Text(TextKind::Plain | TextKind::Loose, _) => self.place_text(block, x, y, width),
                Block::Text(TextKind::Paragraph, _) if self.style.plain => {
                    // `textPaneContent` leaves out the space above the first one.
                    let above = if y == 0. { 0. } else { self.style.margin(PLAIN_PARAGRAPH) };
                    self.place_text(block, x, y + above, width)
                }
                Block::Text(TextKind::Heading(_), _) if self.style.plain => {
                    self.place_text(block, x, y + self.style.css(PLAIN_MARGIN), width) + self.style.css(PLAIN_MARGIN)
                }
                Block::Text(TextKind::Paragraph, _) => self.place_text(block, x, y + self.style.css(SPACE), width) + self.style.css(SPACE),
                Block::Text(TextKind::Heading(_), _) => {
                    self.place_text(block, x, y + self.style.css_sum(4, SPACE), width) + self.style.css(SPACE)
                }
                Block::Code(_) if self.style.plain => {
                    self.place_text(block, x, y + self.style.css(PLAIN_CODE), width) + self.style.css(PLAIN_CODE)
                }
                // Without the style of `div.code-block` nothing is around it.
                Block::Code(_) if !self.style.code_boxes.1 => self.place_text(block, x, y, width),
                Block::Code(_) => {
                    let index = self.paints.len();
                    let style = self.style;
                    let inset = style.css_sum(SPACE, BLOCK_PADDING.1);
                    let left = style.css(BLOCK_PADDING.0);
                    let bottom = self.place_text(block, x + left, y + inset, width - 2. * left) + inset;
                    let (background, border) = (Some(style.block_background), Some(style.block_border));
                    // The border's middle has the radius.
                    let border_width = style.border(1);
                    let paint = Paint::Box { background, border, border_width, radius: style.radius + border_width / 2. };
                    let (above, height) = (style.css(SPACE), bottom - y);
                    self.paints.insert(index, (bounds(point(x, y + above), size(width, height - 2. * above)), paint));
                    bottom
                }
                // The space above it is a number without a unit in the style sheet.
                Block::Rule => {
                    self.rule(x, y, width);
                    y + self.style.scaled(SPACE) as f32 + 2. * self.style.css(1) + self.style.css(SPACE)
                }
                Block::Quote(blocks) => {
                    let (index, top) = (self.paints.len(), y + self.style.css(SPACE));
                    let left = self.style.border(2) + self.style.css(10);
                    let bottom = self.place(blocks, x + left, top, width - left, depth);
                    // Beside what the margins leave of its whole height, in whole pixels.
                    let height = bottom + self.style.css(SPACE) - y - 2. * 1.3 * self.style.scaled(SPACE) as f32;
                    self.rect(x, top, self.style.border(2), height.floor(), self.style.grayed);
                    self.paints[index..].rotate_right(1);
                    bottom + self.style.css(SPACE)
                }
                Block::List { first, items } => {
                    let plain = self.style.plain;
                    let (bullets, numbers) = self.style.list_margins();
                    let margin = self.style.margin(if plain { PLAIN_MARGIN } else { SPACE });
                    // `li`'s padding.
                    let (above, below) = if plain { (0., 0.) } else { (self.style.css(4), self.style.css(2)) };
                    let indent = self.style.margin(if first.is_some() { numbers } else { bullets });
                    let depth = if first.is_some() { depth } else { depth + 1 };
                    y += margin;
                    for (index, item) in items.iter().enumerate() {
                        let (paints, texts) = (self.paints.len(), self.texts.len());
                        y += above;
                        let bottom = self.place(item, x + indent, y, width - indent, depth).max(y);
                        let baseline = self.paints[paints..].iter().find_map(|(_, paint)| match paint {
                            Paint::Text { baseline, .. } => Some(*baseline),
                            _ => None,
                        });
                        let row = self.texts.get(texts).and_then(|text| Some((text, text.lines.first()?)));
                        if let Some((baseline, (text, line))) = baseline.zip(row) {
                            let row = (text.at.y + line.top, line.height);
                            self.marker(x + indent, baseline, row, first.map(|first| first + index as u64), depth);
                        }
                        y = bottom + below;
                    }
                    y + margin
                }
                Block::Table(rows) => self.table(rows, x, y, width),
                Block::PlainTable(look, rows) => self.plain_table(look, rows, x, y, width),
            };
        }
        y
    }

    fn rule(&mut self, x: f32, y: f32, width: f32) {
        let bottom = self.style.above_margin(y + self.style.scaled(SPACE) as f32 + 2. * self.style.css(1) + self.style.css(SPACE));
        self.rect(x, bottom - self.style.border(1), width, self.style.border(1), self.style.separator);
    }

    /// The bullet or number of a list item whose text starts at `x`. `row` is the top and the height of its first line.
    fn marker(&mut self, x: f32, baseline: i32, row: (f32, f32), number: Option<u64>, depth: usize) {
        let (font, color, size) = (self.style.font.clone(), self.style.text, self.style.size);
        if let Some(number) = number {
            let text = SharedString::from(format!("{number}."));
            // The graphics it is painted with measure whole letters.
            let width = f32::from(integer_string_width(&text, &font, size, self.window));
            let area = bounds(point(x - MARKER_GAP - width, baseline as f32 - f32::from(size)), gpui::size(width, f32::from(size)));
            self.paints.push((
                area,
                Paint::Text { text, font, color, size, baseline, strikethrough: false, link: None, underlined: 0., piece: None },
            ));
            return;
        }
        // A third of the font, at the middle of the line.
        let side = (f32::from(size) / 3.).floor();
        let top = row.0 + ((row.1 - side) / 2.).floor();
        let area = bounds(point(x - MARKER_GAP - side, top), size_of(side));
        // A disc, a circle, then squares; a line is drawn along the middle of its width.
        let paint = match depth {
            ..=1 => (area, Paint::Box { background: Some(color), border: None, border_width: 0., radius: side / 2. }),
            depth => (
                area.dilate(0.5),
                Paint::Box { background: None, border: Some(color), border_width: 1., radius: if depth == 2 { side } else { 0. } },
            ),
        };
        self.paints.push(paint);
    }

    /// The space a cell keeps around its text, with its border.
    fn cell_insets(&self, header: bool) -> gpui::Edges<f32> {
        if header {
            // Swing's own for a `th`.
            return gpui::Edges::all(1. + 3.);
        }
        gpui::Edges {
            left: 1.,
            top: 1. + self.style.css(SPACE),
            right: 1. + css(2 * self.style.scaled(SPACE)),
            bottom: 1. + self.style.css(SPACE),
        }
    }

    fn table(&mut self, rows: &[Vec<Block>], x: f32, y: f32, width: f32) -> f32 {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0f32; columns];
        let mut least = vec![0f32; columns];
        for (index, row) in rows.iter().enumerate() {
            let insets = self.cell_insets(index == 0);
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
            let insets = self.cell_insets(index == 0);
            let mut placed = Vec::new();
            let mut left = x;
            for (cell, width) in row.iter().zip(&widths) {
                let before = (self.paints.len(), self.texts.len(), self.links.len());
                let inner = width - insets.left - insets.right;
                let bottom = self.place(std::slice::from_ref(cell), left + insets.left, top + insets.top, inner, 0);
                let after = (self.paints.len(), self.texts.len(), self.links.len());
                placed.push((before, after, bottom, left, *width));
                left += width;
            }
            let bottom = placed.iter().map(|cell| cell.2).fold(top, f32::max);
            for (before, after, cell_bottom, left, width) in placed {
                // Cells are centered in their row.
                let down = ((bottom - cell_bottom) / 2.).floor();
                self.texts[before.1..after.1].iter_mut().for_each(|text| text.at.y += down);
                for link in &mut self.links[before.2..after.2] {
                    link.area.origin.y += down;
                    link.line.0 += down;
                }
                for (area, paint) in &mut self.paints[before.0..after.0] {
                    area.origin.y += down;
                    if let Paint::Text { baseline, .. } = paint {
                        *baseline += down as i32;
                    }
                }
                let area = bounds(point(left, top), size(width, bottom + insets.bottom - top));
                self.paints.push((area, Paint::Box { background: None, border: Some(self.style.separator), border_width: 1., radius: 0. }));
            }
            top = bottom + insets.bottom;
        }
        top
    }

    /// The columns of a table without lines, each as wide as the widest of its cells is by `measure`.
    fn column_widths(look: &TableLook, rows: &[PlainRow], measure: impl Fn(&Block) -> f32) -> Vec<f32> {
        let mut widths = Vec::<f32>::new();
        for row in rows {
            let (PlainRow::Header(cells, _) | PlainRow::Cells(cells)) = row else { continue };
            widths.resize(widths.len().max(cells.len()), 0.);
            for (width, cell) in widths.iter_mut().zip(cells) {
                *width = width.max(measure(cell) + 2. * look.padding);
            }
        }
        widths
    }

    /// The width of a block's widest word, or of the words of a table's columns.
    fn least_width(&self, block: &Block) -> f32 {
        if let Block::PlainTable(look, rows) = block {
            let columns = Self::column_widths(look, rows, |cell| self.least_width(cell));
            let least = columns.iter().sum::<f32>() + look.spacing * (columns.len() + 1) as f32 + 2. * TABLE_BORDER;
            return look.widths.as_ref().map_or(least, |(width, _)| least.max(*width));
        }
        let Some((text, _)) = self.text(block) else { return 0. };
        // A word may be in several runs.
        let (mut widest, mut word) = (0f32, 0f32);
        for run in &text.runs {
            for (index, part) in run.text.split(' ').enumerate() {
                if index > 0 {
                    word = 0.;
                }
                word += f32::from(java_string_width(part, &run.font, run.size.unwrap_or(text.size), self.window));
                widest = widest.max(word);
            }
        }
        widest
    }

    fn plain_table(&mut self, look: &TableLook, rows: &[PlainRow], x: f32, y: f32, width: f32) -> f32 {
        let (width, mut widths) = match &look.widths {
            Some((width, columns)) => (*width, columns.clone()),
            None => (width, Self::column_widths(look, rows, |cell| self.natural_width(cell))),
        };
        let left = x + TABLE_BORDER + look.spacing;
        // How wide each column is with the space after it.
        let mut steps = widths.clone();
        let room = width - 2. * TABLE_BORDER - look.spacing * (widths.len() + 1) as f32;
        let wanted = widths.iter().sum::<f32>();
        if wanted > room {
            // The columns give what their words leave, in whole pixels, and then a pixel each from the first one on, until it is
            // enough.
            let least = Self::column_widths(look, rows, |cell| self.least_width(cell));
            let share = ((wanted - room) / (wanted - least.iter().sum::<f32>()).max(1.)).min(1.);
            widths.iter_mut().zip(&least).for_each(|(width, least)| *width -= (share * (*width - least)).floor());
            // Those pixels don't move the columns after it.
            steps.clone_from(&widths);
            let mut over = widths.iter().sum::<f32>() - room;
            for (width, least) in widths.iter_mut().zip(least) {
                if over >= 1. && *width - least >= 1. {
                    *width -= 1.;
                    over -= 1.;
                }
            }
        }
        let whole = widths.iter().sum::<f32>() + look.spacing * widths.len().saturating_sub(1) as f32;
        let line = crate::FontMetrics::new(&self.style.font.family, self.style.size, self.style.font.weight, self.cx).height as f32;
        let mut top = y + TABLE_BORDER + look.spacing;
        for row in rows {
            let text = top + look.padding;
            let bottom = match row {
                PlainRow::Header(cells, _) | PlainRow::Cells(cells) => {
                    let (index, mut left, mut bottom) = (self.paints.len(), left, text);
                    for (cell, (width, step)) in cells.iter().zip(widths.iter().zip(&steps)) {
                        let room = width - 2. * look.padding;
                        let is_centered = look.centered_header && matches!(row, PlainRow::Header(..));
                        let beside = if is_centered { ((room - self.natural_width(cell)) / 2.).floor().max(0.) } else { 0. };
                        bottom = bottom.max(self.place_text(cell, left + look.padding + beside, text, room - beside));
                        left += step + look.spacing;
                    }
                    if let PlainRow::Header(_, Some(background)) = row {
                        let area = bounds(point(x + TABLE_BORDER + look.spacing, top), size(whole, bottom + look.padding - top));
                        let background = Some(*background);
                        self.paints.insert(index, (area, Paint::Box { background, border: None, border_width: 0., radius: 0. }));
                    }
                    bottom
                }
                PlainRow::Title(title) => {
                    let room = whole - 2. * look.padding;
                    let beside = ((room - self.natural_width(title)) / 2.).floor().max(0.);
                    self.place_text(title, left + look.padding + beside, text, room - beside)
                }
                PlainRow::Blank => text + line,
            };
            top = bottom + look.padding + look.spacing;
        }
        top + TABLE_BORDER
    }

    /// The width of a block's text with no line wrapped.
    fn natural_width(&self, block: &Block) -> f32 {
        let Some((text, _)) = self.text(block) else { return 0. };
        self.lines(&text, f32::MAX).iter().map(Line::natural_width).fold(0., f32::max)
    }

    /// `DocumentationPanePreferredWidthProvider`: the width that code and tables want, `sides` being
    /// the space at both sides of the blocks.
    fn preferred_width(&self, blocks: &[Block], sides: f32) -> f32 {
        let width = |block: &Block| match block {
            Block::Path(_) | Block::Definition(_) => sides + self.natural_width(block),
            Block::Code(_) => sides + 2. * self.style.css(BLOCK_PADDING.0) + self.natural_width(block),
            Block::Text(..) => self.widest_code(block).map_or(0., |width| sides + width),
            Block::Quote(blocks) => self.preferred_width(blocks, sides + self.style.border(2) + self.style.css(10)),
            Block::List { first, items } => {
                let sides = sides + self.style.css(if first.is_some() { 20 } else { 10 });
                items.iter().map(|item| self.preferred_width(item, sides)).fold(0., f32::max)
            }
            Block::Rule | Block::PlainTable(..) => 0.,
            Block::Table(rows) => {
                let cell = |cell: &Block| {
                    let insets = self.cell_insets(false);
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
        Block::PlainTable(_, rows) => rows.iter().map(|row| text_length(row.cells())).sum(),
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
    location: Option<Location>,
}

/// The pane laid out at a width.
pub struct PlacedPane {
    paints: Vec<(Bounds<f32>, Paint)>,
    texts: Vec<PlacedText>,
    links: Vec<PlacedLink>,
    background: Hsla,
    width: f32,
    /// The height it takes, scrolled if its text is taller.
    pub height: f32,
    text_height: f32,
    /// What is under the text, and its height with the space around it.
    location: Option<(Location, f32)>,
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
        let block = Block::Text(TextKind::Loose, html_spans(&self.html, &style));
        let mut layout = Layout::new(&style, std::slice::from_ref(&block), window, cx);
        let height = layout.place_text(&block, 0., 0., self.width);
        let paints = layout.paints;
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let paints = Paint::render_all(&paints, &open, cx);
        div().relative().w(px(self.width)).h(px(height)).children(paints)
    }
}

/// Text with code and links in a pane of its own (a `JEditorPane` with `HTMLEditorKitBuilder.simple` that can't have the focus). It
/// wraps in its parent's width, and can't be selected.
#[derive(Clone, IntoElement)]
pub struct HtmlPane {
    html: SharedString,
    border: gpui::Edges<f32>,
    enabled: bool,
    open: OpenLink,
}

impl HtmlPane {
    pub fn new(html: impl Into<SharedString>, open: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        Self { html: html.into(), border: gpui::Edges::default(), enabled: true, open: Rc::new(open) }
    }

    pub fn border(mut self, border: gpui::Edges<f32>) -> Self {
        self.border = border;
        self
    }

    /// Disabled, it is gray, and its links don't open.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What it paints at a width, and its height.
    fn placed(&self, width: Pixels, window: &Window, cx: &App) -> (Vec<(Bounds<f32>, Paint)>, f32) {
        let style = Style::new(Hsla::default(), cx);
        let (text, link) = if self.enabled {
            (cx.theme().color_or("Label.foreground", 0xD1D3D9), style.link)
        } else {
            let disabled = cx.theme().color_or("EditorPane.inactiveForeground", 0x6F737A);
            (disabled, disabled)
        };
        // `code { font-size: medium }` (`LafCssProvider`) is the pane's own size.
        let code_size = cx.theme().ui_font_size;
        let style = Style { plain: true, text, link, code_text: text, code_size, ..style };
        let block = Block::Text(TextKind::Loose, html_spans(&self.html, &style));
        let mut layout = Layout::new(&style, std::slice::from_ref(&block), window, cx);
        let border = self.border;
        let bottom = layout.place_text(&block, border.left, border.top, f32::from(width) - border.left - border.right);
        (layout.paints, bottom + border.bottom)
    }
}

impl RenderOnce for HtmlPane {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let measured = self.clone();
        let room = height_for_width(move |width, window, cx| px(measured.placed(width, window, cx).1));
        let page = size_aware(move |size, window, cx| {
            let (paints, _) = self.placed(size.width, window, cx);
            let open: OpenLink = if self.enabled { self.open.clone() } else { Rc::new(|_, _, _| {}) };
            div().size_full().children(Paint::render_all(&paints, &open, cx))
        });
        div().relative().flex_none().w_full().child(room).child(div().absolute().inset_0().child(page))
    }
}

/// The spans of HTML without paragraphs and lists in it.
fn html_spans(html: &str, style: &Style) -> Vec<Span> {
    let fonts = HtmlStyle { font: style.font.clone(), bold: style.bold.clone(), color: style.text, link: style.link };
    let span = |part: html::HtmlRun| Span {
        bold: part.run.font.weight == style.bold.weight,
        italic: part.run.font.style == FontStyle::Italic,
        text: part.run.text.to_string(),
        code: part.code,
        color: (part.run.color != style.text && part.link.is_none()).then_some(part.run.color),
        link: part.link,
        ..Span::default()
    };
    html::runs(html, &fonts).into_iter().map(span).collect()
}

/// The blocks of `html` up to the end of the element it is in, which goes with them: text, paragraphs and lists.
fn html_blocks(html: &mut &str, style: &Style) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut inline = String::new();
    let flush = |inline: &mut String, blocks: &mut Vec<Block>| {
        let spans = html_spans(&std::mem::take(inline), style);
        if spans.iter().any(|span| !span.text.trim().is_empty()) {
            blocks.push(Block::Text(TextKind::Loose, spans));
        }
    };
    while let Some(start) = html.find('<') {
        let Some(end) = html[start..].find('>').map(|end| start + end) else { break };
        let tag = &html[start + 1..end];
        let name = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let is_block = matches!(name.trim_start_matches('/'), "ul" | "ol" | "li" | "p");
        inline.push_str(&html[..if is_block { start } else { end + 1 }]);
        *html = &html[end + 1..];
        if !is_block {
            continue;
        }
        flush(&mut inline, &mut blocks);
        if name.starts_with('/') {
            return blocks;
        }
        let mut children = html_blocks(html, style);
        match name.as_str() {
            "ul" | "ol" => {
                let items = children.into_iter().filter_map(|item| match item {
                    Block::Quote(blocks) => Some(blocks),
                    _ => None,
                });
                blocks.push(Block::List { first: (name == "ol").then_some(1), items: items.collect() });
            }
            // Its list takes it apart again.
            "li" => blocks.push(Block::Quote(children)),
            _ => {
                let slanted = html::attribute(tag, "style").is_some_and(|css| css.contains("italic"));
                for block in &mut children {
                    if let Block::Text(kind, spans) = block {
                        *kind = TextKind::Paragraph;
                        for span in spans {
                            span.italic |= slanted;
                            span.color = span.color.or(html::text_color(tag));
                        }
                    }
                }
                blocks.extend(children);
            }
        }
    }
    inline.push_str(html);
    *html = "";
    flush(&mut inline, &mut blocks);
    blocks
}

/// A label's HTML (`BasicHTML`), also with paragraphs and lists in it.
pub(crate) struct HtmlLabel {
    blocks: Vec<Block>,
    style: Style,
}

/// The same laid out at a width.
pub(crate) struct PlacedLabel {
    paints: Vec<(Bounds<f32>, Paint)>,
    pub size: gpui::Size<f32>,
    /// How many lines it has.
    pub lines: usize,
}

impl HtmlLabel {
    /// Whether `html` has more in it than text and line breaks.
    pub fn needed_for(html: &str) -> bool {
        ["<ul", "<ol", "<p", "<b>", "<code>", "<em>", "<span"].iter().any(|tag| html.contains(tag))
    }

    pub fn new(html: &str, size: Pixels, color: Hsla, cx: &App) -> Self {
        let style = Style { plain: true, label: true, text: color, code_text: color, code_size: size, size, ..Style::new(color, cx) };
        let mut rest = html;
        let mut blocks = Vec::new();
        while !rest.is_empty() {
            blocks.extend(html_blocks(&mut rest, &style));
        }
        Self { blocks, style }
    }

    /// Its width without line breaks (`View.getPreferredSpan`).
    pub fn natural_width(&self, window: &Window, cx: &App) -> f32 {
        let line = |layout: &Layout, block: &Block| {
            let Some((text, _)) = layout.text(block) else { return 0. };
            let lines = layout.lines(&text, f32::MAX);
            let end = |index: usize| {
                let before_empty = lines[index].breaks && lines.get(index + 1).is_none_or(|next| next.width() == 0.);
                let run = lines[index].pieces.last().map(|piece| &text.runs[piece.run]).filter(|_| before_empty);
                run.map_or(0., |run| wrapped_text::break_width(&run.font, text.size, window))
            };
            lines.iter().enumerate().map(|(index, line)| line.natural_width() + end(index)).fold(0., f32::max)
        };
        self.width(line, window, cx)
    }

    /// The width that it has at least: a label doesn't break its words (`View.getMinimumSpan`).
    pub fn least_width(&self, window: &Window, cx: &App) -> f32 {
        let words = |layout: &Layout, block: &Block| {
            let Some((text, _)) = layout.text(block) else { return 0. };
            wrapped_text::least_width(text.runs.iter().map(|run| (run.text.as_ref(), &run.font)), text.size, window)
        };
        self.width(words, window, cx)
    }

    fn width(&self, measure: impl Fn(&Layout, &Block) -> f32, window: &Window, cx: &App) -> f32 {
        fn width(layout: &Layout, blocks: &[Block], measure: &impl Fn(&Layout, &Block) -> f32) -> f32 {
            let widths = blocks.iter().map(|block| match block {
                Block::List { first, items } => {
                    let (bullets, numbers) = layout.style.list_margins();
                    let indent = layout.style.margin(if first.is_some() { numbers } else { bullets });
                    indent + items.iter().map(|item| width(layout, item, measure)).fold(0., f32::max)
                }
                block => measure(layout, block),
            });
            widths.fold(0., f32::max)
        }
        width(&Layout::new(&self.style, &self.blocks, window, cx), &self.blocks, &measure)
    }

    pub fn place(&self, width: f32, window: &Window, cx: &App) -> PlacedLabel {
        let mut layout = Layout::new(&self.style, &self.blocks, window, cx);
        let height = layout.place(&self.blocks, 0., 0., width, 0);
        let lines = layout.texts.iter().map(|text| text.lines.len()).sum();
        PlacedLabel { paints: layout.paints, size: size(width, height), lines }
    }
}

impl PlacedLabel {
    pub fn render(self, cx: &App) -> gpui::Div {
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let paints = Paint::render_all(&self.paints, &open, cx);
        div().relative().flex_none().w(px(self.size.width)).h(px(self.size.height)).children(paints)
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
            Block::PlainTable(..) | Block::Rule => {}
        }
    }
}

impl RenderOnce for MarkdownText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let documentation = Documentation { description: self.markdown, markdown: true, ..Documentation::default() };
        let mut blocks = read(&documentation, Hsla::default(), &|_, _| Vec::new());
        remove_link_icons(&mut blocks);
        let text = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        // Code has the text's size (`getCssFontDeclaration`).
        let code_size = cx.theme().ui_font_size;
        let style = Style { plain: true, text, code_text: text, code_size, ..Style::new(self.background, cx) };
        let mut layout = Layout::new(&style, &blocks, window, cx);
        let height = layout.place(&blocks, 0., 0., self.width, 0);
        let paints = layout.paints;
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let paints = Paint::render_all(&paints, &open, cx);
        div().relative().flex_none().w(px(self.width)).h(px(height)).children(paints)
    }
}

/// What a [`Page`] looks like.
pub(crate) struct PageLook {
    pub border: gpui::Edges<f32>,
    pub background: Hsla,
    /// The font of its style sheet and its size; the label's without one.
    pub font: Option<(SharedString, Pixels)>,
}

/// A page in a pane of its own (a `JEditorPane` with `HTMLEditorKitBuilder.simple`), laid out at a width.
pub(crate) struct Page {
    paints: Vec<(Bounds<f32>, Paint)>,
    texts: Vec<PlacedText>,
    size: gpui::Size<f32>,
}

impl Page {
    /// Lays out `blocks`. In a pane that is too narrow for a word in them, the page is wider than `width`.
    pub fn new(blocks: &[Block], look: &PageLook, width: f32, window: &Window, cx: &App) -> Self {
        let style = match &look.font {
            Some((family, size)) => {
                let font = crate::fonts::ui_font(family);
                Style { bold: font.clone().bold(), font, ..Style::sized(*size, look.background, cx) }
            }
            None => Style::new(look.background, cx),
        };
        let size = f32::from(style.size);
        let headings = PLAIN_HEADINGS.map(|heading| (heading * size / PLAIN_HEADINGS_FOR).floor());
        let text = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        // Code is in a `tt` there.
        let code_font = gpui::font(crate::fonts::monospaced(cx));
        let style = Style { plain: true, headings, text, code_font, code_text: text, code_size: style.size, ..style };
        let mut layout = Layout::new(&style, blocks, window, cx);
        let least = blocks.iter().map(|block| layout.least_width(block)).fold(0., f32::max);
        let border = look.border;
        let width = width.max(least + border.left + border.right);
        let bottom = layout.place(blocks, border.left, border.top, width - border.left - border.right, 0);
        Self { paints: layout.paints, texts: layout.texts, size: gpui::size(width, bottom + border.bottom) }
    }

    #[cfg(test)]
    pub fn size(&self) -> gpui::Size<f32> {
        self.size
    }

    /// The page, in a pane scrolled by `scroll`. Its text can be selected once it has the focus.
    pub fn render(&self, scroll: &ScrollHandle, focus: &FocusHandle, open: &OpenLink, window: &mut Window, cx: &mut App) -> gpui::Div {
        let texts: Vec<_> = self.texts.iter().map(PlacedText::laid_out).collect();
        let how = Selectable::new("page-text", SelectableKind::EditorPane);
        let how = Selectable { scroll: Some(scroll.clone()), focus_handle: Some(focus.clone()), ..how };
        let selection = Selection::new(how, &texts, window, cx);
        let (window, cx): (&Window, &App) = (window, cx);
        // Only what shows; before the pane was laid out, it isn't known to be lower than the window.
        let height = Some(scroll.bounds().size.height).filter(|height| *height > px(0.)).unwrap_or(window.viewport_size().height);
        let top = -f32::from(scroll.offset().y);
        let shown = |area: &Bounds<f32>| area.bottom() >= top && area.top() <= top + f32::from(height);
        let shown = self.paints.iter().enumerate().filter(|(_, (area, _))| shown(area));
        let (boxes, texts): (Vec<_>, Vec<_>) = shown.partition(|(_, (_, paint))| matches!(paint, Paint::Box { .. }));
        let whole = Paint::whole_links(&self.paints);
        let render =
            |(index, (area, paint)): (usize, &(Bounds<f32>, Paint))| paint.render(index, area, (open, &whole), Some(&selection), cx);
        let boxes = div().absolute().size_full().children(boxes.into_iter().map(render)).into_any_element();
        let texts = div().relative().size_full().children(texts.into_iter().map(render)).into_any_element();
        let page = div().relative().flex_none().w(px(self.size.width)).h(px(self.size.height));
        selection.wrap(page, Some(boxes), texts, cx)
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
        let style = Style::documentation(background, cx);
        let blocks = read(documentation, style.grayed, highlighter);
        let layout = Layout::new(&style, &blocks, window, cx);
        // The document starts with the head's line break.
        let width =
            layout.preferred_width(&blocks, 2. * (style.cut(OUTER) + style.cut(INNER))).max(width_for_length(text_length(&blocks) + 1));
        let preferred_width = (width.clamp(MIN_WIDTH, MAX_WIDTH) + f32::from(scrollbar::THICKNESS)).min(MAX_WIDTH);
        Self { blocks, style, background, preferred_width, location: documentation.location.clone() }
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn place(self, width: f32, window: &Window, cx: &App) -> PlacedPane {
        let place = |text_width: f32| {
            let mut layout = Layout::new(&self.style, &self.blocks, window, cx);
            let (mut y, mut blocks) = (VERTICAL_BORDER, self.blocks.as_slice());
            let (left, width) = (self.style.cut(OUTER), text_width - 2. * self.style.cut(OUTER));
            if let [path @ Block::Path(_), rest @ ..] = blocks {
                blocks = rest;
                y = layout.place(std::slice::from_ref(path), left + self.style.cut(INNER), y, width - 2. * self.style.cut(INNER), 0);
            }
            // The definition and the line after it are beside the description's padding.
            if let [definition @ Block::Definition(_), rest @ ..] = blocks {
                blocks = rest;
                y = layout.place(std::slice::from_ref(definition), left + self.style.cut(INNER), y, width - 2. * self.style.cut(INNER), 0);
                if let [rule @ Block::Rule, rest @ ..] = blocks {
                    blocks = rest;
                    y = layout.place(std::slice::from_ref(rule), left, y, width, 0);
                }
            }
            let height = layout.place(blocks, left + self.style.cut(INNER), y, width - 2. * self.style.cut(INNER), 0);
            ((layout.paints, layout.texts, layout.links), height)
        };
        let (mut placed, mut text_height) = place(width);
        // `DocumentationScrollPane.getPreferredSize`: the label, else as much room as over the text.
        let line = crate::gui_form::label_size("", window, cx).height as f32;
        let location = self.location.map(|location| (location, LOCATION_TOP + line.max(LOCATION_ICON) + LOCATION_BOTTOM));
        let under = location.as_ref().map_or(0., |(_, height)| *height);
        let height = (text_height + if under > 0. { under } else { VERTICAL_BORDER }).min(MAX_HEIGHT);
        if text_height + under > height && scrollbar::style(cx) == scrollbar::Style::Legacy {
            (placed, text_height) = place(width - f32::from(scrollbar::THICKNESS));
        }
        let (paints, texts, links) = placed;
        PlacedPane { paints, texts, links, background: self.background, width, height, text_height, location }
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
const ADJUST_FONT_SIZE: &str = "javadoc.adjust.font.size";
const RESTORE_SIZE: &str = "javadoc.restore.size";
const COPY: &str = "QuickDocCopy";
const EDIT_SOURCE: &str = "Documentation.EditSource";
const SHOW_IN_COMPLETION: &str = "Documentation.ToggleAutoShow";

/// What the menu of a popup with documentation depends on.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuState {
    /// `isShowQuickDocOnMouseOverElement`.
    pub shows_on_hover: bool,
    /// Beside a list of suggestions, whether it shows there by itself (`AUTO_POPUP_JAVADOC_INFO`).
    pub shows_in_completion: Option<bool>,
    /// Whether the user has resized it.
    pub resized: bool,
    /// Whether some of its text is selected.
    pub selected: bool,
}

/// What the menu of a popup with documentation can do.
pub enum MenuChoice {
    /// Switches [`MenuState::shows_on_hover`].
    ShowOnHover,
    /// Switches [`MenuState::shows_in_completion`].
    ShowInCompletion,
    /// Shows [`crate::documentation_font_size::FontSizePopup`].
    AdjustFontSize,
    RestoreSize,
    /// Calls [`PaneState::copy`].
    Copy,
}

impl MenuChoice {
    pub fn of(id: &str) -> Option<Self> {
        match id {
            SHOW_ON_HOVER => Some(Self::ShowOnHover),
            SHOW_IN_COMPLETION => Some(Self::ShowInCompletion),
            ADJUST_FONT_SIZE => Some(Self::AdjustFontSize),
            RESTORE_SIZE => Some(Self::RestoreSize),
            COPY => Some(Self::Copy),
            _ => None,
        }
    }
}

/// The text `message` of an action.
fn action_text(message: &str, cx: &App) -> String {
    let text = ActionTexts::message("messages.ActionsBundle", &format!("action.{message}.text"), &[], cx).unwrap_or_default();
    crate::mnemonic::extract_mnemonic(&text)
}

/// An action of the group `Documentation.PrimaryGroup`.
struct PrimaryAction {
    id: &'static str,
    text: String,
    icon: Option<SharedString>,
    shortcut: Option<SharedString>,
    enabled: bool,
}

/// What shows of the group, for a pane with text selected or not, and with a source to go to or none. There is no page to view, which
/// leaves that out.
fn primary_actions(selected: bool, source: bool, cx: &App) -> Vec<PrimaryAction> {
    let action = |id: &'static str, message: &str, icon: &str, shortcut: &str, enabled| PrimaryAction {
        id,
        text: action_text(message, cx),
        icon: jolt_icons::action_icon(icon).map(Into::into),
        shortcut: ActionShortcuts::text(shortcut, cx),
        enabled,
    };
    let copy = selected.then(|| action(COPY, COPY, "AllIcons.Actions.Copy", "$Copy", true));
    // There is nowhere to go: links open in the browser.
    let back = action("Back", "Documentation.Back", "AllIcons.Actions.Back", "Back", false);
    let forward = action("Forward", "Documentation.Forward", "AllIcons.Actions.Forward", "Forward", false);
    let source = source.then(|| action(EDIT_SOURCE, EDIT_SOURCE, "AllIcons.Actions.EditSource", "EditSource", true));
    copy.into_iter().chain([back, forward]).chain(source).collect()
}

/// The menu (`gearActions` of `DocumentationPopupUI`).
pub fn menu(state: MenuState, cx: &App) -> Vec<ListEntry> {
    let MenuState { shows_on_hover, shows_in_completion, resized, selected } = state;
    let code_insight = |key: &str| ActionTexts::message("messages.CodeInsightBundle", key, &[], cx).unwrap_or_default();
    let open = ListItem::new("OpenInToolWindow", code_insight("action.Documentation.OpenInToolWindow.text"));
    let open = ListItem { shortcut: ActionShortcuts::text("QuickJavaDoc", cx), ..open };
    let in_popup = ListItem::new("ToggleShowInPopup", action_text("Documentation.ToggleShowInPopup", cx));
    let mut entries = vec![
        ListEntry::Item(open.unported()),
        ListEntry::Item(in_popup.toggle(true).unported()),
        ListEntry::Item(ListItem::new(SHOW_ON_HOVER, code_insight(SHOW_ON_HOVER)).toggle(shows_on_hover)),
    ];
    // `ToggleAutoShowAction`.
    let in_completion = |shows| ListItem::new(SHOW_IN_COMPLETION, action_text(SHOW_IN_COMPLETION, cx)).toggle(shows);
    entries.extend(shows_in_completion.map(|shows| ListEntry::Item(in_completion(shows))));
    entries.push(ListEntry::Item(ListItem::new(ADJUST_FONT_SIZE, code_insight(ADJUST_FONT_SIZE))));
    if resized {
        entries.push(ListEntry::Item(ListItem::new(RESTORE_SIZE, code_insight(RESTORE_SIZE))));
    }
    entries.push(ListEntry::Separator);
    // The popup has a button for the source.
    entries.extend(primary_actions(selected, false, cx).into_iter().map(|PrimaryAction { id, text, icon, shortcut, enabled }| {
        let item = ListItem { shortcut, ..ListItem::new(id, text).enabled(enabled) };
        ListEntry::Item(match icon {
            Some(icon) => item.icon(icon),
            None => item,
        })
    }));
    crate::list_popup::shown_icons(entries, cx)
}

/// Goes to where what is documented is defined.
pub type EditSource = Rc<dyn Fn(&mut Window, &mut App)>;

/// How far a pane is scrolled, which of its links is chosen, and what can be done with it.
pub struct PaneState {
    handle: ScrollHandle,
    bar: Entity<Scrollbar>,
    link: Cell<Option<usize>>,
    /// What to focus it by, if it can have the focus.
    focus: Option<FocusHandle>,
    wheel: Rc<Cell<crate::wheel::Wheel>>,
    /// The menu that a right click shows.
    menu: Entity<ContextMenu>,
    /// Its text, once it was drawn.
    text: Rc<RefCell<Option<Entity<SelectableText>>>>,
    source: Option<EditSource>,
}

impl PaneState {
    pub fn new(cx: &mut App) -> Self {
        let handle = ScrollHandle::new();
        let bar = scrollbar::for_handle(&handle, cx);
        Self {
            handle,
            bar,
            link: Cell::new(None),
            focus: None,
            wheel: Rc::default(),
            menu: cx.new(|_| ContextMenu::default()),
            text: Rc::default(),
            source: None,
        }
    }

    /// One of something with a source (`DocumentationEditSourceAction`): there is a button and an entry of the menu to go to it.
    pub fn with_source(self, source: Option<EditSource>) -> Self {
        Self { source, ..self }
    }

    /// `DocumentationEditSourceAction`: goes to the source. False without one.
    pub fn edit_source(&self, window: &mut Window, cx: &mut App) -> bool {
        self.source.clone().inspect(|source| source(window, cx)).is_some()
    }

    /// One that can have the focus: its text can be selected and copied.
    pub fn focused_by(self, focus: FocusHandle) -> Self {
        Self { focus: Some(focus), ..self }
    }

    /// Whether the menu of a right click shows, which has the keys then.
    pub fn menu_is_open(&self, cx: &App) -> bool {
        self.menu.read(cx).is_open()
    }

    /// Whether some of its text is selected.
    pub fn has_selection(&self, cx: &App) -> bool {
        self.text.borrow().as_ref().is_some_and(|text| !text.read(cx).selected_text().is_empty())
    }

    /// `CopyQuickDocAction`.
    pub fn copy(&self, cx: &mut App) {
        copy(&self.text, cx);
    }

    /// `PopupHandler.installPopupMenu` with `Documentation.PrimaryGroup`.
    fn shows_menu(&self) -> impl Fn(gpui::Point<Pixels>, &mut Window, &mut App) + 'static {
        let (menu, text, source) = (self.menu.clone(), self.text.clone(), self.source.clone());
        move |position, window, cx| {
            let selected = text.borrow().as_ref().is_some_and(|text| !text.read(cx).selected_text().is_empty());
            let item = |PrimaryAction { id, text, icon, shortcut, enabled }| {
                let icon = icon.map_or(MenuIcon::None, MenuIcon::Path);
                MenuEntry::Item(MenuItem { icon, shortcut, enabled, ..MenuItem::new(id, text) })
            };
            let entries = popup_menu::shown_icons(primary_actions(selected, source.is_some(), cx).into_iter().map(item).collect(), cx);
            let (text, source) = (text.clone(), source.clone());
            let chosen =
                move |_: &mut ContextMenu, id: SharedString, window: &mut Window, cx: &mut gpui::Context<ContextMenu>| match &source {
                    Some(edit) if id == EDIT_SOURCE => edit(window, cx),
                    _ => copy(&text, cx),
                };
            menu.update(cx, |menu, cx| ContextMenu::show(menu, |menu| menu, entries, position, chosen, window, cx));
        }
    }

    /// Scrolls down, or up by less than nothing, no further than there is text.
    fn scroll_by(&self, distance: f32) {
        let offset = self.handle.offset();
        let bottom = f32::from(self.handle.max_offset().y);
        let y = (distance - f32::from(offset.y)).clamp(0., bottom.max(0.));
        self.handle.set_offset(point(offset.x, px(-y)));
    }
}

fn copy(text: &RefCell<Option<Entity<SelectableText>>>, cx: &mut App) {
    let text = text.borrow().as_ref().map(|text| text.read(cx).selected_text()).filter(|text| !text.is_empty());
    if let Some(text) = text {
        crate::clipboard::write(text, cx);
    }
}

/// `DocumentationLinkHighlightPainter`: dots a pixel wide and a pixel apart around a link.
fn outline(area: Bounds<f32>, color: Hsla) -> gpui::AnyElement {
    let paint = move |pane: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let origin = pane.origin.map(f32::from);
        // `drawRect` with a pixel less than the size.
        let (left, top) = (origin.x + area.left().floor(), origin.y + area.top().floor());
        let (right, bottom) = (left + (area.size.width + 0.5).floor() - 1., top + (area.size.height + 0.5).floor() - 1.);
        let path = [
            Segment::Move(left, top),
            Segment::Line(right, top),
            Segment::Line(right, bottom),
            Segment::Line(left, bottom),
            Segment::Close,
        ];
        let stroke = Stroke { cap: Cap::Butt, ..Stroke::new(color, 1.).dashed(1., 1.) };
        let paint = java2d::Paint { fill: None, stroke: Some(stroke), normalize: StrokeControl::Normalize };
        java2d::paint_path(&path, paint, pane, window, cx);
    };
    canvas(|_, _, _| {}, paint).absolute().top_0().left_0().size_full().into_any_element()
}

impl PlacedPane {
    /// What a key does in the pane with the focus: `DocumentationScrollPane.keyboardActions`, and the actions of
    /// `DocumentationLinkHandler`. Returns whether it is one of them.
    pub fn key(&self, state: &PaneState, stroke: &Keystroke, open: &OpenLink, window: &mut Window, cx: &mut App) -> bool {
        let modifiers = stroke.modifiers;
        if modifiers.alt || modifiers.platform {
            return false;
        }
        // `JBScrollBar.getUnitIncrement`, the size of the view's font, and `getBlockIncrement`.
        let (unit, block) = (f32::from(cx.theme().ui_font_size), self.height);
        match (stroke.key.as_str(), modifiers.control, modifiers.shift) {
            ("up", false, false) => state.scroll_by(-unit),
            ("down", false, false) => state.scroll_by(unit),
            ("pageup", false, false) => state.scroll_by(-block),
            ("pagedown", false, false) => state.scroll_by(block),
            ("home", true, false) => state.scroll_by(f32::MIN),
            ("end", true, false) => state.scroll_by(f32::MAX),
            // They scroll it sideways, where it has nothing more.
            ("left" | "right", false, false) => {}
            ("tab", false, back) => self.choose_link(state, back),
            ("enter", false, false) => {
                if let Some(chosen) = state.link.get().and_then(|index| self.links.get(index)) {
                    open(&chosen.link, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Goes to the next link or the one before (`DocumentationEditorPane.highlightLink`), and scrolls to where it starts.
    fn choose_link(&self, state: &PaneState, back: bool) {
        let count = self.links.len();
        let next = match (state.link.get(), back) {
            _ if count == 0 => return,
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        };
        state.link.set(Some(next));
        let (top, height) = self.links[next].line;
        let shown = -f32::from(state.handle.offset().y);
        let above = top - shown;
        let below = top + height - (shown + self.height);
        if above < 0. {
            state.scroll_by(above);
        } else if below > 0. {
            state.scroll_by(below);
        }
    }

    /// The label under the text, `buttons` from the right.
    fn location_label(&self, buttons: f32, window: &Window, cx: &App) -> Option<gpui::Div> {
        let (location, height) = self.location.as_ref()?;
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let left = LOCATION_LEFT + LOCATION_ICON + LOCATION_ICON_GAP;
        let width = (self.width - left - LOCATION_RIGHT - buttons).max(0.);
        let text = crate::text_metrics::trim_center(&location.text, LOCATION_TRIM, width, &font, theme.ui_font_size, window);
        let tooltip = (text != location.text.as_ref()).then(|| location.text.clone());
        let line = height - LOCATION_TOP - LOCATION_BOTTOM;
        // Centered on the text in whole points, as Swing's layoutCompoundLabel has it.
        let icon_top = (line as i32 / 2 - LOCATION_ICON as i32 / 2) as f32;
        let icon = crate::icon::icon(location.icon.clone()).size(px(LOCATION_ICON));
        let icon = div().flex_none().pt(px(icon_top)).child(icon);
        let label = crate::gui_form::plain_label_box(text.into(), line as i32, theme.color_or("Label.foreground", 0xD1D3D9), cx);
        let label = div().relative().w(px(width)).h(px(line)).child(label);
        let label = match tooltip {
            Some(tooltip) => crate::help_tooltip::tipped("documentation-location", tooltip, label).into_any_element(),
            None => label.into_any_element(),
        };
        let row = div().absolute().left_0().bottom(px(LOCATION_BOTTOM)).h(px(line)).pl(px(LOCATION_LEFT));
        Some(row.flex().items_start().gap(px(LOCATION_ICON_GAP)).child(icon).child(label))
    }

    /// Without `menu` the button in the corner has nothing to open.
    pub fn render(&self, state: &PaneState, open: &OpenLink, menu: Option<&OpenMenu>, window: &mut Window, cx: &mut App) -> gpui::Div {
        let selection = state.focus.clone().map(|focus| {
            let texts = self.texts.iter().map(PlacedText::laid_out);
            let how = Selectable::new("documentation-text", SelectableKind::Documentation);
            let how = Selectable { scroll: Some(state.handle.clone()), focus_handle: Some(focus), ..how };
            Selection::new(how, &texts.collect::<Vec<_>>(), window, cx)
        });
        *state.text.borrow_mut() = selection.as_ref().map(Selection::text);
        let (window, cx): (&Window, &App) = (window, cx);
        let shown = -f32::from(state.handle.offset().y);
        let shown = shown - self.height..shown + 2. * self.height;
        let visible = |(_, (area, _)): &(usize, &(Bounds<f32>, Paint))| area.bottom() > shown.start && area.top() < shown.end;
        // The boxes are behind what is selected, and the outline is behind them.
        let (boxes, texts): (Vec<_>, Vec<_>) =
            self.paints.iter().enumerate().filter(visible).partition(|(_, (_, paint))| matches!(paint, Paint::Box { .. }));
        let whole = Paint::whole_links(&self.paints);
        let render =
            |(index, (area, paint)): (usize, &(Bounds<f32>, Paint))| paint.render(index, area, (open, &whole), selection.as_ref(), cx);
        let chosen = state.link.get().and_then(|index| self.links.get(index));
        let outline = chosen.map(|chosen| outline(chosen.area, cx.theme().color_or("EditorPane.selectionBackground", 0x2E436E)));
        let boxes = div().absolute().size_full().children(outline).children(boxes.into_iter().map(render));
        let texts = div().relative().size_full().children(texts.into_iter().map(render));
        // The label is at the bottom of a pane with room left (`BorderLayout.SOUTH`).
        let under = self.location.as_ref().map_or(0., |(_, height)| *height);
        let text_height = if under > 0. { (self.text_height + under).max(self.height) } else { self.text_height };
        let text = div().relative().w_full().h(px(text_height));
        let text = match selection {
            Some(selection) => selection.wrap(text, Some(boxes.into_any_element()), texts, cx),
            None => text.child(boxes).child(texts),
        };
        let buttons = MORE_BUTTON.0 * if state.source.is_some() { 2. } else { 1. };
        let text = text.children(self.location_label(buttons + MORE_BUTTON_MARGIN.0, window, cx));
        let (shows_menu, pane) = (Rc::new(state.shows_menu()), state.handle.clone());
        let menu_at_mouse = shows_menu.clone();
        // `ShowPopupMenuAction`, in the middle of what shows (`guessBestPopupLocation`).
        let menu_in_middle = move |action: &crate::PerformAction, window: &mut Window, cx: &mut App| {
            if action.id == crate::SHOW_CONTEXT_MENU { shows_menu(pane.bounds().center(), window, cx) } else { cx.propagate() }
        };
        let view = div()
            .id("documentation")
            .on_action(menu_in_middle)
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&state.handle)
            .on_mouse_down(MouseButton::Right, move |event, window, cx| menu_at_mouse(event.position, window, cx))
            .child(text);
        // Its menu: the documentation tool window, the font size and other settings.
        let text = ActionTexts::message("messages.ActionsBundle", "group.MoreActionGroup.text", &[], cx).unwrap_or_default();
        let more = ActionButton::new("documentation-more", "expui/general/moreVertical.svg").size(px(MORE_BUTTON.1));
        let more = more.help(HelpTooltip::new(text));
        let more = match menu.cloned() {
            Some(open) => more.on_click_bounds(move |bounds, window, cx| {
                // The button is wider than what is drawn of it.
                let inset = px((MORE_BUTTON.0 - MORE_BUTTON.1) / 2.);
                let left = point(bounds.left() - inset, bounds.top());
                open(Bounds::new(left, size(px(MORE_BUTTON.0), bounds.size.height)), window, cx)
            }),
            None => more,
        };
        let edit = state.source.clone().map(|source| {
            let help = HelpTooltip::new(action_text(EDIT_SOURCE, cx)).shortcut(ActionShortcuts::text("EditSource", cx));
            let icon = jolt_icons::action_icon("AllIcons.Actions.EditSource").unwrap_or_default();
            let edit = ActionButton::new("documentation-source", icon).size(px(MORE_BUTTON.1)).help(help);
            edit.on_click(move |_, window, cx| source(window, cx))
        });
        let more = div()
            .absolute()
            .right(px(MORE_BUTTON_MARGIN.0))
            .bottom(px(MORE_BUTTON_MARGIN.1))
            .w(px(buttons))
            .h(px(MORE_BUTTON.1))
            .flex()
            .justify_around()
            .bg(self.background)
            // It isn't the text's.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(edit)
            .child(more);
        let more = if menu.is_some() { more.into_any_element() } else { more.unported().into_any_element() };
        scrollbar::vertical_pane_over_corner(view, &state.handle, &state.bar, px(MORE_BUTTON.1 + MORE_BUTTON_MARGIN.1 + BAR_GAP), cx)
            .w(px(self.width))
            .h(px(self.height))
            .bg(self.background)
            .child(crate::documentation_font_size::changed_by_wheel(state.wheel.clone()))
            .child(more)
            .children(state.menu.read(cx).render(window))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Modifiers, MouseButton, MouseDownEvent, Render, TestAppContext, VisualTestContext};

    use super::*;

    /// A pane with the focus, a hundred pixels high.
    struct Pane {
        pane: PlacedPane,
        state: PaneState,
        opened: Rc<RefCell<Vec<SharedString>>>,
        moved: usize,
    }

    impl Pane {
        fn new(markdown: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let documentation = Documentation { description: markdown.into(), markdown: true, ..Documentation::default() };
            let pane = DocumentationPane::new(&documentation, gpui::white(), &|_, _| Vec::new(), window, cx);
            let pane = PlacedPane { height: 100., ..pane.place(400., window, cx) };
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Self { pane, state: PaneState::new(cx).focused_by(focus), opened: Rc::default(), moved: 0 }
        }

        fn open(&self) -> OpenLink {
            let opened = self.opened.clone();
            Rc::new(move |link, _, _| opened.borrow_mut().push(link.clone()))
        }
    }

    impl Render for Pane {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let open = self.open();
            let moves = cx.listener(|this, _: &MouseDownEvent, _, _| this.moved += 1);
            div().size_full().on_mouse_down(MouseButton::Left, moves).child(self.pane.render(&self.state, &open, None, window, cx))
        }
    }

    fn pane(markdown: &'static str, cx: &mut TestAppContext) -> (Entity<Pane>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
            crate::clipboard::keep_private(None, cx);
        });
        let (pane, cx) = cx.add_window_view(|window, cx| Pane::new(markdown, window, cx));
        cx.run_until_parked_with_frame();
        (pane, cx)
    }

    /// Whether the pane has a use for the key, which link is chosen after it, and how far the pane is scrolled.
    fn key(pane: &Entity<Pane>, key: &'static str, cx: &mut VisualTestContext) -> (bool, Option<usize>, f32) {
        let stroke = Keystroke::parse(key).expect("a key");
        let taken = pane.update_in(cx, |this, window, cx| {
            let taken = this.pane.key(&this.state, &stroke, &this.open(), window, cx);
            cx.notify();
            taken
        });
        cx.run_until_parked_with_frame();
        pane.read_with(cx, |this, _| (taken, this.state.link.get(), -f32::from(this.state.handle.offset().y)))
    }

    /// A right click shows a menu that has the keys. It copies what is selected, if there is something.
    #[gpui::test]
    fn a_right_click_shows_a_menu(cx: &mut TestAppContext) {
        let (pane, mut cx) = pane("Some words", cx);
        let cx = &mut cx;
        let right_click = |cx: &mut VisualTestContext| {
            cx.simulate_mouse_down(point(px(30.), px(20.)), MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(point(px(30.), px(20.)), MouseButton::Right, Modifiers::none());
            cx.run_until_parked();
            pane.read_with(cx, |this, cx| (this.state.menu_is_open(cx), this.state.has_selection(cx)))
        };
        let ids = |selected, cx: &App| primary_actions(selected, false, cx).iter().map(|action| action.id).collect::<Vec<_>>();
        cx.update(|_, cx| assert_eq!((ids(false, cx), ids(true, cx)), (vec!["Back", "Forward"], vec![COPY, "Back", "Forward"])));
        assert_eq!(right_click(cx), (true, false));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!pane.read_with(cx, |this, cx| this.state.menu_is_open(cx)));
        cx.simulate_keystrokes("secondary-a");
        // It keeps what is selected.
        assert_eq!(right_click(cx), (true, true));
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        assert!(!pane.read_with(cx, |this, cx| this.state.menu_is_open(cx)));
        assert_eq!(cx.update(|_, cx| crate::clipboard::read(cx)).as_deref(), Some("Some words"));
    }

    #[gpui::test]
    fn the_menu_opens_with_the_keyboard(cx: &mut TestAppContext) {
        let (pane, mut cx) = pane("Some words", cx);
        let cx = &mut cx;
        cx.dispatch_action(crate::PerformAction { id: crate::SHOW_CONTEXT_MENU.into() });
        cx.run_until_parked_with_frame();
        assert!(pane.read_with(cx, |this, cx| this.state.menu_is_open(cx)));
        // The pane is 400 wide and 100 high.
        assert_eq!(cx.update(|_, cx| popup_menu::open_places(cx)), [point(px(200.), px(50.))]);
    }

    #[gpui::test]
    fn the_wheel_over_the_text_changes_the_font_size(cx: &mut TestAppContext) {
        use crate::documentation_font_size::WheelChangesFontSize;
        let (_pane, mut cx) = pane("One\n\nTwo", cx);
        let cx = &mut cx;
        cx.update(|_, cx| cx.set_global(WheelChangesFontSize(|_| true)));
        let modifiers = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(10.)));
        cx.simulate_event(gpui::ScrollEvent { position: point(px(30.), px(20.)), delta, modifiers, ..Default::default() });
        assert_eq!(cx.update(|_, cx| DocumentationFontSize::get(cx).pixels()), px(14.));
    }

    const LINKS: &str =
        "A [link](https://a) and [one *more*](https://b).\n\nOne\n\nTwo\n\nThree\n\nFour\n\n| A | B |\n| - | - |\n| x | [y](https://c) |\n";

    #[gpui::test]
    fn tab_goes_round_the_links_and_enter_opens_them(cx: &mut TestAppContext) {
        let (pane, mut cx) = pane(LINKS, cx);
        let cx = &mut cx;
        assert_eq!(key(&pane, "enter", cx), (true, None, 0.));
        assert_eq!(key(&pane, "tab", cx), (true, Some(0), 0.));
        key(&pane, "enter", cx);
        assert_eq!(key(&pane, "tab", cx), (true, Some(1), 0.));
        // It scrolls until the link's line shows.
        let (_, last, down) = key(&pane, "tab", cx);
        let (top, height) = pane.read_with(cx, |this, _| this.pane.links[2].line);
        assert_eq!((last, down), (Some(2), top + height - 100.));
        key(&pane, "enter", cx);
        let first = pane.read_with(cx, |this, _| this.pane.links[0].line.0);
        assert_eq!(key(&pane, "tab", cx), (true, Some(0), first));
        assert_eq!(key(&pane, "shift-tab", cx), (true, Some(2), down));
        let opened = pane.read_with(cx, |this, _| this.opened.borrow().clone());
        assert_eq!(opened, ["https://a", "https://c"]);
        pane.update_in(cx, |this, _, cx| this.state = PaneState::new(cx));
        assert_eq!(key(&pane, "shift-tab", cx).1, Some(2));
    }

    /// The mouse over a link's icon underlines its text too, on each of its lines (`JBHtmlEditorKit.LinkUnderlineListener`).
    #[gpui::test]
    fn the_icon_is_a_part_of_its_link(cx: &mut TestAppContext) {
        let (pane, mut cx) = pane("Some words, then [a link that goes on in the next line](https://a) and more", cx);
        let cx = &mut cx;
        let placed = |icon: bool, cx: &VisualTestContext| {
            pane.read_with(cx, |this, _| {
                let is_wanted = |paint: &&(Bounds<f32>, Paint)| match &paint.1 {
                    Paint::Icon { .. } => icon,
                    Paint::Text { link, .. } => !icon && link.is_some(),
                    Paint::Box { .. } => false,
                };
                this.pane.paints.iter().filter(is_wanted).map(|(area, _)| *area).collect::<Vec<_>>()
            })
        };
        let (icons, texts) = (placed(true, cx), placed(false, cx));
        let lines: std::collections::BTreeSet<i32> = texts.iter().map(|area| area.top() as i32).collect();
        assert_eq!((icons.len(), lines.len()), (1, 2));
        let color = cx.update(|_, cx| cx.theme().color_or("Link.activeForeground", 0x548AF7));
        let mut underlined = |at: gpui::Point<f32>| {
            cx.simulate_mouse_move(at.map(px), None, Modifiers::none());
            cx.run_until_parked_with_frame();
            cx.update(|window, _| window.painted_quads().iter().filter(|quad| quad.background == color.into()).count())
        };
        let below = point(5., 95.);
        assert_eq!([underlined(below), underlined(icons[0].center()), underlined(below)], [0, texts.len(), 0]);
        assert_eq!(underlined(texts[0].center()), texts.len());
    }

    #[gpui::test]
    fn keys_scroll(cx: &mut TestAppContext) {
        let (pane, mut cx) = pane(LINKS, cx);
        let cx = &mut cx;
        let unit = cx.update(|_, cx| f32::from(cx.theme().ui_font_size));
        let bottom = pane.read_with(cx, |this, _| f32::from(this.state.handle.max_offset().y));
        for (stroke, scrolled) in [
            ("down", unit),
            ("down", 2. * unit),
            ("up", unit),
            ("right", unit),
            ("pagedown", (unit + 100.).min(bottom)),
            ("ctrl-end", bottom),
            ("pageup", bottom - 100.),
            ("ctrl-home", 0.),
        ] {
            assert_eq!(key(&pane, stroke, cx), (true, None, scrolled), "{stroke}");
        }
        // These are for the text, or for the application.
        for stroke in ["home", "end", "shift-down", "cmd-c", "alt-right", "a"] {
            assert!(!key(&pane, stroke, cx).0, "{stroke}");
        }
    }

    fn press(at: (f32, f32), cx: &mut VisualTestContext) {
        let event = MouseDownEvent { position: point(px(at.0), px(at.1)), click_count: 1, first_mouse: false, ..Default::default() };
        cx.simulate_event(event);
    }

    #[gpui::test]
    fn a_drag_selects_over_blocks_unless_it_starts_beside_the_text(cx: &mut TestAppContext) {
        let (pane, mut cx) = pane("A [link](https://a).\n\n- One\n- Two\n\nThe end.", cx);
        let cx = &mut cx;
        pane.update_in(cx, |this, _, cx| {
            this.pane.height = 200.;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let lines = pane.read_with(cx, |this, _| this.pane.texts.iter().map(|text| (text.at.x, text.at.y)).collect::<Vec<_>>());
        let [first, one, two, end] = lines[..] else { panic!("{lines:?}") };
        press((first.0 + 1., first.1 + 8.), cx);
        cx.simulate_mouse_move(point(px(two.0 + 100.), px(two.1 + 8.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point(px(two.0 + 100.), px(two.1 + 8.)), MouseButton::Left, Modifiers::default());
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("secondary-c");
        let copied = |cx: &mut VisualTestContext| cx.update(|_, cx| crate::clipboard::read(cx));
        assert_eq!(copied(cx).as_deref(), Some("A link.\nOne\nTwo"));
        assert_eq!(pane.read_with(cx, |this, _| (this.moved, this.opened.borrow().len())), (0, 0));
        for (at, moves) in [
            ((one.0 + 100., one.1 + 8.), true),
            // The space above a block is its start, that below it its end.
            ((first.0 + 1., 2.), false),
            ((end.0 + 10., end.1 + 60.), true),
            ((first.0 - 6., first.1 + 8.), false),
            ((end.0 + 10., end.1 + 8.), false),
        ] {
            pane.update_in(cx, |this, _, _| this.moved = 0);
            press(at, cx);
            cx.simulate_mouse_up(point(px(at.0), px(at.1)), MouseButton::Left, Modifiers::default());
            assert_eq!(pane.read_with(cx, |this, _| this.moved == 1), moves, "{at:?}");
        }
        cx.simulate_keystrokes("secondary-a secondary-c");
        assert_eq!(copied(cx).as_deref(), Some("A link.\nOne\nTwo\nThe end."));
    }

    fn blocks(markdown: &str) -> Vec<Block> {
        let documentation = Documentation { description: markdown.into(), markdown: true, ..Documentation::default() };
        read(&documentation, Hsla::default(), &|_, _| Vec::new())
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
    fn code_is_highlighted_as_set() {
        let color = gpui::red();
        let keywords = |_: Option<&str>, code: &str| {
            let found = ["fn", "let"].into_iter().filter_map(|word| code.find(word).map(|start| start..start + word.len()));
            found.map(|range| CodeSpan { range, color: Some(color), bold: true, italic: false }).collect::<Vec<_>>()
        };
        let read = |settings: &[(&'static str, &str)]| {
            crate::advanced_settings::load(settings.iter().copied());
            let documentation =
                Documentation { description: "`fn f`\n\n```\nlet a\n```".into(), markdown: true, ..Documentation::default() };
            let blocks = read(&documentation, Hsla::default(), &keywords);
            crate::advanced_settings::load([]);
            let [Block::Text(_, inline), Block::Code(code)] = &blocks[..] else { panic!("{blocks:?}") };
            let texts = |spans: &[Span]| spans.iter().map(|span| span.text.clone()).collect::<Vec<_>>();
            assert!(inline.iter().all(|span| span.code));
            assert_eq!(inline[0].color.is_some(), inline.len() > 1);
            (texts(inline), texts(code))
        };
        let texts = |parts: &[&str]| parts.iter().map(|part| part.to_string()).collect::<Vec<_>>();
        assert_eq!(read(&[]), (texts(&["fn f"]), texts(&["let", " a"])));
        assert_eq!(read(&[(INLINE_CODE.id, "SEMANTIC_HIGHLIGHTING")]), (texts(&["fn", " f"]), texts(&["let", " a"])));
        assert_eq!(read(&[(HIGHLIGHT_CODE_BLOCKS.id, "false")]), (texts(&["fn f"]), texts(&["let a"])));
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
        assert_eq!(
            read(&documentation, Hsla::default(), &highlighter),
            vec![definition, Block::Rule, Block::Text(TextKind::Paragraph, vec![span("b c")])]
        );
    }

    #[test]
    fn a_path_is_above_the_definition() {
        let documentation = Documentation { path: Some("a::b".into()), definition: Some("c".into()), ..Documentation::default() };
        assert_eq!(
            read(&documentation, Hsla::default(), &|_, _| Vec::new()),
            vec![Block::Path(vec![span("a::b")]), Block::Definition(vec![span("c")])]
        );
    }

    #[test]
    fn widths_follow_the_length_of_the_text() {
        assert_eq!(width_for_length(10), 300.);
        assert_eq!(width_for_length(340), 335.);
        assert_eq!(width_for_length(5000), 500.);
    }
}
