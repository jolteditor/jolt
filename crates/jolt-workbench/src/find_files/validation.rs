// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupPanel.java (getValidationInfo, myComponentValidator)
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java (updateInfo)
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java (createFileMaskCondition)

//! Whether the popup's search can run, and the error a field shows when it is why not.

use std::{cell::Cell, rc::Rc};

use gpui::{App, Bounds, Context, Focusable as _, Pixels, Point, Window};
use jolt_editor::search::Search;
use jolt_ui::{search_text_area::SearchTextArea, validation_popup::ValidationTooltip};

use super::{FindFiles, Scope, bad_pattern};

/// The component an error is about (`ValidationInfo.component`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Search,
    Replace,
    Directory,
    Mask,
}

/// `myComponentValidator`: the error it was last given, and its popup.
#[derive(Default)]
pub(super) struct Validator {
    info: Option<(Part, String)>,
    /// A new `updateInfo`: whether its popup shows is known once drawn, by the focus.
    updated: bool,
    shown: bool,
    tooltip: ValidationTooltip,
    /// Where the Directory and File mask combo boxes were last painted.
    pub directory: Rc<Cell<Bounds<Pixels>>>,
    pub mask: Rc<Cell<Bounds<Pixels>>>,
}

impl FindFiles {
    /// `FindUIHelper.canSearchThisString`: a file mask alone lists the files it takes.
    pub(super) fn can_search(&self, cx: &App) -> bool {
        !self.field.read(cx).text().is_empty() || !self.replace && self.mask_on
    }

    /// `getValidationInfo`: why the search can't run, or the replacement can't be made.
    pub(super) fn validation(&self, cx: &App) -> Option<(Part, String)> {
        let error = |part, message: &str| Some((part, message.to_owned()));
        if self.scope == Scope::Directory && self.search_root(cx).is_none() {
            return error(Part::Directory, super::DIRECTORY_NOT_FOUND);
        }
        let query = self.field.read(cx).text();
        if !self.can_search(cx) {
            // FindBundle `find.empty.search.text.error`, which no one sees.
            return error(Part::Search, "");
        }
        if self.options.regex {
            // FindBundle `find.empty.match.regular.expression.error`.
            const MATCHES_EMPTY: &str = "Regular expression matches empty string";
            let search = match Search::new(query, self.options) {
                None => return error(Part::Search, MATCHES_EMPTY),
                Some(Err(message)) => return Some((Part::Search, bad_pattern(query, &message))),
                Some(Ok(search)) if search.matches_empty(query) => return error(Part::Search, MATCHES_EMPTY),
                Some(Ok(search)) => search,
            };
            if self.replace
                && let Err(message) = search.validate_replacement(self.replacement.read(cx).text())
            {
                return Some((Part::Replace, message));
            }
        }
        if self.mask_on {
            let mask = self.file_mask(cx);
            if mask.is_empty() {
                // FindBundle `find.filter.empty.file.mask.error`.
                return error(Part::Mask, "Empty file mask");
            }
            if mask.contains(';') {
                // FindBundle `message.file.masks.should.be.comma.separated`.
                return error(Part::Mask, "File masks should be comma-separated");
            }
        }
        None
    }

    /// `myComponentValidator.updateInfo`: an error in the search field doesn't show there.
    pub(super) fn update_validator(&mut self, info: Option<(Part, String)>, cx: &mut Context<Self>) {
        let info = info.filter(|(part, _)| *part != Part::Search);
        let on = |part| info.as_ref().is_some_and(|(of, _)| *of == part);
        let (directory, mask) = (on(Part::Directory), on(Part::Mask));
        self.directory.update(cx, |combo, cx| combo.set_error(directory, cx));
        self.mask.update(cx, |combo, cx| combo.set_error(mask, cx));
        self.validator.shown &= self.validator.info == info;
        self.validator.info = info;
        self.validator.updated = true;
        cx.notify();
    }

