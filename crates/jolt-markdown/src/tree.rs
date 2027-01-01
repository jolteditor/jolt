// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/at/MarkdownAtPathLexer.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/testlink/TestLinkSequentialParser.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/MarkdownActionUtil.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/BaseToggleStateAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/CreateOrChangeListActionGroup.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/MarkdownCreateLinkAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelImpl.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleBoldAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleCodeSpanAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleItalicAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleStrikethroughAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/floating/MarkdownFloatingToolbar.kt

//! What a Markdown text consists of, by places in it: what IntelliJ's actions look up in its syntax tree.

use std::ops::Range;

use pulldown_cmark::{BrokenLink, CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Strong,
    Emphasis,
    Strikethrough,
    CodeSpan,
    /// Code between fences.
    Fence,
    /// Code by its indentation.
    IndentedCode,
    Html,
    /// `[text](address)`, also after a picture's `!`.
    InlineLink,
    /// A link's `[text]`.
    LinkText,
    LinkDestination,
    /// Links of other kinds: to a definition, between `<` and `>`, an address in the text, `@path`, and `[@test] path`'s path.
    OtherLink,
    Image,
    Paragraph,
    /// With its level.
    Heading(u8),
    Quote,
    Item,
    Table,
    Cell,
    Other,
}

impl Kind {
    pub fn is_link(self) -> bool {
        matches!(self, Self::InlineLink | Self::LinkText | Self::LinkDestination | Self::OtherLink | Self::Image)
    }

    fn is_block(self) -> bool {
        !matches!(self, Self::Strong | Self::Emphasis | Self::Strikethrough | Self::CodeSpan) && !self.is_link()
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: Kind,
    pub range: Range<usize>,
    /// How long the signs at both its ends are.
    pub sign: usize,
    /// From its first to its last inline part.
    pub text: Option<Range<usize>>,
}

impl Node {
    pub fn contains(&self, at: usize) -> bool {
        self.range.contains(&at)
    }

    /// `getContentRange`: without its signs.
    pub fn content(&self) -> Range<usize> {
        self.range.start + self.sign..self.range.end.saturating_sub(self.sign).max(self.range.start + self.sign)
    }
}

pub struct Tree {
    // ASCII byte and character indices coincide.
    offsets: Option<Vec<usize>>,
    pub text: Vec<char>,
    /// Each before what is in it.
    pub nodes: Vec<Node>,
}

impl Tree {
    pub fn byte_to_char(&self, byte: usize) -> usize {
        self.offsets.as_ref().map_or(byte, |offsets| offsets.binary_search(&byte).expect("invalid UTF-8 boundary"))
    }

    pub fn char_to_byte(&self, index: usize) -> usize {
        self.offsets.as_ref().map_or(index, |offsets| offsets[index])
    }

