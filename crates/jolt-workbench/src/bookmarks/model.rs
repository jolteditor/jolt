// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/BookmarksManagerImpl.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/BookmarkOccurrence.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/providers/InvalidBookmark.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/providers/LineBookmarkImpl.kt
// - platform/lang-api/src/com/intellij/ide/bookmark/BookmarkType.kt

//! The project's bookmarks: files, folders and lines in named lists, each with an optional sign (a digit or a letter) and
//! description. How lines follow their text is in `following.rs`.

use std::collections::HashSet;
use std::ops::Range;

use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use serde_json::{Value, json};

/// A bookmark's sign, or none (`BookmarkType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BookmarkType(Option<char>);

impl BookmarkType {
    pub const DEFAULT: Self = Self(None);
    /// The signs in `BookmarkType.values()`'s order.
    const SIGNS: &str = "1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ";

    /// `BookmarkType.get`.
    pub fn get(mnemonic: char) -> Self {
        Self(Self::SIGNS.contains(mnemonic).then_some(mnemonic))
    }

    pub fn all_signs() -> impl Iterator<Item = Self> {
        Self::SIGNS.chars().map(|sign| Self(Some(sign)))
    }

    pub fn mnemonic(self) -> Option<char> {
        self.0
    }

    /// The enum constant's name, which the state stores.
    fn name(self) -> String {
        match self.0 {
            None => "DEFAULT".into(),
            Some(sign) if sign.is_ascii_digit() => format!("DIGIT_{sign}"),
            Some(sign) => format!("LETTER_{sign}"),
        }
    }

    fn from_name(name: &str) -> Self {
        name.strip_prefix("DIGIT_").or(name.strip_prefix("LETTER_")).and_then(|sign| sign.chars().next()).map_or(Self::DEFAULT, Self::get)
    }
}

/// `LineBookmarkImpl`.
#[derive(Debug, Clone)]
pub struct LineBookmark {
    pub path: MachinePathBuf,
    pub line: usize,
    /// The line's text, once the file was changed: what finds the line again.
    pub expected_text: Option<String>,
    /// Joins the bookmark with those that remember its earlier texts.
    pub memorial_key: Option<String>,
}

/// `InvalidBookmark`: a bookmark whose file or line is gone, kept until it is back; or a "memorial", an earlier text of a
/// line that was changed.
#[derive(Debug, Clone)]
pub struct InvalidBookmark {
    pub path: MachinePathBuf,
    /// None for a file's bookmark.
    pub line: Option<usize>,
    pub expected_text: Option<String>,
    pub memorial_key: Option<String>,
    pub is_memorial: bool,
}

impl InvalidBookmark {
    pub(super) fn restored_memorial_key(&self) -> Option<String> {
        self.memorial_key.clone().filter(|_| !self.is_memorial)
    }
}

#[derive(Debug, Clone)]
pub enum Bookmark {
    /// A file or folder (`FileBookmarkImpl`).
    File(MachinePathBuf),
    Line(LineBookmark),
    Invalid(InvalidBookmark),
}

impl PartialEq for Bookmark {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (Self::Line(a), Self::Line(b)) => a.line == b.line && a.path == b.path,
            (Self::Invalid(a), Self::Invalid(b)) => a.line == b.line && a.expected_text == b.expected_text && a.path == b.path,
            _ => false,
        }
    }
}

impl Eq for Bookmark {}

impl std::hash::Hash for Bookmark {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.path().hash(state);
        match self {
            Self::File(_) => {}
            Self::Line(line) => line.line.hash(state),
            Self::Invalid(invalid) => (invalid.line, &invalid.expected_text).hash(state),
        }
    }
}

impl Bookmark {
    pub fn line(path: impl Into<MachinePathBuf>, line: usize) -> Self {
        Self::Line(LineBookmark { path: path.into(), line, expected_text: None, memorial_key: None })
    }

    pub fn path(&self) -> &MachinePath {
        match self {
            Self::File(path) => path,
            Self::Line(bookmark) => &bookmark.path,
            Self::Invalid(bookmark) => &bookmark.path,
        }
    }

    pub fn path_mut(&mut self) -> &mut MachinePathBuf {
        match self {
            Self::File(path) => path,
            Self::Line(bookmark) => &mut bookmark.path,
            Self::Invalid(bookmark) => &mut bookmark.path,
        }
    }

    pub fn as_line(&self) -> Option<&LineBookmark> {
        if let Self::Line(bookmark) = self { Some(bookmark) } else { None }
    }

    pub fn is_line(&self) -> bool {
        self.as_line().is_some()
    }

    fn state(&self) -> Value {
        match self {
            Self::File(path) => json!({ "path": path }),
            Self::Line(LineBookmark { path, line, expected_text, memorial_key }) => {
                json!({ "path": path, "line": line, "lineText": expected_text, "memorialKey": memorial_key })
            }
            Self::Invalid(InvalidBookmark { path, line, expected_text, memorial_key, is_memorial }) => json!({
                "path": path, "line": line, "lineText": expected_text, "memorialKey": memorial_key, "memorial": is_memorial,
                "invalid": true,
            }),
        }
    }

    fn from_state(state: &Value) -> Option<Self> {
        let path = MachinePathBuf::from(state["path"].as_str()?);
        let line = state["line"].as_u64().map(|line| line as usize);
        let text = |key: &str| state[key].as_str().map(str::to_owned);
        let (expected_text, memorial_key, is_memorial) = (text("lineText"), text("memorialKey"), state["memorial"] == true);
        Some(match line {
            _ if is_memorial || state["invalid"] == true => {
                Self::Invalid(InvalidBookmark { path, line, expected_text, memorial_key, is_memorial })
            }
            Some(line) => Self::Line(LineBookmark { path, line, expected_text, memorial_key }),
            None => Self::File(path),
        })
    }
}