    /// Shows the error's popup over its component if that had the focus as the error came
    /// (`fc.hasFocus()`), until it is gone or the popup is dismissed.
    pub(super) fn show_validation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let part = self.validator.info.as_ref().map(|(part, _)| *part);
        if std::mem::take(&mut self.validator.updated) && !self.validator.shown {
            let focus = match part {
                Some(Part::Replace) => Some(self.replacement.focus_handle(cx)),
                Some(Part::Directory) => Some(self.directory.focus_handle(cx)),
                Some(Part::Mask) => Some(self.mask.focus_handle(cx)),
                Some(Part::Search) | None => None,
            };
            self.validator.shown = focus.is_some_and(|focus| focus.contains_focused(window, cx));
        }
        let (origin, inset) = match self.validated_bounds() {
            Some(bounds) if part == Some(Part::Replace) => (bounds.origin, SearchTextArea::text_area_top_inset(super::FIELD_STYLE)),
            Some(bounds) => (bounds.origin, jolt_ui::combo_box::INSETS),
            None => (Point::default(), 0.),
        };
        let wanted = self.validator.info.as_ref().filter(|_| self.validator.shown).map(|(_, message)| (message.clone(), false));
        self.validator.tooltip.show(wanted, origin, inset, window, cx);
    }

    /// `setCancelOnMouseOutCallback`: a press outside the component closes its popup.
    pub(super) fn dismiss_validation(&mut self, pressed: Point<Pixels>, cx: &mut Context<Self>) {
        if self.validator.shown && self.validated_bounds().is_none_or(|bounds| !bounds.contains(&pressed)) {
            self.validator.shown = false;
            cx.notify();
        }
    }

    pub(super) fn close_validation(&self, cx: &mut App) {
        self.validator.tooltip.close(cx);
    }

    fn validated_bounds(&self) -> Option<Bounds<Pixels>> {
        Some(match self.validator.info.as_ref()?.0 {
            Part::Replace => SearchTextArea::text_area(self.areas[1].get(), super::FIELD_FRAME, super::FIELD_STYLE),
            Part::Directory => self.validator.directory.get(),
            Part::Mask => self.validator.mask.get(),
            Part::Search => return None,
        })
    }
}

/// `createFileMaskCondition`: "*.js, !*_min.js" takes the names one mask matches and none after a
/// "!" does, whatever their case.
pub(crate) struct FileMask {
    masks: Vec<regex::Regex>,
    excluded: Vec<regex::Regex>,
}

impl FileMask {
    pub fn new(filter: &str) -> Self {
        let (mut masks, mut excluded) = (Vec::new(), Vec::new());
        // `StringUtil.split` leaves empty parts out.
        for mask in filter.split(',').filter(|mask| !mask.is_empty()).map(str::trim) {
            let (list, mask) = match mask.strip_prefix('!') {
                Some(mask) => (&mut excluded, mask),
                None => (&mut masks, mask),
            };
            let pattern = regex::escape(mask).replace(r"\*", ".*").replace(r"\?", ".");
            list.extend(regex::Regex::new(&format!("(?i)^{pattern}$")));
        }
        Self { masks, excluded }
    }

    pub fn takes(&self, name: &str) -> bool {
        (self.masks.is_empty() || self.masks.iter().any(|mask| mask.is_match(name)))
            && !self.excluded.iter().any(|mask| mask.is_match(name))
    }
}

/// Keeps where its parent is painted in `place`.
pub(super) fn track(place: &Rc<Cell<Bounds<Pixels>>>) -> impl gpui::IntoElement {
    use gpui::Styled as _;
    let place = place.clone();
    gpui::canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_take_and_exclude() {
        let mask = FileMask::new("*.js, !*_min.js");
        assert!(mask.takes("a.js") && mask.takes("A.JS"));
        assert!(!mask.takes("a_min.js") && !mask.takes("a.jsx"));
        let mask = FileMask::new("!*.lock");
        assert!(mask.takes("a.rs") && !mask.takes("Cargo.lock"));
        assert!(FileMask::new("").takes("any") && FileMask::new("a?.r+").takes("ab.r+"));
    }
}
