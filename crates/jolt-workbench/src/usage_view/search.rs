//! What a usage view shows the results of.

use gpui::App;

use super::model::Targets;
use crate::find_files::FindRequest;
use crate::search_everywhere::TabResults;

#[derive(Clone)]
pub(crate) enum UsageSearch {
    /// Find in Files' search, or the find bar's.
    Find(FindRequest),
    /// The results of a tab of Search Everywhere.
    Everywhere(TabResults),
}

impl UsageSearch {
    pub fn find(&self) -> Option<&FindRequest> {
        match self {
            Self::Find(request) => Some(request),
            Self::Everywhere(_) => None,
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
        }
    }

    /// The text of the group over all usages (`NonCodeUsageGroupingRule.buildText`: the code usages'
    /// text, with the scope's if there is one).
    pub fn found_text(&self, cx: &App) -> String {
        match self {
            Self::Find(request) => request.found_text(cx),
            Self::Everywhere(results) => results.title(cx),
        }
    }

    /// The targets to begin with: the text searched for, or none until some are found.
    pub fn targets(&self) -> Targets {
        match self {
            Self::Find(_) => Targets::Search,
            Self::Everywhere(_) => Targets::Found(Vec::new()),
        }
    }
}
