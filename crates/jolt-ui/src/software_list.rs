// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/build-scripts/licenses/src/LibraryLicensesListGenerator.kt
// - platform/platform-impl/src/com/intellij/ide/actions/AboutDialog.java (showOssInfo)
// - platform/platform-impl/src/com/intellij/util/ui/SwingHelper.java (createHtmlViewer)

//! The table of the software that a program is made with: the name, the version and the license of each, with links.
//!
//! IntelliJ's is a page of HTML that its build writes. A license is one link there; here each license in an expression such as
//! `MIT OR Apache-2.0` has its own, to its text on the site of SPDX.

use std::rc::Rc;

use gpui::{
    App, Context, Edges, Entity, FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::documentation_pane::{Block, OpenLink, Page, PageLook, PlainRow, Span, TableLook, TextKind};
use crate::scrollbar::{self, Scrollbar};
use crate::{ActiveTheme as _, fonts};

/// The page's own style sheet, whose pixels Swing makes 1.3 as large, as it does those of the padding in `LafCssProvider`: 3 of
/// 3.9 are left.
const PIXEL: f32 = 1.3;
const TABLE_WIDTH: f32 = 560. * PIXEL;
const COLUMN_WIDTHS: [f32; 2] = [410. * PIXEL, 150. * PIXEL];
const CELL_PADDING: f32 = 3.;
/// Swing's default `border-spacing`.
const CELL_SPACING: f32 = 2.;
const NAME_COLOR: u32 = 0x4A78C2;
const VERSION_COLOR: u32 = 0x888888;
const LICENSE_COLOR: u32 = 0x779DBD;
/// What replaces it in a dark theme (`showOssInfo`).
const DARK_LICENSE_COLOR: u32 = 0x5676A0;
/// `body {font-size: 14pt}`.
const FONT_SIZE: f32 = 14.;
/// `JBUI.Borders.empty(0, 5, 5, 5)`.
const BORDER: Edges<f32> = Edges { top: 0., right: 5., bottom: 5., left: 5. };
const LICENSES: &str = "https://spdx.org/licenses/";

/// `body {font-family: "Segoe UI", Tahoma, …, sans-serif}`: Swing finds none of them on macOS and Linux and takes its own default.
fn font(cx: &App) -> SharedString {
    if cfg!(target_os = "windows") { "Segoe UI".into() } else { fonts::sans_serif(cx) }
}

/// What a program is made with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Software {
    pub name: String,
    pub version: String,
    /// An SPDX license expression.
    pub license: String,
    pub url: String,
}

/// The table in a pane that scrolls.
pub struct SoftwareList {
    page: Vec<Block>,
    /// Laid out for a width and a background.
    placed: Option<(Pixels, Hsla, Rc<Page>)>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    bar: Entity<Scrollbar>,
}

impl SoftwareList {
    /// `software` is in the order it shows in.
    pub fn new(software: &[Software], cx: &mut Context<Self>) -> Self {
        let license = gpui::rgb(if cx.theme().is_dark() { DARK_LICENSE_COLOR } else { LICENSE_COLOR }).into();
        let scroll = ScrollHandle::new();
        let bar = scrollbar::for_handle(&scroll, cx);
        Self { page: vec![table(software, license)], placed: None, focus: cx.focus_handle(), scroll, bar }
    }

    fn placed(&mut self, width: Pixels, background: Hsla, window: &Window, cx: &App) -> Rc<Page> {
        if let Some((for_width, on, page)) = &self.placed
            && (*for_width, *on) == (width, background)
        {
            return page.clone();
        }
        let look = PageLook { border: BORDER, background, font: Some((font(cx), px(FONT_SIZE))) };
        let page = Rc::new(Page::new(&self.page, &look, f32::from(width), window, cx));
        self.placed = Some((width, background, page.clone()));
        page
    }
}

impl Focusable for SoftwareList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SoftwareList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `JBColor.WHITE`.
        let background = if cx.theme().is_dark() { cx.theme().color_or("List.background", 0x191A1C) } else { gpui::white() };
        // Before it was laid out once, it isn't known how wide the pane is; the table is wider than the dialog it is for anyway.
        let bar = if self.bar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let width = self.scroll.bounds().size.width - bar;
        let page = self.placed(width, background, window, cx);
        let open: OpenLink = Rc::new(|link, _, cx| cx.open_url(link));
        let page = page.render(&self.scroll, &self.focus, &open, window, cx);
        // `HORIZONTAL_SCROLLBAR_NEVER`.
        let page = div().id("software").size_full().overflow_x_hidden().overflow_y_scroll().track_scroll(&self.scroll).child(page);
        let pane = scrollbar::vertical_pane(page, &self.scroll, &self.bar, cx).size_full().bg(background);
        scrollbar::pane_border(pane, window, cx).bg(background)
    }
}

