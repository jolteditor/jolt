// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchFilterModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchPopupBuilder.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/DateFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/MultipleValueFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/UserFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogBranchFilterImpl.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogDateFilterImpl.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogFilters.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogRootFilterImpl.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/filters/VcsLogUserFilterImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogUserResolver.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUtil.kt (createLogPathsFilter)
// - platform/vcs-impl/shared/src/com/intellij/vcs/log/util/VcsUserUtil.java
// - plugins/git4idea/backend/src/log/GitRefManager.kt (groupForBranchFilter, isFavorite)

//! The log's Branch, User and Date filters: their values, how they choose commits, how they read
//! in their components and the log's tab name, and the actions of their popups.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use jolt_git::{Ref, RefKind};

use crate::changes_comparator::system_independent;

/// `VcsLogFilterObject.ME`: the current user, in a user filter's values.
pub(crate) const ME: &str = "*";
/// VcsLogBundle `vcs.log.user.filter.me`.
pub(crate) const ME_TEXT: &str = "me";
/// `MultipleValueFilterPopupComponent.MAX_FILTER_VALUE_LENGTH`.
const MAX_FILTER_VALUE_LENGTH: usize = 20;

/// A date filter (`VcsLogDateFilterImpl`): commits made after and before these times, in
/// milliseconds since the epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DateFilter {
    pub after: Option<i64>,
    pub before: Option<i64>,
}

impl DateFilter {
    /// `VcsLogDateFilterImpl.matches`: by when it was committed, in seconds since the epoch, as Git filters, strictly after and
    /// before.
    pub(crate) fn matches(&self, time: i64) -> bool {
        let time = time * 1000;
        self.after.is_none_or(|after| time > after) && self.before.is_none_or(|before| time < before)
    }

    /// The component's text (`DateFilterPopupComponent.getText`).
    pub(crate) fn text(&self) -> String {
        match (self.after, self.before) {
            (Some(after), Some(before)) => format!("{}-{}", format_date(after), format_date(before)),
            (Some(after), None) => format!("Since {}", format_date(after)),
            (None, Some(before)) => format!("Until {}", format_date(before)),
            (None, None) => String::new(),
        }
    }

    /// `getDisplayText`, alone in the tab's name.
    fn display_text(&self) -> String {
        match (self.after, self.before) {
            (Some(after), Some(before)) => format!("between {} and {}", format_date(after), format_date(before)),
            (Some(after), None) => format!("since {}", format_date(after)),
            (None, Some(before)) => format!("until {}", format_date(before)),
            (None, None) => String::new(),
        }
    }

    /// `getDisplayTextWithPrefix`, among other filters in the tab's name.
    fn display_text_with_prefix(&self) -> String {
        match (self.after, self.before) {
            (Some(after), Some(before)) => format!("made between {} and {}", format_date(after), format_date(before)),
            (Some(after), None) => format!("made since {}", format_date(after)),
            (None, Some(before)) => format!("made until {}", format_date(before)),
            (None, None) => String::new(),
        }
    }
}

/// `DateFormatUtil.formatDate` of a time in milliseconds.
fn format_date(millis: i64) -> String {
    use chrono::TimeZone as _;
    chrono::Local.timestamp_millis_opt(millis).single().map(|moment| moment.format("%d/%m/%Y").to_string()).unwrap_or_default()
}

/// The filters besides the text filter (`VcsLogClassicFilterUi`'s models), each with the values it
/// is set to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Filters {
    /// The Branch filter's values (`BranchFilterModel.getFilterPresentation`): branch names and
    /// patterns, `-` before an excluded one, full hashes and `a..b` ranges.
    pub branch: Option<Vec<String>>,
    /// The User filter's values: names, `ME` for the current user.
    pub user: Option<Vec<String>>,
    pub date: Option<DateFilter>,
    /// The Paths filter's paths (`VcsLogStructureFilter`), relative to the root, a folder's
    /// ending with a slash (`path2Text`).
    pub paths: Option<Vec<String>>,
    /// The repository's folder (`VcsLogRootFilter`), which nothing is outside of.
    pub root: Option<PathBuf>,
    /// Without merges (`VcsLogFilterObject.noMerges`).
    pub no_merges: bool,
}

