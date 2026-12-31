// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/providers/LineBookmarkProvider.kt
// - platform/core-impl/src/com/intellij/openapi/editor/impl/RangeMarkerImpl.java (persistentHighlighterUpdate)
// - platform/core-impl/src/com/intellij/openapi/editor/impl/PersistentRangeMarkerUtil.java

//! How bookmarks stay with their lines while the text changes, in the editor and on the disk.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use jolt_editor::line_status::LineStatusRange;
use jolt_editor::{Document, DocumentChange};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::model::{Bookmark, Bookmarks, InvalidBookmark, LineBookmark};
use crate::editor_area::Kinds;

/// The changed bookmarks, and what each is now, if anything (`BookmarksManager.update`'s map).
pub type Updates = Vec<(Bookmark, Option<Bookmark>)>;

/// `readLineText`.
fn line_text(document: &Document, line: usize) -> Option<String> {
    (line < document.line_count()).then(|| document.line(line).trim_end_matches(['\n', '\r']).to_owned())
}

/// The range of a persistent line highlighter: from the line's first character that isn't a space or tab, to its end.
fn marker_of(document: &Document, line: usize) -> Range<usize> {
    let indent = document.line(line).chars().take_while(|char| matches!(char, ' ' | '\t')).count();
    document.char_index(line, indent)..document.char_index(line, document.line_len(line))
}

/// `LineTextIndexBuilder.findLineByText`: the line with the text that is nearest to `preferred`.
fn line_with_text(document: &Document, text: &str, preferred: usize) -> Option<usize> {
    let has = |line: &usize| line_text(document, *line).is_some_and(|other| other == text);
    let near = |distance: usize| [preferred.checked_sub(distance), Some(preferred + distance)];
    Some(preferred).filter(has).or_else(|| (1..document.line_count()).flat_map(near).flatten().find(has))
}

/// `translateLineViaDiffStrict`: none for a line that was changed.
fn line_after(line: usize, changes: &[LineStatusRange]) -> Option<usize> {
    jolt_editor::line_status::translate_line(line, changes).ok()
}

impl LineBookmark {
    fn moved_to(&self, line: usize, expected_text: Option<String>) -> Bookmark {
        Bookmark::Line(Self { line, expected_text, ..self.clone() })
    }

    fn invalidated(&self) -> Bookmark {
        let Self { path, line, expected_text, memorial_key } = self.clone();
        Bookmark::Invalid(InvalidBookmark { path, line: Some(line), expected_text, memorial_key, is_memorial: false })
    }
}

impl InvalidBookmark {
    fn restored_at(&self, line: usize) -> Bookmark {
        let (expected_text, memorial_key) = (self.expected_text.clone(), self.restored_memorial_key());
        Bookmark::Line(LineBookmark { path: self.path.clone(), line, expected_text, memorial_key })
    }
}

impl Bookmarks {
    fn lines_in(&self, path: &MachinePath) -> Vec<LineBookmark> {
        self.bookmarks().filter_map(Bookmark::as_line).filter(|line| line.path == path).cloned().collect()
    }

    /// Whether a line of the file has a bookmark.
    pub fn has_lines_in(&self, path: &MachinePath) -> bool {
        self.bookmarks().any(|bookmark| bookmark.as_line().is_some_and(|line| line.path == path))
    }

    /// Whether a bookmark in the file waits for its text to come back.
    pub fn has_invalid_in(&self, path: &MachinePath) -> bool {
        self.bookmarks().any(|bookmark| matches!(bookmark, Bookmark::Invalid(invalid) if invalid.path == path))
    }

    /// Finds where the file's bookmarks are in its open text, those not followed yet (`createHighlighter`); whether there
    /// were any.
    pub fn follow(&mut self, path: &MachinePath, document: &Document) -> bool {
        let mut found = false;
        for info in &mut self.infos {
            let Bookmark::Line(LineBookmark { path: other, line, .. }) = &info.bookmark else { continue };
            if info.marker.is_none() && other == path && *line < document.line_count() {
                info.marker = Some(marker_of(document, *line));
                info.text = line_text(document, *line);
                found = true;
            }
        }
        found
    }

