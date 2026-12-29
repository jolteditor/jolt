// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupTypedHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupActionHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/BackspaceHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/actions/ChooseItemAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/CodeCompletionHandlerBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/CommandCompletionService.kt (CommandCompletionCharFilter)
// - platform/lang-impl/src/com/intellij/codeInsight/completion/CompletionProgressIndicator.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/DefaultCharFilter.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/CompletionAutoPopupHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedAutoPopupImpl.java
// - platform/lang-impl/src/com/intellij/util/textCompletion/TextCompletionContributor.java
// - platform/lang-impl/src/com/intellij/util/textCompletion/TextCompletionCharFilter.java
// - platform/lang-impl/src/com/intellij/codeInsight/completion/ComboEditorCompletionContributor.java
// - platform/analysis-impl/src/com/intellij/codeInsight/completion/BaseCompletionLookupArranger.java
// - platform/analysis-impl/src/com/intellij/codeInsight/completion/impl/CamelHumpMatcher.java
// - platform/lsp-impl/src/impl/features/completion/LspCompletionItemInsertHandler.kt

//! Code completion: suggestions for what is being typed, in a list under the caret.

use std::collections::HashMap;
use std::ops::Range;

use jolt_syntax::{PathKind, PathPlace};
use jolt_ui::documentation_pane::Documentation;
use jolt_ui::lookup_popup::{Anchor, Lookup, LookupContents, LookupEvent, LookupItem, LookupKind};
use jolt_ui::name_matcher::{MatcherBuilder, MatchingMode, MinusculeMatcher};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts};

use super::carets::Change;
use super::live_templates::TemplateItem;
use super::offered_commands::{Entry, Offered};
use super::snippet::Snippet;
use super::word_completion::{Words, suggestions};
use super::*;
use crate::command_completion::Invocation;
use crate::completion_statistics::{Choice, Choices, CompletionStatistics};
use crate::feature_usage::{self, FeatureUsage};
use crate::live_templates::{ExpandKey, LiveTemplates};
use crate::postfix::{Form, PostfixSettings};
use crate::settings::{CodeEditingSettings, CompletionSettings};
use crate::text_completion::Order;

/// `BaseCompletionLookupArranger.MAX_PREFERRED_COUNT`.
const MAX_PREFERRED_COUNT: usize = 5;
/// `ide.completion.auto.insert.item.timeout`: the list asked for shows then, whether there is anything in it or not.
const LONGEST_WAIT: Duration = Duration::from_millis(2000);
/// `LookupImpl.mayBeNoticed`.
const NOTICED_AFTER: Duration = Duration::from_millis(300);
/// `CompletionBundle`'s text.
const NO_SUGGESTIONS: &str = "No suggestions";

/// Something to insert (`LookupElement`), its places counted from the one asked about.
#[derive(Clone)]
pub struct CompletionItem {
    pub text: SharedString,
    pub tail: SharedString,
    pub type_text: SharedString,
    pub icon: Option<SharedString>,
    pub bold: bool,
    pub strikeout: bool,
    /// What the typed text is compared to.
    pub match_text: SharedString,
    /// The same, if that doesn't match as well (`withLookupString`).
    pub also: Option<SharedString>,
    pub sort_text: Option<SharedString>,
    /// How many characters before the place it replaces; else the identifier there.
    pub before: Option<usize>,
    /// How many after the place it replaces when inserted, and when it replaces.
    pub after: (usize, usize),
    pub insert: SharedString,
    pub is_snippet: bool,
    /// It is something that can be called.
    pub is_callable: bool,
    /// It is a word of the text, not a server's.
    pub is_word: bool,
    /// It matches what is typed in any case.
    pub any_case: bool,
    /// Its place among those that match as well and were chosen as often (`ProximityWeigher`).
    pub rank: u8,
    /// How many characters before the place asked about and after the caret it replaces, if that is more than what it is
    /// compared to.
    pub replaces: Option<(usize, usize)>,
    /// It is a file or folder that a server names.
    pub is_file: bool,
    /// It is a folder, after which there is a slash and what is in it is suggested.
    pub opens: bool,
    /// The live template to expand instead.
    pub template: Option<TemplateItem>,
    /// The postfix template to expand instead (`PostfixTemplateLookupElement`).
    pub postfix: Option<Rc<Form>>,
    /// The command to run instead (`CommandCompletionLookupElement`).
    pub command: Option<Rc<Entry>>,
    /// Finds the rest of what is known of it.
    pub details: Rc<dyn Fn(&mut App) -> Option<gpui::Task<CompletionDetails>>>,
}

impl CompletionItem {
    /// One that shows and inserts `text`, at the place asked about.
    pub fn new(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self {
            text: text.clone(),
            tail: "".into(),
            type_text: "".into(),
            icon: None,
            bold: false,
            strikeout: false,
            match_text: text.clone(),
            also: None,
            sort_text: None,
            before: Some(0),
            after: (0, 0),
            insert: text,
            is_snippet: false,
            is_callable: false,
            is_word: false,
            any_case: false,
            rank: u8::MAX,
            replaces: None,
            is_file: false,
            opens: false,
            template: None,
            postfix: None,
            command: None,
            details: Rc::new(|_| None),
        }
    }

    /// One that does something else than to put its text there (`LiveTemplateLookupElement` and commands).
    fn is_template(&self) -> bool {
        self.template.is_some() || self.postfix.is_some() || self.command.is_some()
    }

    /// Its group: one that has none of its own is among the others (`GroupedCompletionContributor`).
    fn group(&self, groups: Groups) -> u8 {
        match (&self.command, &self.postfix) {
            (Some(_), _) if groups.commands => 2,
            (_, Some(_)) => {
                if groups.postfixes {
                    3
                } else {
                    1
                }
            }
            _ => 0,
        }
    }

    pub(super) fn is_grouped(&self, groups: Groups) -> bool {
        self.group(groups) > 1
    }

    /// `isPrefixItem`: whether it is what is typed, but for the case, and as it is.
    pub(super) fn is_typed(&self, typed: &str) -> (bool, bool) {
        let of_command = self.command.as_ref().map(|command| command.texts());
        let texts = of_command.iter().flatten().map(String::as_str).chain([self.match_text.as_ref()]);
        let typed_in_any_case = typed.to_lowercase();
        let whole = texts.filter(|text| text.to_lowercase() == typed_in_any_case).map(|text| text == typed);
        whole.fold((false, false), |(_, exact), is_exact| (true, exact || is_exact))
    }
}

/// Which kinds of items are apart from the others, at the end.
#[derive(Clone, Copy, Default)]
pub(super) struct Groups {
    commands: bool,
    postfixes: bool,
}

impl Groups {
    pub fn get(cx: &App) -> Self {
        Self { commands: CompletionSettings::get(cx).commands_as_group, postfixes: PostfixSettings::get(cx).as_group }
    }
}

/// What is asked for when an item is selected.
#[derive(Clone, Default)]
pub struct CompletionDetails {
    pub documentation: Option<Documentation>,
    /// Edits elsewhere that come with it, in order.
    pub edits: Vec<(Range<usize>, String)>,
    /// To run once it is inserted.
    pub run: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
}

#[derive(Clone, Default)]
pub struct CompletionList {
    pub items: Vec<CompletionItem>,
    /// Typing on needs a new list.
    pub is_incomplete: bool,
}

/// Suggests what to type.
pub trait CompletionProvider {
    /// Suggestions at an offset, if there is anyone to ask. `typed` tells that typing asks.
    fn suggest(&self, offset: usize, typed: bool, cx: &mut App) -> Option<gpui::Task<CompletionList>>;
    /// Whether typing a character that is not part of an identifier asks too.
    fn suggests_after(&self, character: char, cx: &App) -> bool;
}

/// What to choose from in a text field that is only for that: nothing else is suggested there.
pub struct FieldValues {
    /// What there is to choose from now.
    pub values: Rc<dyn Fn(&App) -> Vec<FieldValue>>,
    /// What is typed of a value, at the end of the text before the caret (`TextCompletionProvider.getPrefix`).
    pub typed: fn(&str) -> &str,
    pub kind: ValuesKind,
}

/// One of them (`TextCompletionValueDescriptor`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldValue {
    pub text: SharedString,
    pub icon: Option<SharedString>,
    /// What is told of it at the right (`getTypeText`).
    pub note: SharedString,
}

impl From<SharedString> for FieldValue {
    fn from(text: SharedString) -> Self {
        Self { text, icon: None, note: SharedString::default() }
    }
}

pub enum ValuesKind {
    /// Any number of values in a text (`TextFieldWithCompletion` with a `TextCompletionProviderBase`), or one without separators.
    Several {
        /// What parts one from the next.
        separators: &'static [char],
        /// `getAdvertisement`: `TextCompletionProviderBase`'s is an empty one, which takes its turn with the others.
        tip: SharedString,
        /// They stay in the order given, whatever was chosen before and however they match, which is anywhere as they are typed.
        /// Without it they are matched and ordered as code is, in any case (`TextCompletionProviderBase.applyPrefixMatcher`).
        keeps_order: bool,
        /// They are suggested while typing even if the settings say that nothing is (`AutoPopupController.ALWAYS_AUTO_POPUP`).
        always_suggested: bool,
    },
    /// The value of a combo box (`ComboBoxWithAutoCompletion`), suggested after every change of the text.
    One {
        /// Called before the list shows.
        on_request: Rc<dyn Fn(&mut App)>,
    },
    /// The items of a combo box (`ComboEditorCompletionContributor`), only when they are asked for: they are matched and
    /// ordered as code is, and the one chosen takes the place of the whole text.
    Items,
}

impl FieldValues {
    /// Whether a character goes on with the value typed (`TextCompletionProviderBase.acceptChar`), if this decides that.
    fn has(&self, character: char) -> Option<bool> {
        match self.kind {
            ValuesKind::Several { separators, .. } => Some(!separators.contains(&character)),
            ValuesKind::One { .. } | ValuesKind::Items => None,
        }
    }

    fn is_items(&self) -> bool {
        matches!(self.kind, ValuesKind::Items)
    }

    fn is_one(&self) -> bool {
        matches!(self.kind, ValuesKind::One { .. })
    }

    fn keeps_order(&self) -> bool {
        matches!(self.kind, ValuesKind::Several { keeps_order: true, .. })
    }

    fn always_suggested(&self) -> bool {
        matches!(self.kind, ValuesKind::Several { always_suggested: true, .. })
    }

    /// Whether they are matched by what is typed as it is (`PlainPrefixMatcher`), not as code is (`CamelHumpMatcher`).
    fn is_plain(&self) -> bool {
        self.is_one() || self.keeps_order()
    }
}

/// The language of text without one.
pub(crate) const PLAIN_TEXT: &str = "text";

#[derive(Default)]
pub(super) struct Completion {
    /// The last item chosen, while its text can still take that back.
    choice: Option<Choice>,
    /// Where nothing was found, and how often that was asked for.
    unanswered: Option<(usize, usize)>,
    provider: Option<Rc<dyn CompletionProvider>>,
    values: Option<Rc<FieldValues>>,
    /// The text of a combo box has changed, for which values are to be suggested.
    wants_values: bool,
    session: Option<Session>,
    /// The session changes the text or the caret itself (`performGuardedChange`).
    guarded: bool,
}

/// `CompletionProgressIndicator` with its `LookupImpl`.
pub(super) struct Session {
    /// The user asked for it, not typing.
    pub explicit: bool,
    /// `CompletionType.SMART`.
    is_smart: bool,
    /// How often it was asked for in a row (`getInvocationCount`); not at all by typing.
    presses: usize,
    /// The path that it is about.
    path: Option<PathPlace>,
    /// `LookupFocusDegree.FOCUSED`, else `SEMI_FOCUSED`.
    focused: bool,
    touched: bool,
    /// What to choose from is said by a template (`TemplateExpressionLookupElement`).
    is_choice: bool,
    /// Only live templates are listed (`ListTemplatesHandler`).
    lists_templates: bool,
    /// The documentation of what is selected shows: by itself, or asked for.
    documents: bool,
    caret: usize,
    asked_at: usize,
    /// Where the caret was then, or before what was taken back since.
    opened_at: usize,
    /// Whether the hint about commands had its turn.
    pub hinted: bool,
    /// What is typed for commands.
    pub invocation: Option<Invocation>,
    pub offered: Offered,
    pub list: CompletionList,
    arranged: Arranged,
    lookup: Option<Lookup>,
    /// When the list showed first.
    opened: Option<std::time::Instant>,
    details: HashMap<usize, (CompletionDetails, usize)>,
    /// The item whose documentation shows or will.
    documented: Option<usize>,
    _documentation: Option<gpui::Task<()>>,
    request: Option<gpui::Task<()>>,
    /// The list shows without suggestions until there are some.
    shows_empty: bool,
    _longest_wait: Option<gpui::Task<()>>,
    scroll: Point<Pixels>,
    _closing: Vec<gpui::Subscription>,
}

