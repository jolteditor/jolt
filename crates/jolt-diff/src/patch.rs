// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/TextPatchBuilder.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/UnifiedDiffWriter.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/GitPatchWriter.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/BinaryPatchWriter.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/diff/impl/patch/BinaryEncoder.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/diff/impl/patch/PatchFormatConstants.kt
// - platform/vcs-api/vcs-api-core/src/com/intellij/openapi/diff/impl/patch/PatchHunk.java
// - platform/vcs-api/vcs-api-core/src/com/intellij/openapi/diff/impl/patch/TextFilePatch.java

//! Patches: the changes of files as a unified diff with git's headers, which git and `patch` can apply.

use std::fmt::Write as _;
use std::io::Write as _;
use std::ops::Range as Lines;

use crate::by_line;
use crate::iterable::Range;
use crate::trim::ComparisonPolicy;

/// The unchanged lines around a change (`patch.context.line.count`).
pub const CONTEXT_LINES: usize = 3;

const HEADER_SEPARATOR: &str = "===================================================================";
const NO_NEWLINE: &str = "\\ No newline at end of file";
const DEV_NULL: &str = "/dev/null";
const REGULAR_FILE_MODE: u32 = 100_644;
const EXECUTABLE_FILE_MODE: u32 = 100_755;
/// The most bytes in a line of a binary file's content (`BinaryEncoder.encode`).
const BINARY_LINE: usize = 52;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Removed,
    Added,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchLine {
    pub kind: LineKind,
    pub text: String,
    /// The last line of a text that doesn't end with a line break.
    pub no_newline: bool,
}

/// Lines that changed, with some unchanged ones around them (`PatchHunk`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchHunk {
    /// The lines before and after, none where there is no file.
    pub before: Option<Lines<usize>>,
    pub after: Option<Lines<usize>>,
    pub lines: Vec<PatchLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchContent {
    Text(Vec<PatchHunk>),
    /// The bytes after, if there is a file then, and git's names for both contents.
    Binary {
        after: Option<Vec<u8>>,
        hashes: [String; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchStatus {
    Added { is_executable: bool },
    Deleted,
    Modified,
}

/// A changed file (`FilePatch`): both paths from the patch's base folder, and what tells the versions apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePatch {
    pub names: [String; 2],
    pub versions: [Option<String>; 2],
    pub status: PatchStatus,
    pub content: PatchContent,
}

/// `LineTokenizer.tokenizeIntoList`: the lines without their breaks; a break at the end starts no other line.
pub(crate) fn lines(text: &str) -> (Vec<&str>, bool) {
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(end) = rest.find(['\n', '\r']) {
        lines.push(&rest[..end]);
        rest = &rest[end + if rest[end..].starts_with("\r\n") { 2 } else { 1 }..];
    }
    let no_newline = !rest.is_empty();
    if no_newline {
        lines.push(rest);
    }
    (lines, no_newline)
}

/// Turns a text's lines into lines of a hunk.
struct Side<'a> {
    lines: Vec<&'a str>,
    no_newline: bool,
}

impl<'a> Side<'a> {
    fn new(text: &'a str) -> Self {
        let (lines, no_newline) = lines(text);
        Self { lines, no_newline }
    }

    fn take(&self, range: Lines<usize>, kind: LineKind) -> impl Iterator<Item = PatchLine> + '_ {
        range.map(move |index| PatchLine {
            kind,
            text: self.lines[index].to_owned(),
            no_newline: self.no_newline && index + 1 == self.lines.len(),
        })
    }
}

/// `createWholeFileHunk`: all the lines of a file that is new or gone, or, if there `is_file` on the other side too, of one
/// that was or becomes empty.
fn whole_file(text: &str, kind: LineKind, is_file: bool) -> PatchHunk {
    let side = Side::new(text);
    let (all, none) = (Some(0..side.lines.len()), is_file.then_some(0..0));
    let lines = side.take(0..side.lines.len(), kind).collect();
    let (before, after) = if kind == LineKind::Added { (none, all) } else { (all, none) };
    PatchHunk { before, after, lines }
}

