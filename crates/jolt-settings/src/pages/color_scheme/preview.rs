// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/highlighting/HighlightsExtractor.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorSettingsUtil.java
// - platform/platform-impl/src/com/intellij/openapi/options/colors/pages/GeneralColorsPage.kt

//! The texts of the color pages' previews: the places that their tags stand for.

use std::ops::Range;

use gpui::SharedString;
use jolt_editor::{ColorSample, SampleMark};

use super::model::SchemeOption;

/// What an option is an example of: a tag or a hint's name, and its key.
type Tags = &'static [(&'static str, &'static str)];

/// A page's text, with tags around the places that have a key's attributes.
pub struct SampleText {
    /// The name of a file in its language.
    pub file: Option<&'static str>,
    pub tags: Tags,
    /// The tags of hints (`getAdditionalInlineElementToDescriptorMap`), which don't close; what follows the name is their text.
    pub hints: Tags,
    /// The color keys that tags are examples of instead (`getAdditionalHighlightingTagToColorKeyMap`).
    pub colors: Tags,
    pub text: &'static str,
}

/// What a page sets in its preview (`EditorCustomization`).
#[derive(Clone, Copy, Default)]
pub struct Customization {
    /// The key of the color of the place that is folded.
    pub folded: Option<&'static str>,
    pub soft_margins: &'static [usize],
}

/// `GeneralColorsPage.customize`.
pub const GENERAL_CUSTOMIZATION: Customization = Customization { folded: Some("FOLDED_TEXT_BORDER_COLOR"), soft_margins: &[50, 70] };

fn find(tags: Tags, tag: &str) -> Option<&'static str> {
    tags.iter().find(|(name, _)| *name == tag).map(|(_, key)| *key)
}

/// A tag in the text.
struct Tag<'a> {
    range: Range<usize>,
    name: &'a str,
    opens: bool,
}

/// The next tag from `at` on, known or not (`findTagName`).
fn next_tag(text: &str, mut at: usize) -> Option<Tag<'_>> {
    loop {
        let mut start = at + text[at..].find('<')?;
        start += text[start..].bytes().take_while(|byte| *byte == b'<').count() - 1;
        let opens = !text[start + 1..].starts_with('/');
        let name = start + 1 + usize::from(!opens);
        if !text[name..].starts_with(|first: char| first.is_alphabetic() || first == '_') {
            at = name;
            continue;
        }
        let end = name + text[name..].find('>')?;
        match text[name..end].find('<') {
            Some(other) => at = name + other,
            None => return Some(Tag { range: start..end + 1, name: &text[name..end], opens }),
        }
    }
}

impl SampleText {
    /// The text without its tags, and the places that they stand for (`extractHighlights`).
    pub fn sample(&self, options: &[SchemeOption], customization: Customization) -> ColorSample {
        let mut sample =
            ColorSample { file: self.file.map(Into::into), soft_margins: customization.soft_margins.to_vec(), ..ColorSample::default() };
        // `keyToDisplayTextMap`.
        let name = |key: &str| options.iter().find(|option| option.key == key).map(|option| option.path.into()).unwrap_or_default();
        let (mut at, mut cut, mut chars, mut open) = (0, 0, 0, Vec::new());
        while let Some(tag) = next_tag(self.text, at) {
            at = tag.range.end;
            let (word, rest) = tag.name.split_once(' ').unwrap_or((tag.name, ""));
            let (hint, key) = (find(self.hints, word), find(self.tags, tag.name));
            if hint.is_none() && key.is_none() {
                continue;
            }
            let before = &self.text[cut..tag.range.start];
            sample.text.push_str(before);
            chars += before.chars().count();
            cut = tag.range.end;
            let color_key = find(self.colors, word);
            if let Some(key) = hint {
                let hint = Some(SharedString::from(rest.trim()));
                sample.marks.push(SampleMark { range: chars..chars, key, color_key, hint, name: name(key) });
            } else if tag.opens {
                open.push(chars);
            } else if let (Some(start), Some(key)) = (open.pop(), key) {
                sample.marks.push(SampleMark { range: start..chars, key, color_key, hint: None, name: name(key) });
            }
        }
        sample.text.push_str(&self.text[cut..]);
        let folded = customization.folded.and_then(|key| sample.marks.iter().find(|mark| mark.color_key == Some(key)));
        sample.folded = folded.map(|mark| mark.range.clone());
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::super::{options, samples};
    use super::*;

    const TEXT: SampleText = SampleText {
        file: None,
        tags: &[("a", "KEY_A"), ("b", "KEY_B")],
        hints: &[("hint", "HINT")],
        colors: &[("b", "COLOR")],
        text: "é <a>x<b>y</b></a> <<a>2</a> <c>z</c> f(<hint p: >1) 1 < 2 </ 3 <d <a>e</a>",
    };

    #[test]
    fn known_tags_become_places() {
        let sample = TEXT.sample(&[], Customization::default());
        assert_eq!(sample.text, "é xy <2 <c>z</c> f(1) 1 < 2 </ 3 <d e");
        let places: Vec<_> = sample.marks.iter().map(|mark| (mark.range.clone(), mark.key, mark.color_key)).collect();
        let expected =
            [(3..4, "KEY_B", Some("COLOR")), (2..4, "KEY_A", None), (6..7, "KEY_A", None), (19..19, "HINT", None), (36..37, "KEY_A", None)];
        assert_eq!(places, expected);
        assert_eq!(sample.marks[3].hint, Some("p:".into()));
    }

    #[test]
    fn the_general_page_has_a_fold() {
        let sample = samples::GENERAL.sample(options::GENERAL, GENERAL_CUSTOMIZATION);
        let folded = sample.folded.unwrap();
        let text: String = sample.text.chars().skip(folded.start).take(folded.len()).collect();
        assert_eq!(text, "Folded text with highlighting");
        assert_eq!(sample.marks[0].name, "Code//TODO defaults");
    }

    #[test]
    fn no_tag_is_left() {
        let pages = [&samples::GENERAL, &samples::LANGUAGE_DEFAULTS, &samples::HTML, &samples::JSON, &samples::MARKDOWN];
        for page in pages.into_iter().chain([&samples::PYTHON, &samples::SHELL, &samples::TOML, &samples::XML, &samples::YAML]) {
            let sample = page.sample(&[], Customization::default());
            for (tag, _) in page.tags {
                assert!(!sample.text.contains(&format!("</{tag}>")), "{tag} is left in {:?}", page.file);
            }
        }
    }
}