impl Session {
    pub fn selected_item(&self) -> Option<&CompletionItem> {
        self.list.items.get(self.arranged.current()?)
    }

    /// Whether a command that a server may know is being named.
    fn waits_for_name(&self) -> bool {
        self.offered.is_waiting()
            && self.invocation.as_ref().is_some_and(|invocation| invocation.dots > 0 && !invocation.typed().is_empty())
    }

    /// Where the list is on the screen.
    pub fn list_bounds(&self) -> Option<gpui::Bounds<Pixels>> {
        self.lookup.as_ref().map(Lookup::bounds)
    }
}

/// The items to show, as indexes of the list, and the selected one's place.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Arranged {
    pub items: Vec<usize>,
    selected: usize,
}

impl Arranged {
    fn current(&self) -> Option<usize> {
        self.items.get(self.selected).copied()
    }
}

pub(super) enum Handled {
    Yes,
    No,
    /// The action does its work, then the list follows.
    Follow,
}

pub(crate) fn is_identifier_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// `CompletionProgressIndicator.addDefaultAdvertisements`, after the keys that choose. `is_inside` a word there is more of
/// it after the caret.
pub(crate) fn completion_tips(
    is_inside: bool,
    explicit: bool,
    one_line: bool,
    settings: &CompletionSettings,
    cx: &mut App,
) -> Rc<Vec<SharedString>> {
    let mut tips = Vec::new();
    let shortcut = |id: &str, cx: &App| ActionShortcuts::text(id, cx).filter(|text| !text.is_empty());
    if is_inside
        && FeatureUsage::should_show(feature_usage::COMPLETION_REPLACE, cx)
        && let Some(replace) = shortcut("EditorChooseLookupItemReplace", cx)
    {
        tips.push(format!("Use {replace} to overwrite the current identifier with the chosen variant").into());
    }
    if explicit {
        return tips.into();
    }
    if !settings.select_by_characters
        && FeatureUsage::is_advertised(feature_usage::COMPLETION_CONTROL_DOT, cx)
        && let Some(dot) = shortcut("EditorChooseLookupItemDot", cx)
    {
        tips.push(format!("Press {dot} to choose the selected (or first) suggestion and insert a dot afterwards").into());
    }
    if !one_line
        && FeatureUsage::is_advertised(feature_usage::COMPLETION_CONTROL_ARROWS, cx)
        && let Some((down, up)) = shortcut("EditorLookupDown", cx).zip(shortcut("EditorLookupUp", cx))
    {
        tips.push(format!("{down} and {up} will move caret down and up in the editor").into());
    }
    tips.into()
}

/// `CamelHumpMatcher`.
pub(crate) struct PrefixMatcher {
    pub prefix: String,
    matcher: MinusculeMatcher,
    any_case: MinusculeMatcher,
}

impl PrefixMatcher {
    pub fn new(prefix: String, case: MatchingMode) -> Self {
        // `applyMiddleMatching`.
        let pattern = if prefix.is_empty() { String::new() } else { format!("*{}", prefix.replace('.', ". ").trim()) };
        let matcher = MatcherBuilder::new(&pattern).with_matching_mode(case).build();
        Self { prefix, matcher, any_case: MatcherBuilder::new(&pattern).build() }
    }

    /// What of a text matches in any case.
    pub fn fragments(&self, text: &str) -> Option<Vec<Range<usize>>> {
        self.any_case.matching_fragments(text)
    }

    fn matches(&self, name: &str) -> bool {
        if name.starts_with('_') {
            let first = |text: &str| text.chars().find(|character| *character != '_');
            let differs = |a: char, b: char| a.is_lowercase() != b.is_lowercase() || a.is_uppercase() != b.is_uppercase();
            if first(name).zip(first(&self.prefix)).is_some_and(|(a, b)| differs(a, b)) {
                return false;
            }
        }
        self.matcher.matches(name)
    }

    /// `isStartMatch` of a text.
    pub fn starts(&self, name: &str) -> bool {
        self.matcher.matching_fragments(name).is_some_and(|fragments| fragments.first().is_none_or(|first| first.start == 0))
    }

    fn is_start_match(&self, name: &str) -> bool {
        let underscores = name.chars().take_while(|character| *character == '_').count();
        self.any_case.matching_fragments(name).is_some_and(|fragments| fragments.first().is_none_or(|first| underscores >= first.start))
    }

    fn degree(&self, name: &str) -> i32 {
        let underscores = name.chars().take_while(|character| *character == '_').count();
        if underscores > 0
            && let Some(first) = self.any_case.matching_fragments(name).as_deref().and_then(<[_]>::first)
            && (1..=underscores).contains(&first.start)
        {
            let rest: String = name.chars().skip(first.start).collect();
            return self.any_case.matching_degree_with_start_case(&rest, true) - 1;
        }
        self.matcher.matching_degree_with_start_case(name, true)
    }
}

/// How to arrange items.
struct How<'a> {
    /// What was chosen before.
    choices: &'a Choices,
    touched: bool,
    /// The selection is made anew unless the user made it.
    again: bool,
    /// Without it words show only once a part of one is typed.
    explicit: bool,
    /// Only commands are wanted, and what is in a group with them.
    only_commands: bool,
    groups: Groups,
    settings: &'a CompletionSettings,
}

/// `doArrangeItems`: the items that match, in order. `typed` tells the text typed for an item, and `before` is what was shown.
fn arrange(items: &[CompletionItem], typed: impl Fn(&CompletionItem) -> Option<String>, before: &Arranged, how: &How) -> Arranged {
    let How { choices, touched, again, explicit, only_commands, groups, settings } = *how;
    let of_commands = |item: &CompletionItem| item.command.is_some() || item.postfix.is_some() && groups.postfixes;
    let mut command_matcher: Option<Option<PrefixMatcher>> = None;
    let mut matchers: HashMap<(Option<usize>, bool), Option<PrefixMatcher>> = HashMap::new();
    // How well each matches: `middleMatching`, the server's order and `prefix`.
    struct Match {
        index: usize,
        /// `isPrefixItem`: it is what is typed, as it is or but for the case.
        exact: bool,
        whole: bool,
        start_match: bool,
        degree: i32,
        name: SharedString,
    }
    let mut found = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if only_commands && !of_commands(item) {
            continue;
        }
        let case = if item.any_case { MatchingMode::IgnoreCase } else { settings.case };
        let new_matcher = || typed(item).map(|typed| PrefixMatcher::new(typed, case));
        let matcher = match &item.command {
            Some(_) => command_matcher.get_or_insert_with(new_matcher),
            None => matchers.entry((item.before, item.any_case)).or_insert_with(new_matcher),
        };
        let Some(matcher) = matcher else { continue };
        if item.is_word && !explicit && matcher.prefix.is_empty() {
            continue;
        }
        let name = item.match_text.as_ref();
        // `PostfixTemplatePrefixMatcher`.
        let matches = match (&item.command, &item.postfix) {
            (Some(command), _) => command.matches(matcher),
            (_, Some(_)) => name.starts_with(&matcher.prefix),
            _ => matcher.matches(name) || item.also.as_ref().is_some_and(|also| matcher.matches(also)),
        };
        if !matches {
            continue;
        }
        // A template's text has its dot, which after two isn't a part of what is typed.
        let (whole, exact) = if only_commands && item.postfix.is_some() { (false, false) } else { item.is_typed(&matcher.prefix) };
        found.push(Match {
            index,
            exact,
            whole,
            start_match: matcher.is_start_match(name) || item.also.as_ref().is_some_and(|also| matcher.is_start_match(also)),
            degree: item.also.iter().map(|also| matcher.degree(also)).fold(matcher.degree(name), i32::max),
            name: item.text.clone(),
        });
    }
    let presentation =
        |a: &Match, b: &Match| b.start_match.cmp(&a.start_match).then_with(|| jolt_ui::strings::natural_compare(&a.name, &b.name));
    // A word of the text can go on from what is typed in two ways: from the longer one.
    let mut longest: HashMap<SharedString, usize> = HashMap::new();
    let of_text = |index: usize| items[index].before.filter(|_| items[index].is_word);
    for found in &found {
        if let Some(before) = of_text(found.index) {
            let longest = longest.entry(found.name.clone()).or_default();
            *longest = before.max(*longest);
        }
    }
    found.retain(|found| of_text(found.index).is_none_or(|before| longest[&found.name] == before));
    found.sort_by(presentation);
    let names: Vec<usize> = found.iter().map(|found| found.index).collect();
    let sort_text = |found: &Match| items[found.index].sort_text.clone();
    // An item without a place in the server's order goes last (`null` weights).
    found.sort_by(|a, b| {
        // `LiveTemplateWeigher`.
        let is_template = |found: &Match| items[found.index].template.is_some();
        let is_postfix = |found: &Match| items[found.index].postfix.is_some();
        let group = |found: &Match| items[found.index].group(groups);
        // `CommandCompletionProvider.createSorter`: others have none.
        let priority = |found: &Match| items[found.index].command.as_ref().map_or(0, |command| command.priority());
        let is_command = |found: &Match| items[found.index].command.is_some();
        if is_postfix(a) && is_postfix(b) {
            return a.name.cmp(&b.name);
        }
        let of_commands = group(a).cmp(&group(b)).then(priority(b).cmp(&priority(a)));
        if is_command(a) && is_command(b) {
            return of_commands.then_with(|| jolt_ui::strings::natural_compare(&a.name, &b.name));
        }
        of_commands
            .then(is_template(a).cmp(&is_template(b)))
            .then(b.start_match.cmp(&a.start_match))
            .then_with(|| match (sort_text(a), sort_text(b)) {
                (Some(a), Some(b)) => a.cmp(&b),
                (a, b) => a.is_none().cmp(&b.is_none()),
            })
            .then_with(|| b.degree.cmp(&a.degree))
            // `StatisticsWeigher`.
            .then_with(|| choices.weight(&items[b.index].match_text).cmp(&choices.weight(&items[a.index].match_text)))
            .then_with(|| items[a.index].rank.cmp(&items[b.index].rank))
    });
    let by_relevance: Vec<usize> = found.iter().map(|found| found.index).collect();
    let mut model: Vec<usize> = Vec::new();
    let mut seen = vec![false; items.len()];
    let matching: Vec<bool> = {
        let mut matching = vec![false; items.len()];
        by_relevance.iter().for_each(|index| matching[*index] = true);
        matching
    };
    let mut add = |model: &mut Vec<usize>, index: usize| {
        if matching.get(index) == Some(&true) && !std::mem::replace(&mut seen[index], true) {
            model.push(index);
        }
    };
    found.iter().filter(|found| found.exact).for_each(|found| add(&mut model, found.index));
    found.iter().filter(|found| found.whole).for_each(|found| add(&mut model, found.index));
    for index in &by_relevance {
        if model.len() >= MAX_PREFERRED_COUNT {
            break;
        }
        add(&mut model, *index);
    }
    let current = before.current();
    // One of a group stays in that.
    if let Some(current) =
        current.filter(|current| !touched && items.get(*current).is_some_and(|item| item.postfix.is_none() && item.command.is_none()))
    {
        add(&mut model, current);
    }
    by_relevance.iter().for_each(|index| add(&mut model, *index));
    let shown = if settings.sort_by_name { names } else { model };
    // `getItemToSelect`.
    let place = |index: usize| shown.iter().position(|shown| *shown == index);
    let kept = current.filter(|_| touched || !again).and_then(place);
    let best = found.iter().find(|found| found.exact).or(found.first()).map(|found| found.index);
    let selected = kept.or_else(|| best.and_then(place)).unwrap_or(0);
    Arranged { items: shown, selected }
}