/// The content of a file that is new (`buildAddedFile`).
pub fn added(text: &str) -> PatchContent {
    PatchContent::Text(if text.is_empty() { Vec::new() } else { vec![whole_file(text, LineKind::Added, false)] })
}

/// The content of a file that is gone (`buildDeletedFile`).
pub fn deleted(text: &str) -> PatchContent {
    PatchContent::Text(if text.is_empty() { Vec::new() } else { vec![whole_file(text, LineKind::Removed, false)] })
}

/// `TextPatchBuilder.buildPatchHunks`: what turns one text into the other, with `context` unchanged lines around each change.
pub fn hunks(before: &str, after: &str, context: usize) -> Vec<PatchHunk> {
    if before == after {
        return Vec::new();
    }
    if before.is_empty() {
        return vec![whole_file(after, LineKind::Added, true)];
    }
    if after.is_empty() {
        return vec![whole_file(before, LineKind::Removed, true)];
    }
    let (before, after) = (Side::new(before), Side::new(after));
    let changes = compare(&before, &after);
    let mut hunks = Vec::new();
    let mut rest = changes.as_slice();
    while !rest.is_empty() {
        // `getAdjacentFragments`: the changes whose context overlaps or touches.
        let touches = |pair: &[Range]| pair[0].end1 + 2 * context >= pair[1].start1 || pair[0].end2 + 2 * context >= pair[1].start2;
        let count = 1 + rest.windows(2).take_while(|pair| touches(pair)).count();
        let (adjacent, others) = rest.split_at(count);
        hunks.push(hunk(adjacent, &before, &after, context));
        rest = others;
    }
    hunks
}

/// `createHunk`.
fn hunk(changes: &[Range], before: &Side, after: &Side, context: usize) -> PatchHunk {
    let (first, last) = (&changes[0], &changes[changes.len() - 1]);
    let start1 = first.start1.saturating_sub(context);
    let start2 = first.start2.saturating_sub(context);
    let end1 = (last.end1 + context).min(before.lines.len());
    let end2 = (last.end2 + context).min(after.lines.len());
    let mut lines = Vec::new();
    let mut done = start1;
    for change in changes {
        lines.extend(before.take(done..change.start1, LineKind::Context));
        lines.extend(before.take(change.start1..change.end1, LineKind::Removed));
        lines.extend(after.take(change.start2..change.end2, LineKind::Added));
        done = change.end1;
    }
    lines.extend(before.take(done..end1, LineKind::Context));
    PatchHunk { before: Some(start1..end1), after: Some(start2..end2), lines }
}

/// `compareLines`: patches treat a last line without a line break as another line than the same one with it.
fn compare(before: &Side, after: &Side) -> Vec<Range> {
    let (last1, last2) = (before.lines.len() - usize::from(before.no_newline), after.lines.len() - usize::from(after.no_newline));
    let mut changes = compare_lines(&before.lines[..last1], &after.lines[..last2]);
    let is_same_end = before.no_newline && after.no_newline && before.lines[last1] == after.lines[last2];
    if !is_same_end && (before.no_newline || after.no_newline) {
        // `appendRange`.
        let end = Range::new(last1, before.lines.len(), last2, after.lines.len());
        match changes.last_mut().filter(|last| last.end1 == end.start1 && last.end2 == end.start2) {
            Some(last) => *last = Range::new(last.start1, end.end1, last.start2, end.end2),
            None => changes.push(end),
        }
    }
    changes
}

/// `doCompareLines`.
fn compare_lines(before: &[&str], after: &[&str]) -> Vec<Range> {
    let units = |lines: &[&str]| lines.iter().map(|line| line.encode_utf16().collect::<Vec<u16>>()).collect::<Vec<_>>();
    let (units1, units2) = (units(before), units(after));
    let (lines1, lines2): (Vec<&[u16]>, Vec<&[u16]>) =
        (units1.iter().map(Vec::as_slice).collect(), units2.iter().map(Vec::as_slice).collect());
    match by_line::compare(&lines1, &lines2, ComparisonPolicy::Default) {
        Ok(iterable) => iterable.changes().to_vec(),
        Err(_) => vec![Range::new(0, before.len(), 0, after.len())],
    }
}

