//! What the worker is asked to search for, and what it finds as the views show it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{App, AsyncApp};
use jolt_editor::Document;
use jolt_protocol::{
    ConfigurationFiles, FileMatches, FileReplacement, FindText, FindUsagesAt, LinePosition, MatchRows, PlaceInFile, PlacesInFile,
    PlacesToReplace, PlanReplacements, PlannedReplacements, SearchEnd, SearchPattern, SearchPosition, SearchScope, SearchedFiles,
    SearchedTexts, TextFound, UnsavedText, UsagesFound, Watch, Watching,
};
use jolt_settings::encodings;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use super::{FileChange, Hit};
use crate::editor_area::disk;
use crate::usage_view::model::Usage;
use crate::workers;

/// The texts of the files that are open in a project. The default is for where no file shows.
#[derive(Clone, Default)]
pub(crate) struct Buffers {
    root: MachinePathBuf,
    texts: HashMap<MachinePathBuf, Arc<Document>>,
    /// Those that differ from what is saved.
    unsaved: HashSet<MachinePathBuf>,
}

impl Buffers {
    pub fn new(root: MachinePathBuf) -> Self {
        Self { root, texts: HashMap::new(), unsaved: HashSet::new() }
    }

    pub fn add(&mut self, path: MachinePathBuf, text: Arc<Document>, is_unsaved: bool) {
        if is_unsaved {
            self.unsaved.insert(path.clone());
        } else {
            self.unsaved.remove(&path);
        }
        self.texts.insert(path, text);
    }

    /// The computer that has the files.
    pub fn machine(&self) -> Machine {
        self.root.machine()
    }

    pub fn remove(&mut self, path: &MachinePath) {
        self.texts.remove(path);
        self.unsaved.remove(path);
    }

    /// The text of a file: that of its editor, or as it is saved.
    pub fn load(&self, path: &MachinePath, cx: &mut App) -> BoxFuture<'static, Option<Arc<Document>>> {
        if let Some(text) = self.texts.get(path) {
            return futures::future::ready(Some(text.clone())).boxed();
        }
        let read = disk::read(&self.root, path, cx);
        async move { read.await?.document().cloned() }.boxed()
    }

    pub fn searched(&self) -> SearchedTexts {
        let unsaved = self.unsaved.iter().filter_map(|path| {
            let text = self.texts.get(path)?.contents();
            Some(UnsavedText { path: workers::folder(path), text })
        });
        let encodings = encodings::of_files(&self.root, crate::editor_config::is_active_for(&self.root));
        SearchedTexts { encodings, unsaved: unsaved.collect() }
    }
}

/// A number for scopes whose files are listed once, as for the searches of a popup while it shows.
pub(super) fn next_listing() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Some of the files in a folder, as `project` has them.
pub(crate) fn scope_of(folder: &MachinePath, project: &MachinePath, files: SearchedFiles) -> SearchScope {
    SearchScope {
        folder: workers::folder(folder),
        project: workers::folder(project),
        files,
        default_exclusions: crate::project_files::default_lines(),
        listing: None,
    }
}

/// A search for text whose matches are asked for a page at a time.
#[derive(Clone)]
pub(crate) struct TextSearch {
    pub scope: SearchScope,
    /// Without one the files themselves are found.
    pub pattern: Option<SearchPattern>,
    pub mask: String,
    /// The files that are searched first.
    pub open: Vec<MachinePathBuf>,
    pub configuration: ConfigurationFiles,
    pub rows: MatchRows,
    /// Where the next page starts, after the first one.
    pub after: Option<SearchPosition>,
}

