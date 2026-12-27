//! Which list items, quotes and code blocks the lines of a Markdown text are in, by CommonMark's rules for blocks.
//!
//! They go line by line, so a text can be read around the caret after every key, finished or not. The markers count as IntelliJ's
//! parser has them: with the blanks after them, and before them in the item around.

use std::ops::Range;

use crate::Document;

/// The lines read before the one asked about.
const REACH: usize = 20_000;
/// The lines a front matter can have.
const FRONT_MATTER: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leaf {
    Blank,
    Text,
    /// Between fences, with their lines, or a front matter.
    Fence,
    /// By its indentation, HTML's comments, and lines across the page.
    Other,
}

/// A quote or an item around a line, as the line shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Quote,
    /// With the columns that its text goes in.
    Item(usize),
}

#[derive(Debug, Clone)]
pub(crate) struct Line {
    pub leaf: Leaf,
    /// The innermost item around it; also around a line that isn't indented but goes on with an item's text.
    pub item: Option<usize>,
    pub containers: Vec<Container>,
    /// Where its text starts after their signs, in characters from the line's start.
    pub content: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub first: usize,
    /// Its last line that isn't blank.
    pub last: usize,
    /// The item around it.
    pub parent: Option<usize>,
    /// The one before it in its list.
    pub previous: Option<usize>,
    /// Items with the same number are in one list.
    pub list: usize,
    /// The marker, in characters from the line's start: with the blanks before it in what is around, its sign, and its end.
    pub start: usize,
    pub sign: usize,
    pub end: usize,
    /// Without blanks: `-` or `12.`.
    pub marker: String,
    pub check_box: Option<Range<usize>>,
    /// Nothing but the marker and a check box.
    pub is_empty: bool,
}

impl Item {
    pub fn number(&self) -> Option<u64> {
        self.marker[..self.marker.len() - 1].parse().ok()
    }

    /// `normalizedMarker`'s length.
    pub fn marker_width(&self) -> usize {
        self.marker.len() + 1
    }
}

pub(crate) struct Blocks {
    /// The number of the first line read.
    start: usize,
    lines: Vec<Line>,
    pub items: Vec<Item>,
}

/// Reads a line's blanks by columns.
struct Cursor<'a> {
    text: &'a [char],
    at: usize,
    column: usize,
    /// Columns of a tab that is only partly read.
    rest: usize,
}

impl Cursor<'_> {
    /// Where the text goes on, and the columns until there.
    fn text(&self) -> (usize, usize) {
        let (mut at, mut column) = (self.at, self.column);
        while let Some(c) = self.text.get(at) {
            match c {
                ' ' => column += 1,
                '\t' => column += 4 - column % 4,
                _ => break,
            }
            at += 1;
        }
        (at, column - self.column + self.rest)
    }

    fn is_blank(&self) -> bool {
        self.text().0 == self.text.len()
    }

    /// Goes on by so many columns of blanks.
    fn skip(&mut self, mut columns: usize) {
        while columns > 0 {
            if self.rest > 0 {
                let part = self.rest.min(columns);
                (self.rest, columns) = (self.rest - part, columns - part);
                continue;
            }
            match self.text.get(self.at) {
                Some(' ') => self.rest = 1,
                Some('\t') => self.rest = 4 - self.column % 4,
                _ => return,
            }
            self.column += self.rest;
            self.at += 1;
        }
    }

    /// Goes past a sign after its blanks.
    fn pass(&mut self, length: usize) {
        let (at, columns) = self.text();
        (self.column, self.at, self.rest) = (self.column + columns - self.rest + length, at + length, 0);
    }
}

/// The marker of an item at a place: its text and what follows it.
fn marker(text: &[char], at: usize) -> Option<String> {
    let digits = text[at..].iter().take_while(|c| c.is_ascii_digit()).count();
    let sign = *text.get(at + digits)?;
    let is_sign = if digits == 0 { matches!(sign, '-' | '+' | '*') } else { digits < 10 && matches!(sign, '.' | ')') };
    let is_free = text.get(at + digits + 1).is_none_or(|c| matches!(c, ' ' | '\t'));
    (is_sign && is_free).then(|| text[at..=at + digits].iter().collect())
}

