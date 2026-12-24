// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateToggleAction.java (doAnnotate, computeBgColors)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotationsSettings.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotationPresentation.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/FillerColumn.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShortNameType.kt
// - platform/analysis-impl/src/com/intellij/codeHighlighting/ColorGenerator.java
// - plugins/git4idea/backend/src/annotate/GitFileAnnotation.java

//! "Annotate with Git Blame" (`AnnotateToggleAction` with Git's `GitFileAnnotation`): the gutter
//! columns for a file's blame, as the New UI shows them by default: a filler, the date and the
//! author's last name, each line over the color of its commit's age.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Local, TimeZone as _};
use gpui::{Hsla, SharedString};
use jolt_editor::{AnnotationColumn, GutterAnnotation};
use jolt_git::BlameLine;

/// `AnnotationsSettings`: five anchor colors and four between each two.
const ANCHORS: usize = 5;
const COLORS_BETWEEN_ANCHORS: usize = 4;
/// `FillerColumn.getWidth` in the New UI.
const FILLER_WIDTH: f32 = 8.;

/// The annotation of a file whose lines come from `lines`, `last_revision` being the file's last
/// commit (`getCurrentRevision`), whose lines show in the last commit's color.
pub(crate) fn annotation(
    lines: &[Option<BlameLine>],
    last_revision: Option<&str>,
    theme: &jolt_ui::Theme,
    now: &DateTime<Local>,
) -> GutterAnnotation {
    let color = |key: &str, fallback: u32| theme.scheme_color(key).unwrap_or_else(|| gpui::rgb(fallback).into());
    let normal = color("ANNOTATIONS_COLOR", 0x8D9199);
    let last = color("ANNOTATIONS_LAST_COMMIT_COLOR", 0xCED0D6);
    let palette = ordered_colors(theme);
    let backgrounds = order_colors(lines, &palette);

    let mut date = Vec::with_capacity(lines.len());
    let mut author = Vec::with_capacity(lines.len());
    let mut foreground = Vec::with_capacity(lines.len());
    let mut background = Vec::with_capacity(lines.len());
    for line in lines {
        match line {
            Some(info) => {
                date.push(SharedString::from(pretty_date(info.author_time, now)));
                author.push(SharedString::from(last_name(&info.author, &info.author_mail)));
                foreground.push(if last_revision == Some(info.hash.as_str()) { last } else { normal });
                background.push(backgrounds.as_ref().and_then(|colors| colors.get(&info.hash).copied()));
            }
            // A line not committed yet has no annotation (`UpToDateLineNumberProvider` maps it
            // to none).
            None => {
                date.push(SharedString::default());
                author.push(SharedString::default());
                foreground.push(normal);
                background.push(None);
            }
        }
    }
    // The revision column is hidden by default and the extra column shows only with no other.
    let columns = vec![
        AnnotationColumn { lines: Vec::new(), filler: Some(FILLER_WIDTH), margin: false },
        AnnotationColumn { lines: date, filler: None, margin: true },
        AnnotationColumn { lines: author, filler: None, margin: true },
    ];
    GutterAnnotation { columns, foreground, background }
}

/// `AnnotationsSettings.getOrderedColors`: the scheme's anchor colors with colors between them
/// (`ColorGenerator.generateLinearColorSequence`).
fn ordered_colors(theme: &jolt_ui::Theme) -> Vec<[u8; 3]> {
    let anchors: Vec<[u8; 3]> = (1..=ANCHORS)
        .filter_map(|index| theme.scheme_color(&format!("VCS_ANNOTATIONS_COLOR_{index}")))
        .map(|color| {
            let rgba = color.to_rgb();
            [(rgba.r * 255.).round() as u8, (rgba.g * 255.).round() as u8, (rgba.b * 255.).round() as u8]
        })
        .collect();
    if anchors.len() < 2 {
        return anchors;
    }
    let mut colors = vec![anchors[0]];
    for pair in anchors.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        for i in 1..=COLORS_BETWEEN_ANCHORS {
            let ratio = i as f32 / (COLORS_BETWEEN_ANCHORS + 1) as f32;
            let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * ratio) as i32;
            colors.push([mix(a[0], b[0]).clamp(0, 255) as u8, mix(a[1], b[1]).clamp(0, 255) as u8, mix(a[2], b[2]).clamp(0, 255) as u8]);
        }
        colors.push(b);
    }
    colors
}

