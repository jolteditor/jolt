//! Searches in the files of a project.

mod changed_lines;
pub mod files;
pub mod replacements;
pub mod scopes;
pub mod text;
mod texts;
pub mod usages;

#[cfg(test)]
mod tests {
    use std::ops::Range;
    use std::path::Path;

    use futures::executor::block_on;
    use jolt_protocol::{
        CheckSearchScope, Client, ConfigurationFiles, FileMatches, FindFiles, FindSharedNames, FindText, FindUsagesAt, LinePosition,
        ListSearchedFiles, MatchRows, PlaceInFile, PlacesInFile, PlacesToReplace, PlanReplacements, SearchEnd, SearchPattern, SearchScope,
        SearchedFiles, SearchedTexts, TextFound, UnsavedText, UsagesFound,
    };
    use jolt_text::charset::Charset;
    use jolt_text::encodings::ProjectEncodings;
    use jolt_text::snippet::marked;
    use jolt_text::usages::UsageKind;

    use crate::tests::{on_worker, with_worker};

    fn scope(root: &Path, files: SearchedFiles) -> SearchScope {
        SearchScope { folder: on_worker(root), project: on_worker(root), files, default_exclusions: Vec::new(), listing: None }
    }

    fn texts(unsaved: &[(&Path, &str)]) -> SearchedTexts {
        let unsaved = unsaved.iter().map(|(path, text)| UnsavedText { path: on_worker(path), text: (*text).to_owned() });
        let encodings = ProjectEncodings { files: Default::default(), usual: Charset::UTF_8, properties: Charset::UTF_8 };
        SearchedTexts { encodings, unsaved: unsaved.collect() }
    }

    fn pattern(text: &str) -> SearchPattern {
        SearchPattern { text: text.to_owned(), options: Default::default() }
    }

    fn request(root: &Path, files: SearchedFiles, text: &str) -> FindText {
        FindText {
            scope: scope(root, files),
            texts: texts(&[]),
            pattern: Some(pattern(text)),
            mask: String::new(),
            open: Vec::new(),
            configuration: ConfigurationFiles::LeftOut,
            limit: usize::MAX,
            rows: MatchRows::PerMatch,
            after: None,
            found_before: Vec::new(),
        }
    }

    fn find(client: &Client, request: FindText) -> (Vec<FileMatches>, SearchEnd) {
        let mut watching = client.watch(request);
        let mut files = Vec::new();
        loop {
            match block_on(watching.next()).expect("the end of the search") {
                TextFound::File(file) => files.push(file),
                TextFound::End(end) => return (files, end),
            }
        }
    }

    fn name(root: &Path, path: &jolt_protocol::WorkerPath) -> String {
        path.to_path_buf().unwrap().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")
    }

    fn starts(files: &[FileMatches]) -> Vec<Vec<usize>> {
        let rows = files.iter().flat_map(|file| &file.rows);
        rows.map(|row| row.matches.iter().map(|found| found.start).collect()).collect()
    }

