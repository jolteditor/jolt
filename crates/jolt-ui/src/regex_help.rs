// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/impl/RegExHelpPopup.java.

//! The help for regular expressions, in a popup that stays until it is closed. Its text is Jolt's own: it describes the
//! syntax of the `regex` crate, which Jolt searches with.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, Size, Styled as _, Subscription, Window, WindowId, div, px, size,
};

use crate::dialog::DialogPlace;
use crate::documentation_pane::{Block, OpenLink, Page, PageLook, PlainRow, Span, TableLook, TextKind};
use crate::popup_menu::ActionTexts;
use crate::scrollbar::{self, Scrollbar};
use crate::title_panel::TitlePanel;
use crate::window_mouse::{WindowMouse, resize_zones};
use crate::{ActiveTheme as _, popup_window};

/// `getPreferredSize`: that of the content, under the title.
const SIZE: Size<f32> = Size { width: 600., height: 300. };
/// The border around the text.
const BORDER: f32 = 5.;

const HEADING: &str = "Syntax of regular expressions";
const COLUMNS: [&str; 2] = ["Expression", "Matches"];
const MORE: &str = "The whole syntax: ";
const LINK: (&str, &str) = ("Regular expressions in the regex crate", "https://docs.rs/regex/latest/regex/#syntax");

/// The page's sections: their titles, and what each expression matches. `_x_` is in italics, `` `x` `` in a monospaced font.
const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Characters",
        &[
            ("_x_", "The character _x_"),
            (r"`\\`", "A backslash"),
            (r"`\.` `\*` `\(`", "A dot, a star, a parenthesis: any sign with a meaning of its own, after a backslash"),
            (r"`\t`", "A tab"),
            (r"`\n`", "A line break (line feed)"),
            (r"`\r`", "A carriage return"),
            (r"`\x`_hh_", "The character with the hexadecimal code _hh_"),
            (r"`\u`_hhhh_", "The character with the hexadecimal code _hhhh_"),
            (r"`\x{`_h_...`}`", "The character with a hexadecimal code of any length"),
        ],
    ),
    (
        "Sets of characters",
        &[
            ("`[abc]`", "`a`, `b` or `c`"),
            ("`[^abc]`", "Any character but `a`, `b` and `c`"),
            ("`[a-zA-Z]`", "A character from `a` to `z` or from `A` to `Z`"),
            ("`[a-z&&[^aeiou]]`", "A character in both sets: from `a` to `z` and no vowel"),
            ("`[a-z--[aeiou]]`", "A character in the first set and not in the second"),
            ("`[a-g~~b-h]`", "A character in only one of the two sets: `a` or `h`"),
        ],
    ),
    (
        "Kinds of characters",
        &[
            ("`.`", "Any character but a line break; with the flag `s` that too"),
            (r"`\d`", "A digit, in any script"),
            (r"`\D`", "Anything but a digit"),
            (r"`\s`", "White space: a blank, a tab, a line break and the like"),
            (r"`\S`", "Anything but white space"),
            (r"`\w`", "A character of a word: a letter, a mark, a digit or `_`"),
            (r"`\W`", "Anything that isn't part of a word"),
            ("`[[:alpha:]]`", "An ASCII letter; `lower`, `upper`, `digit`, `alnum`, `punct`, `xdigit` and others work alike"),
            (r"`\p{L}`", "A letter, in any script"),
            (r"`\p{Lu}`", "An uppercase letter"),
            (r"`\p{Greek}`", "A character of the Greek script"),
            (r"`\P{L}`", "Anything but a letter"),
        ],
    ),
    (
        "Places in the text",
        &[
            ("`^`", "The start of a line"),
            ("`$`", "The end of a line"),
            (r"`\b`", "Where a word starts or ends"),
            (r"`\B`", "Anywhere else"),
            (r"`\b{start}`", "Where a word starts"),
            (r"`\b{end}`", "Where a word ends"),
            (r"`\A`", "The start of the text"),
            (r"`\z`", "The end of the text"),
        ],
    ),
    (
        "Repetition, as often as possible",
        &[
            ("_X_`?`", "_X_ once or not at all"),
            ("_X_`*`", "_X_ any number of times, or not at all"),
            ("_X_`+`", "_X_ once or more"),
            ("_X_`{`_n_`}`", "_X_ exactly _n_ times"),
            ("_X_`{`_n_`,}`", "_X_ at least _n_ times"),
            ("_X_`{`_n_`,`_m_`}`", "_X_ from _n_ to _m_ times"),
        ],
    ),
    (
        "Repetition, as seldom as possible",
        &[
            ("_X_`??`", "_X_ once or not at all"),
            ("_X_`*?`", "_X_ any number of times, or not at all"),
            ("_X_`+?`", "_X_ once or more"),
            ("_X_`{`_n_`,`_m_`}?`", "_X_ from _n_ to _m_ times"),
        ],
    ),
    (
        "Alternatives and groups",
        &[
            ("_XY_", "_X_, then _Y_"),
            ("_X_`|`_Y_", "_X_ or _Y_"),
            ("`(`_X_`)`", "_X_, as a group with a number"),
            ("`(?<`_name_`>`_X_`)`", "_X_, as a group with a name"),
            ("`(?:`_X_`)`", "_X_, without keeping it as a group"),
        ],
    ),
    (
        "Flags",
        &[
            ("`(?i)`", "Nothing itself; from here on the case of letters doesn't matter"),
            ("`(?-i)`", "Nothing itself; from here on it does"),
            ("`(?i:`_X_`)`", "_X_, whatever the case of its letters"),
            ("`(?s)`", "Nothing itself; from here on `.` matches line breaks too"),
            ("`(?x)`", "Nothing itself; from here on blanks and comments after `#` are left out"),
        ],
    ),
    (
        "In the replacement",
        &[
            ("`$0`", "All that was found"),
            ("`$1`", "What the first group matched"),
            ("`${`_name_`}`", "What the group with that name matched"),
            (r"`\n` `\t`", "A line break, a tab"),
            (r"`\u` `\l`", "The next character in uppercase, in lowercase"),
            (r"`\U`...`\E` `\L`...`\E`", "Everything between them in uppercase, in lowercase"),
            (r"`\$` `\\`", "A dollar sign, a backslash"),
        ],
    ),
];