impl Filters {
    pub(crate) fn is_empty(&self) -> bool {
        self.branch.is_none()
            && self.user.is_none()
            && self.date.is_none()
            && self.paths.is_none()
            && self.root.is_none()
            && !self.no_merges
    }

    /// What the current branch changed in folders of the repository at `root`, or in all of it (`VcsLogDirectoryHistoryProvider`);
    /// none for files, or for both at once.
    pub(crate) fn of_folders(root: &Path, folders: &[PathBuf]) -> Option<Self> {
        let relative = folders.iter().map(|folder| folder.strip_prefix(root).ok().filter(|_| folder.is_dir()).map(system_independent));
        let relative: Vec<String> = relative.collect::<Option<_>>()?;
        let branch = Some(vec!["HEAD".to_owned()]);
        if !relative.is_empty() && relative.iter().all(String::is_empty) {
            return Some(Self { branch, root: Some(root.to_owned()), ..Self::default() });
        }
        if relative.iter().any(String::is_empty) || relative.is_empty() {
            return None;
        }
        Some(Self { branch, paths: Some(relative.into_iter().map(|folder| folder + "/").collect()), ..Self::default() })
    }

    /// Whether both let the same commits through, however their paths are ordered (`VcsLogStructureFilterImpl.equals`).
    pub(crate) fn are_same_as(&self, other: &Self) -> bool {
        let sorted = |filters: &Self| {
            let mut filters = filters.clone();
            filters.paths.iter_mut().for_each(|paths| paths.sort());
            filters
        };
        sorted(self) == sorted(other)
    }
}

/// `StructureFilterPopupComponent.FILTER_LABEL_LENGTH`.
const FILTER_LABEL_LENGTH: usize = 30;

/// A path without the slash that marks a folder (`FilePath.getPresentableUrl`).
pub(crate) fn plain_path(path: &str) -> &str {
    path.strip_suffix('/').unwrap_or(path)
}

/// `getTextFromFilePaths`: the first path by its presentable form, shortened to 30 characters
/// (`StringUtil.shortenPathWithEllipsis`, three dots), and how many others there are.
pub(crate) fn paths_text(paths: &[String]) -> String {
    let Some(first) = paths.iter().min_by(|a, b| plain_path(a).cmp(plain_path(b))) else { return "No paths".to_owned() };
    let text = jolt_ui::strings::shorten_text_with_symbol(first, FILTER_LABEL_LENGTH, (FILTER_LABEL_LENGTH as f32 * 0.7) as usize, "...");
    if paths.len() == 1 { text } else { format!("{text} + {}", paths.len() - 1) }
}

/// `StructureFilterPopupComponent.getTooltipTextForFiles`: the first ten paths.
pub(crate) fn paths_tooltip(title: &str, paths: &[String]) -> String {
    const SHOWN: usize = 10;
    let mut sorted: Vec<&String> = paths.iter().collect();
    sorted.sort_by(|a, b| plain_path(a).cmp(plain_path(b)));
    let shown = sorted.iter().take(SHOWN).map(|path| jolt_ui::notification_balloon::escape_html(path));
    let more = (paths.len() > SHOWN).then(|| "...".to_owned());
    std::iter::once(title.to_owned()).chain(shown).chain(more).collect::<Vec<_>>().join("<br>")
}

/// `VcsLogStructureFilter.getDisplayText`: the files' names.
fn paths_display_text(paths: &[String]) -> String {
    paths.iter().map(|path| plain_path(path).rsplit('/').next().unwrap_or_default().to_owned()).collect::<Vec<_>>().join(", ")
}

