// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/SpeedSearchBase.java (SearchPopup, SearchField)
// - platform/platform-api/src/com/intellij/ui/speedSearch/SpeedSearchSupply.java (the colors)
// - platform/platform-api/src/com/intellij/ui/speedSearch/SpeedSearch.java (PUNCTUATION_MARKS)
// - platform/platform-impl/src/com/intellij/ui/SpeedSearchComparator.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java (the icon's place)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java (margins, height)

//! A component's speed search (`SpeedSearchBase`): typing over a tree or a list opens a small field
//! above the component's top left (`SearchPopup` in the window's popup layer), and the component
//! selects the next element whose text matches what was typed (`SpeedSearchComparator`); the
//! field's text turns red when nothing matches. The component keeps the focus and hands the field
//! its keys (the field is not focusable); its renderers mark the matches
//! ([`crate::colored_text::ColoredCell::highlight_matches`]).

mod host;

pub use host::{SpeedSearch, SpeedSearchHost, SpeedSearchInput, bind_keys};

use gpui::{AnyElement, App, Hsla, InteractiveElement as _, IntoElement, ParentElement, Styled, Window, div, px, size};

use crate::name_matcher::{MinusculeMatcher, name_to_word_list, split_name_into_word_list};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `SpeedSearch.PUNCTUATION_MARKS`: the characters besides letters and digits that start a search.
pub const PUNCTUATION_MARKS: &str = "*_-+\"'/.#$>: ,;?!@%^&";

/// `SpeedSearchBase.processKeyEvent`: whether a typed character opens the popup.
pub fn starts_search(c: char) -> bool {
    c.is_alphanumeric() || (!c.is_whitespace() && PUNCTUATION_MARKS.contains(c))
}

/// `UIUtil.isReallyTypedEvent`: the text that a keystroke types, if it does.
pub(crate) fn typed(keystroke: &gpui::Keystroke) -> Option<&str> {
    let modifiers = keystroke.modifiers;
    let types = if cfg!(target_os = "macos") { !modifiers.platform } else { !modifiers.alt } && !modifiers.control;
    keystroke.key_char.as_deref().filter(|text| types && !text.is_empty() && text.chars().all(|c| !c.is_control()))
}

thread_local! {
    /// The keystroke being dispatched, recorded before the key bindings run.
    static KEYSTROKE: std::cell::RefCell<Option<gpui::Keystroke>> = const { std::cell::RefCell::new(None) };
}

/// Records each keystroke before the keymap's bindings take it, so that a component's own
/// shortcut can outrank the keymap's action for the same keys, as `IdeKeyEventDispatcher` lets a
/// shortcut registered on the focused component (`registerCustomShortcutSet`) do when enabled.
pub fn init(cx: &mut App) {
    static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    cx.intercept_keystrokes(|event, _, _| KEYSTROKE.with(|keystroke| *keystroke.borrow_mut() = Some(event.keystroke.clone()))).detach();
}

/// Whether the keystroke being dispatched is the delete-last-word action's: Cmd+Backspace on
/// macOS, Ctrl+Backspace elsewhere (`SpeedSearchBase.setupListeners`).
pub fn is_delete_word_keystroke() -> bool {
    KEYSTROKE.with(|keystroke| {
        keystroke.borrow().as_ref().is_some_and(|k| {
            let m = &k.modifiers;
            let command = if cfg!(target_os = "macos") { m.platform && !m.control } else { m.control && !m.platform };
            k.key == "backspace" && command && !m.alt && !m.shift
        })
    })
}

/// `SpeedSearchComparator`: how a pattern matches an element's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comparator {
    /// `shouldMatchFromTheBeginning`: else the pattern may match anywhere (a leading `*`).
    pub from_beginning: bool,
    /// `shouldMatchCamelCase`: the pattern's words joined by `*`.
    pub camel_case: bool,
    /// `hardSeparators`: a lowercase letter of the pattern doesn't match across them.
    pub separators: &'static str,
    /// Whether every match in the text is one (`MatcherBuilder.allOccurrences`), not only the first.
    pub all_occurrences: bool,
    /// Whether the pattern is only looked for as it is, ignoring case (`SubstringSpeedSearchComparator`).
    pub is_substring: bool,
}