/// What tells a list from another of the same name before or after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(u64);

/// A list of bookmarks (`Group`), the newest first.
#[derive(Debug, Clone)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
    entries: Vec<InGroup>,
}

/// `InGroupInfo`.
#[derive(Debug, Clone)]
struct InGroup {
    bookmark: Bookmark,
    /// The description the user gave it. Without one it is described by its line's text.
    description: Option<String>,
}

/// `InManagerInfo`: what a bookmark has in all its lists.
#[derive(Debug, Clone)]
pub(super) struct Info {
    pub(super) bookmark: Bookmark,
    kind: BookmarkType,
    /// The line's text as it was read last.
    pub(super) text: Option<String>,
    /// Where the line is in the open file's text: from its first character that isn't a space to its end (the range of the
    /// `GutterLineBookmarkRenderer`'s highlighter).
    pub(super) marker: Option<Range<usize>>,
}

/// A bookmark in one of its lists (`BookmarkOccurrence`).
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    pub group: GroupId,
    pub bookmark: Bookmark,
}

/// `BookmarksViewState`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ViewState {
    pub proportion_popup: f32,
    pub proportion_view: f32,
    pub group_line_bookmarks: bool,
    pub rewrite_bookmark_type: bool,
    pub ask_before_deleting_lists: bool,
    pub autoscroll_from_source: bool,
    pub autoscroll_to_source: bool,
    pub show_preview: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            proportion_popup: 0.3,
            proportion_view: 0.5,
            group_line_bookmarks: true,
            rewrite_bookmark_type: false,
            ask_before_deleting_lists: true,
            autoscroll_from_source: false,
            autoscroll_to_source: false,
            show_preview: false,
        }
    }
}

/// `BookmarksManagerImpl`.
#[derive(Debug, Default)]
pub struct Bookmarks {
    /// The name the first list gets.
    project: String,
    groups: Vec<Group>,
    default: Option<GroupId>,
    pub(super) infos: Vec<Info>,
    pub view: ViewState,
    next_group: u64,
    /// Counts the changes (`ModificationNotifier`).
    pub(super) changes: u64,
    /// What was added last, for the tool window to select it (`selectLater`).
    pub(super) added: Option<(GroupId, Option<Bookmark>)>,
}

impl Bookmarks {
    pub fn new(project: impl Into<String>) -> Self {
        Self { project: project.into(), ..Default::default() }
    }

    pub fn state(&self) -> Value {
        let groups = self.groups.iter().map(|group| {
            let bookmarks = group.entries.iter().map(|entry| {
                let mut state = entry.bookmark.state();
                state["type"] = self.kind(&entry.bookmark).unwrap_or_default().name().into();
                state["description"] = json!(entry.description);
                state
            });
            json!({ "name": group.name, "isDefault": self.default == Some(group.id), "bookmarks": bookmarks.collect::<Vec<_>>() })
        });
        json!({ "groups": groups.collect::<Vec<_>>() })
    }

    /// For the debug port: the lists as the reference's inspection port gives them.
    pub fn describe(&self) -> Value {
        let groups = self.groups.iter().map(|group| {
            let bookmarks = group.entries.iter().map(|entry| {
                let bookmark = &entry.bookmark;
                let (line, text, state) = match bookmark {
                    Bookmark::File(_) => (None, None, ""),
                    Bookmark::Line(line) => (Some(line.line), line.expected_text.as_ref(), ""),
                    Bookmark::Invalid(gone) => {
                        (gone.line, gone.expected_text.as_ref(), if gone.is_memorial { "memorial" } else { "invalid" })
                    }
                };
                let kind = self.kind(bookmark).unwrap_or_default().name();
                let name = bookmark.path().file_name().map(|name| name.to_string_lossy());
                json!([kind, name, line.map_or(-1, |line| line as i64), text, state, self.description(group.id, bookmark)])
            });
            json!([group.name, self.default == Some(group.id), bookmarks.collect::<Vec<_>>()])
        });
        Value::Array(groups.collect())
    }

    fn clear(&mut self) {
        for group in self.groups.iter().map(|group| group.id).collect::<Vec<_>>() {
            self.remove_group(group);
        }
    }

    /// For the debug port: the lists that `state` holds, as stored, instead of those there are.
    pub fn replace(&mut self, state: &Value) {
        self.clear();
        self.load(state);
    }

    /// For the debug port: a single list with these bookmarks of a file.
    pub fn set_only(&mut self, name: &str, path: &MachinePath, lines: Vec<(usize, String, Option<String>)>) {
        self.clear();
        let Some(group) = self.add_group(name, false) else { return };
        for (line, kind, description) in lines.into_iter().rev() {
            self.add(group, Bookmark::line(path, line), BookmarkType::from_name(&kind), description);
        }
    }

    pub fn load(&mut self, state: &Value) {
        for stored in state["groups"].as_array().into_iter().flatten() {
            let name = stored["name"].as_str().unwrap_or_default();
            let group = self.add_or_reuse_group(name, stored["isDefault"] == true);
            for stored in stored["bookmarks"].as_array().into_iter().flatten() {
                let Some(bookmark) = Bookmark::from_state(stored) else { continue };
                let kind = BookmarkType::from_name(stored["type"].as_str().unwrap_or_default());
                self.insert(group, bookmark, kind, stored["description"].as_str().map(str::to_owned), None);
            }
        }
        self.added = None;
    }

    /// `noStateLoaded`: a first list, with the bookmarks earlier versions of Jolt kept.
    pub fn load_older(&mut self, lines: impl IntoIterator<Item = (MachinePathBuf, usize)>) {
        let group = self.add_or_reuse_group(&self.project.clone(), false);
        for (path, line) in lines {
            self.insert(group, Bookmark::line(path, line), BookmarkType::DEFAULT, None, Some(0));
        }
        self.added = None;
    }