/// A full hash (`VcsLogProvider.isFullHash`, Git's 40 hex digits).
fn is_full_hash(text: &str) -> bool {
    text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// A branch filter (`VcsLogBranchFilterImpl`, with the revision and range filters
/// `BranchFilterModel.createFilterFromPresentation` makes alongside).
#[derive(Default)]
pub(crate) struct BranchFilter {
    branches: Vec<String>,
    patterns: Vec<regex::Regex>,
    excluded_branches: Vec<String>,
    excluded_patterns: Vec<regex::Regex>,
    pub revisions: Vec<String>,
    pub ranges: Vec<(String, String)>,
}

impl BranchFilter {
    /// `createFilterFromPresentation` and `VcsLogFilterObject.fromBranchPatterns`: a value with a
    /// single `..` is a range; a full hash a revision; else a branch, a pattern when it isn't an
    /// existing branch's name and looks like a regular expression, excluded after a `-`.
    pub(crate) fn new(values: &[String], existing: &HashSet<String>) -> Self {
        let mut filter = Self::default();
        for value in values {
            if let Some(dots) = value.find("..")
                && dots > 0
                && value.rfind("..") == Some(dots)
            {
                filter.ranges.push((value[..dots].to_owned(), value[dots + 2..].to_owned()));
                continue;
            }
            if is_full_hash(value) {
                filter.revisions.push(value.clone());
                continue;
            }
            let (excluded, name) = match value.strip_prefix('-') {
                Some(name) => (true, name),
                None => (false, value.as_str()),
            };
            let pattern = (!existing.contains(name) && crate::log_filter::is_regexp(name))
                .then(|| regex::Regex::new(&format!("^(?:{name})$")).ok())
                .flatten();
            match (pattern, excluded) {
                (Some(pattern), false) => filter.patterns.push(pattern),
                (Some(pattern), true) => filter.excluded_patterns.push(pattern),
                (None, false) => filter.branches.push(name.to_owned()),
                (None, true) => filter.excluded_branches.push(name.to_owned()),
            }
        }
        filter
    }

    /// Whether the filter has branches or patterns to match (`isEmpty`, negated).
    pub(crate) fn has_branches(&self) -> bool {
        !(self.branches.is_empty() && self.patterns.is_empty() && self.excluded_branches.is_empty() && self.excluded_patterns.is_empty())
    }

    /// `matches`: included (every branch when none is) and not excluded.
    pub(crate) fn matches(&self, name: &str) -> bool {
        let matched = |branches: &[String], patterns: &[regex::Regex]| {
            branches.iter().any(|branch| branch == name) || patterns.iter().any(|pattern| pattern.is_match(name))
        };
        let included = (self.branches.is_empty() && self.patterns.is_empty()) || matched(&self.branches, &self.patterns);
        included && !matched(&self.excluded_branches, &self.excluded_patterns)
    }
}

/// Whether there are revisions among the branches `values`.
pub(crate) fn has_revisions(values: &[String], refs: &crate::log_refs::LogRefs) -> bool {
    !BranchFilter::new(values, &branch_names(&refs.refs)).revisions.is_empty()
}

/// Whether the current branch's commits get a background when the log is filtered by the branches `values`
/// (`CurrentBranchHighlighter.update`): not if they are the only ones shown.
pub(crate) fn highlights_current_branch(values: Option<&[String]>, refs: &crate::log_refs::LogRefs) -> bool {
    // `GitLogProvider.getCurrentBranch`: `HEAD` stands for a commit checked out.
    let current = refs.current_branch.as_deref().or(refs.head.as_deref().map(|_| "HEAD"));
    let Some(current) = current else { return false };
    let Some(values) = values else { return true };
    let names = branch_names(&refs.refs);
    let single = single_filtered_branch(&BranchFilter::new(values, &names), &names);
    single.is_none_or(|single| single != "HEAD" && single != current)
}

/// `VcsLogUtil.getSingleFilteredBranch`: the one of the branches `names` that the filter lets through.
fn single_filtered_branch<'a>(filter: &BranchFilter, names: &'a HashSet<String>) -> Option<&'a str> {
    if !filter.has_branches() || !filter.revisions.is_empty() || !filter.ranges.is_empty() {
        return None;
    }
    let mut shown = names.iter().filter(|name| filter.matches(name));
    let single = shown.next()?;
    shown.next().is_none().then_some(single)
}

/// The only branch that `values` let through, or the end of their only range
/// (`CherryPickedCommitsHighlighter.getComparedBranchFromFilters`).
pub(crate) fn compared_branch(values: &[String], refs: &crate::log_refs::LogRefs) -> Option<String> {
    let names = branch_names(&refs.refs);
    let filter = BranchFilter::new(values, &names);
    let end_of_range = || if let [(_, end)] = filter.ranges.as_slice() { Some(end.clone()) } else { None };
    single_filtered_branch(&filter, &names).map(str::to_owned).or_else(end_of_range)
}

/// A user as the log knows them (`VcsUser`): a name and an email in lower case.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct User {
    pub name: String,
    pub email: String,
}