/// Not in the table: what other kinds of regular expressions have.
const LEFT_OUT: &str = "An expression can't refer to its own groups (`\\1`), nor ask what is after or before a match, as `(?=`_X_`)` \
                        and `(?<=`_X_`)` do elsewhere.";

/// Where the popup was last and how large, kept for all projects (`setDimensionServiceKey`), for one that opens over a window.
pub struct RegexHelpPlace(pub Rc<dyn Fn(&Window, &App) -> DialogPlace>);

impl gpui::Global for RegexHelpPlace {}

thread_local! {
    /// The windows that have such a popup, and the popups'.
    static SHOWN: RefCell<Vec<(WindowId, Entity<RegexHelp>)>> = const { RefCell::new(Vec::new()) };
}

/// Texts in which `_x_` and `` `x` `` have their own fonts.
fn spans(text: &str) -> Vec<Span> {
    let (mut spans, mut span) = (Vec::new(), Span::default());
    for letter in text.chars() {
        let (code, italic) = match letter {
            '`' => (!span.code, span.italic),
            '_' if !span.code => (span.code, !span.italic),
            _ => {
                span.text.push(letter);
                continue;
            }
        };
        let ended = std::mem::replace(&mut span, Span { code, italic, ..Span::default() });
        spans.extend((!ended.text.is_empty()).then_some(ended));
    }
    spans.extend((!span.text.is_empty()).then_some(span));
    spans
}

fn text(text: &str) -> Block {
    Block::Text(TextKind::Plain, spans(text))
}

fn bold(text: &str) -> Block {
    Block::Text(TextKind::Plain, vec![Span { text: text.into(), bold: true, ..Span::default() }])
}

fn page(cx: &App) -> Vec<Block> {
    // `UIUtil.getLabelBackground`.
    let background = cx.theme().color_or("Label.background", 0x191A1C);
    let mut rows = vec![PlainRow::Header(COLUMNS.map(bold).into(), Some(background))];
    for (title, expressions) in SECTIONS {
        rows.extend([PlainRow::Blank, PlainRow::Title(bold(title))]);
        rows.extend(expressions.iter().map(|(expression, matches)| PlainRow::Cells(vec![text(expression), text(matches)])));
    }
    rows.push(PlainRow::Blank);
    let link = Span { text: LINK.0.into(), link: Some(LINK.1.into()), ..Span::default() };
    let more = Block::Text(TextKind::Plain, spans(MORE).into_iter().chain([link]).collect());
    let heading = Block::Text(TextKind::Heading(2), spans(HEADING));
    // `cellpadding="1" cellspacing="0"`, and `align="left"` in the header.
    let look = TableLook { padding: 1., spacing: 0., widths: None, centered_header: false };
    vec![heading, Block::PlainTable(look, rows), text(LEFT_OUT), more]
}

fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.LangBundle", key, &[], cx).unwrap_or_default()
}

struct RegexHelp {
    window: Option<AnyWindowHandle>,
    page: Vec<Block>,
    /// The popup's own, which it opens with.
    focus: FocusHandle,
    /// The text's, once it was clicked.
    text_focus: FocusHandle,
    scroll: ScrollHandle,
    bars: [Entity<Scrollbar>; 2],
    mouse: Entity<WindowMouse>,
    place: Option<DialogPlace>,
    owned: Option<popup_window::Owned>,
    closed: bool,
    _subscriptions: Vec<Subscription>,
}

/// `createRegExLinkRunnable`: shows the help in the middle of `owner`, a component's place in the window `parent`, unless that
/// window shows it already.
pub fn show(owner: Bounds<Pixels>, parent: &mut Window, cx: &mut App) {
    let parent_id = parent.window_handle().window_id();
    if SHOWN.with_borrow(|shown| shown.iter().any(|(owner, _)| *owner == parent_id)) {
        return;
    }
    let place = cx.try_global::<RegexHelpPlace>().map(|place| place.0.clone()).map(|place| place(parent, cx));
    let content = size(SIZE.width, SIZE.height + TitlePanel::height(cx));
    let last = place.as_ref().and_then(|place| place.last);
    let (display, bounds) = match last {
        Some((display, bounds)) => (Some(display), bounds),
        None => {
            let owner = Bounds::new(parent.bounds().origin + owner.origin, owner.size);
            let border = popup_window::default_content_border(cx);
            let inset = 2. * popup_window::border_inset(border);
            let size = size(content.width + inset, content.height + inset);
            let origin = popup_window::shown_at(popup_window::centered(owner, content, cx), border);
            (parent.display(cx).map(|display| display.id()), Bounds::new(popup_window::fitted(origin, size, parent, cx), size.map(px)))
        }
    };
    let owned = popup_window::Owned::staying(parent);
    let help = cx.new(|cx| RegexHelp::new(parent_id, owned, place, cx));
    SHOWN.with_borrow_mut(|shown| shown.push((parent_id, help.clone())));
    let options = popup_window::resizable_options(parent, bounds, display, RegexHelp::minimum_size(parent, cx));
    let task = cx.open_window(options, {
        let help = help.clone();
        move |window, cx| {
            popup_window::configure(window, popup_window::PopupCornerType::RoundedWindow, Some(popup_window::default_border(cx)), cx);
            popup_window::normal_level(window);
            help.update(cx, |this, cx| {
                this.window = Some(window.window_handle());
                cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
            });
            let focus = help.read(cx).focus.clone();
            window.focus(&focus, cx);
            help
        }
    });
    cx.spawn(async move |cx| {
        let Ok(window) = task.await else { return };
        // It may have been closed while it opened.
        cx.update(|cx| {
            if help.read(cx).closed {
                window.update(cx, |_, window, _| window.remove_window()).ok();
            }
        });
    })
    .detach();
}

impl RegexHelp {
    fn new(parent: WindowId, owned: popup_window::Owned, place: Option<DialogPlace>, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        let bars = [scrollbar::for_handle(&scroll, cx), scrollbar::for_handle_horizontal(&scroll, cx)];
        let this = cx.weak_entity();
        // `AbstractPopup.dispatchKeyEvent`: whatever in it has the focus.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let Some(this) = this.upgrade() else { return };
            let is_own = this.read(cx).window == Some(window.window_handle());
            if is_own && event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                this.update(cx, |this, cx| this.close(cx));
                cx.stop_propagation();
            }
        });
        let this = cx.weak_entity();
        // A window's popups close with it.
        let windows = cx.on_window_closed(move |cx, closed| {
            let Some(this) = this.upgrade() else { return };
            if closed == parent || this.read(cx).window.is_some_and(|own| own.window_id() == closed) {
                this.update(cx, |this, cx| this.close(cx));
            }
        });
        Self {
            window: None,
            page: page(cx),
            focus: cx.focus_handle(),
            text_focus: cx.focus_handle(),
            scroll,
            bars,
            mouse: cx.new(|_| WindowMouse::default()),
            place,
            owned: Some(owned),
            closed: false,
            _subscriptions: vec![keys, windows],
        }
    }

    fn title(cx: &App) -> TitlePanel {
        TitlePanel::new(message("popup.title.regular.expressions.syntax", cx), true)
    }

    /// `AbstractPopup.setMinimumSize` without one: the title's.
    fn minimum_size(window: &Window, cx: &App) -> Size<f32> {
        size(Self::title(cx).button(div()).preferred_width(window, cx), TitlePanel::height(cx))
    }

    /// Closes the popup, remembering its place and size.
    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.owned = None;
        let this = cx.entity_id();
        SHOWN.with_borrow_mut(|shown| shown.retain(|(_, help)| help.entity_id() != this));
        let (window, place) = (self.window, self.place.take());
        // Its own window may be handling the event that closes it.
        cx.defer(move |cx| {
            let Some(window) = window else { return };
            window
                .update(cx, |_, window, cx| {
                    if let Some(place) = place {
                        (place.keep)(window.bounds(), window, cx);
                    }
                    window.remove_window();
                })
                .ok();
        });
    }
}