    // Lists.

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|group| group.id == id)
    }

    pub fn group_named(&self, name: &str) -> Option<GroupId> {
        self.groups.iter().find(|group| group.name == name).map(|group| group.id)
    }

    pub fn default_group(&self) -> Option<GroupId> {
        self.default
    }

    /// A new list, before the others but the default one. None when the name is empty or taken.
    pub fn add_group(&mut self, name: &str, is_default: bool) -> Option<GroupId> {
        if name.trim().is_empty() || self.group_named(name).is_some() {
            return None;
        }
        let group = self.new_group(name, is_default, true);
        self.added = Some((group, None));
        Some(group)
    }

    fn add_or_reuse_group(&mut self, name: &str, is_default: bool) -> GroupId {
        let Some(group) = self.group_named(name) else { return self.new_group(name, is_default, false) };
        self.set_default(group, is_default);
        group
    }

    fn new_group(&mut self, name: &str, is_default: bool, first: bool) -> GroupId {
        let index = match () {
            () if is_default => 0,
            () if !first => self.groups.len(),
            () if self.default.is_none() => 0,
            () => self.groups.len().min(1),
        };
        let id = GroupId(self.next_group);
        self.next_group += 1;
        self.groups.insert(index, Group { id, name: name.to_owned(), entries: Vec::new() });
        self.changes += 1;
        if is_default {
            self.set_default(id, true);
        }
        id
    }

    /// The default list is always the first one.
    pub fn set_default(&mut self, group: GroupId, is_default: bool) {
        if !is_default {
            if self.default == Some(group) {
                self.default = None;
                self.changes += 1;
            }
        } else if self.default != Some(group)
            && let Some(index) = self.groups.iter().position(|other| other.id == group)
        {
            self.groups[..=index].rotate_right(1);
            self.default = Some(group);
            self.changes += 1;
        }
    }

    /// Neither an empty name nor another list's is taken.
    pub fn rename_group(&mut self, group: GroupId, name: &str) {
        if !name.trim().is_empty()
            && self.group_named(name).is_none()
            && let Some(group) = self.group_mut(group)
        {
            group.name = name.to_owned();
            self.changes += 1;
        }
    }

    pub fn remove_group(&mut self, group: GroupId) {
        let Some(index) = self.groups.iter().position(|other| other.id == group) else { return };
        self.set_default(group, false);
        for bookmark in self.groups[index].bookmarks() {
            self.remove_from_group(group, &bookmark);
        }
        self.groups.remove(index);
        self.changes += 1;
    }

    // Bookmarks.

    /// All bookmarks, each once.
    pub fn bookmarks(&self) -> impl Iterator<Item = &Bookmark> {
        self.infos.iter().map(|info| &info.bookmark)
    }

    pub(super) fn info(&self, bookmark: &Bookmark) -> Option<&Info> {
        self.infos.iter().find(|info| info.bookmark == *bookmark)
    }

    pub(super) fn info_mut(&mut self, bookmark: &Bookmark) -> Option<&mut Info> {
        self.infos.iter_mut().find(|info| info.bookmark == *bookmark)
    }

    /// The bookmark's sign, or none when there is no such bookmark (`getType`).
    pub fn kind(&self, bookmark: &Bookmark) -> Option<BookmarkType> {
        self.info(bookmark).map(|info| info.kind)
    }

    /// The bookmark with the sign (`getBookmark`).
    pub fn with_sign(&self, kind: BookmarkType) -> Option<&Bookmark> {
        self.infos.iter().find(|info| kind != BookmarkType::DEFAULT && info.kind == kind).map(|info| &info.bookmark)
    }

    /// `getAssignedTypes`.
    pub fn assigned_signs(&self) -> Vec<BookmarkType> {
        BookmarkType::all_signs().filter(|kind| self.with_sign(*kind).is_some()).collect()
    }

    /// The lists the bookmark is in, in their order.
    pub fn groups_of(&self, bookmark: &Bookmark) -> Vec<GroupId> {
        self.groups.iter().filter(|group| group.index_of(bookmark).is_some()).map(|group| group.id).collect()
    }

    /// The bookmark's description in the list: the one it was given, else its line's text, else an empty one.
    pub fn description(&self, group: GroupId, bookmark: &Bookmark) -> Option<String> {
        let group = self.group(group)?;
        let entry = &group.entries[group.index_of(bookmark)?];
        if let Some(description) = &entry.description {
            return Some(description.clone());
        }
        // `createDescription`.
        let text = match bookmark {
            Bookmark::File(_) => None,
            Bookmark::Line(line) => line.expected_text.as_deref().or_else(|| self.info(bookmark)?.text.as_deref()),
            Bookmark::Invalid(invalid) => invalid.expected_text.as_deref(),
        };
        Some(text.unwrap_or_default().trim().to_owned())
    }

    /// The description in the first list where it has one (`firstGroupWithDescription`).
    pub fn first_description(&self, bookmark: &Bookmark) -> Option<String> {
        self.groups_of(bookmark).into_iter().filter_map(|group| self.description(group, bookmark)).find(|text| !text.trim().is_empty())
    }

    /// `ensureExpectedTextInitialized` for the lists' own copies of the bookmark.
    pub(super) fn set_expected_text(&mut self, bookmark: &Bookmark, text: Option<String>) {
        for entry in self.groups.iter_mut().flat_map(|group| &mut group.entries).filter(|entry| entry.bookmark == *bookmark) {
            if let Bookmark::Line(line) = &mut entry.bookmark {
                line.expected_text = text.clone();
            }
        }
    }

    pub fn set_description(&mut self, group: GroupId, bookmark: &Bookmark, description: &str) {
        let Some(group) = self.group_mut(group) else { return };
        let Some(index) = group.index_of(bookmark) else { return };
        if group.entries[index].description.as_deref() != Some(description) {
            group.entries[index].description = Some(description.to_owned());
            self.changes += 1;
        }
    }

    /// Where a new bookmark can go (`findGroupsToAdd`): the default list, or any; for a bookmark there is, the lists it isn't
    /// in. None for a line that has one already.
    pub fn groups_to_add(&mut self, bookmark: &Bookmark) -> Option<Vec<GroupId>> {
        if self.groups.is_empty() {
            self.add_or_reuse_group(&self.project.clone(), false);
        }
        let all = || self.groups.iter().map(|group| group.id);
        if self.info(bookmark).is_none() {
            return Some(self.default.map_or_else(|| all().collect(), |default| vec![default]));
        }
        let holding = self.groups_of(bookmark);
        (!bookmark.is_line()).then(|| all().filter(|group| !holding.contains(group)).collect())
    }

    /// `Group.canAdd`.
    fn can_add(&self, group: GroupId, bookmark: &Bookmark) -> bool {
        let absent = self.group(group).is_some_and(|group| group.index_of(bookmark).is_none());
        absent && !(bookmark.is_line() && self.info(bookmark).is_some())
    }

    /// Adds the bookmark at the list's start.
    pub fn add(&mut self, group: GroupId, bookmark: Bookmark, kind: BookmarkType, description: Option<String>) -> bool {
        let added = self.insert(group, bookmark.clone(), kind, description, Some(0));
        if added {
            self.added = Some((group, Some(bookmark)));
        }
        added
    }

    /// `Group.add`: at `index`, or the end.
    fn insert(
        &mut self,
        group: GroupId,
        bookmark: Bookmark,
        kind: BookmarkType,
        description: Option<String>,
        index: Option<usize>,
    ) -> bool {
        if !self.can_add(group, &bookmark) {
            return false;
        }
        self.rewrite_sign(kind, &bookmark);
        match self.info_mut(&bookmark) {
            Some(info) => info.kind = kind,
            None => self.infos.push(Info { bookmark: bookmark.clone(), kind, text: None, marker: None }),
        }
        if let Some(group) = self.group_mut(group) {
            let index = index.unwrap_or(group.entries.len()).min(group.entries.len());
            group.entries.insert(index, InGroup { bookmark, description });
        }
        self.changes += 1;
        true
    }

    /// The other bookmark that has the sign, which it would lose (`canRewriteType`).
    pub fn sign_taken_by(&self, kind: BookmarkType, allowed: &Bookmark) -> Option<&Bookmark> {
        self.with_sign(kind).filter(|taken| *taken != allowed)
    }

    /// `rewriteType`: a line that loses its sign goes, a file only loses the sign.
    fn rewrite_sign(&mut self, kind: BookmarkType, allowed: &Bookmark) {
        let Some(taken) = self.sign_taken_by(kind, allowed).cloned() else { return };
        match &taken {
            Bookmark::Line(_) | Bookmark::Invalid(InvalidBookmark { line: Some(_), .. }) => self.remove_from_all_groups(&taken),
            _ => {
                if let Some(info) = self.info_mut(&taken) {
                    info.kind = BookmarkType::DEFAULT;
                    self.changes += 1;
                }
            }
        }
        self.remove_memorials_of(&taken, Some(allowed));
    }

    /// `setType`, after the question about a sign that is taken.
    pub fn set_kind(&mut self, bookmark: &Bookmark, kind: BookmarkType) {
        if self.kind(bookmark).is_none_or(|old| old == kind) {
            return;
        }
        self.rewrite_sign(kind, bookmark);
        if let Some(info) = self.info_mut(bookmark) {
            info.kind = kind;
            self.changes += 1;
        }
    }

    /// Removes a bookmark that is in one list; IntelliJ leaves one in several alone.
    pub fn remove(&mut self, bookmark: &Bookmark) {
        if let [group] = self.groups_of(bookmark)[..] {
            self.remove_from(group, bookmark);
        }
    }

    /// `Group.remove`.
    pub fn remove_from(&mut self, group: GroupId, bookmark: &Bookmark) {
        let known = self.info(bookmark).map(|info| info.bookmark.clone());
        if self.remove_from_group(group, bookmark).is_some()
            && let Some(known) = known
        {
            self.remove_memorials_of(&known, None);
        }
    }

    pub(super) fn remove_from_all_groups(&mut self, bookmark: &Bookmark) {
        for group in self.groups_of(bookmark) {
            self.remove_from_group(group, bookmark);
        }
    }

    /// `removeFromGroup`: what the bookmark was, and its description there.
    fn remove_from_group(&mut self, group: GroupId, bookmark: &Bookmark) -> Option<(Bookmark, BookmarkType, Option<String>)> {
        let kind = self.kind(bookmark)?;
        let group = self.group_mut(group)?;
        let entry = group.entries.remove(group.index_of(bookmark)?);
        if self.groups_of(bookmark).is_empty() {
            self.infos.retain(|info| info.bookmark != *bookmark);
        }
        self.changes += 1;
        Some((entry.bookmark, kind, entry.description))
    }

    /// `removeMemorialsOf`: once the bookmark is gone, its earlier texts go too.
    fn remove_memorials_of(&mut self, bookmark: &Bookmark, except: Option<&Bookmark>) {
        let key = match bookmark {
            Bookmark::Line(line) => line.memorial_key.clone(),
            Bookmark::Invalid(invalid) => invalid.restored_memorial_key(),
            Bookmark::File(_) => None,
        };
        if key.is_none() || self.info(bookmark).is_some() {
            return;
        }
        let is_memorial = |other: &&Bookmark| matches!(other, Bookmark::Invalid(other) if other.is_memorial && other.memorial_key == key);
        let memorials: Vec<_> = self.bookmarks().filter(is_memorial).filter(|other| except != Some(*other)).cloned().collect();
        for memorial in &memorials {
            self.remove_from_all_groups(memorial);
        }
    }

    /// `update`: puts bookmarks in the place of others, or removes them. One whose place another is still in waits for that
    /// one to move.
    pub fn update(&mut self, mut updates: Vec<(Bookmark, Option<Bookmark>)>) {
        loop {
            let count = updates.len();
            let mut index = 0;
            while index < updates.len() {
                let (old, new) = updates[index].clone();
                let done = match new {
                    Some(new) => self.replace_everywhere(&old, new, &updates),
                    None => {
                        self.remove_from_all_groups(&old);
                        true
                    }
                };
                if done {
                    updates.remove(index);
                } else {
                    index += 1;
                }
            }
            if updates.is_empty() || updates.len() == count {
                return;
            }
        }
    }

    /// `updateInAllGroups`: false when it has to wait.
    fn replace_everywhere(&mut self, old: &Bookmark, new: Bookmark, updates: &[(Bookmark, Option<Bookmark>)]) -> bool {
        let Some(at) = self.infos.iter().position(|info| info.bookmark == *old) else { return true };
        let existing = self.infos.iter().position(|info| info.bookmark == new).filter(|existing| *existing != at);
        if let Some(existing) = existing {
            let existing = self.infos[existing].bookmark.clone();
            if updates.iter().any(|(old, _)| *old == existing) {
                return false;
            }
            // `mergeBookmarkIntoExisting`.
            for group in &mut self.groups {
                let Some(index) = group.index_of(old) else { continue };
                if group.index_of(&existing).is_some() {
                    group.entries.remove(index);
                } else {
                    group.entries[index].bookmark = existing.clone();
                }
            }
            self.infos.remove(at);
        } else {
            // `replaceBookmarkInAllGroups`.
            for group in &mut self.groups {
                if let Some(index) = group.index_of(old) {
                    group.entries[index].bookmark = new.clone();
                }
            }
            let kind = self.infos[at].kind;
            self.infos[at] = Info { bookmark: new, kind, text: None, marker: None };
        }
        self.changes += 1;
        true
    }

    /// The file or folder `old` is now `new`.
    pub fn renamed(&mut self, old: &MachinePath, new: &MachinePath) {
        let mut changed = false;
        let entries = self.groups.iter_mut().flat_map(|group| &mut group.entries).map(|entry| &mut entry.bookmark);
        for bookmark in entries.chain(self.infos.iter_mut().map(|info| &mut info.bookmark)) {
            let path = bookmark.path_mut();
            if let Ok(rest) = path.strip_prefix(old) {
                *path = if rest.as_os_str().is_empty() { new.to_owned() } else { new.join(rest) };
                changed = true;
            }
        }
        self.changes += u64::from(changed);
    }

    // Going from one to another.

    /// `NextBookmarkService.next`: the line bookmark after or before a place, by the files' paths and the lines; the first or
    /// last one from nowhere, and once there are no more (`BookmarkOccurrence.cyclic`, on in `registry.properties`).
    pub fn next_line(&self, forward: bool, from: Option<(&MachinePath, usize)>) -> Option<&LineBookmark> {
        let mut lines: Vec<_> = self.bookmarks().filter_map(Bookmark::as_line).collect();
        fn at(bookmark: &LineBookmark) -> (&std::ffi::OsStr, usize) {
            (bookmark.path.as_os_str(), bookmark.line)
        }
        lines.sort_by(|a, b| at(a).cmp(&at(b)));
        let place = from.map(|(path, line)| (path.as_os_str(), line));
        let next = place.and_then(|place| match forward {
            true => lines.iter().find(|bookmark| at(bookmark) > place),
            false => lines.iter().rev().find(|bookmark| at(bookmark) < place),
        });
        next.or(if forward { lines.first() } else { lines.last() }).copied()
    }

    /// `NextBookmarkInEditor.getNextBookmark`.
    pub fn next_line_in(&self, forward: bool, path: &MachinePath, line: usize) -> Option<usize> {
        let lines = || self.bookmarks().filter_map(Bookmark::as_line).filter(|other| other.path == path).map(|other| other.line);
        let (next, around) = match forward {
            true => (lines().filter(|other| *other > line).min(), lines().min()),
            false => (lines().filter(|other| *other < line).max(), lines().max()),
        };
        next.or(around.filter(|other| *other != line))
    }

    fn occurrences(&self) -> impl DoubleEndedIterator<Item = Occurrence> {
        let of = |group: &Group| group.bookmarks().into_iter().map(|bookmark| Occurrence { group: group.id, bookmark }).collect::<Vec<_>>();
        self.groups.iter().flat_map(of).collect::<Vec<_>>().into_iter()
    }

    /// `nextLineBookmark` and `previousLineBookmark` in the lists' order; the first or last one from nowhere and once there are
    /// no more.
    pub fn next_occurrence(&self, forward: bool, from: Option<&Occurrence>) -> Option<Occurrence> {
        let is_line = |occurrence: &Occurrence| occurrence.bookmark.is_line();
        let all: Vec<_> = self.occurrences().collect();
        // One that isn't in its list (a file only shown to hold its lines) is before the first and after the last.
        let at = from.and_then(|from| all.iter().position(|other| other == from));
        let next = match forward {
            true => all.iter().skip(at.map_or(0, |at| at + 1)).find(|other| is_line(other)),
            false => all.iter().take(at.unwrap_or(all.len())).rev().find(|other| is_line(other)),
        };
        let around = || if forward { all.iter().find(|other| is_line(other)) } else { all.iter().rev().find(|other| is_line(other)) };
        next.or_else(around).cloned()
    }

    // Moving.

    /// `move(group, anchor)`: puts a list where the other is. The default one stays first.
    pub fn move_group(&mut self, group: GroupId, anchor: GroupId) {
        if self.default == Some(group) || self.default == Some(anchor) {
            return;
        }
        let index = |id| self.groups.iter().position(|group| group.id == id);
        if let (Some(from), Some(to)) = (index(group), index(anchor))
            && from != to
        {
            let group = self.groups.remove(from);
            self.groups.insert(to, group);
            self.changes += 1;
        }
    }

    /// `Group.move`.
    pub fn move_bookmark(&mut self, group: GroupId, bookmark: &Bookmark, anchor: &Bookmark) {
        let grouping = self.view.group_line_bookmarks;
        let Some(group) = self.group_mut(group) else { return };
        if let (Some(from), Some(to)) = (group.index_with_grouping(bookmark, grouping), group.index_with_grouping(anchor, grouping))
            && from != to
        {
            let entry = group.entries.remove(from.max(to));
            group.entries.insert(from.min(to), entry);
            self.changes += 1;
        }
    }

    /// `Group.sort`: by `LineBookmarkProvider.compare`.
    pub fn sort(&mut self, group: GroupId, folders: &HashSet<MachinePathBuf>) {
        if let Some(group) = self.group_mut(group) {
            group.entries.sort_by(|a, b| compare(&a.bookmark, &b.bookmark, folders));
            self.changes += 1;
        }
    }

    fn can_drag_one_into(&self, group: GroupId, Occurrence { group: from, bookmark }: &Occurrence) -> bool {
        if self.info(bookmark).is_none() {
            // A file only shown to hold its lines.
            return self.view.group_line_bookmarks;
        }
        let holding = self.groups_of(bookmark);
        holding.contains(from) && (*from == group || !holding.contains(&group))
    }

    pub fn can_drag_into(&self, group: GroupId, dragged: &[Occurrence]) -> bool {
        self.group(group).is_some() && dragged.iter().all(|one| self.can_drag_one_into(group, one))
    }

    pub fn drag_into(&mut self, group: GroupId, dragged: &[Occurrence]) -> bool {
        let can = self.can_drag_into(group, dragged);
        if can {
            self.drag_to(group, dragged, |_| Some(0));
        }
        can
    }

    pub fn can_drag(&self, above: bool, target: &Occurrence, dragged: &[Occurrence]) -> bool {
        if self.group(target.group).is_none() || !dragged.iter().all(|one| one != target && self.can_drag_one_into(target.group, one)) {
            return false;
        }
        if !self.view.group_line_bookmarks {
            return true;
        }
        let lines_of = |path: &MachinePath| dragged.iter().all(|one| one.bookmark.as_line().is_some_and(|line| line.path == path));
        match &target.bookmark {
            Bookmark::File(path) if !above && lines_of(path) => true,
            Bookmark::Line(line) => lines_of(&line.path),
            _ => dragged.iter().all(|one| !one.bookmark.is_line()),
        }
    }

    pub fn drag(&mut self, above: bool, target: &Occurrence, dragged: &[Occurrence]) -> bool {
        let can = self.can_drag(above, target, dragged);
        if can {
            let grouping = self.view.group_line_bookmarks;
            self.drag_to(target.group, dragged, |group| {
                group.index_with_grouping(&target.bookmark, grouping).map(|index| if above { index } else { index + 1 })
            });
        }
        can
    }

    fn drag_to(&mut self, group: GroupId, dragged: &[Occurrence], index: impl Fn(&Group) -> Option<usize>) {
        let mut taken = Vec::new();
        for Occurrence { group, bookmark } in dragged {
            // `removeWithGrouping`: a file takes the lines it holds with it.
            taken.extend(self.remove_from_group(*group, bookmark));
            if let (true, Bookmark::File(path)) = (self.view.group_line_bookmarks, bookmark) {
                let held = self.group(*group).into_iter().flat_map(Group::bookmarks);
                let held: Vec<_> = held.filter(|other| other.as_line().is_some_and(|line| line.path == *path)).collect();
                taken.extend(held.iter().filter_map(|line| self.remove_from_group(*group, line)));
            }
        }
        let index = self.group(group).and_then(index).unwrap_or(0);
        for (bookmark, kind, description) in taken.into_iter().rev() {
            self.insert(group, bookmark, kind, description, Some(index));
        }
    }

    pub fn can_drag_groups(&self, above: bool, target: GroupId, dragged: &[GroupId]) -> bool {
        (!above || self.default != Some(target))
            && self.group(target).is_some()
            && dragged.iter().all(|one| self.default != Some(*one) && *one != target && self.group(*one).is_some())
    }

    pub fn drag_groups(&mut self, above: bool, target: GroupId, dragged: &[GroupId]) -> bool {
        if !self.can_drag_groups(above, target, dragged) {
            return false;
        }
        let moved: Vec<_> = dragged.iter().filter_map(|one| self.group(*one).cloned()).collect();
        self.groups.retain(|group| !dragged.contains(&group.id));
        let index = self.groups.iter().position(|group| group.id == target).unwrap_or(0) + usize::from(!above);
        self.groups.splice(index..index, moved);
        self.changes += 1;
        true
    }

    /// `canDragAddInto`: whether none of the files is in the list.
    pub fn can_add_files(&self, group: GroupId, files: &[MachinePathBuf]) -> bool {
        self.group(group)
            .is_some_and(|group| !group.entries.iter().any(|entry| matches!(&entry.bookmark, Bookmark::File(path) if files.contains(path))))
    }

    /// `dragAdd`: at the list's start, or beside the bookmark.
    pub fn add_files(&mut self, group: GroupId, beside: Option<(bool, &Bookmark)>, files: &[MachinePathBuf]) -> bool {
        if files.is_empty() || !self.can_add_files(group, files) {
            return false;
        }
        let grouping = self.view.group_line_bookmarks;
        let index = beside.and_then(|(above, bookmark)| {
            let index = self.group(group)?.index_with_grouping(bookmark, grouping)?;
            Some(if above { index } else { index + 1 })
        });
        for file in files {
            self.insert(group, Bookmark::File(file.clone()), BookmarkType::DEFAULT, None, Some(index.unwrap_or(0)));
        }
        true
    }
}

