// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBLabel.java (setCopyable)
// - platform/diff-impl/src/com/intellij/diff/impl/ui/FilePathDiffTitleCustomizer.kt (DiffFilePathLabel, SplitBySeparatorKeepFileNamePolicy)
// - platform/util/ui/src/com/intellij/util/ui/FilePathSplittingPolicy.java
// - platform/util/ui/src/com/intellij/util/ui/SplitBySeparatorPolicy.java

//! A label of one line whose text can be selected and copied, and which takes the room it is given: a text too wide for it ends in
//! dots after a whole letter, a path loses folders in its middle.

use gpui::{App, ElementId, Hsla, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::selectable_text::{Selectable, SelectableKind};
use crate::text_metrics::{TEXT_PANE_CARET_WIDTH, java_string_width};
use crate::wrapped_text::{Run, WrappedText};
use crate::{ActiveTheme as _, size_aware};

const DOTS: &str = "...";

#[derive(IntoElement)]
pub struct CopyableLabel {
    id: ElementId,
    text: SharedString,
    color: Option<Hsla>,
    is_path: bool,
}

impl CopyableLabel {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), color: None, is_path: false }
    }

    /// Of a file's path.
    pub fn path(id: impl Into<ElementId>, path: impl Into<SharedString>) -> Self {
        Self { is_path: true, ..Self::new(id, path) }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// The room that a label with `text` takes (`JBLabel.getPreferredSize`, its text pane's).
    pub fn preferred_size(text: &str, window: &Window, cx: &App) -> gpui::Size<Pixels> {
        let theme = cx.theme();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let height = crate::FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx).height;
        gpui::size(java_string_width(text, &font, size, window) + px(TEXT_PANE_CARET_WIDTH), px(height as f32))
    }
}

impl RenderOnce for CopyableLabel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let Self { id, text, color, is_path } = self;
        let color = color.unwrap_or_else(|| theme.color_or("Label.foreground", 0xDFE1E5));
        size_aware(move |room: gpui::Size<Pixels>, window, _| {
            let width = |text: &str| f32::from(java_string_width(text, &font, size, window));
            let room = f32::from(room.width);
            let (text, shown) = match is_path {
                true => (shortened_path(&text, |text| width(text) <= room).into(), None),
                false => {
                    let end = place_of_dots(&text, room, &width);
                    (text, end)
                }
            };
            let label = WrappedText::new(vec![Run::new(text, font.clone(), color)], f32::MAX, size);
            let label = label.selectable(Selectable::new(id, SelectableKind::Label));
            let place = div().size_full().overflow_hidden().flex().items_center().whitespace_nowrap();
            match shown {
                None => place.child(label),
                Some(end) => place
                    .child(div().flex_none().w(px(end)).h_full().overflow_hidden().flex().items_center().child(label))
                    .child(WrappedText::new(vec![Run::new(DOTS, font, color)], f32::MAX, size)),
            }
        })
    }
}

/// Where the dots start, for a text that has no room: a letter before the one next to the last place for them, so that no half of a
/// letter shows.
fn place_of_dots(text: &str, room: f32, width: &impl Fn(&str) -> f32) -> Option<f32> {
    if width(text) + TEXT_PANE_CARET_WIDTH <= room {
        return None;
    }
    let last = room - width(DOTS);
    let places: Vec<f32> = text.char_indices().map(|(at, _)| at).chain([text.len()]).map(|end| width(&text[..end])).collect();
    let nearest = places.windows(2).take_while(|pair| (pair[0] + pair[1]) / 2. <= last).count();
    Some(places[nearest.saturating_sub(1)])
}

/// The most of `path` that `fits` (`FilePathSplittingPolicy.getOptimalTextForComponent`), at least the file's name.
fn shortened_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    let mut shown = path_in(path, 0);
    // Any shorter one is the name too.
    for length in file_name(path).chars().count()..=path.chars().count() {
        let longer = path_in(path, length);
        if longer != shown && !fits(&longer) {
            return shown;
        }
        shown = longer;
    }
    shown
}

fn file_name(path: &str) -> &str {
    path.rsplit(std::path::is_separator).next().unwrap_or(path)
}

/// `path` in `length` characters: its name, and folders of its start and its end by turns around dots
/// (`SplitBySeparatorPolicy.getPresentableName`). Just the name where there is no room for more.
fn path_in(path: &str, length: usize) -> String {
    let count = |text: &str| text.chars().count();
    let name = file_name(path);
    if count(path) <= length {
        return path.to_owned();
    }
    if length <= count(name) {
        return name.to_owned();
    }
    // The name, a separator, its folder, a separator, that one's folder and so on.
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = path;
    while let Some((at, separator)) = rest.char_indices().rev().find(|(_, c)| std::path::is_separator(*c)) {
        parts.push(&rest[at + separator.len_utf8()..]);
        parts.push(&rest[at..at + separator.len_utf8()]);
        rest = &rest[..at];
    }
    parts.push(rest);
    let (mut start, mut end) = (String::new(), Vec::new());
    let mut used = 0;
    // The next of the name's side, then of the root's side.
    let (mut low, mut high) = (0, parts.len());
    while low < high {
        let of_end = low + high == parts.len();
        let part = if of_end { parts[low] } else { parts[high - 1] };
        used += count(part);
        if used + DOTS.len() > length {
            break;
        }
        if of_end {
            end.push(part);
            low += 1;
        } else {
            start.push_str(part);
            high -= 1;
        }
    }
    if end.is_empty() {
        return name.to_owned();
    }
    end.reverse();
    format!("{start}{DOTS}{}", end.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_loses_folders_in_its_middle() {
        let path = "one/two/three/file.txt";
        let shown = |length| path_in(path, length);
        assert_eq!(shown(3), "file.txt");
        assert_eq!(shown(10), "file.txt", "no room for the dots");
        assert_eq!(shown(11), "...file.txt");
        assert_eq!(shown(14), "one...file.txt");
        assert_eq!(shown(15), "one.../file.txt");
        assert_eq!(shown(16), "one/.../file.txt");
        assert_eq!(shown(21), "one/...three/file.txt");
        assert_eq!(shown(22), path);
        assert_eq!(path_in("/file.txt", 8), "file.txt");
        let fitting = |room: usize| shortened_path(path, |text| text.len() <= room);
        assert_eq!(fitting(2), "file.txt");
        assert_eq!(fitting(15), "one.../file.txt");
        assert_eq!(fitting(40), path);
        assert_eq!(shortened_path("file.txt", |_| false), "file.txt");
    }

    #[test]
    fn dots_come_after_a_whole_letter() {
        let width = |text: &str| text.chars().count() as f32 * 10.;
        assert_eq!(place_of_dots("abcdefgh", 81., &width), None);
        assert_eq!(place_of_dots("abcdefgh", 80., &width), Some(40.));
        assert_eq!(place_of_dots("abcdefgh", 74., &width), Some(30.));
        assert_eq!(place_of_dots("abcdefgh", 20., &width), Some(0.));
    }
}