/// `SpeedSearchUtil.getDefaultHardSeparators`.
pub const HARD_SEPARATORS: &str = "\u{1F}";

impl Comparator {
    /// `TreeSpeedSearch`'s: `new SpeedSearchComparator(false, true)`.
    pub const TREE: Self = Self { camel_case: true, ..Self::DEFAULT };
    /// `new SpeedSearchComparator(false)`, `SpeedSearchBase`'s own.
    pub const DEFAULT: Self =
        Self { from_beginning: false, camel_case: false, separators: "", all_occurrences: false, is_substring: false };

    /// `LiveTemplateTree.SubstringSpeedSearchComparator`.
    pub const SUBSTRING: Self = Self { is_substring: true, ..Self::DEFAULT };

    /// `ListWithFilter`'s with `highlightAllOccurrences` (`SpeedSearch.createNewMatcher`).
    pub const LIST_FILTER: Self = Self { separators: HARD_SEPARATORS, all_occurrences: true, ..Self::DEFAULT };

    /// `obtainMatcher`: `NameUtil.buildMatcher` (case ignored, no hard separators) for the pattern.
    pub fn matcher(&self, pattern: &str) -> MinusculeMatcher {
        if self.is_substring {
            return MinusculeMatcher::substring(pattern);
        }
        let mut pattern = pattern.to_owned();
        if self.camel_case {
            pattern = name_to_word_list(&pattern).join("*");
        }
        if !self.from_beginning && !pattern.starts_with('*') {
            pattern = format!("*{pattern}");
        }
        let builder = crate::name_matcher::MatcherBuilder::new(&pattern).with_separators(self.separators);
        if self.all_occurrences { builder.all_occurrences() } else { builder }.build()
    }
}

/// `SpeedSearchBase.SearchField`'s icon extension: `AllIcons.Actions.Search` before the text,
/// `getIconGap` 10 after it.
const ICON: &str = "expui/general/search.svg";
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 10.;
/// `IconHolder`'s width in the New UI: the icon and `JBUI.scale(1) * 2`.
const ICON_SLOT: f32 = ICON_SIZE + 2.;
/// `DarculaTextFieldUI.getDefaultMargins` for a field without a `DarculaTextBorderNew` (the search
/// field's border is null): 2 above and below, 6 at the sides.
const MARGIN_X: f32 = 6.;
const MARGIN_Y: f32 = 2.;
/// `SearchField.getPreferredSize`: the text's width plus 10.
const TEXT_EXTRA: f32 = 10.;
/// `JBUI.Borders.customLine(BORDER_COLOR)`: the popup's line.
const BORDER: f32 = 1.;
/// `editorsearch.search.hint`: the field's empty text.
const EMPTY_TEXT: &str = "Search";

/// The popup's state: the pattern (typed at its end: the field's caret never moves), whether
/// nothing matches it, and the caret's blink phase.
#[derive(Clone, Debug)]
pub struct SearchPopup {
    text: String,
    /// Where text an input method is composing starts: it runs to the end, underlined, and is part
    /// of the pattern while it's composed (Swing puts composed text in the field's document).
    marked: Option<usize>,
    error: bool,
    caret_visible: bool,
    /// Bumped to restart the caret's blink.
    pub blink_epoch: u64,
}