/// `***`, `- - -`.
fn is_rule(text: &[char]) -> bool {
    let mut signs = text.iter().copied().filter(|c| !matches!(c, ' ' | '\t'));
    let Some(first) = signs.next().filter(|c| matches!(c, '*' | '-' | '_')) else { return false };
    let signs: Vec<_> = signs.collect();
    signs.len() > 1 && signs.iter().all(|c| *c == first)
}

/// The sign and length of a fence that starts a text.
fn fence(text: &[char]) -> Option<(char, usize)> {
    let sign = *text.first().filter(|c| matches!(c, '`' | '~'))?;
    let length = text.iter().take_while(|c| **c == sign).count();
    (length > 2 && !(sign == '`' && text[length..].contains(&'`'))).then_some((sign, length))
}

#[derive(Clone, Copy)]
enum Open {
    Quote,
    Item { index: usize, width: usize },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inner {
    None,
    Paragraph,
    Fence(char, usize),
    /// HTML, until a line with one of these texts, or a blank one.
    Html(&'static [&'static str]),
}

fn has_any(text: &[char], ends: &[&str]) -> bool {
    let text: String = text.iter().collect::<String>().to_lowercase();
    ends.iter().any(|end| text.contains(end))
}

/// CommonMark's seven starts of HTML blocks: the texts that end the one starting here; none for one that ends at a blank line.
fn html(text: &[char], in_paragraph: bool) -> Option<&'static [&'static str]> {
    /// The tags that start one anywhere.
    const BLOCKS: &str = " address article aside base basefont blockquote body caption center col colgroup dd details dialog dir div dl dt \
        fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu \
        menuitem nav noframes ol optgroup option p param search section summary table tbody td tfoot th thead title tr track ul ";
    if text.first() != Some(&'<') {
        return None;
    }
    let text: String = text[1..].iter().collect::<String>().to_lowercase();
    let rest = text.as_str();
    let starts = [("!--", &["-->"] as &[_]), ("?", &["?>"]), ("![cdata[", &["]]>"])];
    if let Some((_, ends)) = starts.iter().find(|(start, _)| rest.starts_with(start)) {
        return Some(ends);
    }
    if rest.strip_prefix('!').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic())) {
        return Some(&[">"]);
    }
    let is_end = rest.starts_with('/');
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let (name, after) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-').unwrap_or(rest.len()));
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let is_whole = after.is_empty() || after.starts_with([' ', '\t', '>']) || after.starts_with("/>");
    if is_whole && !is_end && matches!(name, "script" | "pre" | "style" | "textarea") {
        return Some(&["</script>", "</pre>", "</style>", "</textarea>"]);
    }
    if is_whole && BLOCKS.contains(&format!(" {name} ")) {
        return Some(&[]);
    }
    // Any other tag alone on its line, but not in a text.
    let is_alone = after.trim_end().strip_suffix('>').is_some_and(|inside| !inside.contains(['<', '>']));
    (is_alone && !in_paragraph && (after.starts_with([' ', '\t', '>', '/']))).then_some(&[])
}

struct Reader {
    items: Vec<Item>,
    open: Vec<Open>,
    inner: Inner,
    /// The last item at each depth, while nothing else came after it.
    last: Vec<usize>,
    lists: usize,
}