/// `LookupArranger.DefaultArranger` with a `PlainPrefixMatcher`: what has the typed text in it, in the given order but for
/// what starts with it.
fn arrange_choices(items: &[CompletionItem], typed: &str, before: &Arranged, touched: bool) -> Arranged {
    let typed = typed.to_lowercase();
    let mut found: Vec<(usize, String)> = items.iter().map(|item| item.text.to_lowercase()).enumerate().collect();
    found.retain(|(_, text)| text.contains(&typed));
    found.sort_by_key(|(index, text)| (items[*index].text.as_ref() != typed && *text != typed, !text.starts_with(&typed)));
    let items: Vec<usize> = found.into_iter().map(|(index, _)| index).collect();
    let current = before.current().filter(|_| touched);
    let selected = current.and_then(|current| items.iter().position(|index| *index == current)).unwrap_or(0);
    Arranged { items, selected }
}

/// `TemplatesArranger`: those whose key starts as what is typed, then those that have it in the key or the description.
fn arrange_templates(
    items: &[CompletionItem],
    typed: impl Fn(&CompletionItem) -> Option<String>,
    before: &Arranged,
    touched: bool,
) -> Arranged {
    let mut found: Vec<(usize, bool)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let typed = typed(item).unwrap_or_default();
        if item.template.as_ref().is_some_and(|template| template.matches(&typed)) {
            found.push((index, !item.text.starts_with(&typed)));
        }
    }
    found.sort_by_key(|(_, is_other)| *is_other);
    let items: Vec<usize> = found.into_iter().map(|(index, _)| index).collect();
    let current = before.current().filter(|_| touched);
    let selected = current.and_then(|current| items.iter().position(|index| *index == current)).unwrap_or(0);
    Arranged { items, selected }
}

/// What a typed character does while the list shows (`CharFilter.Result`).
#[derive(Debug, PartialEq, Eq)]
enum Typed {
    AddToPrefix,
    SelectAndFinish,
    Hide,
}

impl Editor {
    /// Has only these values suggested.
    pub fn set_completion_values(&mut self, values: Option<Rc<FieldValues>>) {
        self.completion.values = values;
    }

    pub(super) fn completes_values(&self) -> bool {
        self.completion.values.is_some()
    }

    /// Whether a character goes on with the value typed, in a field of values that says so itself.
    fn value_has(&self, character: char) -> Option<bool> {
        self.completion.values.as_ref().and_then(|values| values.has(character))
    }

    fn completes_one_value(&self) -> bool {
        self.completion.values.as_ref().is_some_and(|values| values.is_one())
    }

    /// The document listener of `ComboBoxWithAutoCompletion`: its values are suggested after a change by the user, unless that
    /// empties the text or puts a value into an empty one (`isValueReplaced`).
    pub(super) fn value_changed(&mut self, change: &crate::DocumentChange, cx: &mut Context<Self>) {
        if self.programmatic || !self.completes_one_value() || self.completion.session.is_some() {
            return;
        }
        let length = self.document.len_chars();
        let was_empty = change.range.is_empty() && length == change.inserted;
        let is_value = was_empty
            && self.completion.values.as_ref().is_some_and(|values| {
                let text = self.text();
                (values.values)(cx).iter().any(|value| *value.text == *text)
            });
        if length > 0 && !is_value {
            self.request_values(cx);
        }
    }