impl SearchPopup {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_owned(), marked: None, error: false, caret_visible: true, blink_epoch: 0 }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_owned();
        self.show_caret();
    }

    /// `updateSelection` and `handleInsert`: the field's text red while nothing matches.
    pub fn set_error(&mut self, error: bool) {
        self.error = error;
    }

    pub fn insert(&mut self, text: &str) {
        self.compose(text, false);
    }

    /// An input method's text: in place of the text being composed (or at the end), still
    /// composed when `mark` is set (`processInputMethodEvent`), committed otherwise.
    pub fn compose(&mut self, text: &str, mark: bool) {
        let start = self.marked.unwrap_or(self.text.len());
        self.text.truncate(start);
        self.text.push_str(text);
        self.marked = (mark && !text.is_empty()).then_some(start);
        self.show_caret();
    }

    /// The composed text's byte range, if any.
    pub fn marked_range(&self) -> Option<std::ops::Range<usize>> {
        self.marked.map(|start| start..self.text.len())
    }

    /// The input method stopped composing: the composed text stays.
    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Where the field's text starts in the popup, and the x after `text`'s first `byte` bytes
    /// from there: the caret's place for an input method's candidate window.
    pub fn text_x(&self, byte: usize, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let insets = border_insets(cx);
        let start = BORDER + insets.0 + MARGIN_X + ICON_SLOT + ICON_GAP;
        let prefix = &self.text[..byte.min(self.text.len())];
        (start, crate::text_metrics::java_text_width(prefix, &font, theme.ui_font_size, window).floor())
    }

    /// Backspace: the last character goes; an empty field keeps the key to itself
    /// (`SearchField.processKeyEvent`). Whether the text changed.
    pub fn backspace(&mut self) -> bool {
        self.marked = None;
        let changed = self.text.pop().is_some();
        self.show_caret();
        changed
    }

    /// The delete-last-word action (Cmd+Backspace, Ctrl+Backspace elsewhere): the text up to its last
    /// word (`NameUtilCore.splitNameIntoWordList`), trimmed. Whether it applied.
    pub fn delete_last_word(&mut self) -> bool {
        let words = split_name_into_word_list(&self.text);
        let Some(last) = words.last() else { return false };
        let Some(index) = self.text.rfind(last.as_str()) else { return false };
        self.text = self.text[..index].trim().to_owned();
        self.show_caret();
        true
    }

    /// `DefaultCaret`: a change shows the caret and starts its blink over.
    pub fn show_caret(&mut self) {
        self.caret_visible = true;
        self.blink_epoch += 1;
    }

    /// The caret's blink (`TextField.caretBlinkRate`, 500 ms).
    pub fn blink(&mut self) {
        self.caret_visible = !self.caret_visible;
    }

    /// The popup's size (`SearchPopup.getPreferredSize`): the field's (`SearchField.getPreferredSize`:
    /// the wider of the text and the empty text, 10 more, the margins with the icon) inside the
    /// line and `SpeedSearch.borderInsets`.
    pub fn size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let text = f32::from(java_string_width(&self.text, &font, theme.ui_font_size, window));
        let empty = f32::from(java_string_width(EMPTY_TEXT, &font, theme.ui_font_size, window));
        let (field_width, field_height) = field_size(text.max(empty), cx);
        let insets = border_insets(cx);
        size(field_width + 2. * BORDER + insets.0 + insets.1, field_height + 2. * BORDER + insets.2 + insets.3)
    }

    /// The middle of the field's right edge in the popup.
    fn field_end(&self, window: &Window, cx: &App) -> gpui::Point<gpui::Pixels> {
        let size = self.size(window, cx);
        let (_, right, top, bottom) = border_insets(cx);
        let height = size.height - 2. * BORDER - top - bottom;
        gpui::point(px(size.width - BORDER - right), px(BORDER + top + (height / 2.).floor()))
    }

    /// The popup's panel at its size.
    pub fn render(&self, window: &Window, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let background = theme.color_chain(&["SpeedSearch.background", "Editor.SearchField.background", "TextField.background"], 0x1E1F22);
        let border = theme.color_chain(&["SpeedSearch.borderColor", "Editor.Toolbar.borderColor"], 0x43454A);
        let foreground: Hsla = if self.error {
            theme.color_chain(&["SpeedSearch.errorForeground", "SearchField.errorForeground"], 0xF75464)
        } else {
            theme.color_chain(&["SpeedSearch.foreground", "TextField.foreground", "ToolTip.foreground"], 0xDFE1E5)
        };
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let popup = self.size(window, cx);
        let insets = border_insets(cx);
        let (field_x, field_y) = (BORDER + insets.0, BORDER + insets.2);
        let field_height = popup.height - 2. * BORDER - insets.2 - insets.3;
        // `updateIconsLayout`: the icon's slot after the left margin, centered in the field less its
        // margins; the icon centered in the slot.
        let slot_top = MARGIN_Y + ((field_height - 2. * MARGIN_Y - ICON_SLOT) / 2.).floor();
        let icon_x = field_x + MARGIN_X + ((ICON_SLOT - ICON_SIZE) / 2.).floor();
        let icon_y = field_y + slot_top + ((ICON_SLOT - ICON_SIZE) / 2.).floor();
        // The text after the margin with the icon, centered (`BasicTextFieldUI`).
        let text_x = field_x + MARGIN_X + ICON_SLOT + ICON_GAP;
        let text_top = field_y + ((field_height as i32 - metrics.height) / 2) as f32;
        let baseline = text_top as i32 + metrics.ascent;
        // The caret at the text's end (`modelToView`), at the whole pixel its exact x falls in.
        let text_width = crate::text_metrics::java_text_width(&self.text, &font, theme.ui_font_size, window).floor();
        let caret = theme.color_or("TextField.caretForeground", 0xCED0D6);
        let placeholder = theme.color_or("Component.infoForeground", 0x73767C);
        // Children are placed inside the line (from the padding box).
        let line = |text: String, color: Hsla| {
            div()
                .absolute()
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(font.clone())
                .text_size(theme.ui_font_size)
                .text_color(color)
                .child(text)
        };
        // Composed text's underline: the input method's highlight as JBR's `CInputMethod` maps a
        // plain underline (`UNSELECTED_CONVERTED_TEXT_HIGHLIGHT`, `UNDERLINE_LOW_ONE_PIXEL`): a line
        // a pixel wide in the text's color, a pixel below the font's underline offset
        // (`StandardUnderline(1, 1)` at `y + underlineOffset`), over the composed text's advance,
        // filling the device pixels whose centers it covers.
        let underline = self.marked_range().filter(|range| !range.is_empty()).map(|range| {
            let scale = window.scale_factor();
            let offset = crate::fonts::underline_metrics(&theme.ui_font_family, gpui::FontWeight::NORMAL)
                .map_or(0., |(offset, _)| offset * f32::from(theme.ui_font_size));
            let advance = |text: &str| crate::text_metrics::java_text_width(text, &font, theme.ui_font_size, window);
            let x0 = text_x + advance(&self.text[..range.start]);
            let x1 = x0 + advance(&self.text[range.clone()]);
            let y = baseline as f32 + offset + 1.;
            let snap = |v: f32| (v * scale - 0.5).ceil() / scale;
            let (left, right, top, bottom) = (snap(x0), snap(x1), snap(y - 0.5), snap(y + 0.5));
            div().absolute().left(px(left - BORDER)).top(px(top - BORDER)).w(px(right - left)).h(px(bottom - top)).bg(foreground)
        });
        div()
            .id("speed-search-popup")
            .relative()
            .w(px(popup.width))
            .h(px(popup.height))
            .bg(background)
            .border(px(BORDER))
            .border_color(border)
            // A text field: the text cursor; the press stays in the popup (the layered pane's
            // component takes it).
            .cursor_text()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().absolute().left(px(icon_x - BORDER)).top(px(icon_y - BORDER)).child(crate::icon(ICON).size(px(ICON_SIZE))))
            .child(if self.text.is_empty() {
                // The empty text (`TextComponentEmptyText`): a `SimpleColoredComponent` from the
                // field's insets and margins less its own ipad, as wide as its text, in grayed
                // attributes.
                let (ipad_x, ipad_y) = (crate::colored_text::IPAD_LEFT, crate::colored_text::IPAD_TOP);
                let left = field_x + MARGIN_X + ICON_SLOT + ICON_GAP - ipad_x;
                let top = field_y + MARGIN_Y - ipad_y;
                let height = field_height - 2. * (MARGIN_Y - ipad_y);
                div()
                    .absolute()
                    .left(px(left - BORDER))
                    .top(px(top - BORDER))
                    .h(px(height))
                    .child(
                        crate::colored_text::ColoredCell::new(height).append(crate::colored_text::Fragment::new(EMPTY_TEXT, placeholder)),
                    )
                    .into_any_element()
            } else {
                line(self.text.clone(), foreground)
                    .left(px(text_x - BORDER))
                    .top(metrics.top_for_baseline(baseline - BORDER as i32))
                    .into_any_element()
            })
            .children(underline)
            .children(self.caret_visible.then(|| {
                div()
                    .absolute()
                    .left(px(text_x - BORDER + text_width))
                    .top(px(text_top - BORDER))
                    .w(px(1.))
                    .h(px(metrics.height as f32))
                    .bg(caret)
            }))
            .into_any_element()
    }
}