    /// The file has no open text any more.
    pub fn unfollow(&mut self, path: &MachinePath) {
        for info in self.infos.iter_mut().filter(|info| info.bookmark.path() == path) {
            info.marker = None;
        }
    }

    /// Line bookmarks whose texts weren't read yet, as their files aren't open.
    pub fn without_text(&self) -> Vec<(MachinePathBuf, usize)> {
        let unread = self.infos.iter().filter(|info| info.text.is_none()).filter_map(|info| info.bookmark.as_line());
        unread.filter(|line| line.expected_text.is_none()).map(|line| (line.path.clone(), line.line)).collect()
    }

    /// Takes the texts read for [`Self::without_text`].
    pub fn set_texts(&mut self, texts: Vec<((MachinePathBuf, usize), String)>) {
        for ((path, line), text) in texts {
            if let Some(info) = self.info_mut(&Bookmark::line(path, line))
                && info.text.is_none()
            {
                info.text = Some(text);
                self.changes += 1;
            }
        }
    }

    /// `captureExpectedText`: before a text changes, its bookmarks remember their lines.
    fn capture_texts(&mut self, path: &MachinePath) {
        let mut texts = Vec::new();
        for info in &mut self.infos {
            if let Bookmark::Line(line) = &mut info.bookmark
                && line.path == path
                && line.expected_text.is_none()
                && info.text.is_some()
            {
                line.expected_text = info.text.clone();
                texts.push((info.bookmark.clone(), info.text.clone()));
            }
        }
        // The lists hold the same bookmarks.
        for (bookmark, text) in texts {
            self.set_expected_text(&bookmark, text);
        }
    }

    /// `validateBookmarksUsingRangeMarker`: the bookmarks go where their lines went; of two that meet on a line the later one
    /// goes away, and one whose line is gone becomes invalid. `document` is the text after `change`.
    pub fn text_changed(&mut self, path: &MachinePath, change: &DocumentChange, document: &Document) {
        self.capture_texts(path);
        let old_length = document.len_chars() + change.range.len() - change.inserted;
        // `DocumentEvent.isWholeTextReplaced` is only for a text that is set anew: see `text_replaced`.
        let (mut moved, mut taken) = (Vec::new(), HashSet::new());
        for info in &mut self.infos {
            let Bookmark::Line(line) = &info.bookmark else { continue };
            if line.path != path {
                continue;
            }
            // A bookmark past the text's end has no highlighter.
            let marker = info.marker.take().filter(|marker| marker.end <= old_length);
            info.marker = marker.and_then(|marker| jolt_editor::apply_change(marker, change));
            let now = info.marker.as_ref().map(|marker| document.position_of(marker.start).0);
            if let Some(now) = now {
                info.marker = Some(marker_of(document, now));
            }
            if now == Some(line.line) {
                taken.insert(line.line);
            } else {
                moved.push((line.clone(), now));
            }
        }
        moved.sort_by_key(|(line, _)| line.line);
        let updates = moved.into_iter().map(|(line, now)| {
            let new = match now {
                None => Some(line.invalidated()),
                Some(now) => taken.insert(now).then(|| line.moved_to(now, line_text(document, now))),
            };
            (Bookmark::Line(line), new)
        });
        let updates: Updates = updates.collect();
        self.update(updates);
        self.follow(path, document);
    }