impl Group {
    pub fn bookmarks(&self) -> Vec<Bookmark> {
        self.entries.iter().map(|entry| entry.bookmark.clone()).collect()
    }

    fn index_of(&self, bookmark: &Bookmark) -> Option<usize> {
        self.entries.iter().position(|entry| entry.bookmark == *bookmark)
    }

    /// `indexWithGrouping`: a file that only holds its lines is where the first of them is.
    fn index_with_grouping(&self, bookmark: &Bookmark, grouping: bool) -> Option<usize> {
        let first_line = || {
            let Bookmark::File(path) = bookmark else { return None };
            self.entries.iter().position(|entry| entry.bookmark.as_line().is_some_and(|line| line.path == *path))
        };
        self.index_of(bookmark).or_else(|| if grouping { first_line() } else { None })
    }
}

/// `LineBookmarkProvider.compare`: folders first, then by the files' names, each file before its lines.
fn compare(a: &Bookmark, b: &Bookmark, folders: &HashSet<MachinePathBuf>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let valid = |bookmark: &Bookmark| !matches!(bookmark, Bookmark::Invalid(_));
    match (valid(a), valid(b)) {
        (false, false) => return Ordering::Equal,
        (false, true) => return Ordering::Less,
        (true, false) => return Ordering::Greater,
        (true, true) => {}
    }
    if a.path() == b.path() {
        let line = |bookmark: &Bookmark| bookmark.as_line().map(|bookmark| bookmark.line);
        return line(a).cmp(&line(b));
    }
    let name = |bookmark: &Bookmark| bookmark.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
    let is_folder = |bookmark: &Bookmark| folders.contains(bookmark.path());
    is_folder(b).cmp(&is_folder(a)).then_with(|| jolt_ui::strings::natural_compare(&name(a), &name(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: BookmarkType = BookmarkType::DEFAULT;

    fn line(name: &str, line: usize) -> Bookmark {
        Bookmark::line(name, line)
    }

    /// The bookmarks of all lists as text: `list: a:1 b`.
    fn shown(bookmarks: &Bookmarks) -> Vec<String> {
        let one = |bookmark: &Bookmark| match bookmark {
            Bookmark::File(path) => format!(" {}", path.display()),
            Bookmark::Line(line) => format!(" {}:{}", line.path.display(), line.line),
            Bookmark::Invalid(invalid) => format!(" -{}:{:?}", invalid.path.display(), invalid.line),
        };
        let group = |group: &Group| format!("{}:{}", group.name, group.bookmarks().iter().map(one).collect::<String>());
        bookmarks.groups().iter().map(group).collect()
    }

    fn add(bookmarks: &mut Bookmarks, bookmark: Bookmark, kind: BookmarkType) -> bool {
        let group = bookmarks.groups_to_add(&bookmark).expect("a new bookmark")[0];
        bookmarks.add(group, bookmark, kind, None)
    }

    #[test]
    fn new_bookmarks_and_lists_come_first() {
        let mut bookmarks = Bookmarks::new("demo");
        add(&mut bookmarks, line("a", 1), PLAIN);
        add(&mut bookmarks, line("a", 5), PLAIN);
        assert_eq!(shown(&bookmarks), ["demo: a:5 a:1"]);
        assert!(bookmarks.groups_to_add(&line("a", 5)).is_none());
        let second = bookmarks.add_group("second", false).unwrap();
        assert_eq!(bookmarks.add_group("second", false), None);
        assert_eq!(shown(&bookmarks), ["second:", "demo: a:5 a:1"]);
        let first = bookmarks.add_group("first", true).unwrap();
        bookmarks.add_group("third", false);
        assert_eq!(shown(&bookmarks), ["first:", "third:", "second:", "demo: a:5 a:1"]);
        assert_eq!(bookmarks.groups_to_add(&line("b", 0)), Some(vec![first]));
        // A line is in one list only, a file can be in several.
        let demo = bookmarks.group_named("demo").unwrap();
        assert!(!bookmarks.add(second, line("a", 5), PLAIN, None));
        assert!(bookmarks.add(second, Bookmark::File("a".into()), PLAIN, None));
        assert!(bookmarks.add(demo, Bookmark::File("a".into()), PLAIN, None));
        // One in several lists isn't removed.
        bookmarks.remove(&Bookmark::File("a".into()));
        assert_eq!(shown(&bookmarks), ["first:", "third:", "second: a", "demo: a a:5 a:1"]);
        bookmarks.remove_group(demo);
        assert_eq!(bookmarks.bookmarks().count(), 1);
    }

    #[test]
    fn a_sign_belongs_to_one_bookmark() {
        let mut bookmarks = Bookmarks::new("demo");
        let (one, letter) = (BookmarkType::get('1'), BookmarkType::get('B'));
        add(&mut bookmarks, line("a", 1), one);
        add(&mut bookmarks, Bookmark::File("f".into()), letter);
        assert_eq!(bookmarks.assigned_signs(), [one, letter]);
        assert_eq!(bookmarks.sign_taken_by(one, &line("a", 1)), None);
        assert_eq!(bookmarks.sign_taken_by(one, &line("a", 2)), Some(&line("a", 1)));
        // A line goes with its sign, a file stays without it.
        add(&mut bookmarks, line("a", 2), one);
        bookmarks.set_kind(&line("a", 2), letter);
        assert_eq!(shown(&bookmarks), ["demo: a:2 f"]);
        assert_eq!(bookmarks.kind(&Bookmark::File("f".into())), Some(PLAIN));
        assert_eq!(bookmarks.with_sign(letter), Some(&line("a", 2)));
    }

    #[test]
    fn the_state_comes_back() {
        let mut bookmarks = Bookmarks::new("demo");
        add(&mut bookmarks, line("a", 1), BookmarkType::get('C'));
        add(&mut bookmarks, Bookmark::File("f".into()), PLAIN);
        let group = bookmarks.groups()[0].id;
        bookmarks.set_description(group, &line("a", 1), "Here");
        bookmarks.set_default(group, true);
        let lost = InvalidBookmark {
            path: "gone".into(),
            line: Some(3),
            expected_text: Some("x".into()),
            memorial_key: Some("k".into()),
            is_memorial: true,
        };
        bookmarks.add(group, Bookmark::Invalid(lost), PLAIN, None);
        let mut loaded = Bookmarks::new("demo");
        loaded.load(&bookmarks.state());
        assert_eq!(loaded.state(), bookmarks.state());
        assert_eq!(shown(&loaded), ["demo: -gone:Some(3) f a:1"]);
        assert_eq!(loaded.default_group(), Some(loaded.groups()[0].id));
        assert_eq!(loaded.first_description(&line("a", 1)).as_deref(), Some("Here"));
        assert_eq!(loaded.kind(&line("a", 1)), Some(BookmarkType::get('C')));
        let mut older = Bookmarks::new("demo");
        older.load_older([("a".into(), 1), ("b".into(), 2)]);
        assert_eq!(shown(&older), ["demo: b:2 a:1"]);
    }

    #[test]
    fn next_and_previous_go_around() {
        let mut bookmarks = Bookmarks::new("demo");
        for (name, at) in [("b", 4), ("a", 9), ("a", 2)] {
            add(&mut bookmarks, line(name, at), PLAIN);
        }
        let next = |forward, from: Option<(&str, usize)>| {
            let from = from.map(|(path, line)| (MachinePath::new(path), line));
            bookmarks.next_line(forward, from).map(|line| (line.path.to_string_lossy().into_owned(), line.line))
        };
        assert_eq!(next(true, None), Some(("a".into(), 2)));
        assert_eq!(next(true, Some(("a", 2))), Some(("a".into(), 9)));
        assert_eq!(next(true, Some(("a", 10))), Some(("b".into(), 4)));
        assert_eq!(next(true, Some(("b", 4))), Some(("a".into(), 2)));
        assert_eq!(next(false, Some(("b", 0))), Some(("a".into(), 9)));
        assert_eq!(next(false, Some(("a", 1))), Some(("b".into(), 4)));
        assert_eq!(bookmarks.next_line_in(true, MachinePath::new("a"), 2), Some(9));
        assert_eq!(bookmarks.next_line_in(false, MachinePath::new("a"), 2), Some(9));
        assert_eq!(bookmarks.next_line_in(false, MachinePath::new("b"), 4), None);
        let first = bookmarks.next_occurrence(true, None).unwrap();
        assert_eq!(first.bookmark, line("a", 2));
        assert_eq!(bookmarks.next_occurrence(true, Some(&first)).unwrap().bookmark, line("a", 9));
        assert_eq!(bookmarks.next_occurrence(false, Some(&first)).unwrap().bookmark, line("b", 4));
    }

    #[test]
    fn dragging_a_file_takes_its_lines() {
        let mut bookmarks = Bookmarks::new("demo");
        for bookmark in [line("b", 1), line("a", 2), line("a", 1), Bookmark::File("a".into())] {
            add(&mut bookmarks, bookmark, PLAIN);
        }
        let demo = bookmarks.groups()[0].id;
        let of = |group, bookmark| Occurrence { group, bookmark };
        let file = of(demo, Bookmark::File("a".into()));
        assert_eq!(shown(&bookmarks), ["demo: a a:1 a:2 b:1"]);
        // Lines stay with their file, below it.
        assert!(!bookmarks.can_drag(false, &of(demo, line("b", 1)), &[of(demo, line("a", 1))]));
        assert!(bookmarks.can_drag(false, &file, &[of(demo, line("a", 2))]));
        assert!(!bookmarks.can_drag(true, &file, &[of(demo, line("a", 2))]));
        assert!(bookmarks.drag(false, &file, &[of(demo, line("a", 2))]));
        assert_eq!(shown(&bookmarks), ["demo: a a:2 a:1 b:1"]);
        let other = bookmarks.add_group("other", false).unwrap();
        assert!(bookmarks.drag_into(other, &[file]));
        assert_eq!(shown(&bookmarks), ["other: a a:2 a:1", "demo: b:1"]);
        assert!(bookmarks.drag_groups(false, demo, &[other]));
        assert_eq!(shown(&bookmarks), ["demo: b:1", "other: a a:2 a:1"]);
        bookmarks.move_group(other, demo);
        assert_eq!(shown(&bookmarks), ["other: a a:2 a:1", "demo: b:1"]);
        assert!(!bookmarks.can_add_files(other, &["a".into()]));
        assert!(bookmarks.add_files(demo, Some((false, &line("b", 1))), &["c".into()]));
        assert_eq!(shown(&bookmarks)[1], "demo: b:1 c");
    }
}