impl FilePatch {
    fn is_empty_text(&self) -> bool {
        matches!(&self.content, PatchContent::Text(hunks) if hunks.is_empty())
    }

    /// `GitPatchWriter.writeGitHeader`.
    fn write_git_header(&self, out: &mut String) {
        let [before, after] = &self.names;
        line(out, format_args!("diff --git a/{before} b/{after}"));
        match self.status {
            PatchStatus::Deleted => line(out, format_args!("deleted file mode {REGULAR_FILE_MODE}")),
            PatchStatus::Added { is_executable } => {
                line(out, format_args!("new file mode {}", if is_executable { EXECUTABLE_FILE_MODE } else { REGULAR_FILE_MODE }));
            }
            PatchStatus::Modified if before != after => {
                line(out, format_args!("rename from {before}"));
                line(out, format_args!("rename to {after}"));
            }
            PatchStatus::Modified => {}
        }
    }

    /// `UnifiedDiffWriter.writeRevisionHeading`.
    fn write_version(&self, side: usize, out: &mut String) {
        let is_missing = matches!((side, self.status), (0, PatchStatus::Added { .. }) | (1, PatchStatus::Deleted));
        let (mark, prefix) = [("---", "a/"), ("+++", "b/")][side];
        let (prefix, name) = if is_missing { ("", DEV_NULL) } else { (prefix, self.names[side].as_str()) };
        let version = self.versions[side].as_ref().map(|version| format!("\t{version}")).unwrap_or_default();
        line(out, format_args!("{mark} {prefix}{name}{version}"));
    }

    fn write_text(&self, hunks: &[PatchHunk], out: &mut String) {
        line(out, format_args!("Index: {}", self.names[0]));
        line(out, format_args!("{HEADER_SEPARATOR}"));
        self.write_git_header(out);
        self.write_version(0, out);
        self.write_version(1, out);
        for hunk in hunks {
            let place = |lines: &Option<Lines<usize>>| lines.as_ref().map_or((0, 0), |lines| (lines.start + 1, lines.len()));
            let ((start1, count1), (start2, count2)) = (place(&hunk.before), place(&hunk.after));
            line(out, format_args!("@@ -{start1},{count1} +{start2},{count2} @@"));
            for PatchLine { kind, text, no_newline } in &hunk.lines {
                let mark = match kind {
                    LineKind::Context => ' ',
                    LineKind::Removed => '-',
                    LineKind::Added => '+',
                };
                line(out, format_args!("{mark}{text}"));
                if *no_newline {
                    line(out, format_args!("{NO_NEWLINE}"));
                }
            }
        }
    }

    /// `BinaryPatchWriter.writeBinaries`.
    fn write_binary(&self, after: &[u8], [hash1, hash2]: &[String; 2], out: &mut String) {
        self.write_git_header(out);
        line(out, format_args!("index {hash1}..{hash2}"));
        line(out, format_args!("GIT binary patch"));
        line(out, format_args!("literal {}", after.len()));
        encode_binary(after, out);
        out.push('\n');
    }
}

/// Writes a line. All end as git wants them (`PatchWriter.shouldForceUnixLineSeparator`), whatever the files use.
fn line(out: &mut String, text: std::fmt::Arguments) {
    writeln!(out, "{text}").expect("a string takes it");
}

/// `PatchWriter.write`: the patch of `files`, with a commit's `message` before it.
pub fn write(files: &[FilePatch], message: Option<&str>) -> String {
    let mut out = String::new();
    // `UnifiedDiffWriter.writeCommitMessageHeader`.
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        let message = message.trim().replace("\r\n", "\n").replace('\r', "\n");
        line(&mut out, format_args!("Subject: [PATCH] {message}"));
        line(&mut out, format_args!("---"));
    }
    for file in files {
        if let PatchContent::Text(hunks) = &file.content
            && !hunks.is_empty()
        {
            file.write_text(hunks, &mut out);
        }
    }
    // Files whose text stays come after the others, which IntelliJ's own reader needs.
    for file in files.iter().filter(|file| file.is_empty_text()) {
        file.write_git_header(&mut out);
    }
    for file in files {
        if let PatchContent::Binary { after, hashes } = &file.content {
            file.write_binary(after.as_deref().unwrap_or_default(), hashes, &mut out);
        }
    }
    out
}