    /// `updateBookmarksUsingDiffMapping`: the whole text was set anew, as when the file changed on the disk. The lines are
    /// found by comparing the texts, or by what they said.
    pub fn text_replaced(&mut self, path: &MachinePath, old: &str, document: &Document) {
        self.capture_texts(path);
        let changes = jolt_editor::line_status::compute(old, &document.contents());
        let old: Vec<_> = old.split('\n').map(|line| line.trim_end_matches('\r')).collect();
        let (mut updates, mut taken) = (Updates::new(), HashSet::new());
        for line in self.lines_in(path) {
            let mapped = line_after(line.line, &changes);
            let text = mapped.and_then(|mapped| line_text(document, mapped));
            let same = text.is_some() && (text == line.expected_text || text.as_deref() == old.get(line.line).copied());
            let new = match (&line.expected_text, mapped) {
                (_, Some(mapped)) if same => match taken.insert(mapped) {
                    true if mapped == line.line => continue,
                    true => line.moved_to(mapped, line.expected_text.clone()),
                    false => line.invalidated(),
                },
                (Some(expected), _) => match line_with_text(document, expected, mapped.unwrap_or(line.line)) {
                    Some(found) if taken.insert(found) => line.moved_to(found, line.expected_text.clone()),
                    _ => line.invalidated(),
                },
                (None, _) => line.invalidated(),
            };
            updates.push((Bookmark::Line(line), Some(new)));
        }
        // `tryRestoreInvalidBookmark`: first among the lines that are new.
        let inserted: Vec<_> = changes.iter().flat_map(|change| change.line1..change.line2).collect();
        for bookmark in self.bookmarks() {
            let Bookmark::Invalid(invalid) = bookmark else { continue };
            let (Some(expected), Some(line), true) = (&invalid.expected_text, invalid.line, invalid.path == path) else { continue };
            let found = if inserted.is_empty() {
                line_with_text(document, expected, line)
            } else {
                inserted.iter().copied().find(|line| line_text(document, *line).as_ref() == Some(expected))
            };
            if let Some(found) = found {
                updates.push((bookmark.clone(), taken.insert(found).then(|| invalid.restored_at(found))));
            }
        }
        self.unfollow(path);
        self.update(updates);
        self.follow(path, document);
    }

    /// `onBookmarkEdit`: a while after an edit, the bookmarks take what their lines say now, and leave a memorial of what
    /// they said when they were set.
    pub fn text_edited(&mut self, path: &MachinePath, document: &Document, new_key: impl Fn() -> String) {
        let (mut updates, mut memorials) = (Updates::new(), Vec::new());
        for line in self.lines_in(path) {
            let Some(expected) = &line.expected_text else { continue };
            let Some(text) = line_text(document, line.line).filter(|text| text != expected) else { continue };
            let key = line.memorial_key.clone().unwrap_or_else(&new_key);
            if line.memorial_key.is_none() {
                let expected_text = line.expected_text.clone();
                let (path, at) = (line.path.clone(), Some(line.line));
                let memorial = InvalidBookmark { path, line: at, expected_text, memorial_key: Some(key.clone()), is_memorial: true };
                memorials.push((Bookmark::Line(line.clone()), memorial));
            }
            let new = LineBookmark { expected_text: Some(text), memorial_key: Some(key), ..line.clone() };
            updates.push((Bookmark::Line(line), Some(Bookmark::Line(new))));
        }
        if updates.is_empty() {
            return;
        }
        self.update(updates);
        for (original, memorial) in memorials {
            for group in self.groups_of(&original) {
                self.add(group, Bookmark::Invalid(memorial.clone()), super::BookmarkType::DEFAULT, None);
            }
        }
        self.follow(path, document);
    }
}

/// What the files of bookmarks have on the disk.
pub struct OnDisk {
    pub kinds: Kinds,
    /// Those of files that aren't open.
    pub texts: HashMap<MachinePathBuf, Arc<Document>>,
}

/// The files that aren't open whose texts [`validated`] needs.
pub fn wanted_texts(bookmarks: &[Bookmark], just_loaded: bool, is_open: impl Fn(&MachinePath) -> bool) -> Vec<MachinePathBuf> {
    let wanted = bookmarks.iter().filter_map(|bookmark| match bookmark {
        Bookmark::Line(line) if just_loaded && line.expected_text.is_some() => Some(&line.path),
        Bookmark::Invalid(invalid) if invalid.line.is_some() && invalid.expected_text.is_some() => Some(&invalid.path),
        _ => None,
    });
    let wanted: HashSet<_> = wanted.filter(|path| !is_open(path)).cloned().collect();
    wanted.into_iter().collect()
}

