// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/FontInfo.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/ComplexGlyphFragment.java

//! More or less room between the letters of a line: each is in the middle of a cell, its own width and the spacing.

use std::sync::{Arc, LazyLock};

use gpui::{Font, FontId, GlyphId, LineLayout, Pixels, ShapedGlyph, ShapedGlyphs, ShapedLine, ShapedRun, TextRun, Window, px};
use regex::Regex;

/// A line with spaced letters.
pub struct Spaced {
    /// With each glyph at the left of its cell: where carets and backgrounds are.
    pub cells: ShapedLine,
    /// With each glyph where it is drawn.
    pub drawn: ShapedLine,
}

/// Glyphs without ink that a ligature's own is drawn over.
#[derive(Default)]
pub struct Spacers(Vec<(FontId, GlyphId)>);

impl Spacers {
    /// Those of fonts whose ligatures have as many glyphs as characters. IntelliJ measures how far each glyph reaches to the left
    /// (`FontInfo.glyphLeftSideBearing`); here it is the glyph that different characters of ligatures become.
    pub fn of<'a>(fonts: impl Iterator<Item = &'a Font>, size: Pixels, window: &Window) -> Self {
        let mut done: Vec<&Font> = Vec::new();
        let mut found = Vec::new();
        for font in fonts {
            if done.contains(&font) {
                continue;
            }
            done.push(font);
            let first = |text: &'static str| {
                let run = TextRun { len: text.len(), font: font.clone(), ..TextRun::default() };
                let line = window.text_system().shape_line(text.into(), size, &[run], None);
                line.runs.first().and_then(|run| run.glyphs.first().map(|glyph| (run.font_id, glyph.id)))
            };
            found.extend(first("==").filter(|glyph| first("!=") == Some(*glyph)));
        }
        Self(found)
    }
}

fn is_mark_or_format(character: char) -> bool {
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{M}\p{Cf}]").unwrap());
    !character.is_ascii() && MARK.is_match(character.encode_utf8(&mut [0; 4]))
}

/// `takesLetterSpacingByUnicode`: not the letters of scripts that join them.
fn takes_spacing(character: char) -> bool {
    // `SCRIPTS_WITHOUT_LETTER_SPACING` and the tatweel.
    static JOINED: LazyLock<Regex> = LazyLock::new(|| {
        let scripts = [
            "Adlam",
            "Arabic",
            "Chorasmian",
            "Hanifi_Rohingya",
            "Mandaic",
            "Manichaean",
            "Mongolian",
            "Nko",
            "Old_Uyghur",
            "Phags_Pa",
            "Psalter_Pahlavi",
            "Sogdian",
            "Syriac",
            "Bengali",
            "Devanagari",
            "Gurmukhi",
            "Modi",
            "Ogham",
            "Sharada",
            "Syloti_Nagri",
            "Tirhuta",
        ];
        let scripts: String = scripts.iter().map(|script| format!(r"\p{{sc={script}}}")).collect();
        Regex::new(&format!(r"^[{scripts}\x{{640}}]")).unwrap()
    });
    !is_mark_or_format(character) && (character < '\u{600}' || !JOINED.is_match(character.encode_utf8(&mut [0; 4])))
}