/// `BinaryEncoder.encode`: the bytes packed and written in base 85, each line starting with its length.
fn encode_binary(bytes: &[u8], out: &mut String) {
    const DIGITS: &[u8; 85] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";
    /// The digit that stands for a line of one byte.
    const LENGTHS: usize = 10;
    let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    packer.write_all(bytes).expect("memory takes it");
    let packed = packer.finish().expect("memory takes it");
    for row in packed.chunks(BINARY_LINE) {
        out.push(char::from(DIGITS[LENGTHS + row.len() - 1]));
        for block in row.chunks(4) {
            let mut word = [0; 4];
            word[..block.len()].copy_from_slice(block);
            let mut value = u32::from_be_bytes(word) as usize;
            let mut digits = [0; 5];
            for digit in digits.iter_mut().rev() {
                *digit = DIGITS[value % DIGITS.len()];
                value /= DIGITS.len();
            }
            out.extend(digits.map(char::from));
        }
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The patch of one file, as `PatchBuilderTest` names it and its versions.
    fn patch_of(before: Option<&str>, after: Option<&str>) -> String {
        let (status, content) = match (before, after) {
            (None, Some(after)) => (PatchStatus::Added { is_executable: false }, added(after)),
            (Some(before), None) => (PatchStatus::Deleted, deleted(before)),
            (before, after) => (PatchStatus::Modified, PatchContent::Text(hunks(before.unwrap_or(""), after.unwrap_or(""), CONTEXT_LINES))),
        };
        let version = |name: &str| Some(format!("(revision {name})"));
        let versions = match status {
            PatchStatus::Added { .. } => [version("after"), version("after")],
            PatchStatus::Deleted => [version("before"), version("before")],
            PatchStatus::Modified => [version("before"), version("after")],
        };
        write(&[FilePatch { names: ["1.txt".into(), "1.txt".into()], versions, status, content }], None)
    }

    fn hunks_of(before: &str, after: &str) -> String {
        let patch = patch_of(Some(before), Some(after));
        let heading = "Index: 1.txt\n===================================================================\ndiff --git a/1.txt b/1.txt\n\
            --- a/1.txt\t(revision before)\n+++ b/1.txt\t(revision after)\n";
        patch.strip_prefix(heading).expect("the heading of a changed file").to_owned()
    }

    /// `PatchBuilderTest`, with its texts.
    #[test]
    fn changed_lines() {
        let cases = [
            // `singleLine`, `overlappingContext`, `addLine`.
            ("qqq\n", "www\n", "@@ -1,1 +1,1 @@\n-qqq\n+www\n"),
            ("one\nthree\nfive\n", "one\ntwo\nthree\nfour\nfive\n", "@@ -1,3 +1,5 @@\n one\n+two\n three\n+four\n five\n"),
            // `addLineToEmptyFileNoNewline`, `deleteWholeFile`.
            ("", "first\nsecond", "@@ -1,0 +1,2 @@\n+first\n+second\n\\ No newline at end of file\n"),
            ("first\nsecond\n", "", "@@ -1,2 +1,0 @@\n-first\n-second\n"),
            // `addNewlineAtEOF`, `modifyNewline1`, `modifyLineNoNewlineContext`.
            ("uno\ndos", "uno\ndos\n", "@@ -1,2 +1,2 @@\n uno\n-dos\n\\ No newline at end of file\n+dos\n"),
            ("unchanged\nnew\n", "unchanged\nnew", "@@ -1,2 +1,2 @@\n unchanged\n-new\n+new\n\\ No newline at end of file\n"),
            ("old\nunchanged", "new\nunchanged", "@@ -1,2 +1,2 @@\n-old\n+new\n unchanged\n\\ No newline at end of file\n"),
        ];
        for (before, after, expected) in cases {
            assert_eq!(hunks_of(before, after), expected, "{before:?} to {after:?}");
        }
        // Line separators aren't compared.
        assert_eq!(hunks("a\r\nb\r\n", "a\nb\n", CONTEXT_LINES), []);
    }

    /// `modifyNewline4`: changes far from each other get hunks of their own.
    #[test]
    fn hunks_apart() {
        let numbers = |first: usize, last: usize| (first..=last).map(|n| format!("{n}\n")).collect::<String>();
        let before = numbers(1, 20);
        let after = before.replace("3\n4\n", "3 qwerty\n4\n");
        let expected = "@@ -1,6 +1,6 @@\n 1\n 2\n-3\n+3 qwerty\n 4\n 5\n 6\n\
            @@ -17,4 +17,4 @@\n 17\n 18\n 19\n-20\n\\ No newline at end of file\n+20\n";
        assert_eq!(hunks_of(before.trim_end(), &after), expected);
        // Six unchanged lines between two changes are the context of both, seven aren't.
        let changed = |second: usize| {
            let line = format!("\n{second}\n");
            hunks(&before, &before.replace("\n5\n", "\nx\n").replace(&line, "\ny\n"), CONTEXT_LINES).len()
        };
        assert_eq!([changed(12), changed(13)], [1, 2]);
    }

    /// `addFileNoNewline`, `removeFileNoNewline`.
    #[test]
    fn new_and_gone_files() {
        assert_eq!(
            patch_of(None, Some("One\nTwo")),
            "Index: 1.txt\n===================================================================\ndiff --git a/1.txt b/1.txt\n\
             new file mode 100644\n--- /dev/null\t(revision after)\n+++ b/1.txt\t(revision after)\n\
             @@ -0,0 +1,2 @@\n+One\n+Two\n\\ No newline at end of file\n"
        );
        assert_eq!(
            patch_of(Some("One\nTwo\n"), None),
            "Index: 1.txt\n===================================================================\ndiff --git a/1.txt b/1.txt\n\
             deleted file mode 100644\n--- a/1.txt\t(revision before)\n+++ /dev/null\t(revision before)\n\
             @@ -1,2 +0,0 @@\n-One\n-Two\n"
        );
        assert_eq!(patch_of(None, Some("")), "diff --git a/1.txt b/1.txt\nnew file mode 100644\n");
    }

    #[test]
    fn order_and_message() {
        let file = |name: &str, new_name: &str, status, content| FilePatch {
            names: [name.into(), new_name.into()],
            versions: [None, None],
            status,
            content,
        };
        let text = |before, after| PatchContent::Text(hunks(before, after, CONTEXT_LINES));
        let hashes = ["0".repeat(40), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".into()];
        let files = [
            file("picture.png", "picture.png", PatchStatus::Modified, PatchContent::Binary { after: None, hashes }),
            file("a.txt", "b.txt", PatchStatus::Modified, text("", "")),
            file("c.txt", "d.txt", PatchStatus::Modified, text("x\n", "y\n")),
        ];
        assert_eq!(
            write(&files, Some("Say it\r\n\r\ntwice\n")),
            "Subject: [PATCH] Say it\n\ntwice\n---\n\
             Index: c.txt\n===================================================================\n\
             diff --git a/c.txt b/d.txt\nrename from c.txt\nrename to d.txt\n--- a/c.txt\n+++ b/d.txt\n@@ -1,1 +1,1 @@\n-x\n+y\n\
             diff --git a/a.txt b/b.txt\nrename from a.txt\nrename to b.txt\n\
             diff --git a/picture.png b/picture.png\n\
             index 0000000000000000000000000000000000000000..e69de29bb2d1d6434b8b29ae775ad8c2e48c5391\n\
             GIT binary patch\nliteral 0\nHc$@<O00001\n\n"
        );
    }
}