    pub fn parse(source: &str) -> Self {
        let offsets = (!source.is_ascii()).then(|| source.char_indices().map(|(at, _)| at).chain([source.len()]).collect());
        let text: Vec<char> = source.chars().collect();
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        // A link counts as one without its definition too.
        let mut missing = |_: BrokenLink| Some((CowStr::Borrowed(""), CowStr::Borrowed("")));
        let parser = Parser::new_with_broken_link_callback(source, options, Some(&mut missing)).into_offset_iter();
        let mut tree = Self { offsets, text, nodes: Vec::new() };
        let mut open: Vec<usize> = Vec::new();
        // The text of an item without blank lines around it, which the parser doesn't say is a paragraph.
        let mut loose: Option<usize> = None;
        for (event, bytes) in parser {
            let range = tree.byte_to_char(bytes.start)..tree.byte_to_char(bytes.end);
            let (kind, sign, is_open) = match &event {
                Event::Start(tag) => (Self::kind(tag), Self::sign(tag, &tree.text[range.start.min(tree.text.len())..]), true),
                Event::End(end) => {
                    if Self::is_block_end(end) {
                        loose = None;
                    }
                    open.pop();
                    continue;
                }
                Event::Code(_) => (Some(Kind::CodeSpan), tree.run(range.start, '`'), false),
                _ => (None, 0, false),
            };
            let is_block = is_open && kind.is_none_or(Kind::is_block);
            let kind = kind.unwrap_or(Kind::Other);
            if is_block {
                loose = None;
            } else if !matches!(event, Event::TaskListMarker(_) | Event::Rule | Event::Html(_)) {
                let around = open.last().copied();
                if around.is_some_and(|around| tree.nodes[around].kind == Kind::Item) && loose.is_none() {
                    loose = Some(tree.nodes.len());
                    tree.nodes.push(Node { kind: Kind::Paragraph, range: range.clone(), sign: 0, text: None });
                }
                for node in open.iter().rev().take_while(|_| loose.is_none()).chain(&loose) {
                    let node = &mut tree.nodes[*node];
                    node.text = Some(node.text.as_ref().map_or(range.clone(), |text| text.start..text.end.max(range.end)));
                    if node.kind.is_block() {
                        break;
                    }
                }
                if let Some(loose) = loose {
                    tree.nodes[loose].range.end = tree.nodes[loose].range.end.max(range.end);
                }
            }
            let is_code = |node: &usize| matches!(tree.nodes[*node].kind, Kind::Fence | Kind::IndentedCode);
            if matches!(event, Event::Text(_)) && !open.iter().any(is_code) {
                tree.find_addresses(range.clone());
            }
            if is_open {
                open.push(tree.nodes.len());
            }
            if is_open || kind == Kind::CodeSpan {
                // The break after a block isn't part of it.
                let end = range.end - tree.text[range.clone()].iter().rev().take_while(|c| is_block && **c == '\n').count();
                tree.nodes.push(Node { kind, range: range.start..end, sign, text: None });
            }
            if let Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) = &event {
                tree.add_link_parts(range, *link_type, kind == Kind::Image);
            }
        }
        tree
    }

    fn kind(tag: &Tag) -> Option<Kind> {
        Some(match tag {
            Tag::Strong => Kind::Strong,
            Tag::Emphasis => Kind::Emphasis,
            Tag::Strikethrough => Kind::Strikethrough,
            Tag::CodeBlock(CodeBlockKind::Fenced(_)) => Kind::Fence,
            Tag::CodeBlock(CodeBlockKind::Indented) => Kind::IndentedCode,
            Tag::HtmlBlock => Kind::Html,
            Tag::Link { link_type: LinkType::Inline, .. } => Kind::InlineLink,
            Tag::Link { .. } => Kind::OtherLink,
            Tag::Image { .. } => Kind::Image,
            Tag::Paragraph => Kind::Paragraph,
            Tag::Heading { level, .. } => Kind::Heading(*level as u8),
            Tag::BlockQuote(_) => Kind::Quote,
            Tag::Item => Kind::Item,
            Tag::Table(_) => Kind::Table,
            Tag::TableCell => Kind::Cell,
            _ => return None,
        })
    }

    fn sign(tag: &Tag, text: &[char]) -> usize {
        match tag {
            Tag::Strong => 2,
            Tag::Emphasis => 1,
            Tag::Strikethrough => text.iter().take_while(|c| **c == '~').count().min(2),
            _ => 0,
        }
    }

    fn is_block_end(end: &TagEnd) -> bool {
        !matches!(end, TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image)
    }

    /// How many of the same character are at a place.
    pub fn run(&self, at: usize, sign: char) -> usize {
        self.text[at.min(self.text.len())..].iter().take_while(|c| **c == sign).count()
    }

    fn push(&mut self, kind: Kind, range: Range<usize>) {
        self.nodes.push(Node { kind, range, sign: 0, text: None });
    }