impl User {
    pub(crate) fn new(name: &str, email: &str) -> Self {
        Self { name: name.to_owned(), email: email.to_lowercase() }
    }
}

/// `VcsUserUtil.getNameFromEmail`: the email's part before its `@`.
fn name_from_email(email: &str) -> Option<&str> {
    email.find('@').filter(|&at| at > 0).map(|at| &email[..at])
}

/// `VcsUserUtil.getUserName`: the name, or else the email's name part, or the email.
pub(crate) fn user_name(name: &str, email: &str) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    name_from_email(email).unwrap_or(email).to_owned()
}

/// `VcsUserUtil.getFirstAndLastName`: a name of two words (`\w+`, ASCII) joined by one
/// punctuation or space character (`(\w+)[\p{Punct}\s](\w+)`).
pub(crate) fn first_and_last_name(name: &str) -> Option<(&str, &str)> {
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    name.char_indices().find_map(|(i, c)| {
        (c.is_ascii_punctuation() || c.is_whitespace()).then(|| (&name[..i], &name[i + c.len_utf8()..])).filter(|(a, b)| word(a) && word(b))
    })
}

/// `VcsUserUtil.PRINTABLE_ASCII_PATTERN`.
fn printable_ascii(text: &str) -> bool {
    text.chars().all(|c| (' '..='~').contains(&c))
}

/// `VcsUserUtil.nameToLowerCase`.
fn name_to_lower_case(name: &str) -> String {
    if printable_ascii(name) { name.to_lowercase() } else { name.to_owned() }
}

/// `VcsUserUtil.getNameInStandardForm`: "first last" in lower case for a two word name, else the
/// name in lower case when it is printable ASCII.
pub(crate) fn name_in_standard_form(name: &str) -> String {
    match first_and_last_name(name) {
        Some((first, last)) => format!("{} {}", first.to_lowercase(), last.to_lowercase()),
        None => name_to_lower_case(name),
    }
}

/// `VcsUserUtil.capitalizeName`.
fn capitalize_name(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if printable_ascii(name) => first.to_uppercase().chain(chars).collect(),
        _ => name.to_owned(),
    }
}

/// `UserFilterPopupComponent.collectUsers`: each user's short presentation, a two word name
/// capitalized, sorted and once.
pub(crate) fn user_names(users: &HashSet<User>) -> Vec<String> {
    let names: std::collections::BTreeSet<String> = users
        .iter()
        .map(|user| {
            let short = user_name(&user.name, &user.email);
            match first_and_last_name(&short) {
                Some((first, last)) => format!("{} {}", capitalize_name(first), capitalize_name(last)),
                None => short,
            }
        })
        .collect();
    names.into_iter().collect()
}

/// `VcsLogUserResolverBase`: users by their names and their emails' name parts, in standard form.
pub(crate) struct UserResolver {
    by_name: HashMap<String, HashSet<User>>,
    by_email: HashMap<String, HashSet<User>>,
    current: Option<User>,
}

impl UserResolver {
    pub(crate) fn new(users: &HashSet<User>, current: Option<User>) -> Self {
        let mut by_name: HashMap<String, HashSet<User>> = HashMap::new();
        let mut by_email: HashMap<String, HashSet<User>> = HashMap::new();
        for user in users {
            if !user.name.is_empty() {
                by_name.entry(name_in_standard_form(&user.name)).or_default().insert(user.clone());
            }
            if let Some(part) = name_from_email(&user.email) {
                by_email.entry(name_in_standard_form(part)).or_default().insert(user.clone());
            }
        }
        Self { by_name, by_email, current }
    }

    /// `resolveUserName`.
    fn resolve(&self, name: &str) -> HashSet<User> {
        let standard = name_in_standard_form(name);
        let mut users = self.by_name.get(&standard).cloned().unwrap_or_default();
        users.extend(self.by_email.get(&standard).cloned().unwrap_or_default());
        users
    }

    /// The users the current user resolves to.
    pub(crate) fn current_users(&self) -> HashSet<User> {
        self.resolve_current()
    }

    /// `resolveCurrentUser`: the users with the current user's name, and those sharing their
    /// emails found by the email's name part.
    fn resolve_current(&self) -> HashSet<User> {
        let Some(current) = &self.current else { return HashSet::new() };
        let mut users = self.resolve(&current.name);
        let Some(part) = name_from_email(&current.email) else { return users };
        let emails: HashSet<String> = users.iter().map(|user| user.email.to_lowercase()).collect();
        let by_email: Vec<User> = self.resolve(part).into_iter().filter(|user| emails.contains(&user.email.to_lowercase())).collect();
        users.extend(by_email);
        users
    }