/// `addLetterSpacing`: `spacing` after each letter, or nothing where there is none to space.
pub fn space_out(line: &ShapedLine, spacing: f32, spacers: &Spacers) -> Option<Spaced> {
    let text = line.text.as_ref();
    let glyphs: Vec<(FontId, &ShapedGlyph)> =
        line.runs.iter().flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph))).collect();
    let mut original: Vec<f32> = glyphs.iter().map(|(_, glyph)| f32::from(glyph.position.x)).collect();
    original.push(f32::from(line.width));
    let character = |i: usize| text[glyphs[i].1.index..].chars().next().unwrap_or(' ');
    let is_base: Vec<bool> = (0..glyphs.len()).map(|i| !is_mark_or_format(character(i)) && original[i + 1] > original[i]).collect();

    // `basesOfChars`: the glyph that the others at a byte, or after it, move with.
    let mut bases = vec![None; text.len() + 1];
    let mut spaced = vec![None; text.len() + 1];
    for (i, (_, glyph)) in glyphs.iter().enumerate() {
        spaced[glyph.index] = Some(0);
        if is_base[i] && bases[glyph.index].is_none() {
            bases[glyph.index] = Some(i);
        }
    }
    let mut base = bases.iter().flatten().next().copied()?;
    for at in &mut bases {
        base = at.unwrap_or(base);
        *at = Some(base);
    }
    let base_of = |i: usize| bases[glyphs[i].1.index].unwrap_or(base);
    // How many letters each glyph stands for, with those after it that have none.
    let mut cluster = 0;
    for (at, character) in text.char_indices() {
        if spaced[at].is_some() {
            cluster = at;
        }
        if takes_spacing(character) {
            *spaced[cluster].get_or_insert(0) += 1;
        }
    }
    let mut spacings = vec![0.; glyphs.len()];
    for (i, (_, glyph)) in glyphs.iter().enumerate() {
        let base = if is_base[i] { i } else { base_of(i) };
        // Once for several glyphs of the same letters.
        spacings[base] += spacing * spaced[glyph.index].replace(0).unwrap_or(0) as f32;
    }

    let (mut left, mut drawn) = (vec![0.; glyphs.len()], vec![0.; glyphs.len()]);
    // The spacing of each cell, by where it is.
    let mut cells: Vec<f32> = Vec::new();
    let mut shift = 0.;
    for i in (0..glyphs.len()).filter(|i| is_base[*i]) {
        let next = (i + 1..glyphs.len()).find(|next| is_base[*next]).unwrap_or(glyphs.len());
        let cell = spacings[i].max(original[i] - original[next]);
        left[i] = original[i] + shift;
        // `coveredCells`: a ligature is in the middle of all of its cells.
        let is_spacer = |i: &usize| spacers.0.contains(&(glyphs[*i].0, glyphs[*i].1.id));
        let covered = if is_spacer(&i) { 0 } else { (0..i).rev().take_while(is_spacer).count() };
        let before: f32 = cells.iter().rev().take(covered).sum();
        drawn[i] = left[i] + (cell - before) / 2.;
        cells.push(cell);
        shift += cell;
    }
    for i in (0..glyphs.len()).filter(|i| !is_base[*i]) {
        let base = base_of(i);
        (left[i], drawn[i]) = (left[base], original[i] + drawn[base] - original[base]);
    }

    let moved = |to: &[f32]| {
        let mut to = to.iter();
        let mut run = |run: &ShapedRun| {
            let mut glyphs = run.glyphs.clone().into_vec();
            for (glyph, x) in glyphs.iter_mut().zip(&mut to) {
                glyph.position.x = px(*x);
            }
            ShapedRun { font_id: run.font_id, glyphs: ShapedGlyphs::from_vec(glyphs) }
        };
        let layout = LineLayout {
            font_size: line.font_size,
            width: line.width + px(shift),
            ascent: line.ascent,
            descent: line.descent,
            runs: line.runs.iter().map(&mut run).collect(),
            len: line.len,
        };
        let mut line = line.clone();
        *line = Arc::new(layout);
        line
    };
    Some(Spaced { cells: moved(&left), drawn: moved(&drawn) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    /// A line whose glyphs are 10 wide, but for those of `narrow` characters: the glyph's number is the character's.
    fn line(text: &'static str, glyphs: &[(usize, char)], width: f32) -> ShapedLine {
        let mut line = ShapedLine::default();
        line.text = text.into();
        let mut x = 0.;
        let glyph = |&(index, id): &(usize, char)| {
            let glyph = ShapedGlyph { id: GlyphId(id as u32), position: point(px(x), px(0.)), index, is_emoji: false };
            x += if is_mark_or_format(id) { 0. } else { 10. };
            glyph
        };
        let glyphs: Vec<_> = glyphs.iter().map(glyph).collect();
        let run = ShapedRun { font_id: FontId(0), glyphs: ShapedGlyphs::from_vec(glyphs) };
        *line = Arc::new(LineLayout {
            font_size: px(10.),
            width: px(width),
            ascent: px(8.),
            descent: px(2.),
            runs: vec![run],
            len: text.len(),
        });
        line
    }

    fn xs(line: &ShapedLine) -> Vec<f32> {
        line.runs[0].glyphs.iter().map(|glyph| f32::from(glyph.position.x)).collect()
    }

    #[test]
    fn letters_are_in_the_middle_of_their_cells() {
        let spaced = space_out(&line("abc", &[(0, 'a'), (1, 'b'), (2, 'c')], 30.), 2., &Spacers(Vec::new())).unwrap();
        assert_eq!((xs(&spaced.cells), xs(&spaced.drawn)), (vec![0., 12., 24.], vec![1., 13., 25.]));
        assert_eq!(f32::from(spaced.cells.width), 36.);
        // Closer, but no more than on top of each other.
        let spaced = space_out(&line("ab", &[(0, 'a'), (1, 'b')], 20.), -20., &Spacers(Vec::new())).unwrap();
        assert_eq!((xs(&spaced.cells), f32::from(spaced.cells.width)), (vec![0., 0.], 0.));
    }

    #[test]
    fn marks_stay_with_their_letters() {
        let spaced = space_out(&line("a\u{301}b", &[(0, 'a'), (1, '\u{301}'), (3, 'b')], 20.), 2., &Spacers(Vec::new())).unwrap();
        assert_eq!((xs(&spaced.cells), xs(&spaced.drawn)), (vec![0., 0., 12.], vec![1., 11., 13.]));
        // One glyph for several letters has the room of all.
        let spaced = space_out(&line("fib", &[(0, 'x'), (2, 'b')], 20.), 2., &Spacers(Vec::new())).unwrap();
        assert_eq!((xs(&spaced.cells), xs(&spaced.drawn)), (vec![0., 14.], vec![2., 15.]));
        assert!(space_out(&line("", &[], 0.), 2., &Spacers(Vec::new())).is_none());
    }

    #[test]
    fn ligatures_are_in_the_middle_of_all_their_cells() {
        let spacers = Spacers(vec![(FontId(0), GlyphId(1))]);
        let spaced = space_out(&line("a->", &[(0, 'a'), (1, '\u{1}'), (2, '>')], 30.), 2., &spacers).unwrap();
        assert_eq!((xs(&spaced.cells), xs(&spaced.drawn)), (vec![0., 12., 24.], vec![1., 13., 24.]));
    }

    #[test]
    fn joined_scripts_have_no_spacing() {
        assert!(takes_spacing('a') && takes_spacing('é') && takes_spacing('漢') && takes_spacing('א'));
        for character in ['ب', '\u{640}', 'क', '\u{301}', '\u{200d}', 'ᠠ'] {
            assert!(!takes_spacing(character), "{character:?}");
        }
    }
}