impl TextSearch {
    /// The next page. `shown` gives the places that were found in a file before.
    pub fn page(
        &self,
        buffers: &Buffers,
        limit: usize,
        shown: impl FnOnce(&MachinePath) -> Vec<Range<usize>>,
        cx: &mut App,
    ) -> Finding<FindText> {
        let machine = buffers.root.machine();
        let goes_on_in = self.after.as_ref().filter(|after| after.taken > 0).map(|after| machine.path(&after.file));
        let request = FindText {
            scope: self.scope.clone(),
            texts: buffers.searched(),
            pattern: self.pattern.clone(),
            mask: self.mask.clone(),
            open: workers::folders(&self.open),
            configuration: self.configuration,
            limit,
            rows: self.rows,
            after: self.after.clone(),
            found_before: goes_on_in.map(|path| shown(&path)).unwrap_or_default(),
        };
        Finding { found: workers::watch(&buffers.root, |_| request, cx), machine }
    }

    /// Whether the next page starts within the file.
    pub fn goes_on_in(&self, path: &MachinePath) -> bool {
        self.after.as_ref().is_some_and(|after| after.taken > 0 && after.file == workers::folder(path))
    }

    /// All of the next page, and whether it is the last one.
    pub async fn whole_page(mut page: Finding<FindText>) -> (Vec<Hit>, SearchEnd) {
        let mut hits = Vec::new();
        loop {
            let (files, end) = found_meanwhile(&mut page).await;
            hits.extend(files.into_iter().flat_map(|file| Hit::of_file(&page.machine, file)));
            if let Some(end) = end {
                return (hits, end);
            }
        }
    }

    /// Searches everything, giving `take` what has been found since it was given the last, until it has enough. `first` matches
    /// are looked for before it says so. Tells whether there are more in the project's configuration files, which were left out.
    pub async fn run(
        mut self,
        buffers: &Buffers,
        first: usize,
        is_of_files: bool,
        take: &mut impl AsyncFnMut(Vec<Usage>) -> bool,
        cx: &mut AsyncApp,
    ) -> bool {
        let mut limit = first;
        let mut last: Option<(MachinePathBuf, Vec<Range<usize>>)> = None;
        loop {
            let shown = |path: &MachinePath| last.take().filter(|(last, _)| last == path).map(|(_, places)| places).unwrap_or_default();
            let mut page = cx.update(|cx| self.page(buffers, limit, shown, cx));
            loop {
                let (files, end) = found_meanwhile(&mut page).await;
                if let Some(file) = files.last() {
                    let places = file.rows.iter().flat_map(|row| row.matches.iter().cloned());
                    last = Some((page.machine.path(&file.path), places.collect()));
                }
                let usages: Vec<_> = files.into_iter().flat_map(|file| usages_of(&page.machine, file, is_of_files)).collect();
                if !usages.is_empty() && !take(usages).await {
                    return false;
                }
                if let Some(end) = end {
                    if end.after.is_none() {
                        return end.is_in_configuration;
                    }
                    self.after = end.after;
                    break;
                }
            }
            limit = usize::MAX;
        }
    }
}

/// What a computer finds.
pub(crate) struct Finding<R: Watch> {
    found: Watching<R>,
    pub machine: Machine,
}

/// The files found since the last time, and the end of the page if it has come to that. Waits for either.
pub(super) async fn found_meanwhile(page: &mut Finding<FindText>) -> (Vec<FileMatches>, Option<SearchEnd>) {
    let mut files = Vec::new();
    let mut next = page.found.next().await;
    loop {
        match next {
            Some(TextFound::File(file)) => files.push(file),
            Some(TextFound::End(end)) => return (files, Some(end)),
            // The worker is gone.
            None => return (files, Some(SearchEnd { after: None, is_in_configuration: false })),
        }
        next = page.found.next_now();
        if next.is_none() {
            return (files, None);
        }
    }
}

impl Hit {
    /// The rows of a file.
    pub fn of_file(machine: &Machine, file: FileMatches) -> impl Iterator<Item = Self> + use<> {
        let (path, name, stamp) = (Arc::new(machine.path(&file.path)), Arc::<str>::from(file.name), file.hash);
        file.rows.into_iter().filter_map(move |row| {
            let mut matches = row.matches.into_iter().map(|range| (range.start, range.end));
            let (start, end) = matches.next()?;
            let (path, name, merged) = (path.clone(), name.clone(), matches.collect());
            Some(Self { path, name, line: row.line, start, end, merged, stamp, snippet: row.text })
        })
    }
}