/// `SpeedSearchUtil.applySpeedSearchHighlighting(…, mainTextOnly = true, …)`: the matches of the
/// speed search's pattern (`matchingFragments`) in the cell's main text, its first `main_fragments`
/// fragments, marked as search matches. Without main text (0) all of it counts, as in `SimpleColoredComponent.getCharSequence`.
/// A cell without a speed search going is returned as it is.
pub fn highlight(
    cell: crate::colored_text::ColoredCell,
    main_fragments: usize,
    matcher: Option<&MinusculeMatcher>,
) -> crate::colored_text::ColoredCell {
    let Some(matcher) = matcher else { return cell };
    let main_fragments = if main_fragments == 0 { usize::MAX } else { main_fragments };
    let text = cell.main_text(main_fragments);
    match matcher.matching_fragments(&text) {
        Some(fragments) => {
            let ranges = crate::name_matcher::byte_ranges(&text, &fragments);
            cell.highlight_matches(main_fragments, &ranges)
        }
        None => cell,
    }
}

/// `SpeedSearch.borderInsets` (none unless the theme sets them): left, right, top, bottom.
fn border_insets(cx: &App) -> (f32, f32, f32, f32) {
    let insets = cx.theme().insets("SpeedSearch.borderInsets", jolt_theme::Insets { top: 0, left: 0, bottom: 0, right: 0 });
    (f32::from(insets.left), f32::from(insets.right), f32::from(insets.top), f32::from(insets.bottom))
}