    /// The text and the address of a link, which start at its `[`.
    fn add_link_parts(&mut self, range: Range<usize>, link_type: LinkType, is_image: bool) {
        let start = range.start + usize::from(is_image);
        let has_text = !matches!(link_type, LinkType::Autolink | LinkType::Email | LinkType::Shortcut | LinkType::ShortcutUnknown);
        if self.text.get(start) != Some(&'[') || !has_text {
            return;
        }
        let Some(end) = self.closing(start, range.end) else { return };
        let is_inline = link_type == LinkType::Inline;
        if is_image && is_inline {
            self.push(Kind::InlineLink, start..range.end);
        }
        self.push(Kind::LinkText, start..end);
        if is_inline {
            let blanks = self.text[end + 1..range.end].iter().take_while(|c| c.is_whitespace()).count();
            let from = end + 1 + blanks;
            let to = if self.text.get(from) == Some(&'<') {
                self.text[from..range.end].iter().position(|c| *c == '>').map_or(range.end, |at| from + at + 1)
            } else {
                let mut depth = 0;
                let ends = |c: &char| {
                    depth += i32::from(*c == '(') - i32::from(*c == ')');
                    c.is_whitespace() || depth < 0
                };
                self.text[from..range.end].iter().position(ends).map_or(range.end, |at| from + at)
            };
            if from < to {
                self.push(Kind::LinkDestination, from..to);
            }
        }
    }

    /// Past the `]` for a `[`.
    fn closing(&self, start: usize, end: usize) -> Option<usize> {
        let mut depth = 0;
        let mut at = start;
        while at < end {
            match self.text[at] {
                '\\' => at += 1,
                '`' => {
                    let length = self.run(at, '`');
                    let closes = |from: &usize| self.text[*from - 1] != '`' && self.run(*from, '`') == length;
                    at = (at + length + 1..end).find(closes).map_or(at, |close| close) + length - 1;
                }
                '[' => depth += 1,
                ']' if depth == 1 => return Some(at + 1),
                ']' => depth -= 1,
                _ => {}
            }
            at += 1;
        }
        None
    }

    /// Addresses in the text (`GFM_AUTOLINK`), `@path` (`MarkdownAtPathLexer`) and the path after `[@test]`
    /// (`TestLinkSequentialParser`).
    fn find_addresses(&mut self, range: Range<usize>) {
        let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
        let mut at = range.start;
        while at < range.end {
            let before = at.checked_sub(1).map(|at| self.text[at]);
            let rest = &self.text[at..range.end];
            let starts = |with: &str| rest.len() > with.len() && rest.iter().zip(with.chars()).all(|(c, sign)| *c == sign);
            let length = if before.is_some_and(|c| is_word(&c)) {
                0
            } else if ["http://", "https://", "ftp://", "www."].into_iter().any(starts) {
                let length = rest.iter().take_while(|c| !c.is_whitespace() && **c != '<').count();
                length
                    - rest[..length].iter().rev().take_while(|c| matches!(c, '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | ')')).count()
            } else if rest[0] == '@' && before != Some('@') && before != Some('[') {
                1 + rest[1..].iter().take_while(|c| is_word(c) || matches!(c, '.' | '/' | '-')).count()
            } else {
                0
            };
            if length > 0 {
                self.push(Kind::OtherLink, at..at + length);
            }
            at += length.max(1);
        }
        let label: Vec<char> = "[@test]".chars().collect();
        if self.text[..range.start].ends_with(&label) {
            self.push(Kind::OtherLink, range);
        } else if let Some(at) = self.text[range.clone()].windows(label.len()).position(|part| part == label) {
            self.push(Kind::OtherLink, range.start + at + label.len()..range.end);
        }
    }

    /// The place of what is at an offset, or before it at the text's end (`PsiUtilCore.getElementAtOffset`).
    pub fn leaf(&self, offset: usize) -> usize {
        offset.min(self.text.len().saturating_sub(1))
    }

    /// The innermost part of a kind around two places (`getCommonParentOfTypes`).
    pub fn around(&self, first: usize, second: usize, is_wanted: impl Fn(Kind) -> bool) -> Option<&Node> {
        self.nodes.iter().rfind(|node| node.contains(first) && node.contains(second) && is_wanted(node.kind))
    }

    /// Whether a character isn't a sign (`isFormattingContentElement`): signs are signs whether or not they do something.
    pub fn is_content(&self, at: usize) -> bool {
        let is_letter = |at: Option<usize>| at.and_then(|at| self.text.get(at)).is_some_and(|c| c.is_alphanumeric() || *c == '_');
        match self.text[at] {
            '*' | '~' | '=' | '`' => false,
            '_' => is_letter(at.checked_sub(1)) && is_letter(Some(at + 1)),
            _ => true,
        }
    }
}
