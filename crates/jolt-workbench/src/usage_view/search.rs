//! What a usage view shows the results of.

use gpui::App;

use super::language::LanguageUsages;
use super::model::Targets;
use crate::find_files::FindRequest;
use crate::search_everywhere::TabResults;

#[derive(Clone)]
pub(crate) enum UsageSearch {
    /// Find in Files' search, or the find bar's.
    Find(FindRequest),
    /// The results of a tab of Search Everywhere.
    Everywhere(TabResults),
    /// The usages language servers know.
    Language(LanguageUsages),
}

impl UsageSearch {
    pub fn find(&self) -> Option<&FindRequest> {
        match self {
            Self::Find(request) => Some(request),
            Self::Everywhere(_) | Self::Language(_) => None,
        }
    }

    /// `UsageViewImpl.canPerformReRun`: the results of Search Everywhere have no search to run again.
    pub fn can_run_again(&self, cx: &App) -> bool {
        match self {
            Self::Find(_) => true,
            Self::Everywhere(_) => false,
            Self::Language(usages) => usages.can_run(cx),
        }
    }

    /// Whether the view shows even when nothing was found (`showUsages`).
    pub fn shows_nothing_found(&self) -> bool {
        matches!(self, Self::Everywhere(_))
    }

    /// `getSearchString` and `getScopeText`, for a search that finds nothing.
    pub fn nothing_found_texts(&self, cx: &App) -> (String, String) {
        match self {
            Self::Find(request) => (request.search_text(cx), request.scope.clone()),
            Self::Everywhere(results) => (results.title(cx), String::new()),
            Self::Language(usages) => (usages.search_text(cx), usages.scope.name.clone()),
        }
    }

    /// `UsageViewPresentation.isReplaceMode`.
    pub fn replaces(&self) -> bool {
        self.find().is_some_and(|request| request.replace)
    }

    /// `UsageViewPresentation.getTabText`.
    pub fn tab_text(&self, cx: &App) -> String {
        match self {
            Self::Find(request) => request.tab_text(cx),
            Self::Everywhere(results) => results.title(cx),
            Self::Language(usages) => usages.tab_text(cx),
        }
    }

    /// The text of the group over all usages (`NonCodeUsageGroupingRule.buildText`: the code usages'
    /// text, with the scope's if there is one).
    pub fn found_text(&self, cx: &App) -> String {
        match self {
            Self::Find(request) => request.found_text(cx),
            Self::Everywhere(results) => results.title(cx),
            Self::Language(usages) => usages.found_text(cx),
        }
    }

    /// The targets to begin with: the text searched for, or none until some are found.
    pub fn targets(&self) -> Targets {
        match self {
            Self::Find(_) => Targets::Search,
            Self::Everywhere(_) => Targets::Found(Vec::new()),
            Self::Language(usages) => Targets::Found(vec![usages.target()]),
        }
    }
}