impl Render for RegexHelp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        let inset = 2. * popup_window::border_inset(border);
        let size = window.viewport_size().map(|side| f32::from(side) - inset);
        let close = {
            let this = cx.weak_entity();
            Rc::new(move |_: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.close(cx)))
        };
        let title = Self::title(cx).active(window.is_window_active()).hide_button("regex-help-hide", close.clone(), window, cx);
        let title = popup_window::moved_by_title(title.render(size.width, window, cx), move |window, cx| close(window, cx));
        let height = size.height - TitlePanel::height(cx);
        // `HintUtil.getInformationColor`.
        let (_, background, _) = crate::editor_hint::info_colors(cx);
        // The bar at the side takes its room from the text on systems where it always shows.
        let bar = if self.bars[0].read(cx).takes_space(cx) { f32::from(scrollbar::THICKNESS) } else { 0. };
        let look = PageLook { border: gpui::Edges::all(BORDER), background, font: None };
        let page = Page::new(&self.page, &look, size.width - bar, window, cx);
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let page = page.render(&self.scroll, &self.text_focus, &open, window, cx);
        let [vertical, horizontal] = &self.bars;
        let pane = scrollbar::scroll_pane("regex-help", page, &self.scroll, vertical, horizontal, cx);
        let content = div().child(title).child(pane.w(px(size.width)).h(px(height)).bg(background));
        div()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(background)
            .child(popup_window::bordered(border, content))
            .child(resize_zones(&self.mouse, Self::minimum_size(window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{TestAppContext, VisualTestContext, point};

    use super::*;

    /// As the search builds them.
    fn matches(expression: &str, text: &str) -> Vec<String> {
        let regex = regex::RegexBuilder::new(expression).multi_line(true).build().expect(expression);
        regex.find_iter(text).map(|found| found.as_str().to_owned()).collect()
    }

    #[test]
    fn the_expressions_match_what_the_page_says() {
        let found = [
            (r"\\", r"a\b", vec![r"\"]),
            (r"\.\*\(", "a.*(", vec![".*("]),
            (r"\t\n\r", "\t\n\r", vec!["\t\n\r"]),
            (r"\x41\u0042\x{1F600}", "AB\u{1F600}", vec!["AB\u{1F600}"]),
            ("[abc]", "xb", vec!["b"]),
            ("[^abc]", "axb", vec!["x"]),
            ("[a-z&&[^aeiou]]", "aXb", vec!["b"]),
            ("[a-z--[aeiou]]", "aXb", vec!["b"]),
            ("[a-g~~b-h]", "abcgh", vec!["a", "h"]),
            (".", "a\nb", vec!["a", "b"]),
            ("(?s).", "a\nb", vec!["a", "\n", "b"]),
            (r"\d", "a1\u{0663}", vec!["1", "\u{0663}"]),
            (r"\D\S\W", "ab-", vec!["ab-"]),
            (r"\s", "a\t", vec!["\t"]),
            (r"\w+", "l\u{E9}_1-", vec!["l\u{E9}_1"]),
            ("[[:alpha:]]+", "ab\u{E9}", vec!["ab"]),
            ("[[:lower:]][[:upper:]][[:digit:]][[:alnum:]][[:punct:]][[:xdigit:]]", "aB1c.F", vec!["aB1c.F"]),
            (r"\p{L}\p{Lu}\p{Greek}\P{L}", "aB\u{3B1}1", vec!["aB\u{3B1}1"]),
            ("^b$", "a\nb\nc", vec!["b"]),
            (r"\bb\B.", "a bc", vec!["bc"]),
            (r"\b{start}b.\b{end}", "a bc", vec!["bc"]),
            (r"\Aa|c\z", "a\na\nc\nc", vec!["a", "c"]),
            ("ab?c*d+", "acdd", vec!["acdd"]),
            ("a{2}b{1,}c{1,2}", "aabbccc", vec!["aabbcc"]),
            ("a??b*?c+?d{1,2}?", "abcdd", vec!["abcd"]),
            ("ab|cd", "cdab", vec!["cd", "ab"]),
            ("(a)(?<name>b)(?:c)", "abc", vec!["abc"]),
            ("(?i)a(?-i)b", "AbAB", vec!["Ab"]),
            ("(?i:a)b", "AbAB", vec!["Ab"]),
            ("(?x) a b # a comment", "ab", vec!["ab"]),
        ];
        for (expression, text, expected) in found {
            assert_eq!(matches(expression, text), expected, "{expression}");
        }
        // What the page says is left out.
        for expression in [r"(a)\1", "a(?=b)", "(?<=a)b"] {
            assert!(regex::Regex::new(expression).is_err(), "{expression}");
        }
    }

    #[test]
    fn signs_around_a_text_give_it_a_font() {
        let parts = |text| spans(text).into_iter().map(|span| (span.text, span.code, span.italic)).collect::<Vec<_>>();
        assert_eq!(parts("_X_`{`_n_`}`"), [("X", false, true), ("{", true, false), ("n", false, true), ("}", true, false)].map(owned));
        assert_eq!(parts("a digit or `_`"), [("a digit or ", false, false), ("_", true, false)].map(owned));
        // Nothing is left open.
        for text in SECTIONS.iter().flat_map(|section| section.1.iter().flat_map(|row| [row.0, row.1])).chain([LEFT_OUT]) {
            assert_eq!(text.matches('`').count() % 2, 0, "{text}");
        }
    }

    fn owned((text, code, italic): (&str, bool, bool)) -> (String, bool, bool) {
        (text.to_owned(), code, italic)
    }

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// Shows the help over a button of a window, and returns its content and window.
    fn shown(cx: &mut VisualTestContext) -> Option<(Entity<RegexHelp>, AnyWindowHandle)> {
        cx.update(|window, cx| show(Bounds::new(point(px(400.), px(100.)), gpui::size(px(22.), px(22.))), window, cx));
        cx.run_until_parked();
        let help = SHOWN.with_borrow(|shown| shown.last().map(|(_, help)| help.clone()))?;
        let window = help.read_with(cx, |help, _| help.window)?;
        Some((help, window))
    }

    fn window(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, cx) = cx.add_window_view(|_, _| Empty);
        cx.run_until_parked_with_frame();
        cx
    }

    #[gpui::test]
    fn it_stays_until_it_is_closed(cx: &mut TestAppContext) {
        let mut cx = window(cx);
        let cx = &mut cx;
        let kept = Rc::new(Cell::new(None));
        let keeps = kept.clone();
        cx.update(|_, cx| {
            cx.set_global(RegexHelpPlace(Rc::new(move |_, _| {
                let keeps = keeps.clone();
                DialogPlace { last: None, keep: Rc::new(move |bounds, _, _| keeps.set(Some(bounds.size))) }
            })))
        });
        let (help, own) = shown(cx).expect("a popup");
        let before = cx.windows().len();
        // The window has it already.
        assert_eq!(shown(cx).map(|(again, _)| again.entity_id()), Some(help.entity_id()));
        assert_eq!(cx.windows().len(), before);
        // Another window with the focus leaves it open.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), before);
        let mut own = VisualTestContext::from_window(own, cx);
        own.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), before - 1);
        assert!(kept.get().is_some_and(|size| size.width >= px(SIZE.width) && size.height > px(SIZE.height)));
        // It can show again, and closes with its window.
        shown(cx).expect("a popup");
        assert_eq!(cx.windows().len(), before);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert!(SHOWN.with_borrow(|shown| shown.is_empty()));
    }

    #[gpui::test]
    fn its_columns_give_way_down_to_their_words(cx: &mut TestAppContext) {
        let mut cx = window(cx);
        cx.update(|window, cx| {
            let blocks = page(cx);
            let sized = |width: f32| {
                let look = PageLook { border: gpui::Edges::all(BORDER), background: gpui::black(), font: None };
                Page::new(&blocks, &look, width, window, cx).size()
            };
            let (wide, narrow, narrowest) = (sized(700.), sized(400.), sized(100.));
            assert_eq!((wide.width, narrow.width), (700., 400.));
            // It breaks lines, and then it is wider than its pane.
            assert!(wide.height < narrow.height);
            assert!(narrowest.width > 100. && narrowest.width < 400.);
        });
    }
}