impl Reader {
    fn read(&mut self, number: usize, text: &[char]) -> Line {
        let mut cursor = Cursor { text, at: 0, column: 0, rest: 0 };
        let mut containers = Vec::new();
        for open in &self.open {
            let (at, columns) = cursor.text();
            match open {
                Open::Quote if columns < 4 && text.get(at) == Some(&'>') => {
                    cursor.pass(1);
                    cursor.skip(1);
                    containers.push(Container::Quote);
                }
                Open::Item { width, .. } if cursor.is_blank() || columns >= *width => {
                    cursor.skip(*width);
                    containers.push(Container::Item(*width));
                }
                _ => break,
            }
        }
        let is_inside = containers.len() == self.open.len();
        if let (true, Inner::Fence(sign, length)) = (is_inside, self.inner) {
            let (at, columns) = cursor.text();
            let signs = text[at..].iter().take_while(|c| **c == sign).count();
            if columns < 4 && signs >= length && text[at + signs..].iter().all(|c| c.is_whitespace()) {
                self.inner = Inner::None;
            }
            return self.line(number, Leaf::Fence, containers, cursor.at, true);
        }
        if let (true, Inner::Html(ends)) = (is_inside, self.inner)
            && !(ends.is_empty() && cursor.is_blank())
        {
            if has_any(&text[cursor.at..], ends) {
                self.inner = Inner::None;
            }
            return self.line(number, Leaf::Other, containers, cursor.at, true);
        }
        let mut in_paragraph = self.inner == Inner::Paragraph;
        let leaf = loop {
            let (at, columns) = cursor.text();
            let rest = &text[at..];
            // A new block ends those that the line isn't in.
            let depth = containers.len();
            if rest.is_empty() {
                // Items go on, but a quote doesn't.
                self.open.truncate(depth);
                self.inner = Inner::None;
                break Leaf::Blank;
            }
            if columns > 3 {
                if in_paragraph {
                    break Leaf::Text;
                }
                self.close(depth);
                break Leaf::Other;
            }
            if rest[0] == '>' {
                self.close(depth);
                self.last.truncate(depth);
                self.open.push(Open::Quote);
                containers.push(Container::Quote);
                cursor.pass(1);
                cursor.skip(1);
                in_paragraph = false;
                continue;
            }
            if let Some((sign, length)) = fence(rest) {
                self.close(depth);
                self.last.truncate(depth);
                self.inner = Inner::Fence(sign, length);
                break Leaf::Fence;
            }
            if let Some(ends) = html(rest, in_paragraph) {
                self.close(depth);
                self.last.truncate(depth);
                self.inner = if has_any(rest, ends) { Inner::None } else { Inner::Html(ends) };
                break Leaf::Other;
            }
            // `---` below a text makes it a title.
            if is_rule(rest) {
                self.close(depth);
                self.last.truncate(depth);
                break Leaf::Other;
            }
            if let Some(sign) = marker(text, at) {
                let after = at + sign.len();
                let is_empty = rest[sign.len()..].iter().all(|c| c.is_whitespace());
                // Only some interrupt a text. An empty one in an item is about to become one.
                let interrupts = !in_paragraph
                    || depth < self.open.len()
                    || if is_empty {
                        self.item().is_some() && after < text.len()
                    } else {
                        !sign.ends_with(['.', ')']) || sign.len() == 2 && sign.starts_with('1')
                    };
                if interrupts {
                    self.open_item(number, text, &mut cursor, &mut containers, sign);
                    in_paragraph = false;
                    if is_empty {
                        break Leaf::Text;
                    }
                    continue;
                }
            }
            if rest[0] == '#' && !in_paragraph {
                self.close(depth);
                self.last.truncate(depth);
                break Leaf::Text;
            }
            if !in_paragraph {
                self.close(depth);
                self.last.truncate(depth);
                self.inner = Inner::Paragraph;
            }
            break Leaf::Text;
        };
        self.line(number, leaf, containers, cursor.at, leaf != Leaf::Blank)
    }

    /// Ends the blocks from a depth on.
    fn close(&mut self, depth: usize) {
        self.open.truncate(depth);
        self.inner = Inner::None;
    }

    fn item(&self) -> Option<usize> {
        self.open.iter().rev().find_map(|open| if let Open::Item { index, .. } = open { Some(*index) } else { None })
    }