    /// `VcsLogUserFilterImpl.matches`: whether a commit's author is one of the users a value resolves
    /// to; a name that resolves to none matches an author of that name, or whose email starts
    /// with it and an `@`.
    pub(crate) fn matching(&self, values: &[String]) -> impl Fn(&User) -> bool + use<> {
        let mut users = HashSet::new();
        let mut names = Vec::new();
        for value in values {
            let of_value = if value == ME { self.resolve_current() } else { self.resolve(value) };
            if of_value.is_empty() && value != ME {
                names.push(name_to_lower_case(value));
            }
            users.extend(of_value);
        }
        move |author| {
            let is_named = |name: &String| {
                name_to_lower_case(&author.name) == *name
                    || author.email.strip_prefix(name.as_str()).is_some_and(|rest| rest.starts_with('@'))
            };
            users.contains(author) || names.iter().any(is_named)
        }
    }
}

/// `UserFilterPopupComponent.getLocalizedValues`: `ME` as "me".
pub(crate) fn localized_users(values: &[String]) -> Vec<String> {
    values.iter().map(|value| if value == ME { ME_TEXT.to_owned() } else { value.clone() }).collect()
}

/// `MultipleValueFilterPopupComponent.displayableText`: the value, or the values joined by `|`,
/// shortened to `max_length` with an ellipsis.
pub(crate) fn displayable_text(values: &[String], max_length: usize) -> String {
    let text = if values.len() == 1 { values[0].clone() } else { values.join("|") };
    jolt_ui::strings::shorten_text_with_ellipsis(&text, max_length, 0)
}

/// A multiple value filter's component text (`getText`).
pub(crate) fn values_text(values: &[String]) -> String {
    displayable_text(values, MAX_FILTER_VALUE_LENGTH)
}

/// `getActionName`: one value as it is, several as `displayableText` twice as long.
pub(crate) fn action_name(values: &[String]) -> String {
    if values.len() == 1 { values[0].clone() } else { displayable_text(values, 2 * MAX_FILTER_VALUE_LENGTH) }
}

/// `BranchFilterModel.getFilterPresentation`: the branch filter's text presentation sorted, then
/// the revisions and the ranges, as the component shows them.
pub(crate) fn branch_values(values: &[String]) -> Vec<String> {
    let (mut branches, others): (Vec<String>, Vec<String>) =
        values.iter().cloned().partition(|value| !is_full_hash(value) && !value.find("..").is_some_and(|dots| dots > 0));
    branches.sort();
    let (revisions, ranges): (Vec<String>, Vec<String>) = others.into_iter().partition(|value| is_full_hash(value));
    branches.into_iter().chain(revisions).chain(ranges).collect()
}

/// The log's filters as its tab names them (`VcsLogFilterCollection.getPresentation`), by their
/// keys' names (`VcsLogFilterCollectionImpl`'s `TreeMap`): one alone by its display text, several
/// each with its prefix, joined by spaces; so is one alone where `with_prefix` says that something else comes before it.
pub(crate) fn presentation(filters: &Filters, text: Option<String>, with_prefix: bool) -> String {
    let mut parts: Vec<(String, String)> = Vec::new();
    let of_branches = filters.branch.as_ref().map(|values| BranchFilter::new(values, &HashSet::new()));
    if let (Some(values), Some(filter)) = (&filters.branch, &of_branches)
        && filter.has_branches()
    {
        let branches: Vec<String> = values.iter().filter(|value| !is_full_hash(value) && !value.contains("..")).cloned().collect();
        let text = branches.join(", ");
        parts.push((format!("on {text}"), text));
    }
    if let Some(date) = &filters.date {
        parts.push((date.display_text_with_prefix(), date.display_text()));
    }
    if filters.no_merges {
        parts.push(("--no-merges".to_owned(), "--no-merges".to_owned()));
    }
    if let Some(filter) = &of_branches {
        if !filter.ranges.is_empty() {
            let text = filter.ranges.iter().map(|(from, to)| format!("{from}..{to}")).collect::<Vec<_>>().join(", ");
            parts.push((text.clone(), text));
        }
        if !filter.revisions.is_empty() {
            let text = filter.revisions.iter().map(|hash| crate::change_diff::short_hash(hash)).collect::<Vec<_>>().join(", ");
            parts.push((text.clone(), text));
        }
    }
    if let Some(root) = &filters.root {
        let text = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned();
        parts.push((format!("in {text}"), text));
    }
    if let Some(paths) = &filters.paths {
        let text = paths_display_text(paths);
        parts.push((format!("for {text}"), text));
    }
    if let Some(text) = text {
        parts.push((format!("containing {text}"), text));
    }
    if let Some(values) = &filters.user {
        let text = localized_users(values).join(", ");
        parts.push((format!("by {text}"), text));
    }
    if parts.len() == 1 && !with_prefix {
        return parts.remove(0).1;
    }
    parts.into_iter().map(|(with_prefix, _)| with_prefix).collect::<Vec<_>>().join(" ")
}