/// The field's size for text `text_width` wide: `SearchField.getPreferredSize`'s width, and the
/// height `TextFieldWithPopupHandlerUI.updatePreferredSize` gives it: the font's height with the
/// margins, at least `TextField.minimumSize`'s height.
fn field_size(text_width: f32, cx: &App) -> (f32, f32) {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let minimum = f32::from(theme.size("TextField.minimumSize", jolt_theme::Size { width: 49, height: 24 }).height);
    let margin_left = MARGIN_X + ICON_SLOT + ICON_GAP;
    let width = text_width + TEXT_EXTRA + margin_left + MARGIN_X;
    let height = (metrics.height as f32 + 2. * MARGIN_Y).max(minimum);
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_comparator_joins_words() {
        let matcher = Comparator::TREE.matcher("ma");
        assert!(matcher.matches("main.rs"));
        assert!(Comparator::TREE.matcher("f05").matches("f050.txt"));
        let matcher = Comparator::SUBSTRING.matcher("É(x");
        assert_eq!(matcher.matching_fragments("aé(X)"), Some(vec![1..4]));
        assert!(!matcher.matches("é (x") && !matcher.matches("é"));
    }

    #[test]
    fn deleting_the_last_word() {
        let mut popup = SearchPopup::new("fooBar baz");
        assert!(popup.delete_last_word());
        assert_eq!(popup.text(), "fooBar");
        assert!(popup.delete_last_word());
        assert_eq!(popup.text(), "foo");
    }
}