    fn open_item(&mut self, line: usize, text: &[char], cursor: &mut Cursor, containers: &mut Vec<Container>, sign: String) {
        let depth = containers.len();
        self.close(depth);
        let parent = self.item();
        let start = cursor.at;
        let (at, columns) = cursor.text();
        cursor.pass(sign.len());
        let (next, blanks) = cursor.text();
        let is_blank = next == text.len();
        let skipped = if is_blank || blanks > 4 { 1 } else { blanks };
        cursor.skip(skipped);
        let width = columns + sign.len() + skipped;
        // `[ ]`
        let check_box = match text[next.min(text.len())..] {
            ['[', ' ' | 'x' | 'X', ']', ..] if blanks < 5 && text.get(next + 3).is_none_or(|c| matches!(c, ' ' | '\t')) => {
                Some(next..(next + 4).min(text.len()))
            }
            _ => None,
        };
        let content = check_box.as_ref().map_or(next, |check_box| check_box.end);
        let index = self.items.len();
        let previous =
            self.last.get(depth).copied().filter(|last| *last < index && self.items[*last].marker.chars().last() == sign.chars().last());
        let list = previous.map_or(self.lists, |previous| self.items[previous].list);
        if previous.is_none() {
            self.lists += 1;
        }
        self.items.push(Item {
            first: line,
            last: line,
            parent,
            previous,
            list,
            start,
            sign: at,
            end: if is_blank { text.len() } else { cursor.at },
            marker: sign,
            check_box,
            is_empty: text[content..].iter().all(|c| c.is_whitespace()),
        });
        // Quotes have no place among the last items.
        self.last.truncate(depth);
        self.last.resize(depth, usize::MAX);
        self.last.push(index);
        self.open.push(Open::Item { index, width });
        containers.push(Container::Item(width));
    }

    fn line(&mut self, number: usize, leaf: Leaf, containers: Vec<Container>, content: usize, extends: bool) -> Line {
        if extends {
            for open in &self.open {
                if let Open::Item { index, .. } = open {
                    let item = &mut self.items[*index];
                    item.is_empty &= item.first == number;
                    item.last = number;
                }
            }
        }
        let item = if leaf == Leaf::Blank { None } else { self.item() };
        Line { leaf, item, containers, content }
    }
}

/// How far a text is read after the lines asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Until {
    /// The next line, and the end of the text they are in, such as a table.
    Text,
    /// The end of the items they are in.
    Item,
    /// The end of the lists.
    List,
}

impl Blocks {
    /// Reads a text from well before some lines to the end of the text they are in.
    pub fn around(document: &Document, lines: Range<usize>) -> Self {
        Self::read(document, lines, Until::Text)
    }

    /// The same, to the end of the items they are in.
    pub fn with_items(document: &Document, lines: Range<usize>) -> Self {
        Self::read(document, lines, Until::Item)
    }

    /// The same, to the end of the lists they are in.
    pub fn with_lists(document: &Document, lines: Range<usize>) -> Self {
        Self::read(document, lines, Until::List)
    }

    fn read(document: &Document, lines: Range<usize>, until: Until) -> Self {
        let start = lines.start.saturating_sub(REACH);
        // The items that the lines are in.
        let mut wanted = Vec::new();
        let mut reader = Reader { items: Vec::new(), open: Vec::new(), inner: Inner::None, last: Vec::new(), lists: 0 };
        let mut read = Vec::new();
        let is_front = |number: &usize| matches!(document.line(*number).trim_end(), "---" | "...");
        let front = if start == 0 && document.line(0).trim_end() == "---" {
            (1..document.line_count().min(FRONT_MATTER)).find(is_front).map_or(0, |end| end + 1)
        } else {
            0
        };
        for number in start..document.line_count() {
            if number < front {
                read.push(Line { leaf: Leaf::Fence, item: None, containers: Vec::new(), content: 0 });
                continue;
            }
            let text: Vec<char> = document.line(number).chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
            let line = reader.read(number, &text);
            if lines.contains(&number) {
                wanted.extend(line.item);
            }
            let is_over = match until {
                Until::Text => line.leaf != Leaf::Text || line.item != wanted.last().copied(),
                Until::Item => !reader.open.iter().any(|open| matches!(open, Open::Item { index, .. } if wanted.contains(index))),
                Until::List => line.leaf == Leaf::Blank && reader.last.is_empty() && reader.open.is_empty() && reader.inner == Inner::None,
            };
            read.push(line);
            if is_over && number >= lines.end {
                break;
            }
        }
        Self { start, lines: read, items: reader.items }
    }