/// `generateHtml`.
fn table(software: &[Software], license: Hsla) -> Block {
    let look = TableLook {
        padding: CELL_PADDING,
        spacing: CELL_SPACING,
        widths: Some((TABLE_WIDTH, COLUMN_WIDTHS.map(f32::floor).into())),
        centered_header: true,
    };
    let title = |text: &str| Block::Text(TextKind::Plain, vec![Span { text: text.into(), bold: true, ..Span::default() }]);
    let row = |software: &Software| {
        let name = Span {
            text: software.name.clone(),
            color: Some(gpui::rgb(NAME_COLOR).into()),
            link: Some(software.url.clone().into()),
            ..Span::default()
        };
        let mut named = vec![name];
        if !software.version.is_empty() {
            named.push(Span { text: " ".into(), ..Span::default() });
            named.push(Span { text: software.version.clone(), color: Some(gpui::rgb(VERSION_COLOR).into()), ..Span::default() });
        }
        let licenses = parts(&software.license).into_iter().map(|(text, is_license)| Span {
            text: text.into(),
            color: Some(license),
            link: is_license.then(|| format!("{LICENSES}{text}.html").into()),
            ..Span::default()
        });
        PlainRow::Cells(vec![Block::Text(TextKind::Plain, named), Block::Text(TextKind::Plain, licenses.collect())])
    };
    let header = PlainRow::Header(vec![title("Software"), title("License")], None);
    Block::PlainTable(look, std::iter::once(header).chain(software.iter().map(row)).collect())
}

/// The parts of a license expression, and whether each is the identifier of a license or of an exception from one.
fn parts(expression: &str) -> Vec<(&str, bool)> {
    let is_word = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.');
    let words = expression.split_inclusive(|ch| !is_word(ch)).flat_map(|word| {
        let end = word.trim_end_matches(|ch| !is_word(ch)).len();
        let (word, after) = word.split_at(end);
        [(word, !matches!(word, "AND" | "OR" | "WITH")), (after, false)]
    });
    let mut parts: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    for (text, is_license) in words.filter(|(text, _)| !text.is_empty()) {
        let end = start + text.len();
        match parts.last_mut() {
            // What is between two licenses is one text.
            Some((last, false)) if !is_license => *last = &expression[start - last.len()..end],
            _ => parts.push((text, is_license)),
        }
        start = end;
    }
    parts
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn each_license_of_an_expression_is_a_link() {
        assert_eq!(parts("MIT"), [("MIT", true)]);
        assert_eq!(parts("MIT/Apache-2.0"), [("MIT", true), ("/", false), ("Apache-2.0", true)]);
        assert_eq!(
            parts("(MIT OR Apache-2.0) AND Unicode-3.0"),
            [("(", false), ("MIT", true), (" OR ", false), ("Apache-2.0", true), (") AND ", false), ("Unicode-3.0", true)]
        );
        assert_eq!(parts("Apache-2.0 WITH LLVM-exception"), [("Apache-2.0", true), (" WITH ", false), ("LLVM-exception", true)]);
        assert_eq!(parts(""), []);
    }

    #[gpui::test]
    fn the_columns_have_the_widths_of_the_style_sheet(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let software = |name: &str, license: &str| Software {
            name: name.into(),
            version: "1.0".into(),
            license: license.into(),
            url: "https://example.com".into(),
        };
        let software = [software("one", "MIT"), software("two", "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT")];
        let (list, mut cx) = cx.add_window_view(|_, cx| SoftwareList::new(&software, cx));
        let cx = &mut cx;
        cx.run_until_parked();
        let (narrow, wide) = cx.update(|window, cx| {
            list.update(cx, |list, cx| {
                let mut size = |width: f32| list.placed(px(width), gpui::black(), window, cx).size();
                (size(100.), size(1000.))
            })
        });
        // The table is as wide in any pane, so its rows are as high.
        assert_eq!(narrow.width, TABLE_WIDTH + BORDER.left + BORDER.right);
        assert_eq!((wide.width, wide.height), (1000., narrow.height));
    }
}