/// `validateAndUpdate`: looks at the files of the bookmarks. Those that are gone make their bookmarks invalid, and invalid
/// ones whose text is back are valid again. `documents` are the open files' texts. For a background thread.
pub fn validated(
    bookmarks: Vec<Bookmark>,
    documents: &HashMap<MachinePathBuf, Arc<Document>>,
    on_disk: &OnDisk,
    just_loaded: bool,
) -> Updates {
    let OnDisk { kinds, texts } = on_disk;
    let document = |path: &MachinePath| documents.get(path).or_else(|| texts.get(path)).cloned();
    let mut updates = Updates::new();
    for bookmark in bookmarks {
        let new = match &bookmark {
            Bookmark::File(path) if kinds.is_gone(path) => {
                let (path, none) = (path.clone(), None::<String>);
                Bookmark::Invalid(InvalidBookmark { path, line: None, expected_text: none.clone(), memorial_key: none, is_memorial: false })
            }
            Bookmark::Line(line) if kinds.is_gone(&line.path) => line.invalidated(),
            // `createBookmark(map)`: the file may have changed since the bookmarks were stored.
            Bookmark::Line(line) if just_loaded => {
                let Some(expected) = &line.expected_text else { continue };
                let Some(document) = document(&line.path) else { continue };
                match line_with_text(&document, expected, line.line) {
                    Some(found) if found == line.line => continue,
                    Some(found) => line.moved_to(found, line.expected_text.clone()),
                    None => line.invalidated(),
                }
            }
            Bookmark::Invalid(InvalidBookmark { path, line: None, .. }) if kinds.exists(path) => Bookmark::File(path.clone()),
            Bookmark::Invalid(invalid @ InvalidBookmark { line: Some(line), .. }) if kinds.exists(&invalid.path) => {
                let found = match &invalid.expected_text {
                    None => Some(*line),
                    Some(expected) => document(&invalid.path).and_then(|document| line_with_text(&document, expected, *line)),
                };
                let Some(found) = found else { continue };
                invalid.restored_at(found)
            }
            _ => continue,
        };
        updates.push((bookmark, Some(new)));
    }
    updates
}