    pub fn line(&self, number: usize) -> Option<&Line> {
        self.lines.get(number.checked_sub(self.start)?)
    }

    /// `getListItemAtLine`: the innermost item of a line that isn't blank.
    pub fn item(&self, line: usize) -> Option<usize> {
        self.line(line)?.item
    }

    /// The items around an item, itself first.
    pub fn around_item(&self, item: usize) -> impl Iterator<Item = &Item> {
        std::iter::successors(Some(item), |item| self.items[*item].parent).map(|item| &self.items[item])
    }

    /// The items of a list, in order.
    pub fn list(&self, list: usize) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(move |item| item.list == list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each line's kind, the lines where the items around it start, and its containers.
    fn read(text: &str) -> Vec<String> {
        let document = Document::from_text(text);
        let blocks = Blocks::around(&document, 0..document.line_count());
        let line = |number| {
            let line = blocks.line(number).unwrap();
            let items: Vec<_> =
                line.item.into_iter().flat_map(|item| blocks.around_item(item)).map(|item| item.first.to_string()).collect();
            let containers = line.containers.iter().map(|container| match container {
                Container::Quote => ">".to_owned(),
                Container::Item(width) => width.to_string(),
            });
            format!("{:?} {} {}", line.leaf, items.join("<"), containers.collect::<String>())
        };
        (0..document.line_count()).map(line).collect()
    }

    #[test]
    fn lines_belong_to_items_and_quotes() {
        assert_eq!(
            read("- a\n  - b\n    c\n- d\ne\n\n  f\n\ng"),
            ["Text 0 2", "Text 1<0 22", "Text 1<0 22", "Text 3 2", "Text 3 ", "Blank  2", "Text 3 2", "Blank  2", "Text  "]
        );
        assert_eq!(read("> - a\n>   b\n- > c\nd"), ["Text 0 >2", "Text 0 >2", "Text 2 2>", "Text 2 "]);
        assert_eq!(read("1. a\n   ```\n   - b\n   ```\n2. c"), ["Text 0 3", "Fence 0 3", "Fence 0 3", "Fence 0 3", "Text 4 3"]);
        assert_eq!(read("---\n- a\n---\n- - -\n    - b\n- - c"), ["Fence  ", "Fence  ", "Fence  ", "Other  ", "Other  ", "Text 5<5 22"]);
        assert_eq!(
            read("a\n- b\n5. c\n\n5. d\n<!--\n- e\n-->"),
            ["Text  ", "Text 1 2", "Text 2 3", "Blank  3", "Text 4 3", "Other  ", "Other  ", "Other  "]
        );
        assert_eq!(read("- a\n\t- b\n\t\tc"), ["Text 0 2", "Text 1<0 24", "Text 1<0 24"]);
    }

    #[test]
    fn items_know_their_list() {
        let document = Document::from_text("1. a\n   - x\n2. [ ] b\n\n3) c\n4) ");
        let blocks = Blocks::with_lists(&document, 0..5);
        let of = |item: &Item| (item.first, item.list, item.previous, item.marker.clone(), item.start..item.end, item.is_empty);
        let items: Vec<_> = blocks.items.iter().map(of).collect();
        assert_eq!(
            items,
            [
                (0, 0, None, "1.".into(), 0..3, false),
                (1, 1, None, "-".into(), 3..5, false),
                (2, 0, Some(0), "2.".into(), 0..3, false),
                (4, 2, None, "3)".into(), 0..3, false),
                (5, 2, Some(3), "4)".into(), 0..3, true),
            ]
        );
        assert_eq!(blocks.items[2].check_box, Some(3..7));
        assert_eq!(Blocks::with_items(&document, 0..1).items[0].last, 1);
        assert_eq!(Blocks::around(&document, 0..1).items.len(), 2);
    }
}