    /// `ComboBoxWithAutoCompletion.showCompletion`, once the change is done.
    fn request_values(&mut self, cx: &mut Context<Self>) {
        self.completion.wants_values = true;
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(id) = this.upgrade().map(|this| this.entity_id()) else { return };
            cx.with_window(id, |window, cx| {
                this.update(cx, |this, cx| {
                    let values = this.completion.values.clone().filter(|_| std::mem::take(&mut this.completion.wants_values));
                    let Some(ValuesKind::One { on_request }) = values.as_ref().map(|values| &values.kind) else { return };
                    let on_request = on_request.clone();
                    cx.defer(move |cx| on_request(cx));
                    if this.completion.session.is_none() && CompletionSettings::get(cx).auto_popup {
                        this.complete(false, window, cx);
                    }
                })
                .ok();
            });
        });
    }

    /// Closes the list of suggestions, if there is one.
    pub fn hide_suggestions(&mut self, cx: &mut Context<Self>) {
        self.close_completion(cx);
    }

    pub fn set_completion_provider(&mut self, provider: Option<Rc<dyn CompletionProvider>>) {
        self.completion.provider = provider;
    }

    /// Whether the list of suggestions shows, and the texts in it with the selected one's place.
    pub fn completion_state(&self) -> Option<(Vec<(SharedString, bool)>, usize)> {
        let session = self.completion.session.as_ref().filter(|session| session.lookup.is_some())?;
        let shown = session.arranged.items.iter().map(|index| {
            let item = &session.list.items[*index];
            let is_grouped = item.command.is_some() || item.postfix.is_some();
            (if item.command.is_some() { format!("{}{}", item.text, item.type_text).into() } else { item.text.clone() }, is_grouped)
        });
        Some((shown.collect(), session.arranged.selected))
    }

    /// What the choices are counted for (`DefaultCompletionStatistician`).
    fn completion_language(&self) -> &'static str {
        self.document.syntax().map_or(PLAIN_TEXT, |syntax| syntax.language().name)
    }

    /// `StatisticsUpdate.DocumentChangeListener`: a change in the text of the last choice takes it back.
    pub(super) fn choice_changed(&mut self, change: &crate::DocumentChange, cx: &mut Context<Self>) {
        self.completion.unanswered = None;
        let Some(choice) = &mut self.completion.choice else { return };
        let is_inside = choice.range.start < change.range.start && change.range.start < choice.range.end;
        match crate::apply_change(choice.range.clone(), change).filter(|_| !is_inside) {
            Some(range) => choice.range = range,
            None => {
                CompletionStatistics::taken_back(choice, cx);
                self.completion.choice = None;
            }
        }
    }

    pub(super) fn identifier_start(&self, offset: usize) -> usize {
        let position = self.position_of(offset);
        let line: Vec<char> = self.document.line_slice(position.line, 0, position.column).chars().collect();
        offset - line.iter().rev().take_while(|character| is_identifier_part(**character)).count()
    }

    fn identifier_end(&self, offset: usize) -> usize {
        let position = self.position_of(offset);
        let end = self.document.line_len(position.line);
        let line = self.document.line_slice(position.line, position.column, end);
        offset + line.chars().take_while(|character| is_identifier_part(*character)).count()
    }

    /// `CodeCompletionHandlerBase.invokeCompletion`.
    pub(super) fn complete(&mut self, explicit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.complete_for(explicit, false, window, cx);
    }

    /// The same, for Type-Matching Completion with `is_smart`: servers have nothing else to say then, but what Jolt adds to it
    /// is left out, as those add it to `CompletionType.BASIC` only.
    fn complete_for(&mut self, explicit: bool, is_smart: bool, window: &mut Window, cx: &mut Context<Self>) {
        let presses = if explicit { self.count_presses(is_smart) } else { 0 };
        self.close_completion(cx);
        if explicit {
            CompletionStatistics::settle(cx);
            if !self.viewer && !self.is_write_protected() {
                self.fill_virtual_space(false, cx);
            }
        }
        // A template's editor has no project, which completion needs.
        if self.viewer || self.is_composing() || self.document.is_template() {
            return;
        }
        let caret = self.caret_offset();
        let Some(request) = self.ask_for_completion(explicit, is_smart, window, cx) else {
            if explicit {
                self.information_hint(NO_SUGGESTIONS, cx);
            }
            return;
        };
        let settings = CompletionSettings::get(cx);
        self.open_session(caret, explicit || settings.select_by_characters, window, cx);
        if let Some(session) = &mut self.completion.session {
            (session.explicit, session.request, session.documents) = (explicit, Some(request), settings.documentation);
            (session.is_smart, session.presses) = (is_smart, presses);
            session._longest_wait = explicit.then(|| {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(LONGEST_WAIT).await;
                    this.update_in(cx, |this, window, cx| {
                        let session = this.completion.session.as_mut();
                        if let Some(session) = session.filter(|session| session.lookup.is_none() && session.request.is_some()) {
                            session.shows_empty = true;
                            this.show_completion(true, window, cx);
                        }
                    })
                    .ok();
                })
            });
        }
    }

    /// The list of what else a template's place can say (`runLookup`), over which it is selected.
    pub(super) fn offer_choices(&mut self, place: Range<usize>, choices: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_chars() != (place.start, place.end) {
            return;
        }
        self.close_completion(cx);
        self.open_session(place.start, true, window, cx);
        if let Some(session) = &mut self.completion.session {
            session.is_choice = true;
            session.list.items = choices.into_iter().map(CompletionItem::new).collect();
        }
        self.show_completion(true, window, cx);
    }

    /// Shows live templates to choose from (`showTemplatesLookup`).
    pub(super) fn offer_templates(&mut self, items: Vec<CompletionItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_completion(cx);
        self.open_session(self.caret_offset(), true, window, cx);
        if let Some(session) = &mut self.completion.session {
            (session.lists_templates, session.explicit, session.list.items) = (true, true, items);
        }
        self.show_completion(true, window, cx);
    }

    fn open_session(&mut self, caret: usize, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_hover(cx);
        let this = cx.weak_entity();
        let owner = window.window_handle();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let taken = window.window_handle() == owner
                && this.update(cx, |this, cx| this.completion_key(&event.keystroke, window, cx)).unwrap_or(false);
            if taken {
                cx.stop_propagation();
            }
        });
        let has_focus = |this: &Self, cx: &mut App| {
            let lookup = this.completion.session.as_ref().and_then(|session| session.lookup.as_ref());
            lookup.is_some_and(|lookup| lookup.documentation_has_focus(cx))
        };
        let activation = jolt_ui::popup_window::close_unless_focused(window, cx, has_focus, Self::close_completion);
        let origin = window.bounds().origin;
        let moved = cx.observe_window_bounds(window, move |this, window, cx| {
            if window.bounds().origin != origin {
                this.close_completion(cx);
            }
        });
        // The window losing the focus isn't one here.
        let blur = cx.on_blur(&self.focus_handle.clone(), window, |this, window, cx| {
            if window.is_window_active() {
                this.close_completion(cx);
            }
        });
        let invocation = self.command_invocation(cx);
        let release = cx.on_release(|this, cx| {
            if let Some(lookup) = this.completion.session.take().and_then(|session| session.lookup) {
                lookup.close(cx);
            }
        });
        self.completion.session = Some(Session {
            explicit: false,
            is_smart: false,
            presses: 0,
            path: None,
            focused,
            touched: false,
            is_choice: false,
            lists_templates: false,
            documents: false,
            caret,
            asked_at: caret,
            opened_at: caret,
            hinted: false,
            invocation,
            offered: Offered::default(),
            list: CompletionList::default(),
            arranged: Arranged::default(),
            lookup: None,
            opened: None,
            details: HashMap::new(),
            documented: None,
            _documentation: None,
            request: None,
            shows_empty: false,
            _longest_wait: None,
            scroll: self.scroll,
            _closing: vec![keys, activation, moved, blur, release],
        });
    }

    /// Asks for suggestions at the caret, if there is anyone to ask.
    fn ask_for_completion(&self, explicit: bool, is_smart: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Task<()>> {
        let caret = self.caret_offset();
        if let Some(values) = self.completion.values.clone() {
            // `TextCompletionContributor.fillCompletionVariants`, before all others.
            let typed = (values.typed)(&self.document.text(0, caret)).chars().count();
            // `CompletionPhase.shouldSkipAutoPopup`: there is nothing before the caret.
            if !explicit && (self.document.len_chars() == 0 || values.is_items()) {
                return None;
            }
            let rest = if values.is_items() { self.document.len_chars() - caret } else { 0 };
            let items = (values.values)(cx);
            let items = items.into_iter().enumerate().map(|(index, value)| CompletionItem {
                before: Some(typed),
                after: (rest, rest),
                any_case: !values.is_plain() && !values.is_items(),
                rank: if values.is_items() { u8::try_from(index).unwrap_or(u8::MAX) } else { 0 },
                icon: value.icon,
                type_text: value.note,
                ..CompletionItem::new(value.text)
            });
            let found = CompletionList { items: items.collect(), is_incomplete: false };
            return Some(cx.spawn_in(window, async move |this, cx| {
                this.update_in(cx, |_, window, cx| {
                    cx.defer_in(window, move |this, window, cx| this.completion_found(caret, found, window, cx));
                })
                .ok();
            }));
        }
        if self.completion.provider.is_none() && (self.one_line || is_smart) {
            return None;
        }
        let provider = self.completion.provider.clone();
        Some(cx.spawn_in(window, async move |this, cx| {
            // What is asked hears of the text's last change first.
            let asked = this.update_in(cx, |this, window, cx| {
                if is_smart {
                    let asked = provider.and_then(|provider| provider.suggest(caret, false, cx));
                    return (asked, None, Vec::new(), (Vec::new(), false), (None, false), false);
                }
                this.offer_commands(window, cx);
                // With two dots there is nothing else to wait for.
                let is_filtered = this.completion.session.as_ref().is_some_and(|session| this.wants_only_commands(session));
                let asked = provider.filter(|_| !is_filtered).and_then(|provider| provider.suggest(caret, !explicit, cx));
                let path = if is_filtered { None } else { this.path_to_suggest(explicit) };
                let is_path = path.as_ref().is_some_and(|path| path.kind != PathKind::Text);
                let wanted = if is_filtered || is_path { Words::None } else { this.words_to_suggest(asked.is_some(), explicit) };
                let text = this.document.rope().clone();
                let templates = if is_filtered || is_path { Vec::new() } else { this.suggested_templates(caret, explicit, cx) };
                let postfixes = this.suggested_postfixes(caret, cx);
                let has_others = asked.is_some() && this.has_server_postfixes();
                // There are words to add once a part of one is typed.
                let is_incomplete = !explicit && wanted == Words::Typed && this.identifier_start(caret) == caret;
                let words = (wanted != Words::None).then(|| cx.background_spawn(async move { suggestions(&text, caret, wanted) }));
                let presses = this.completion.session.as_ref().map_or(0, |session| session.presses);
                let files = path.as_ref().and_then(|path| this.suggested_files(path, presses, cx));
                if let Some(session) = &mut this.completion.session {
                    session.path = path;
                }
                (asked, words, templates, (postfixes, has_others), (files, is_path), is_incomplete)
            });
            let (asked, words, templates, (postfixes, has_others), (files, is_path), is_incomplete) = asked.unwrap_or_default();
            let mut found = match asked {
                Some(asked) => asked.await,
                None => CompletionList::default(),
            };
            // The server's own instead, unless it knows nothing here (yet).
            let postfixes = if has_others && !found.items.is_empty() { Vec::new() } else { postfixes };
            // Where the text can only be a path a server has nothing to add to the files. In a string it knows what that is for.
            if let Some(files) = files.filter(|files| is_path || found.items.is_empty() || files.is_extended) {
                found.items.retain(|item| !item.is_file && !files.is_all);
                found.is_incomplete |= files.is_incomplete;
                found.items.extend(files.items().await);
            }
            if let Some(words) = words {
                found.items.extend(words.await.into_iter().map(super::word_completion::item));
            }
            found.items.extend(templates);
            found.items.extend(postfixes);
            found.is_incomplete |= is_incomplete;
            // The session owns this task: what replaces it starts once it is done.
            this.update_in(cx, |_, window, cx| {
                cx.defer_in(window, move |this, window, cx| this.completion_found(caret, found, window, cx));
            })
            .ok();
        }))
    }

    /// Asks again for the session; whether there was anyone to ask.
    fn ask_again(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let kind = self.completion.session.as_ref().map(|session| (session.explicit, session.is_smart));
        let Some((explicit, is_smart)) = kind else { return false };
        let request = self.ask_for_completion(explicit, is_smart, window, cx);
        let asked = request.is_some();
        if let Some(session) = self.completion.session.as_mut().filter(|_| asked) {
            session.request = request;
        }
        asked
    }

    pub(super) fn completion_session(&mut self) -> Option<&mut Session> {
        self.completion.session.as_mut()
    }

    pub(super) fn shown_completion(&self) -> Option<&Session> {
        self.completion.session.as_ref()
    }

    fn completion_found(&mut self, asked_at: usize, mut found: CompletionList, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.completion.session else { return };
        session.request = None;
        found.items.extend(session.offered.items(cx));
        self.put_suggestions(asked_at, found, window, cx);
    }

    /// There are other commands.
    pub(super) fn commands_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // With the suggestions, if those are still to come.
        let Some(session) = self.completion.session.as_ref().filter(|session| session.request.is_none()) else { return };
        let others = session.list.items.iter().filter(|item| item.command.is_none()).cloned();
        let items = others.chain(session.offered.items(cx)).collect();
        let (asked_at, is_incomplete) = (session.asked_at, session.list.is_incomplete);
        self.put_suggestions(asked_at, CompletionList { items, is_incomplete }, window, cx);
    }

    fn put_suggestions(&mut self, asked_at: usize, found: CompletionList, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.completion.session else { return };
        // What was shown, by its texts, as the items are new ones.
        let place = |index: usize| {
            let old = session.list.items.get(index)?;
            found.items.iter().position(|new| new.text == old.text && new.tail == old.tail && new.type_text == old.type_text)
        };
        let selected = session.arranged.current().and_then(place);
        let arranged = Arranged { items: selected.into_iter().collect(), selected: 0 };
        session.touched &= selected.is_some();
        let old = std::mem::take(&mut session.details);
        session.details = old.into_iter().filter_map(|(index, details)| Some((place(index)?, details))).collect();
        session.documented = session.documented.and_then(place);
        session.arranged = arranged;
        session.asked_at = asked_at;
        session.list = found;
        self.show_completion(true, window, cx);
    }

    /// The typed text that `item` replaces, up to the caret.
    pub(super) fn typed_for(&self, session: &Session, item: &CompletionItem) -> Option<Range<usize>> {
        // A postfix template's key can come after both dots, too.
        if item.command.is_some() || item.postfix.is_some() && session.invocation.as_ref().is_some_and(|invocation| invocation.dots == 2) {
            return self.typed_for_command(session);
        }
        let start = match item.before {
            Some(before) => session.asked_at.checked_sub(before)?,
            None => self.identifier_start(session.asked_at.min(session.caret)),
        };
        (start <= session.caret).then_some(start..session.caret)
    }

    /// Arranges the items and shows them, or ends the session if there are none (`updateLookup`,
    /// `hideAutopopupIfMeaningless`). `again` tells that what is typed has changed.
    fn show_completion(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.completion.session else { return };
        let typed = |item: &CompletionItem| {
            let range = self.typed_for(session, item)?;
            Some(self.document.text(range.start, range.end))
        };
        let settings = CompletionSettings::get(cx);
        let arranged = if session.is_choice {
            let typed = session.list.items.first().and_then(typed).unwrap_or_default();
            arrange_choices(&session.list.items, &typed, &session.arranged, session.touched)
        } else if session.lists_templates {
            arrange_templates(&session.list.items, typed, &session.arranged, session.touched)
        } else if let Some(values) = self.completion.values.as_ref().filter(|values| values.is_plain()) {
            let texts: Vec<SharedString> = session.list.items.iter().map(|item| item.text.clone()).collect();
            let choices = CompletionStatistics::of(PLAIN_TEXT, cx);
            // `String.compareTo`.
            let compare = |a: &str, b: &str| a.encode_utf16().cmp(b.encode_utf16());
            let order = if values.keeps_order() { Order::Given } else { Order::Weighed(&choices, &compare) };
            let typed = session.list.items.first().and_then(typed);
            let items = typed.map(|typed| crate::text_completion::arrange(&texts, &typed, settings.sort_by_name, order));
            let items = items.unwrap_or_default();
            let kept = session.arranged.current().filter(|_| session.touched || !again && session.lookup.is_some());
            let selected = kept.and_then(|kept| items.iter().position(|index| *index == kept)).unwrap_or(0);
            Arranged { items, selected }
        } else {
            let again = again || session.lookup.is_none();
            let choices = CompletionStatistics::of(self.completion_language(), cx);
            let how = How {
                choices: &choices,
                touched: session.touched,
                again,
                explicit: session.explicit,
                only_commands: self.wants_only_commands(session),
                groups: Groups::get(cx),
                settings: &settings,
            };
            arrange(&session.list.items, typed, &session.arranged, &how)
        };
        let is_new = session.lookup.is_none();
        let waiting = session.request.is_some();
        let shows_empty = arranged.items.is_empty() && waiting && session.shows_empty;
        if arranged.items.is_empty() && !shows_empty {
            if waiting {
                return;
            }
            if session.offered.is_waiting() {
                // Without a list, which commands may bring back.
                if let Some(lookup) = self.completion.session.as_mut().and_then(|session| session.lookup.take()) {
                    lookup.close(cx);
                    self.unmark_command(cx);
                }
                return;
            }
            // `setStartCompletionWhenNothingMatches`.
            if session.is_choice && settings.auto_popup {
                return self.complete(false, window, cx);
            }
            // A new list for the text since the last one.
            let tell = session.explicit && (is_new || session.shows_empty);
            let unanswered = (session.caret, session.presses);
            if session.list.is_incomplete && session.asked_at != session.caret && self.ask_again(window, cx) {
                return;
            }
            self.close_completion(cx);
            if tell {
                self.completion.unanswered = Some(unanswered);
                self.information_hint(NO_SUGGESTIONS, cx);
            }
            return;
        }
        let whole = |index: &usize| {
            let item = &session.list.items[*index];
            !item.is_snippet && !item.is_template() && typed(item).is_some_and(|typed| typed == item.insert.as_ref())
        };
        if !waiting && !session.is_choice && !session.explicit && !session.touched && arranged.items.iter().all(whole) {
            return self.close_completion(cx);
        }
        // `shouldAutoComplete`.
        let inserts = if session.is_smart { settings.insert_single_smart } else { settings.insert_single };
        if let ([only], true, true, false) = (&arranged.items[..], is_new && inserts, session.explicit, waiting) {
            let item = &session.list.items[*only];
            // `DefaultCompletionContributor.handleAutoCompletionPossibility`: not where nothing is typed.
            let starts = !item.is_template()
                && typed(item)
                    .filter(|typed| session.is_smart || !typed.is_empty())
                    .is_some_and(|typed| PrefixMatcher::new(typed, settings.case).is_start_match(&item.match_text));
            if starts && self.identifier_end(session.caret) == session.caret {
                let session = self.completion.session.as_mut().expect("just seen");
                session.arranged = arranged;
                self.choose_completion(None, window, cx);
                return;
            }
        }
        let rows = arranged.items.iter().map(|index| {
            let item = &session.list.items[*index];
            LookupItem {
                text: item.text.clone(),
                bold: item.bold,
                strikeout: item.strikeout,
                matched: Vec::new(),
                grayed: item.command.as_ref().map_or(0..0, |command| command.grayed()),
                tail: item.tail.clone(),
                type_text: item.type_text.clone(),
                icon: item.icon.clone(),
                actions: match (&item.template, &item.postfix) {
                    (Some(item), _) => LiveTemplates::actions(&item.template, cx).into(),
                    (_, Some(form)) => PostfixSettings::actions(form, cx).into(),
                    _ => Vec::new(),
                },
            }
        });
        let mut rows: Vec<LookupItem> = rows.collect();
        // `renderItemName`: by the first letter's case, then in any.
        let mut matchers: HashMap<Option<usize>, Option<PrefixMatcher>> = HashMap::new();
        for (row, index) in rows.iter_mut().zip(&arranged.items) {
            let item = &session.list.items[*index];
            // A command's is as long as what is typed after the dots.
            let key = if item.command.is_some() { Some(usize::MAX) } else { item.before };
            let matcher = matchers
                .entry(key)
                .or_insert_with(|| typed(item).filter(|typed| !typed.is_empty()).map(|typed| PrefixMatcher::new(typed, settings.case)));
            if let Some(matcher) = matcher {
                let found = matcher.matcher.matching_fragments(&row.text).or_else(|| matcher.any_case.matching_fragments(&row.text));
                row.matched = found.unwrap_or_default();
            }
        }
        let tips = match &session.lookup {
            Some(lookup) => lookup.tips(cx),
            None => self.completion_tips(session, &settings, cx),
        };
        if shows_empty {
            // `LookupImpl.addEmptyItem`.
            rows.push(LookupItem { text: " ".into(), ..LookupItem::default() });
        }
        let first = arranged.items.first().map(|first| self.typed_for(session, &session.list.items[*first]));
        let start = match first {
            Some(typed) => typed.map_or(session.caret, |range| range.start),
            None => self.identifier_start(session.caret),
        };
        let contents = LookupContents {
            header: self.header_of(session, &arranged, &settings, cx),
            items: Rc::new(rows),
            selected: arranged.selected,
            focused: session.focused,
            by_name: settings.sort_by_name,
            documents: settings.documentation,
            documents_on_hover: CodeEditingSettings::get(cx).documentation_on_hover,
            calculating: waiting || session.offered.is_waiting(),
            kind: match () {
                () if session.is_choice => LookupKind::Choice,
                () if session.lists_templates => LookupKind::Templates,
                () => LookupKind::Suggestions,
            },
            shows_bulb: settings.shows_bulb,
            limits: settings.limits,
            tips,
        };
        // `LookupOffsets`: what is typed for a command isn't a prefix, so the list stays at the caret it opened at.
        let is_command = session.selected_item().is_some_and(|item| item.command.is_some());
        let start = if is_command { session.opened_at.min(session.caret) } else { start };
        let anchor = self.completion_anchor(start, window, cx);
        let session = self.completion.session.as_mut().expect("just seen");
        session.arranged = arranged;
        session.scroll = self.scroll;
        session.shows_empty = shows_empty;
        match &session.lookup {
            Some(lookup) => lookup.update(contents, again, anchor, window, cx),
            None => {
                let this = cx.weak_entity();
                let owner = window.window_handle();
                let on_event = Rc::new(move |event, cx: &mut App| {
                    let this = this.clone();
                    cx.defer(move |cx| {
                        drop(owner.update(cx, |_, window, cx| this.update(cx, |this, cx| this.on_completion_event(event, window, cx))))
                    });
                });
                let (font, size) = self.font(cx);
                let lookup = Lookup::open(contents, anchor, font, size, on_event, window, cx);
                let session = self.completion.session.as_mut().expect("just seen");
                (session.lookup, session.opened) = (Some(lookup), Some(std::time::Instant::now()));
            }
        }
        self.document_completion(window, cx);
        self.mark_command(cx);
        self.show_filter_hint(cx);
        cx.notify();
    }

    fn completion_anchor(&self, start: usize, window: &Window, cx: &App) -> Anchor {
        let position = self.position_of(start);
        let position = self.projection(cx).as_ref().map_or(position, |projection| projection.visual(position));
        let bounds = self.painted.get();
        let line_height = self.metrics(cx).line_height_px();
        let y = bounds.origin.y + line_height * (position.line + 1) as f32 - self.scroll.y;
        Anchor { at: point(self.x_of(position, window, cx).floor(), y), line_height }
    }

    /// Asks for the selected item's details, and shows its documentation after a while, or at once while
    /// another's shows (`autoShowDocumentationOnItemChange`).
    fn document_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.completion.session else { return };
        let (Some(current), Some(lookup)) = (session.arranged.current(), &session.lookup) else { return };
        if session.documented == Some(current) {
            return;
        }
        session.documented = Some(current);
        let delay = if lookup.shows_documentation() {
            Duration::ZERO
        } else {
            Duration::from_millis(CompletionSettings::get(cx).documentation_delay_ms)
        };
        let caret = session.caret;
        let known = session.details.contains_key(&current);
        let details = (!known).then(|| session.list.items[current].details.clone());
        session._documentation = Some(cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().timer(delay);
            let asked = details.and_then(|details| this.update(cx, |_, cx| details(cx)).ok().flatten());
            if let Some(asked) = asked {
                let details = asked.await;
                let stored = this.update(cx, |this, _| {
                    let session = this.completion.session.as_mut().filter(|session| session.documented == Some(current));
                    session.map(|session| session.details.insert(current, (details, caret)))
                });
                if !matches!(stored, Ok(Some(_))) {
                    return;
                }
            }
            timer.await;
            this.update_in(cx, |this, window, cx| {
                let Some(session) = &this.completion.session else { return };
                let is_wanted = session.documents && session.documented == Some(current);
                let Some(lookup) = session.lookup.as_ref().filter(|_| is_wanted) else { return };
                let documentation = session.details.get(&current).and_then(|(details, _)| details.documentation.as_ref());
                lookup.show_documentation(
                    documentation.map(|found| (found, highlighting::code_spans as jolt_ui::highlight_hover_popup::Highlight)),
                    window,
                    cx,
                );
            })
            .ok();
        }));
    }

    fn completion_tips(&self, session: &Session, settings: &CompletionSettings, cx: &mut Context<Self>) -> Rc<Vec<SharedString>> {
        if session.is_choice {
            return Rc::default();
        }
        let is_inside = self.document.rope().get_char(session.caret).is_some_and(is_identifier_part);
        let tips = completion_tips(is_inside, session.explicit, self.one_line, settings, cx);
        if let Some(values) = &self.completion.values {
            return match &values.kind {
                ValuesKind::Several { tip, .. } => Rc::new([tip.clone()].into_iter().chain(tips.iter().cloned()).collect()),
                ValuesKind::One { .. } | ValuesKind::Items => tips,
            };
        }
        // `FilePathCompletionContributor`.
        let is_extendable = session.presses == 1 && self.project_files.is_some();
        let finds_more = is_extendable && session.path.as_ref().is_some_and(|path| path.kind != PathKind::Shell);
        match ActionShortcuts::text("CodeCompletion", cx).filter(|shortcut| finds_more && !shortcut.is_empty()) {
            Some(shortcut) => {
                let tip = format!("Press {shortcut} again to search for all matching project files").into();
                Rc::new([tip].into_iter().chain(tips.iter().cloned()).collect())
            }
            None => tips,
        }
    }

    /// `isRepeatedInvocation`, `nextInvocationCount`: how often the list has been asked for, with this time.
    fn count_presses(&mut self, is_smart: bool) -> usize {
        let caret = self.caret_offset();
        let unanswered = self.completion.unanswered.take().filter(|(at, _)| *at == caret).map(|(_, presses)| presses);
        let session = self.completion.session.as_ref().filter(|session| {
            // `mayBeNoticed`.
            let may_be_noticed = || session.opened.is_some_and(|opened| opened.elapsed() > NOTICED_AFTER);
            session.is_smart == is_smart && !session.is_choice && (session.explicit || may_be_noticed())
        });
        session.map(|session| session.presses).or(unanswered).map_or(1, |before| (before + 1).max(2))
    }

    fn on_completion_event(&mut self, event: LookupEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            LookupEvent::Selected(row) => self.select_completion(row, window, cx),
            LookupEvent::Chosen(row) => {
                self.select_completion(row, window, cx);
                self.choose_with(false, None, false, window, cx);
            }
            LookupEvent::SortByName(by_name) => {
                let settings = CompletionSettings { sort_by_name: by_name, ..CompletionSettings::get(cx) };
                cx.set_global(settings);
                self.show_completion(false, window, cx);
            }
            LookupEvent::Document => self.document_now(window, cx),
            LookupEvent::DocumentsByItself(documentation) => {
                let settings = CompletionSettings { documentation, ..CompletionSettings::get(cx) };
                cx.set_global(settings);
            }
            LookupEvent::DocumentsOnHover(shown) => CodeEditingSettings::show_documentation_on_hover(shown, cx),
            LookupEvent::DocumentationClosed => {
                let documents = CompletionSettings::get(cx).documentation;
                if let Some(session) = &mut self.completion.session {
                    session.documents = documents;
                    session.lookup.iter().for_each(|lookup| lookup.show_documentation(None, window, cx));
                }
            }
            LookupEvent::Resized(limits) => {
                let settings = CompletionSettings { limits, ..CompletionSettings::get(cx) };
                cx.set_global(settings);
            }
            LookupEvent::Action(row, action) => {
                let session = self.completion.session.as_ref();
                let item = session.and_then(|session| session.list.items.get(*session.arranged.items.get(row)?));
                let template = item.and_then(|item| item.template.as_ref()).map(|item| item.template.clone());
                let postfix = item.and_then(|item| item.postfix.clone());
                self.close_completion(cx);
                if let Some(template) = template {
                    if action == 0 {
                        cx.emit(EditorEvent::EditLiveTemplate(template));
                    } else {
                        LiveTemplates::turn_off(&template, cx);
                    }
                }
                if let Some(form) = postfix {
                    if action == 0 {
                        cx.emit(EditorEvent::EditPostfixTemplate(PostfixSettings::group(&self.document), form));
                    } else {
                        PostfixSettings::turn_off(&self.document, &form, cx);
                    }
                }
            }
            LookupEvent::ShowsBulb(shows_bulb) => {
                let settings = CompletionSettings { shows_bulb, ..CompletionSettings::get(cx) };
                cx.set_global(settings);
                self.show_completion(false, window, cx);
            }
            LookupEvent::Settings => {
                self.close_completion(cx);
                cx.emit(EditorEvent::OpenSettings("editor.preferences.completion.popup"));
            }
        }
    }

    /// `QuickJavaDoc` while the list shows: the documentation shows at once and follows the selection.
    fn document_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.completion.session else { return };
        if session.selected_item().is_some_and(|item| item.command.is_some()) {
            return cx.emit(EditorEvent::ToggleCommandPreview);
        }
        session.documents = true;
        let details = session.arranged.current().and_then(|current| session.details.get(&current));
        if let Some((details, lookup)) = details.zip(session.lookup.as_ref()) {
            let documentation = details.0.documentation.as_ref();
            lookup.show_documentation(
                documentation.map(|found| (found, highlighting::code_spans as jolt_ui::highlight_hover_popup::Highlight)),
                window,
                cx,
            );
        }
    }

    fn select_completion(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.completion.session else { return };
        session.arranged.selected = row.min(session.arranged.items.len().saturating_sub(1));
        (session.touched, session.focused) = (true, true);
        if let Some(lookup) = &session.lookup {
            lookup.select(session.arranged.selected, cx);
        }
        self.document_completion(window, cx);
        self.mark_command(cx);
    }

    /// `hideLookup`.
    pub(super) fn close_completion(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.completion.session.take() {
            if let Some(lookup) = session.lookup {
                lookup.close(cx);
            }
            self.unmark_command(cx);
            cx.notify();
        }
    }

    /// The text or the caret changes: the session ends unless it does so itself (`canHideOnChange`).
    pub(super) fn completion_disturbed(&mut self, cx: &mut Context<Self>) {
        if !self.completion.guarded {
            self.close_completion(cx);
        }
    }

    /// Shortcuts that only the list has.
    fn completion_key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(lookup) = self.completion.session.as_ref().and_then(|session| session.lookup.as_ref()) else { return false };
        if lookup.key(key, cx) {
            return true;
        }
        let matches = |id: &str| ActionKeystrokes::matches(id, key, cx);
        // `ChooseItemAction.Handler`.
        let is_automatic = self
            .completion
            .session
            .as_ref()
            .is_some_and(|session| !session.explicit && !session.touched && !session.is_choice && !session.lists_templates);
        for (id, key) in [("EditorChooseLookupItemReplace", ExpandKey::Tab), ("EditorChooseLookupItem", ExpandKey::Enter)] {
            if is_automatic && matches(id) && self.is_template_typed(key, cx) {
                self.close_completion(cx);
                self.in_named_command(None, |this| this.expand_typed(key, window, cx));
                return true;
            }
        }
        if matches("EditorChooseLookupItemReplace") {
            FeatureUsage::used(feature_usage::COMPLETION_REPLACE, cx);
            let name = undoing::name_of_action("EditorChooseLookupItemReplace", cx);
            self.in_named_command(name, |this| this.choose_with(true, None, false, window, cx));
        } else if matches("EditorChooseLookupItem") {
            let name = undoing::name_of_action("EditorChooseLookupItem", cx);
            self.in_named_command(name, |this| this.choose_with(false, None, false, window, cx));
        } else if matches("EditorChooseLookupItemCompleteStatement") {
            if self.completion.session.as_ref().is_none_or(|session| session.arranged.current().is_none()) {
                return false;
            }
            let name = undoing::name_of_action("EditorChooseLookupItemCompleteStatement", cx);
            self.in_named_command(name, |this| this.choose_and_complete_statement(window, cx));
        } else if matches("EditorChooseLookupItemDot") {
            FeatureUsage::used(feature_usage::COMPLETION_CONTROL_DOT, cx);
            let name = undoing::name_of_action("EditorChooseLookupItemDot", cx);
            self.in_named_command(name, |this| this.choose_with(false, Some("."), false, window, cx));
        } else if matches("QuickJavaDoc") {
            self.document_now(window, cx);
        } else if matches("ShowIntentionActions") {
            if let Some(lookup) = self.completion.session.as_ref().and_then(|session| session.lookup.as_ref()) {
                lookup.show_actions(cx);
            }
        } else {
            return false;
        }
        true
    }

    /// The editor's actions while the list shows (`LookupActionHandler`, `BackspaceHandler`).
    pub(super) fn completion_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Handled {
        if id == "CodeCompletion" || id == "SmartTypeCompletion" {
            if self.completes_one_value() {
                // `installForceCompletionShortCut`: as after a change.
                self.close_completion(cx);
                self.request_values(cx);
            } else if self.completion.provider.is_none() && !self.completes_values() && self.one_line {
                cx.propagate();
            } else {
                self.complete_for(true, id == "SmartTypeCompletion", window, cx);
            }
            return Handled::Yes;
        }
        let Some(session) = &self.completion.session else { return Handled::No };
        let (count, selected) = (session.arranged.items.len(), session.arranged.selected);
        let Some(lookup) = &session.lookup else {
            // It has nothing to show yet.
            if id == "EditorEscape" {
                self.close_completion(cx);
            }
            return if id == "EditorBackSpace" && self.selection().is_none() { Handled::Follow } else { Handled::No };
        };
        let page = lookup.page(cx);
        // `ScrollingUtil`: up and down go round, pages don't.
        let row = match id {
            "EditorUp" | "EditorDown" | "EditorPageUp" | "EditorPageDown" if count == 0 => return Handled::Yes,
            "EditorUp" => (selected + count - 1) % count,
            "EditorDown" => (selected + 1) % count,
            "EditorPageUp" => selected.saturating_sub(page - 1),
            "EditorPageDown" => (selected + page - 1).min(count - 1),
            "EditorEscape" => {
                // `EscapeHandler` of a template.
                if session.is_choice {
                    self.anchor = None;
                }
                self.close_completion(cx);
                return Handled::Yes;
            }
            "EditorBackSpace" | "EditorLeft" | "EditorRight" if self.selection().is_none() => return Handled::Follow,
            // `EditorLookupUp` and `EditorLookupDown`: the caret goes instead.
            "EditorLookupUp" | "EditorLookupDown" => {
                FeatureUsage::used(feature_usage::COMPLETION_CONTROL_ARROWS, cx);
                self.close_completion(cx);
                return Handled::No;
            }
            _ => return Handled::No,
        };
        self.select_completion(row, window, cx);
        Handled::Yes
    }

    /// Lets the session change the text or the caret.
    pub(super) fn guard_completion(&mut self, guarded: bool) {
        self.completion.guarded = guarded && self.completion.session.is_some();
    }

    /// The list follows what is before the caret now (`appendPrefix`, `truncatePrefix`).
    pub(super) fn follow_completion(&mut self, is_backspace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let caret = self.caret_offset();
        let invocation = self.command_invocation(cx);
        if self.completion.session.as_ref().is_some_and(|session| session.caret != caret) {
            self.remove_filter_hint(cx);
        }
        let Some(session) = &mut self.completion.session else { return };
        let was = std::mem::replace(&mut session.caret, caret);
        let opened_at = session.opened_at;
        session.opened_at = opened_at.min(caret);
        let before = std::mem::replace(&mut session.invocation, invocation);
        // What is typed goes on with a command's name, or is the second dot.
        let goes_on = session.invocation.as_ref().zip(before.as_ref()).is_some_and(|(now, before)| now.range.start == before.range.start)
            && !session.offered.commands_are_empty();
        let is_second = goes_on && session.invocation.as_ref().map(|now| now.dots) > before.map(|before| before.dots);
        // `BackspaceHandler.truncatePrefix` keeps the selection of a list asked for.
        session.touched |= session.explicit && caret < was;
        let start = self.identifier_start(caret);
        let Some(session) = &self.completion.session else { return };
        // The place where it started, or what an identifier can't have.
        let origin =
            session.arranged.current().and_then(|index| session.list.items.get(index)).and_then(|item| self.typed_for(session, item));
        let origin = origin.map_or(self.identifier_start(session.asked_at.min(caret)), |range| range.start);
        // `BackspaceHandler`: also once nothing is left of what was typed when it opened.
        let is_gone = is_backspace && caret == origin && origin < opened_at;
        let left = caret < origin || is_gone || session.asked_at > caret && session.list.items.is_empty() && start == caret;
        let added = (caret > was).then(|| self.document.text(was, caret)).unwrap_or_default();
        if is_second && !self.wants_only_commands(session) {
            // `registerRestartPatterns`: other code can come after them.
            let explicit = session.explicit;
            return self.complete(explicit, window, cx);
        }
        let is_path = session.path.is_some();
        let is_part = |character: char| {
            let has = self.value_has(character);
            has.unwrap_or_else(|| is_identifier_part(character) || character == '-' || character == '.' && is_path)
        };
        if !goes_on && (left || !added.chars().all(is_part)) {
            return self.close_completion(cx);
        }
        if caret < session.asked_at && session.asked_at - caret > 0 && session.request.is_some() && session.lookup.is_none() {
            // Suggestions for text that is gone.
            let explicit = session.explicit;
            return self.complete(explicit, window, cx);
        }
        // `restartCompletionOnAnyPrefixChange`. The words of a command's name aren't code to complete.
        let is_words =
            goes_on && session.invocation.as_ref().is_some_and(|now| self.document.text(now.range.start, now.range.end).contains(' '));
        if session.list.is_incomplete && !is_words {
            self.ask_again(window, cx);
        }
        self.show_completion(true, window, cx);
    }

    /// `DefaultCharFilter.acceptChar`, for a list that shows.
    fn typed_in_completion(&self, session: &Session, character: char, cx: &App) -> Typed {
        // `TextCompletionCharFilter`.
        if let Some(has) = self.value_has(character) {
            return if has { Typed::AddToPrefix } else { Typed::Hide };
        }
        // `CommandCompletionCharFilter`.
        if let Some(invocation) = session.invocation.as_ref().filter(|_| !session.offered.commands_are_empty()) {
            if character == '.' && invocation.dots == 1 && invocation.typed().is_empty() {
                return Typed::AddToPrefix;
            }
            if character == ' ' && invocation.dots == 0 && !session.focused {
                return Typed::AddToPrefix;
            }
            if session.selected_item().is_some_and(|item| item.command.is_some()) {
                return Typed::AddToPrefix;
            }
        }
        if is_identifier_part(character) {
            return Typed::AddToPrefix;
        }
        // `LiveTemplateCharFilter`.
        let template = session.arranged.current().and_then(|index| session.list.items[index].template.as_ref());
        if let Some(template) = template.filter(|_| !session.lists_templates) {
            if character == '%' {
                return Typed::AddToPrefix;
            }
            if character == ' ' && template.key(cx) == ExpandKey::Space {
                return Typed::SelectAndFinish;
            }
        }
        match character {
            '-' => {
                let case = CompletionSettings::get(cx).case;
                let matches = |index: &usize| {
                    let item = &session.list.items[*index];
                    self.typed_for(session, item).is_some_and(|range| {
                        PrefixMatcher::new(self.document.text(range.start, range.end) + "-", case).matches(&item.match_text)
                    })
                };
                if session.arranged.items.iter().any(matches) { Typed::AddToPrefix } else { Typed::Hide }
            }
            // `FileReferenceCharFilter`.
            '.' if session.path.is_some() => Typed::AddToPrefix,
            // `XmlCharFilter`.
            '"' | '\'' if session.focused && session.path.as_ref().is_some_and(|path| path.kind == PathKind::Address) => {
                Typed::SelectAndFinish
            }
            // `LiveTemplateCharFilter`.
            _ if session.is_choice && !CompletionSettings::get(cx).select_by_characters => Typed::Hide,
            '.' | ',' | ';' | '=' | ' ' | ':' | '(' if session.focused => Typed::SelectAndFinish,
            _ => Typed::Hide,
        }
    }

    /// Whether the list of suggestions shows over its line.
    pub(super) fn completion_is_above(&self) -> bool {
        self.completion.session.as_ref().and_then(|session| session.lookup.as_ref()).is_some_and(Lookup::is_above)
    }

    /// Types text, with what shows by itself for it (`TypedAction`).
    pub(crate) fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuses_as_viewer(cx) {
            return;
        }
        if self.is_write_protected() {
            let text = text.to_owned();
            return self.request_writing(true, move |this, window, cx| this.type_text(&text, window, cx), window, cx);
        }
        self.end_command();
        // Typing over a bracket is a part of the step too.
        let goes_on = !self.typing_ended && self.undo.last().is_some_and(|step| step.typing);
        let name = undoing::name_of_typing(cx);
        let before = self.before_hard_wrap();
        self.in_named_command(name, |this| {
            this.type_text_now(text, window, cx);
            if let Some(before) = before {
                this.wrap_typed_line(&before, cx);
            }
        });
        if goes_on && !self.typing_ended && self.undo.last().is_some_and(|step| step.typing) {
            self.text_changed_by_command(cx);
        }
    }

    fn type_text_now(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_glide();
        self.cancel_automatic_parameters();
        let mut characters = text.chars();
        let (Some(character), None) = (characters.next(), characters.next()) else {
            self.close_completion(cx);
            return self.replace_typed(None, text, cx);
        };
        // `TypedHandler`: nothing goes with a character but what pops up, with a list open not even that.
        if self.overwriting {
            let is_in_list = self.completion.session.as_ref().is_some_and(|session| session.lookup.is_some());
            self.close_completion(cx);
            self.replace_typed(None, text, cx);
            if !is_in_list {
                self.pop_up_for_typed(character, window, cx);
            }
            return;
        }
        let formats = self.can_format_typed();
        // `SpaceHandler`.
        if character == ' ' && self.completion.session.as_ref().is_none_or(|session| session.lookup.is_none()) {
            if self.expand_typed(ExpandKey::Space, window, cx) {
                return;
            }
        }
        let shown = self.completion.session.as_ref();
        let is_in_list = shown.is_some_and(|session| session.lookup.is_some());
        let typed = match shown {
            Some(session) if is_in_list => self.typed_in_completion(session, character, cx),
            Some(_) if self.value_has(character).unwrap_or_else(|| is_identifier_part(character)) => Typed::AddToPrefix,
            // A server may still know a command that is called so.
            Some(session) if character == ' ' && session.waits_for_name() => Typed::AddToPrefix,
            _ => Typed::Hide,
        };
        match typed {
            Typed::AddToPrefix => {
                self.guard_completion(true);
                // `addCharToPrefix`.
                if is_in_list {
                    self.replace_plainly(None, text, cx)
                } else {
                    self.replace_typed(None, text, cx)
                }
                self.guard_completion(false);
                return self.follow_completion(false, window, cx);
            }
            Typed::SelectAndFinish if self.complete_until(character, window, cx) => return,
            Typed::SelectAndFinish => return self.choose_with(false, Some(text), formats, window, cx),
            Typed::Hide => self.close_completion(cx),
        }
        self.finish_typing(character, formats, window, cx);
    }

    /// `completeTillTypedCharOccurrence`: puts in the selected item up to the first `character` in it that goes on from what is
    /// typed, whether there is one. The list stays.
    fn complete_until(&mut self, character: char, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let session = self.completion.session.as_ref();
        let Some((session, item)) = session.and_then(|session| Some((session, session.selected_item()?))) else { return false };
        let Some(typed) = self.typed_for(session, item) else { return false };
        let expanded = format!("{}{character}", self.document.text(typed.start, typed.end));
        let matcher = PrefixMatcher::new(expanded.clone(), CompletionSettings::get(cx).case);
        let is_plain = self.completion.values.as_ref().is_some_and(|values| values.is_plain());
        let matches = |text: &str| if is_plain { crate::text_completion::has(text, &expanded) } else { matcher.matches(text) };
        let text = &item.match_text;
        let mut starts = text.match_indices(character).map(|(at, found)| &text[..at + found.len()]);
        let Some(start) = starts.find(|start| matches(start)).map(str::to_owned) else { return false };
        self.guard_completion(true);
        self.edit(typed.start, typed.end, &start, false, cx);
        self.guard_completion(false);
        let caret = self.caret_offset();
        if let Some(session) = &mut self.completion.session {
            session.caret = caret;
        }
        self.follow_completion(false, window, cx);
        true
    }

    /// Chooses the selected item, then types `text` after it. A template goes on once its place is said.
    pub(crate) fn choose_with(&mut self, replace: bool, text: Option<&str>, formats: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.completion.session.as_ref();
        let is_choice = session.is_some_and(|session| session.is_choice);
        // `setAddCompletionChar`.
        let is_template = session.and_then(|session| session.arranged.current().map(|index| &session.list.items[index]));
        let is_template = is_template.is_some_and(CompletionItem::is_template);
        let text = match &self.completion.values {
            // `CompletionCharInsertHandler`: a character that parts values goes behind this one, the line break of Enter too.
            Some(values) if matches!(values.kind, ValuesKind::Several { .. }) => {
                let is_part = |character: char| values.has(character) == Some(true);
                text.or((!replace).then_some("\n")).filter(|text| !text.chars().all(is_part))
            }
            _ => text.filter(|_| !is_template),
        };
        let character = text.and_then(|text| text.chars().next());
        let caret = self.caret_offset();
        let has_rest = replace && self.identifier_end(caret) > caret;
        let is_taken = self.choose_completion(if replace { Some('\t') } else { character }, window, cx);
        // For the value put in nothing is suggested, only for the change that takes away what was left of the one before.
        self.completion.wants_values = has_rest && self.completes_one_value();
        if let Some(character) = character.filter(|_| !is_taken) {
            self.finish_typing(character, formats, window, cx);
            // `handleCompletionChar`.
            if is_choice && character != '.' {
                self.leave_choice(cx);
            }
        } else if is_choice {
            self.leave_choice(cx);
        }
    }

    fn finish_typing(&mut self, character: char, formats: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_typed(None, character.encode_utf8(&mut [0; 4]), cx);
        if formats {
            self.format_typed(character, window, cx);
        }
        self.pop_up_for_typed(character, window, cx);
    }

    /// What a typed character brings up: the parameters, and suggestions.
    fn pop_up_for_typed(&mut self, character: char, window: &mut Window, cx: &mut Context<Self>) {
        self.show_parameters_automatically(window, cx);
        // `CompletionAutoPopupHandler.checkAutoPopup` and `LspAutoPopupTypedHandler`.
        let has = self.value_has(character);
        if self.viewer || self.one_line && has.is_none() || self.renaming.is_some() {
            return;
        }
        let caret = self.caret_offset();
        let asks = if let Some(has) = has {
            // `TypedAutoPopupImpl.isAutoPopup` finds nothing at the end of the text, which isn't parsed again yet.
            let is_known = is_identifier_part(character) || character == '.' || caret < self.document.len_chars();
            has && is_known
        } else if is_identifier_part(character) {
            let start = self.position_of(self.identifier_start(caret));
            // A number.
            !self.document.char_at(start.line, start.column).is_some_and(|first| first.is_ascii_digit())
        } else {
            self.completion.provider.as_ref().is_some_and(|provider| provider.suggests_after(character, cx))
                || character == '.' && (self.has_postfixes(cx) || self.has_commands(cx))
                || matches!(character, '/' | '.' | '@') && self.path_to_suggest(false).is_some()
        };
        let always = self.completion.values.as_ref().is_some_and(|values| values.always_suggested());
        if asks && (always || CompletionSettings::get(cx).auto_popup) {
            self.complete(false, window, cx);
        }
    }

    /// Whether suggestions were asked for while typing and don't show yet.
    pub fn awaits_suggestions(&self) -> bool {
        self.completion.session.as_ref().is_some_and(|session| !session.explicit && session.lookup.is_none())
    }

    /// Asks for suggestions again, where the caret is after the text has changed.
    pub fn suggest_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.complete(false, window, cx);
    }

    /// Inserts the selected item (`finishLookup`), with `character` typed to choose it: for a tab the rest of the identifier
    /// goes. Whether that character is there already.
    pub(super) fn choose_completion(&mut self, character: Option<char>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let caret = self.caret_offset();
        let replace = character == Some('\t');
        let Some(session) = self.completion.session.take() else { return false };
        self.unmark_command(cx);
        let Some(index) = session.arranged.current() else {
            // Only the blank row (`EmptyLookupItem`).
            if let Some(lookup) = session.lookup {
                lookup.close(cx);
            }
            cx.notify();
            return false;
        };
        let item = session.list.items[index].clone();
        if self.completes_values() {
            cx.emit(EditorEvent::ValueChosen(index));
        }
        let typed = self.typed_for(&session, &item);
        let details = session.details.get(&index).cloned();
        if let Some(lookup) = session.lookup {
            lookup.close(cx);
        }
        let Some(typed) = typed else { return false };
        if session.is_choice {
            // The text it is about is selected until something is typed.
            let (start, end) = if self.anchor.is_some() { self.selected_chars() } else { (typed.start, caret) };
            self.edit(start, end, &item.insert, false, cx);
            return false;
        }
        if let Some(template) = &item.template {
            CompletionStatistics::chosen(self.completion_language(), &item.match_text, typed.clone(), cx);
            self.expand_item(template, typed, cx);
            return false;
        }
        if let Some(form) = &item.postfix {
            self.expand_postfix(form, typed, cx);
            return false;
        }
        if let Some(command) = item.command {
            self.choose_command(command, session.invocation, session.offered, window, cx);
            return false;
        }
        let end = match item.replaces {
            Some((_, after)) => caret + after,
            None if replace => (caret + item.after.1).max(self.identifier_end(caret)),
            None => caret + item.after.0,
        };
        let has_slash = item.opens && self.document.rope().get_char(end) == Some('/');
        let end = (end + usize::from(has_slash)).min(self.document.len_chars());
        let start = item.replaces.map_or(typed.start, |(before, _)| session.asked_at.saturating_sub(before));
        let place = self.position_of(end);
        let rest = self.document.line_slice(place.line, place.column, self.document.line_len(place.line));
        let takes_nothing = calls::takes_nothing(&item.tail, &item.type_text);
        let call = item
            .is_callable
            .then(|| calls::inserted(&item.insert, takes_nothing, &rest, character, &CompletionSettings::get(cx)))
            .flatten();
        let is_snippet = item.is_snippet && call.is_none();
        let snippet = if is_snippet { Snippet::parse(&item.insert, self.snippet_variables(start..end)) } else { Snippet::default() };
        let insert = match &call {
            Some(call) => call.text.clone(),
            None if is_snippet => snippet.text.clone(),
            None if item.opens => format!("{}/", item.insert),
            None => item.insert.to_string(),
        };
        // Among what follows if it goes past a parenthesis there.
        let length = insert.chars().count();
        let inside = call.as_ref().map_or(length, |call| call.caret.min(length));
        let main = start..end;

        // The other carets, where the same is typed.
        let prefix = self.document.text(start, caret);
        let mut changes = vec![Change { range: main.clone(), text: insert.clone(), caret: Some(inside), selects: None }];
        for (_, other) in self.secondary.clone() {
            let other = self.char_index(other);
            let start = other.checked_sub(caret - start).filter(|start| self.document.text(*start, other) == prefix).unwrap_or(other);
            let change = Change { range: start..other, text: insert.clone(), caret: Some(inside), selects: None };
            if changes.iter().all(|known| known.range.end <= change.range.start || change.range.end <= known.range.start) {
                changes.push(change);
            }
        }
        let alone = changes.len() == 1;
        let apart = |range: &Range<usize>, changes: &[Change]| {
            changes.iter().all(|known| range.end <= known.range.start || known.range.end <= range.start)
        };
        // Edits for the text when they were asked for; what has been typed since is at that place.
        let moved = |range: &Range<usize>, asked_at: usize| {
            let offset = |offset: usize| if offset >= asked_at { (offset + caret).saturating_sub(asked_at) } else { offset };
            offset(range.start)..offset(range.end)
        };
        if let Some((details, asked_at)) = &details {
            for (range, text) in &details.edits {
                let range = moved(range, *asked_at);
                if apart(&range, &changes) {
                    changes.push(Change { range, text: text.clone(), caret: None, selects: None });
                }
            }
        }
        changes.sort_by_key(|change| (change.range.start, change.range.end));
        self.anchor = None;
        if !self.replace_at_carets(changes, false, cx) {
            // It is all there.
            self.move_caret(self.position_of(main.start + inside), cx);
        }
        let place = main.start..self.caret_offset() + length - inside;
        if place.start < place.end {
            self.completion.choice = Some(CompletionStatistics::chosen(self.completion_language(), &item.match_text, place, cx));
        }
        if alone && is_snippet {
            let at = self.caret_offset() - length;
            self.start_template(at, &snippet, cx);
        }
        if let Some(call) = &call {
            if alone && call.caret > length {
                self.move_caret(self.position_of(self.caret_offset() + call.caret - length), cx);
            }
            if call.closes {
                self.close_by_tab(1, cx);
            }
        }
        let takes_character = call.is_some_and(|call| call.takes_character);
        // As inserting a method does in IntelliJ's own languages (`ParenthesesInsertHandler`'s callers).
        self.show_parameters_automatically(window, cx);
        if item.opens && CompletionSettings::get(cx).auto_popup {
            // `scheduleAutoPopup`.
            self.complete(false, window, cx);
        }
        let run = |details: CompletionDetails, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(run) = details.run {
                window.defer(cx, move |window, cx| run(window, cx));
            }
        };
        match details {
            Some((details, _)) => run(details, window, cx),
            // Chosen before the server told of it: what comes with it follows.
            None => {
                let Some(asked) = (item.details)(cx) else { return takes_character };
                let name = self.command_name.clone().flatten();
                cx.spawn_in(window, async move |this, cx| {
                    let details = asked.await;
                    this.update_in(cx, |this, window, cx| {
                        // They are for the text with the item or without it, which is the same before it.
                        let edits: Vec<_> = details.edits.iter().filter(|(range, _)| range.end <= main.start).cloned().collect();
                        this.in_named_command(name, |this| this.replace_ranges(&edits, cx));
                        run(details, window, cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
        takes_character
    }

    /// Moves the list with the text as the view scrolls, and closes it once its line is out of view.
    pub(super) fn completion_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.completion.session else { return };
        if session.scroll == self.scroll || session.lookup.is_none() {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            let caret = this.caret_offset();
            let line = this.completion_anchor(caret, window, cx);
            let bounds = this.painted.get();
            if line.at.y <= bounds.top() || line.at.y - line.line_height >= bounds.bottom() {
                this.close_completion(cx);
            } else {
                this.show_completion(false, window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, sort: &str) -> CompletionItem {
        CompletionItem { sort_text: Some(sort.to_owned().into()), before: None, ..CompletionItem::new(text.to_owned()) }
    }

    /// A press in the documentation beside the list brings it the focus, and the list stays; Escape there closes only that.
    #[gpui::test]
    fn the_list_stays_while_its_documentation_has_the_focus(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let settle = |cx: &mut gpui::TestAppContext| {
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(60));
            cx.run_until_parked();
        };
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("")), window, cx));
        let open = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            window.activate_window();
            window.focus(&editor.focus_handle.clone(), cx);
            let documentation = Documentation { description: "Some words".into(), ..Default::default() };
            let details = CompletionDetails { documentation: Some(documentation), ..Default::default() };
            let details = Rc::new(move |_: &mut App| Some(gpui::Task::ready(details.clone())));
            editor.open_session(0, true, window, cx);
            editor.completion.session.as_mut().unwrap().list.items = vec![CompletionItem { details, ..item("one", "1") }];
            editor.show_completion(true, window, cx);
        };
        window.update(cx, open).unwrap();
        settle(cx);
        window.update(cx, |editor, window, cx| editor.document_now(window, cx)).unwrap();
        settle(cx);
        let state = |cx: &mut gpui::TestAppContext| {
            let shown = |editor: &mut Editor, _: &mut Window, _: &mut Context<Editor>| {
                let lookup = editor.completion.session.as_ref().and_then(|session| session.lookup.as_ref());
                lookup.map(Lookup::shows_documentation)
            };
            window.update(cx, shown).unwrap()
        };
        assert_eq!(state(cx), Some(true));
        let beside = *cx.windows().last().expect("the documentation's window");
        let mut beside_cx = gpui::VisualTestContext::from_window(beside, cx);
        beside_cx.simulate_mouse_down(point(px(30.), px(18.)), MouseButton::Left, Default::default());
        settle(cx);
        assert!(cx.update(|cx| cx.active_window()) == Some(beside));
        assert_eq!(state(cx), Some(true));
        beside_cx.simulate_keystrokes("down");
        assert_eq!(state(cx), Some(true));
        beside_cx.simulate_keystrokes("escape");
        window.update(cx, |_, window, _| window.activate_window()).unwrap();
        settle(cx);
        assert_eq!(state(cx), Some(false));
        // Another window with the focus ends it.
        let other = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("")), window, cx));
        other.update(cx, |_, window, _| window.activate_window()).unwrap();
        settle(cx);
        assert_eq!(state(cx), None);
    }

    type Step = fn(&mut Editor, &mut Window, &mut Context<Editor>);

    /// What the text and the list are after a step.
    fn text_and_list_after(step: Step, window: gpui::WindowHandle<Editor>, cx: &mut gpui::TestAppContext) -> (String, String) {
        window.update(cx, step).unwrap();
        for _ in 0..3 {
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(500));
        }
        let shown = |editor: &mut Editor, _: &mut Window, _: &mut Context<Editor>| {
            let session = editor.completion.session.as_ref().filter(|session| session.lookup.is_some());
            let texts = |session: &Session| {
                let items = session.arranged.items.iter().map(|index| session.list.items[*index].text.to_string());
                items.collect::<Vec<_>>().join(" ")
            };
            (editor.document.contents(), session.map(texts).unwrap_or_default())
        };
        window.update(cx, shown).unwrap()
    }

    fn type_each(text: &str, editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {
        text.chars().for_each(|c| editor.type_text(&c.to_string(), window, cx));
    }

    fn perform(id: &str, editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {
        editor.perform(&PerformAction { id: id.to_owned().into() }, window, cx);
    }

    /// A field of one line for a value of its own suggests in the order given, for all that is typed.
    #[gpui::test]
    fn a_field_of_one_value_suggests_in_order(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(CompletionSettings { auto_popup: false, ..Default::default() });
        });
        let window = cx.add_window(|window, cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text("")), window, cx);
            editor.set_one_line(cx);
            let values = ["topic/main", "Main", "maintenance", "main"];
            let values: Vec<FieldValue> = values.into_iter().map(|value| SharedString::from(value).into()).collect();
            editor.set_completion_values(Some(Rc::new(FieldValues {
                values: Rc::new(move |_| values.clone()),
                typed: |before| before,
                kind: ValuesKind::Several { separators: &[], tip: SharedString::default(), keeps_order: true, always_suggested: true },
            })));
            editor
        });
        window.update(cx, |editor, window, cx| (window.activate_window(), window.focus(&editor.focus_handle.clone(), cx))).unwrap();
        let mut after = |step: Step| text_and_list_after(step, window, cx);
        let shows = |text: &str, list: &str| (text.to_owned(), list.to_owned());
        assert_eq!(after(|this, window, cx| type_each("mai", this, window, cx)), shows("mai", "topic/main Main maintenance main"));
        assert_eq!(after(|this, window, cx| type_each("n", this, window, cx)), shows("main", "main Main topic/main maintenance"));
        assert_eq!(after(|this, window, cx| perform("EditorBackSpace", this, window, cx)).0, "mai");
        // Enter puts no line break behind it, and what is chosen doesn't count the next time.
        assert_eq!(after(|this, window, cx| type_each("nt", this, window, cx)), shows("maint", "maintenance"));
        assert_eq!(after(|this, window, cx| this.choose_with(false, None, false, window, cx)), shows("maintenance", ""));
        assert_eq!(after(|this, _, cx| this.set_text("", 0, cx)), shows("", ""));
        assert_eq!(after(|this, window, cx| type_each("m", this, window, cx)), shows("m", "topic/main Main maintenance main"));
        // A Tab that nothing takes types nothing.
        assert_eq!(after(|this, window, cx| perform("EditorEscape", this, window, cx)), shows("m", ""));
        let tab = |this: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            gpui::EntityInputHandler::replace_text_in_range(this, None, "\t", window, cx);
        };
        assert_eq!(after(tab), shows("m", ""));
    }

    /// A field of values suggests them for any part of theirs that is typed, and each one chosen parts from the next.
    #[gpui::test]
    fn a_field_suggests_its_values(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        fn since_separator(before: &str) -> &str {
            before.rsplit(['|', '\n']).next().unwrap_or_default()
        }
        let window = cx.add_window(|window, cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text("")), window, cx);
            let values = ["release-1.0", "feature/login", "login-10", "login-9"];
            let values: Vec<FieldValue> = values.into_iter().map(|value| SharedString::from(value).into()).collect();
            editor.set_completion_values(Some(Rc::new(FieldValues {
                values: Rc::new(move |_| values.clone()),
                typed: since_separator,
                kind: ValuesKind::Several { separators: &['|', '\n'], tip: "Values".into(), keeps_order: false, always_suggested: false },
            })));
            editor
        });
        window.update(cx, |editor, window, cx| (window.activate_window(), window.focus(&editor.focus_handle.clone(), cx))).unwrap();
        let mut after = |step: Step| text_and_list_after(step, window, cx);
        let shows = |text: &str, list: &str| (text.to_owned(), list.to_owned());
        // What starts with it is first, numbers by their value.
        assert_eq!(after(|this, window, cx| type_each("L", this, window, cx)), shows("L", "login-9 login-10 feature/login release-1.0"));
        // The first letters of words find them, too.
        assert_eq!(after(|this, _, cx| this.set_text("", 0, cx)), shows("", ""));
        assert_eq!(after(|this, window, cx| type_each("fl", this, window, cx)), shows("fl", "feature/login"));
        assert_eq!(after(|this, _, cx| this.set_text("", 0, cx)), shows("", ""));
        assert_eq!(after(|this, window, cx| type_each("L", this, window, cx)), shows("L", "login-9 login-10 feature/login release-1.0"));
        // Any character but a separator goes on with it, and Enter puts a line break behind.
        assert_eq!(after(|this, window, cx| type_each("ogin-1", this, window, cx)), shows("Login-1", "login-10"));
        assert_eq!(after(|this, window, cx| this.choose_with(false, None, false, window, cx)), shows("login-10\n", ""));
        // Tab puts none.
        assert_eq!(after(|this, window, cx| type_each("rel", this, window, cx)), shows("login-10\nrel", "release-1.0"));
        assert_eq!(after(|this, window, cx| this.choose_with(true, None, false, window, cx)), shows("login-10\nrelease-1.0", ""));
        assert_eq!(after(|this, window, cx| type_each("|", this, window, cx)), shows("login-10\nrelease-1.0|", ""));
        // The list goes with the last of the letters it opened for.
        assert_eq!(after(|this, window, cx| type_each("f", this, window, cx)), shows("login-10\nrelease-1.0|f", "feature/login"));
        assert_eq!(after(|this, window, cx| perform("EditorBackSpace", this, window, cx)), shows("login-10\nrelease-1.0|", ""));
        // Asked for, all of them show, the last ones chosen first.
        let all = "release-1.0 login-10 feature/login login-9";
        assert_eq!(after(|this, window, cx| perform("CodeCompletion", this, window, cx)), shows("login-10\nrelease-1.0|", all));
        assert_eq!(after(|this, window, cx| perform("EditorEscape", this, window, cx)), shows("login-10\nrelease-1.0|", ""));
    }

    fn how(settings: &CompletionSettings) -> How<'_> {
        static NONE: Choices = Choices { last: 0, stamps: std::collections::BTreeMap::new() };
        let groups = Groups { commands: true, postfixes: true };
        How { choices: &NONE, touched: false, again: true, explicit: true, only_commands: false, groups, settings }
    }

    fn texts(items: &[CompletionItem], arranged: &Arranged) -> Vec<String> {
        arranged.items.iter().map(|index| items[*index].text.to_string()).collect()
    }

    fn arranged(items: &[CompletionItem], typed: &str) -> Arranged {
        arrange(items, |_| Some(typed.to_owned()), &Arranged::default(), &how(&CompletionSettings::default()))
    }

    #[test]
    fn matching_ones_are_in_order() {
        let items = [item("unwrap", "2"), item("into_wrap", "1"), item("wrap", "3"), item("Wrap", "0"), item("other", "0")];
        let found = arranged(&items, "wrap");
        // The whole word first, then the server's order. The first letter's case counts.
        assert_eq!(texts(&items, &found), ["wrap", "into_wrap", "unwrap"]);
        assert_eq!(found.selected, 0);
        assert_eq!(texts(&items, &arranged(&items, "Wr")), ["Wrap"]);
        assert_eq!(texts(&items, &arranged(&items, "")), ["other", "Wrap", "into_wrap", "unwrap", "wrap"]);
        assert!(arranged(&items, "xyz").items.is_empty());
    }

    #[test]
    fn choices_of_a_template() {
        let items = [item("mut a", ""), item("Ab", ""), item("a", ""), item("b", "")];
        let found = |typed: &str| texts(&items, &arrange_choices(&items, typed, &Arranged::default(), false));
        assert_eq!(found(""), ["mut a", "Ab", "a", "b"]);
        assert_eq!(found("a"), ["a", "Ab", "mut a"]);
        assert_eq!(found("c"), [""; 0]);
        let before = Arranged { items: vec![0, 1, 2, 3], selected: 3 };
        assert_eq!(arrange_choices(&items, "b", &before, true), Arranged { items: vec![3, 1], selected: 0 });
        assert_eq!(arrange_choices(&items, "a", &before, false).selected, 0);
    }

    #[test]
    fn a_choice_stays_while_typing() {
        let items = [item("aab", "0"), item("abb", "1"), item("abc", "2")];
        let mut before = arranged(&items, "a");
        before.selected = 2;
        let next = |touched| arrange(&items, |_| Some("ab".to_owned()), &before, &How { touched, ..how(&CompletionSettings::default()) });
        assert_eq!(next(true).current(), Some(2));
        assert_eq!(next(false).current(), Some(1));
    }

    #[test]
    fn words_wait_for_a_part_of_one() {
        let items = [CompletionItem { is_word: true, ..item("flag", "flag") }, item("if", "if")];
        let shown = |typed: &str, explicit| {
            let typed = |_: &CompletionItem| Some(typed.to_owned());
            arrange(&items, typed, &Arranged::default(), &How { explicit, ..how(&CompletionSettings::default()) }).items
        };
        assert_eq!(shown("", false), [1]);
        assert_eq!(shown("", true).len(), 2);
        assert_eq!(shown("f", false)[0], 0);
    }

    #[test]
    fn commands_are_after_the_others() {
        use crate::command_completion::{Act, Command};
        let command = |name: &str, priority| {
            let command = Command { synonyms: vec!["remove"], ..Command::new(name, priority, Act::Delete(0..0)) };
            CompletionItem { command: Some(super::super::offered_commands::listed(command, 0)), ..item(name, "") }
        };
        let postfix = CompletionItem {
            postfix: PostfixSettings::default().forms("java").into_iter().find(|form| form.key == "return"),
            before: Some(0),
            ..item("return", "")
        };
        let items = [
            command("Rename", None),
            postfix,
            command("Copy", Some(-100)),
            command("Add", None),
            command("Fix", Some(100)),
            item("rest", "0"),
        ];
        let shown = |typed: &str, how: &How| texts(&items, &arrange(&items, |_| Some(typed.to_owned()), &Arranged::default(), how));
        let settings = CompletionSettings::default();
        assert_eq!(shown("", &how(&settings)), ["rest", "Fix", "Add", "Rename", "Copy", "return"]);
        assert_eq!(shown("re", &how(&settings)), ["rest", "Rename", "return"]);
        assert_eq!(shown("re", &How { only_commands: true, ..how(&settings) }), ["Rename", "return"]);
        assert_eq!((items[0].is_typed("rename"), items[0].is_typed("Rename")), ((true, false), (true, true)));
        let apart = How { groups: Groups::default(), ..how(&settings) };
        assert_eq!(shown("", &apart)[..2], ["Fix", "rest"]);
    }

    #[test]
    fn by_name() {
        let items = [item("b", "0"), item("A", "1"), item("c", "2")];
        let settings = CompletionSettings { sort_by_name: true, ..Default::default() };
        let found = arrange(&items, |_| Some(String::new()), &Arranged::default(), &how(&settings));
        assert_eq!(texts(&items, &found), ["A", "b", "c"]);
        assert_eq!(found.selected, 1);
    }
}