/// The branches the Branch filter offers (`VcsLogAggregatedStoredRefs.getBranches`): HEAD, the
/// local and the remote branches.
pub(crate) fn branch_names(refs: &[Ref]) -> HashSet<String> {
    std::iter::once("HEAD".to_owned()).chain(refs.iter().filter(|r| r.kind != RefKind::Tag).map(|r| r.name.clone())).collect()
}

/// What is typed of a branch at the end of `before` (`BranchFilterPopupComponent.getCompletionPrefixProvider`): all since the
/// last separator or `..`, without the minuses that leave a branch out. As in IntelliJ, a separator at the very start or
/// right behind another kind of one isn't seen.
pub(crate) fn typed_branch(before: &str) -> &str {
    let mut start = 0;
    for separator in ["|", "\n", ".."] {
        if let Some(at) = before.rfind(separator).filter(|at| *at > start) {
            start = at + separator.len();
        }
    }
    before[start..].trim_start_matches('-')
}

/// Whether recent branch values still make a filter (`createFilterFromPresentation` with
/// `excludeNotMatched`): a range or a hash, or a name or pattern matching an existing branch.
fn makes_filter(values: &[String], existing: &HashSet<String>) -> bool {
    values.iter().any(|value| {
        if is_full_hash(value) || value.find("..").is_some_and(|dots| dots > 0) {
            return true;
        }
        let name = value.strip_prefix('-').unwrap_or(value);
        existing.contains(name)
            || (crate::log_filter::is_regexp(name)
                && regex::Regex::new(&format!("^(?:{name})$")).is_ok_and(|pattern| existing.iter().any(|branch| pattern.is_match(branch))))
    })
}

/// A step of the Branch filter's popup (`BranchPopupBuilder.createActions`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BranchAction {
    /// Sets the filter to these values (`PredefinedValueAction`), from a branch (with the ref
    /// whose star the row shows) or a group of them.
    Values {
        text: String,
        values: Vec<String>,
        favorite: Option<(Option<RefKind>, String, bool)>,
        add_to_recent: bool,
    },
    /// A submenu (`DefaultActionGroup.setPopup`).
    Group {
        text: String,
        actions: Vec<BranchAction>,
    },
    Separator,
}