/// The texts of lines in files that aren't open.
pub fn read_lines(
    lines: Vec<(MachinePathBuf, usize)>,
    documents: &HashMap<MachinePathBuf, Arc<Document>>,
) -> Vec<((MachinePathBuf, usize), String)> {
    let text = |(path, line): (MachinePathBuf, usize)| {
        let text = line_text(documents.get(&path)?, line)?;
        Some(((path, line), text))
    };
    lines.into_iter().filter_map(text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::BookmarkType;
    use jolt_editor::Position;

    fn following(text: &str, lines: &[usize]) -> (Bookmarks, Document) {
        let (mut bookmarks, document) = (Bookmarks::new("demo"), Document::from_text(text));
        for line in lines.iter().rev() {
            let bookmark = Bookmark::line("a", *line);
            let group = bookmarks.groups_to_add(&bookmark).unwrap()[0];
            bookmarks.add(group, bookmark, BookmarkType::DEFAULT, None);
        }
        bookmarks.follow(MachinePath::new("a"), &document);
        (bookmarks, document)
    }

    fn edit(bookmarks: &mut Bookmarks, document: &mut Document, range: Range<usize>, text: &str) {
        let place = |(line, column)| Position { line, column };
        let change = DocumentChange {
            start: place(document.position_of(range.start)),
            end: place(document.position_of(range.end)),
            inserted_lines: text.matches('\n').count(),
            range: range.clone(),
            inserted: text.chars().count(),
            text: text.into(),
            parts: Default::default(),
        };
        document.replace(range.start, range.end, text);
        bookmarks.text_changed(MachinePath::new("a"), &change, document);
    }

    /// Each bookmark's line, negative (from -1) for an invalid one, and its description.
    fn shown(bookmarks: &Bookmarks) -> Vec<(i32, String)> {
        let group = &bookmarks.groups()[0];
        let shown = group.bookmarks().into_iter().map(|bookmark| {
            let description = bookmarks.description(group.id, &bookmark).unwrap();
            match bookmark {
                Bookmark::Line(line) => (line.line as i32, description),
                Bookmark::Invalid(invalid) => (-1 - invalid.line.unwrap() as i32, description),
                Bookmark::File(_) => unreachable!(),
            }
        });
        shown.collect()
    }

    fn at(line: i32, text: &str) -> (i32, String) {
        (line, text.to_owned())
    }

    #[test]
    fn lines_move_with_their_text() {
        let (mut bookmarks, mut document) = following("one\n  two\nthree\nfour", &[1, 3]);
        assert_eq!(shown(&bookmarks), [at(1, "two"), at(3, "four")]);
        edit(&mut bookmarks, &mut document, 0..0, "zero\n");
        assert_eq!(shown(&bookmarks), [at(2, "two"), at(4, "four")]);
        // A break in the indentation takes the text with it, one at the line's end stays below.
        edit(&mut bookmarks, &mut document, 10..10, "\n");
        assert_eq!(document.contents(), "zero\none\n \n two\nthree\nfour");
        assert_eq!(shown(&bookmarks), [at(3, "two"), at(5, "four")]);
        edit(&mut bookmarks, &mut document, 15..15, "\nmore");
        assert_eq!(shown(&bookmarks), [at(3, "two"), at(6, "four")]);
        // The description follows an edit of the line only later.
        edit(&mut bookmarks, &mut document, 15..15, "!");
        assert_eq!(shown(&bookmarks)[0], at(3, "two"));
        bookmarks.text_edited(MachinePath::new("a"), &document, || "key".into());
        assert_eq!(shown(&bookmarks), [at(-4, "two"), at(3, "two!"), at(6, "four")]);
        // The memorial is of the first text only, and goes with the bookmark.
        edit(&mut bookmarks, &mut document, 16..16, "!");
        bookmarks.text_edited(MachinePath::new("a"), &document, || unreachable!());
        assert_eq!(shown(&bookmarks), [at(-4, "two"), at(3, "two!!"), at(6, "four")]);
        bookmarks.remove(&Bookmark::line("a", 3));
        assert_eq!(shown(&bookmarks), [at(6, "four")]);
    }

    #[test]
    fn a_line_that_is_deleted() {
        let (mut bookmarks, mut document) = following("one\ntwo\nthree\nfour\n", &[1, 2, 3]);
        // Joined with the line before, two are on one line.
        edit(&mut bookmarks, &mut document, 7..8, "");
        assert_eq!(shown(&bookmarks), [at(1, "two"), at(2, "four")]);
        edit(&mut bookmarks, &mut document, 0..13, "");
        assert_eq!(document.contents(), "four\n");
        assert_eq!(shown(&bookmarks), [at(-2, "two"), at(0, "four")]);
        assert!(bookmarks.has_invalid_in(MachinePath::new("a")));
        // It is back with its text.
        let documents = HashMap::from([("a".into(), Arc::new(Document::from_text("x\ny\ntwo\n")))]);
        let invalid = bookmarks.bookmarks().find(|bookmark| !bookmark.is_line()).unwrap().clone();
        // Only for a file that exists.
        let on_disk = OnDisk { kinds: Kinds::default(), texts: HashMap::new() };
        assert!(validated(vec![invalid], &documents, &on_disk, false).is_empty());
    }

    #[test]
    fn a_text_set_anew() {
        let (mut bookmarks, document) = following("one\ntwo\nthree\nfour\n", &[0, 1, 3]);
        let new = Document::from_text("zero\none\nthree\ntwo!\nfour\n");
        bookmarks.text_replaced(MachinePath::new("a"), &document.contents(), &new);
        assert_eq!(shown(&bookmarks), [at(1, "one"), at(-2, "two"), at(4, "four")]);
        let newer = Document::from_text("zero\none\nthree\ntwo!\nfour\ntwo\n");
        bookmarks.text_replaced(MachinePath::new("a"), &new.contents(), &newer);
        assert_eq!(shown(&bookmarks), [at(1, "one"), at(5, "two"), at(4, "four")]);
    }
}