/// The usages in a file, which show its icon if that is all they have (`is_of_files`) or a language server found them.
fn usages_of(machine: &Machine, file: FileMatches, file_icon: bool) -> impl Iterator<Item = Usage> + use<> {
    let (path, name) = (Arc::new(machine.path(&file.path)), Arc::<str>::from(file.name));
    file.rows.into_iter().filter_map(move |row| {
        Some(Usage {
            id: 0,
            path: path.clone(),
            name: name.clone(),
            line: row.line,
            range: row.matches.into_iter().next()?,
            kind: row.usage,
            snippet: row.text,
            merged_snippet: row.merged_text,
            file_icon,
            excluded: false,
        })
    })
}

/// Asks for the usages at the places that a language server found.
pub(super) fn ask_usages_at(
    places: Vec<jolt_lsp::Target>,
    project: &MachinePath,
    files: SearchedFiles,
    buffers: &Buffers,
    cx: &mut App,
) -> Finding<FindUsagesAt> {
    let position = |position: jolt_lsp::types::Position| LinePosition { line: position.line, character: position.character };
    let mut of_files: Vec<PlacesInFile> = Vec::new();
    let mut indices: HashMap<MachinePathBuf, usize> = HashMap::new();
    for place in places {
        let path = workers::folder(&place.path);
        let index = *indices.entry(place.path).or_insert_with(|| {
            of_files.push(PlacesInFile { path, places: Vec::new() });
            of_files.len() - 1
        });
        of_files[index].places.push(PlaceInFile { start: position(place.range.start), end: position(place.range.end) });
    }
    let request = FindUsagesAt { scope: scope_of(project, project, files), texts: buffers.searched(), files: of_files };
    Finding { found: workers::watch(project, |_| request, cx), machine: project.machine() }
}

/// Gives `take` the usages found, until it has enough. Tells how many places are outside of the scope.
pub(crate) async fn take_usages(mut found: Finding<FindUsagesAt>, take: &mut impl AsyncFnMut(Vec<Usage>) -> bool) -> usize {
    loop {
        let (mut usages, mut outside) = (Vec::new(), None);
        let mut next = found.found.next().await;
        let is_gone = next.is_none();
        while let Some(found_now) = next {
            match found_now {
                UsagesFound::File(file) => usages.extend(usages_of(&found.machine, file, true)),
                UsagesFound::Outside(count) => outside = Some(count),
            }
            next = found.found.next_now();
        }
        if !usages.is_empty() && !take(usages).await || is_gone {
            return 0;
        }
        if let Some(outside) = outside {
            return outside;
        }
    }
}

/// Where a usage to replace is, and the hash of the text it was found in. Without one it is found again.
pub(crate) struct Place {
    pub path: Arc<MachinePathBuf>,
    pub range: Range<usize>,
    pub stamp: Option<jolt_protocol::ContentHash>,
}

/// Asks what the places are replaced by.
pub(crate) fn plan_replacements(
    places: &[Place],
    buffers: &Buffers,
    pattern: SearchPattern,
    replacement: String,
    cx: &mut App,
) -> BoxFuture<'static, Option<PlannedReplacements>> {
    let files = places.chunk_by(|a, b| a.path == b.path && a.stamp == b.stamp).map(|places| PlacesToReplace {
        path: workers::folder(&places[0].path),
        hash: places[0].stamp,
        places: places.iter().map(|place| place.range.clone()).collect(),
    });
    let request = PlanReplacements { texts: buffers.searched(), pattern, replacement, files: files.collect() };
    workers::ask(&buffers.root, |_| request, cx)
}

impl FileChange {
    pub(crate) fn of(machine: &Machine, planned: FileReplacement) -> Self {
        let Range { start, end } = planned.range;
        Self { path: machine.path(&planned.path), stamp: planned.hash, start, end, text: planned.text }
    }
}