/// `BranchPopupBuilder.prepareGroups` with `GitRefManager.groupForBranchFilter`, then
/// `createActions`: the singletons (HEAD) that aren't favorites, the Recent group, Favorites when
/// more than one, the favorites by name, a separator, then Local and each remote's group, their
/// branches in natural order.
pub(crate) fn branch_actions(refs: &[Ref], recent: &[Vec<String>], is_favorite: impl Fn(RefKind, &str) -> bool) -> Vec<BranchAction> {
    let existing = branch_names(refs);
    let branch_action = |text: String, kind: Option<RefKind>, name: &str, favorite: bool| BranchAction::Values {
        text,
        values: vec![name.to_owned()],
        favorite: Some((kind, name.to_owned(), favorite)),
        add_to_recent: true,
    };
    let mut favorites: BTreeMap<String, (Option<RefKind>, String)> = BTreeMap::new();
    // `GitRefManager.isFavorite`: HEAD always.
    favorites.insert("HEAD".to_owned(), (None, "HEAD".to_owned()));
    let mut groups: BTreeMap<String, Vec<(RefKind, String)>> = BTreeMap::new();
    for r in refs {
        let group = match r.kind {
            RefKind::Tag => continue,
            RefKind::LocalBranch => "Local".to_owned(),
            // `RemoteRefGroup.getName`.
            RefKind::RemoteBranch => format!("{}/...", r.name.split_once('/').map_or(r.name.as_str(), |(remote, _)| remote)),
        };
        if is_favorite(r.kind, &r.name) {
            favorites.insert(r.name.clone(), (Some(r.kind), r.name.clone()));
        }
        groups.entry(group).or_default().push((r.kind, r.name.clone()));
    }
    let mut actions = Vec::new();
    // `BranchFilterPopupComponent.createActionGroup`: the recent values that still make a filter
    // (`createFilterFromPresentation` excluding what matches no branch).
    let recent: Vec<&Vec<String>> = recent.iter().filter(|values| makes_filter(values, &existing)).collect();
    if !recent.is_empty() {
        actions.push(BranchAction::Group {
            text: "Recent".to_owned(),
            actions: recent
                .into_iter()
                .map(|values| BranchAction::Values {
                    text: action_name(values),
                    values: values.clone(),
                    favorite: None,
                    add_to_recent: true,
                })
                .collect(),
        });
    }
    if favorites.len() > 1 {
        let mut names: Vec<String> = Vec::new();
        for name in favorites.keys() {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        actions.push(BranchAction::Values { text: "Favorites".to_owned(), values: names, favorite: None, add_to_recent: false });
    }
    for (text, (kind, name)) in &favorites {
        actions.push(branch_action(text.clone(), *kind, name, true));
    }
    actions.push(BranchAction::Separator);
    for (group, mut members) in groups {
        members.sort_by(|a, b| jolt_ui::strings::natural_compare(&a.1, &b.1));
        let actions_in_group = members
            .into_iter()
            .map(|(kind, name)| {
                let favorite = is_favorite(kind, &name);
                branch_action(name.clone(), Some(kind), &name, favorite)
            })
            .collect();
        actions.push(BranchAction::Group { text: group, actions: actions_in_group });
    }
    actions
}

/// The Date filter's presets (`DateFilterPopupComponent.createActionGroup`): a day and a week
/// before `now` (milliseconds).
pub(crate) fn date_presets(now: chrono::DateTime<chrono::Local>) -> [(&'static str, i64); 2] {
    let day = now - chrono::Duration::days(1);
    let week = day - chrono::Duration::days(6);
    [("Last 24 hours", day.timestamp_millis()), ("Last 7 days", week.timestamp_millis())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_is_typed_since_the_last_separator() {
        let typed = [("ma", "ma"), ("master|fe", "fe"), ("a\n-fe", "fe"), ("a|b..c", "c"), ("master..", ""), ("-", ""), ("a-b", "a-b")];
        for (before, expected) in typed {
            assert_eq!(typed_branch(before), expected, "{before:?}");
        }
        assert_eq!(typed_branch("|ma"), "|ma");
    }

    #[test]
    fn branch_patterns_and_exclusions() {
        let existing: HashSet<String> = ["main", "feature/a", "feature/b"].iter().map(|s| s.to_string()).collect();
        let filter = BranchFilter::new(&["feature/.*".into(), "-feature/b".into()], &existing);
        assert!(filter.matches("feature/a"));
        assert!(!filter.matches("feature/b"));
        assert!(!filter.matches("main"));
        let filter = BranchFilter::new(&["-main".into()], &existing);
        assert!(filter.matches("feature/a") && !filter.matches("main"));
        let filter = BranchFilter::new(&["main..feature/a".into()], &existing);
        assert_eq!(filter.ranges, vec![("main".to_owned(), "feature/a".to_owned())]);
    }

    #[test]
    fn one_branch_is_compared() {
        let named = |name: &str| jolt_git::Ref { name: name.into(), kind: RefKind::LocalBranch, target: String::new(), upstream: None };
        let refs = crate::log_refs::LogRefs { refs: vec![named("main"), named("fix/a"), named("fix/b")], ..Default::default() };
        let compared = |values: &[&str]| compared_branch(&values.iter().map(|value| value.to_string()).collect::<Vec<_>>(), &refs);
        assert_eq!(compared(&["fix/a"]).as_deref(), Some("fix/a"));
        assert_eq!(compared(&["main..fix/b"]).as_deref(), Some("fix/b"));
        assert_eq!(compared(&["fix/a", "fix/b"]), None);
        assert_eq!(compared(&["main..fix/a", "main..fix/b"]), None);
        assert_eq!(compared(&["fix/.*"]), None);
    }

    #[test]
    fn users_resolve_by_name_and_email() {
        let (jane, bob) = (User::new("Jane Doe", "jane@example.com"), User::new("bob", "Bob@x.org"));
        let users = HashSet::from([jane.clone(), bob.clone()]);
        let resolver = UserResolver::new(&users, Some(User::new("jane.doe", "jane@example.com")));
        let matches = |value: &str, user: &User| resolver.matching(&[value.to_owned()])(user);
        assert!(matches("jane doe", &jane));
        assert!(matches(ME, &jane));
        assert!(!matches(ME, &bob));
        assert!(matches("Bob", &bob));
        let unknown = User::new("Ann", "ann.b@x.org");
        assert!(matches("ann", &unknown) && matches("ann.b", &unknown) && !matches("ann.", &unknown));
        assert_eq!(user_names(&users), vec!["Jane Doe".to_owned(), "bob".to_owned()]);
    }

    #[test]
    fn dates_are_exclusive() {
        let filter = DateFilter { after: Some(1000_000), before: None };
        assert!(!filter.matches(1000));
        assert!(filter.matches(1001));
    }

    #[test]
    fn folders_are_filtered_by() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("project");
        for name in ["a", "b/c"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::write(root.join("file"), "").unwrap();
        let of = |names: &[&str]| {
            let paths: Vec<_> = names.iter().map(|name| if name.is_empty() { root.clone() } else { root.join(name) }).collect();
            Filters::of_folders(&root, &paths)
        };
        let nested = Path::new("b").join("c");
        let both = of(&["a", nested.to_str().unwrap()]).unwrap();
        assert_eq!(both.paths, Some(vec!["a/".to_owned(), "b/c/".to_owned()]));
        assert_eq!(presentation(&both, None, false), "on HEAD for a, c");
        assert!(both.are_same_as(&of(&["b/c", "a"]).unwrap()) && !both.are_same_as(&of(&["a"]).unwrap()));
        assert_eq!(presentation(&of(&[""]).unwrap(), None, false), "on HEAD in project");
        for others in [&[] as &[&str], &["file"], &["a", "file"], &["a", ""], &["gone"]] {
            assert_eq!(of(others), None);
        }
        assert_eq!(Filters::of_folders(&root.join("a"), std::slice::from_ref(&root)), None);
    }

    #[test]
    fn paths_read_as_the_first_and_a_count() {
        assert_eq!(paths_text(&["src/".into()]), "src/");
        assert_eq!(paths_tooltip("Paths:", &["src/".into(), "a&b".into()]), "Paths:<br>a&amp;b<br>src/");
        let many: Vec<String> = (10..22).map(|name| name.to_string()).collect();
        assert_eq!(paths_tooltip("Paths:", &many), "Paths:<br>10<br>11<br>12<br>13<br>14<br>15<br>16<br>17<br>18<br>19<br>...");
        assert_eq!(paths_text(&["src/main.rs".into(), "Cargo.toml".into()]), "Cargo.toml + 1");
        assert_eq!(paths_text(&["a/very/long/path/to/some/deep/file.rs".into()]), "a/very.../to/some/deep/file.rs");
        let filters = Filters { paths: Some(vec!["src/".into(), "Cargo.toml".into()]), ..Default::default() };
        assert_eq!(presentation(&filters, None, false), "src, Cargo.toml");
        assert_eq!(presentation(&filters, None, true), "for src, Cargo.toml");
        let filters = Filters { branch: Some(vec!["a..b".into(), "main".into()]), no_merges: true, ..filters };
        assert_eq!(presentation(&filters, Some("'fix'".into()), false), "on main --no-merges a..b for src, Cargo.toml containing 'fix'");
    }

    #[test]
    fn values_shorten_to_twenty() {
        assert_eq!(values_text(&["main".into()]), "main");
        assert_eq!(values_text(&["a-very-long-branch-name-here".into()]), "a-very-long-branch-\u{2026}");
        assert_eq!(values_text(&["a".into(), "b".into()]), "a|b");
    }
}