/// `computeBgColors` by order (the default `ColorMode.ORDER`): the revisions from the newest
/// commit date down (`GitRevisionsOrderProvider`, revisions of one date together), each group
/// taking its place's share of the palette; none with fewer than two revisions.
fn order_colors(lines: &[Option<BlameLine>], palette: &[[u8; 3]]) -> Option<HashMap<String, Hsla>> {
    if palette.is_empty() {
        return None;
    }
    let mut by_date: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
    for info in lines.iter().flatten() {
        let revisions = by_date.entry(info.committer_time).or_default();
        if !revisions.contains(&info.hash.as_str()) {
            revisions.push(&info.hash);
        }
    }
    let groups: Vec<&Vec<&str>> = by_date.values().rev().collect();
    let mut colors = HashMap::new();
    for (index, revisions) in groups.iter().enumerate() {
        let [r, g, b] = palette[palette.len() * index / groups.len()];
        let color: Hsla = gpui::rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into();
        for revision in revisions.iter() {
            colors.insert((*revision).to_owned(), color);
        }
    }
    (colors.len() > 1).then_some(colors)
}

/// `ShortNameType.shorten` with the default `LASTNAME`: the name's last part, or the address's
/// name part capitalized when there is no name.
fn last_name(name: &str, mail: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let (name, from_mail) = if name.is_empty() { (mail.to_owned(), true) } else { (name, false) };
    let (name, from_mail) = match name.find('@') {
        Some(at) if at > 0 && !name.contains(' ') => {
            (name[..at].chars().map(|ch| if ".,<>()\":_-".contains(ch) { ' ' } else { ch }).collect::<String>(), true)
        }
        _ => (name, from_mail),
    };
    let Some(last) = name.split(' ').rev().find(|part| !part.trim().is_empty()) else { return name };
    let mut last = last.to_owned();
    if from_mail && last.starts_with(|ch: char| ch.is_lowercase()) {
        let mut chars = last.chars();
        if let Some(first) = chars.next() {
            last = first.to_uppercase().chain(chars).collect();
        }
    }
    last
}

/// `DateFormatUtil.formatPrettyDate`: today or yesterday, else the date.
pub(crate) fn pretty_date(time: i64, now: &DateTime<Local>) -> String {
    let Some(date) = Local.timestamp_opt(time, 0).single() else { return String::new() };
    if date.date_naive() == now.date_naive() {
        "Today".into()
    } else if Some(date.date_naive()) == now.date_naive().pred_opt() {
        "Yesterday".into()
    } else {
        date.format("%d/%m/%Y").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_names_to_the_last_name() {
        assert_eq!(last_name("Ada Lovelace", "ada@example.com"), "Lovelace");
        assert_eq!(last_name("  Grace   Brewster Hopper ", ""), "Hopper");
        assert_eq!(last_name("", "alan.turing@example.com"), "Turing");
        assert_eq!(last_name("linus", ""), "linus");
    }

    #[test]
    fn colors_revisions_by_their_order() {
        let line = |hash: &str, time: i64| {
            Some(BlameLine {
                hash: hash.into(),
                author: "A".into(),
                author_mail: String::new(),
                author_time: time,
                committer_time: time,
                summary: String::new(),
            })
        };
        let lines = [line("old", 1), line("new", 2), line("old", 1)];
        let palette: Vec<[u8; 3]> = (0..21).map(|i| [i as u8, 0, 0]).collect();
        let colors = order_colors(&lines, &palette).unwrap();
        // The newest takes the first color, the other of two the palette's middle (21 / 2).
        assert_eq!(colors["new"], Hsla::from(gpui::rgb(0x000000)));
        assert_eq!(colors["old"], Hsla::from(gpui::rgb(0x0A0000)));
        assert!(order_colors(&lines[..1], &palette).is_none());
    }
}