    #[test]
    fn a_folder_is_searched_with_or_without_those_in_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(folder.path()).unwrap();
        std::fs::create_dir(root.join("inner")).unwrap();
        for file in ["top.txt", "inner/deep.txt"] {
            std::fs::write(root.join(file), "apple").unwrap();
        }
        with_worker(|client, _| {
            // An open file below the folder counts only when its subdirectories do, and is the first one then.
            let found = |files| {
                let request = FindText { open: vec![on_worker(&root.join("inner/deep.txt"))], ..request(&root, files, "apple") };
                find(client, request).0.iter().map(|file| name(&root, &file.path)).collect::<Vec<_>>()
            };
            assert_eq!(found(SearchedFiles::Directory), ["top.txt"]);
            assert_eq!(found(SearchedFiles::Subdirectories), ["inner/deep.txt", "top.txt"]);
        });
    }

    #[test]
    fn scopes_have_their_files() {
        with_worker(|client, root| {
            let write = |file: &str, text: &str| std::fs::write(root.join(file), text).unwrap();
            let git = |args: &[&str]| {
                let identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
                assert!(std::process::Command::new("git").args(identity).args(args).current_dir(root).status().unwrap().success());
            };
            write(".gitignore", "ignored.txt");
            write("changed.txt", "apple\nkept apple");
            write("same.txt", "apple");
            git(&["add", "."]);
            git(&["commit", "-qm", "second"]);
            write("changed.txt", "new apple\nkept apple");
            for file in ["added.txt", "unversioned.txt", "ignored.txt"] {
                write(file, "apple\napple");
            }
            git(&["add", "added.txt"]);
            let found = |files| {
                let mut lines = Vec::new();
                for file in find(client, request(root, files, "apple")).0 {
                    let name = name(root, &file.path);
                    lines.extend(file.rows.iter().map(|row| format!("{}:{}", name.trim_end_matches(".txt"), row.line + 1)));
                }
                lines.sort();
                lines.join(" ")
            };
            let new = Some(on_worker(&root.join("unversioned.txt")));
            for (files, expected) in [
                (SearchedFiles::Everything, "added:1 added:2 changed:1 changed:2 ignored:1 ignored:2 same:1 unversioned:1 unversioned:2"),
                (SearchedFiles::Project, "added:1 added:2 changed:1 changed:2 same:1 unversioned:1 unversioned:2"),
                (SearchedFiles::Tracked, "added:1 added:2 changed:1 changed:2 same:1"),
                (SearchedFiles::These { paths: vec![on_worker(&root.join("same.txt"))] }, "same:1"),
                (SearchedFiles::Changed, "added:1 added:2 changed:1 changed:2"),
                (SearchedFiles::ChangedLines { file: None }, "added:1 added:2 changed:1"),
                (SearchedFiles::ChangedLines { file: new }, "unversioned:1 unversioned:2"),
            ] {
                assert_eq!(found(files.clone()), expected, "{files:?}");
            }
            let paths: Vec<_> = ["same.txt", "ignored.txt", "../elsewhere"].iter().map(|path| on_worker(&root.join(path))).collect();
            let are_in = |files| block_on(client.ask(CheckSearchScope { scope: scope(root, files), paths: paths.clone() })).unwrap();
            assert_eq!(are_in(SearchedFiles::Project)[..2], [true, true]);
            assert_eq!(are_in(SearchedFiles::Tracked), [true, false, false]);
        });
    }

    #[test]
    fn unsaved_texts_and_masks_count() {
        with_worker(|client, root| {
            let (one, two) = (root.join("one.txt"), root.join("two.rs"));
            let request = FindText {
                texts: texts(&[(&one, "é apple\r\nAPPLE"), (&two, "apple")]),
                open: vec![on_worker(&one), on_worker(&two)],
                mask: "*.txt".to_owned(),
                ..request(root, SearchedFiles::Project, "apple")
            };
            let (files, end) = find(client, request);
            assert_eq!(end, SearchEnd { after: None, is_in_configuration: false });
            let [file] = &files[..] else { panic!("{files:?}") };
            assert_eq!((file.count, file.rows[1].line, file.rows[1].matches[0].clone()), (2, 1, 9..14));
            assert_eq!(marked(&file.rows[0].text), [("é ", false), ("apple", true)]);
        });
    }

    #[test]
    fn pages_go_on_where_the_last_one_ended() {
        with_worker(|client, root| {
            let path = root.join("typed");
            let page = |text: &str, limit, rows, after, before: &[Vec<usize>]| {
                let found_before = before.iter().flatten().map(|start| *start..*start + 1).collect();
                let files = SearchedFiles::These { paths: vec![on_worker(&path)] };
                let request = FindText { texts: texts(&[(&path, text)]), limit, rows, after, found_before, ..request(root, files, "x") };
                let (files, end) = find(client, request);
                (starts(&files), files.iter().map(|file| file.count).sum::<usize>(), end.after)
            };
            let text = "x x\nx\nx x x\nx";
            // A line's matches share a row, but count one by one.
            let (first, count, after) = page(text, 4, MatchRows::PerLine, None, &[]);
            assert_eq!((&first, count), (&vec![vec![0, 2], vec![4], vec![6]], 4));
            let (second, count, after) = page(text, 4, MatchRows::PerLine, after, &first);
            // The third line has a row already.
            assert_eq!((second, count, after), (vec![vec![12]], 3, None));
            // The first line's matches replaced meanwhile: the rest follow, none twice or left out.
            let (first, _, after) = page(text, 3, MatchRows::PerMatch, None, &[]);
            assert_eq!(first, [[0], [2], [4]]);
            let (rest, _, after) = page("- -\nx\nx x x\nx", 9, MatchRows::PerMatch, after, &first[2..]);
            assert_eq!((rest, after), (vec![vec![6], vec![8], vec![10], vec![12]], None));
        });
    }

    #[test]
    fn matches_in_configuration_files_are_told_of() {
        with_worker(|client, root| {
            std::fs::create_dir(root.join(".idea")).unwrap();
            std::fs::write(root.join(".idea/misc.xml"), "<apple/>").unwrap();
            let found = |configuration| {
                let (files, end) = find(client, FindText { configuration, ..request(root, SearchedFiles::Project, "apple") });
                (files.len(), end.is_in_configuration)
            };
            let kinds = [ConfigurationFiles::Searched, ConfigurationFiles::LeftOut, ConfigurationFiles::Checked];
            assert_eq!(kinds.map(found), [(1, false), (0, false), (0, true)]);
        });
    }

    #[test]
    fn places_become_usages() {
        with_worker(|client, root| {
            std::fs::create_dir(root.join("deep")).unwrap();
            let (first, second) = (root.join("one.rs"), root.join("deep/one.rs"));
            std::fs::write(&first, "old\n").unwrap();
            std::fs::write(&second, "// name\n").unwrap();
            let place = |line, start| PlaceInFile {
                start: LinePosition { line, character: start },
                end: LinePosition { line, character: start + 4 },
            };
            let at = |path: &Path, places: &[PlaceInFile]| PlacesInFile { path: on_worker(path), places: places.to_vec() };
            let mut watching = client.watch(FindUsagesAt {
                scope: scope(root, SearchedFiles::Project),
                texts: texts(&[(&first, "\nname(name)\n")]),
                files: vec![
                    at(&first, &[place(1, 5), place(1, 0)]),
                    at(&second, &[place(0, 3)]),
                    at(root.parent().unwrap(), &[place(0, 0)]),
                ],
            });
            let mut files = Vec::new();
            let outside = loop {
                match block_on(watching.next()).unwrap() {
                    UsagesFound::File(file) => files.push(file),
                    UsagesFound::Outside(outside) => break outside,
                }
            };
            assert_eq!(outside, 1);
            assert_eq!(files.iter().map(|file| file.name.replace('\\', "/")).collect::<Vec<_>>(), ["deep/one.rs", "one.rs"]);
            assert_eq!(starts(&files), [[3], [1], [6]]);
            assert_eq!(files[0].rows[0].usage, UsageKind::Comment);
            assert!(files[1].rows[0].merged_text.is_some() && files[1].rows[1].merged_text.is_none());
        });
    }

    #[test]
    fn plans_the_replacements_of_what_still_matches() {
        with_worker(|client, root| {
            let path = root.join("one.txt");
            let plan = |text: &str, places: &[Range<usize>], replacement: &str| {
                let mut pattern = pattern(text);
                pattern.options.regex = true;
                let request = PlanReplacements {
                    texts: texts(&[(&path, "ab ac ad")]),
                    pattern,
                    replacement: replacement.to_owned(),
                    files: vec![PlacesToReplace { path: on_worker(&path), hash: None, places: places.to_vec() }],
                };
                block_on(client.ask(request)).unwrap()
            };
            let planned = plan("a(.)", &[0..2, 3..4, 6..8], "$1!");
            let [file] = &planned.files[..] else { panic!("{planned:?}") };
            assert_eq!((file.range.clone(), &*file.text), (0..8, "b! ac d!"));
            let planned = plan("a(.)", &[0..2, 3..5], "$2");
            assert_eq!(planned.malformed.iter().map(|malformed| malformed.place).collect::<Vec<_>>(), [0, 1]);
            assert!(planned.files.is_empty());
        });
    }

    #[test]
    fn finds_files_and_the_names_that_several_have() {
        with_worker(|client, root| {
            std::fs::create_dir(root.join("sub")).unwrap();
            for file in ["sub/typed", "sub/one.rs"] {
                std::fs::write(root.join(file), "").unwrap();
            }
            let scope = SearchScope { listing: Some(1), ..scope(root, SearchedFiles::Project) };
            let find = |pattern: &str, hidden: &[&str], limit| {
                let hidden_types = hidden.iter().map(|name| (*name).to_owned()).collect();
                let request = FindFiles { scope: scope.clone(), pattern: pattern.to_owned(), hidden_types, limit };
                let found = block_on(client.ask(request)).unwrap();
                (found.files.iter().map(|file| name(root, &file.path)).collect::<Vec<_>>(), found.has_more)
            };
            assert_eq!(find("type", &[], 9), (vec!["sub/typed".to_owned(), "typed".to_owned()], false));
            assert_eq!(find("type", &[], 1), (vec!["sub/typed".to_owned()], true));
            assert_eq!(find("one", &["Rust"], 9).0, [""; 0]);
            // It isn't listed again.
            std::fs::write(root.join("new"), "").unwrap();
            let list = |scope: &SearchScope| block_on(client.ask(ListSearchedFiles { scope: scope.clone() })).unwrap().len();
            assert_eq!([list(&scope), list(&SearchScope { listing: Some(2), ..scope.clone() })], [4, 5]);
            let names = ["typed", "edited"].map(str::to_owned).to_vec();
            assert_eq!(block_on(client.ask(FindSharedNames { scope: scope.clone(), names })).unwrap(), ["typed"]);
        });
    }
}
