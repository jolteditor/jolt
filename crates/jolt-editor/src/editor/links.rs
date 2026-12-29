// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/HyperlinkAnnotator.java
// - platform/lang-impl/src/com/intellij/openapi/paths/WebReference.java
// - platform/lang-impl/src/com/intellij/openapi/paths/WebReferenceDocumentationProvider.java
// - platform/lsp-impl/src/impl/features/highlighting/LspDocumentLinkCache.kt
// - platform/lsp-impl/src/impl/features/highlighting/LspHighlightingApplier.kt (`collectDocumentLinkHighlightInfos`)

//! The parts of the text that are links: web addresses, and what a language server says leads somewhere.

use std::ops::Range;

use jolt_ui::popup_menu::{ActionClickTexts, ActionShortcuts, ActionTexts};

use super::*;
use crate::web_links::{WebLink, console_links, near, web_links};

/// Characters of the text that lead somewhere.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLink {
    pub range: Range<usize>,
    /// What the provider says of it.
    pub tooltip: Option<SharedString>,
    /// Whether it is known to lead to a web page.
    pub is_web: bool,
    /// What the provider knows it by.
    pub id: usize,
}

/// Knows the links in the file.
pub trait LinkProvider {
    /// The links in the text's order; none if they can't be told now. None at all if there is no one to ask.
    fn links(&self, cx: &mut App) -> Option<gpui::Task<Option<Vec<TextLink>>>>;
    /// Follows a link; the answer is whether it leads anywhere.
    fn open(&self, id: usize, window: &mut Window, cx: &mut App) -> gpui::Task<bool>;
}

#[derive(Default)]
pub(super) struct Links {
    provider: Option<Rc<dyn LinkProvider>>,
    found: Rc<Vec<TextLink>>,
    asking: asking::Asking,
}

/// Whether an action follows links.
pub(super) fn follows_links(action: &str) -> bool {
    matches!(action, "GotoDeclaration" | "GotoDeclarationOnly")
}

fn open_in_browser(cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", "open.url.in.browser.tooltip", &[], cx).unwrap_or_else(|| "Open in browser".into())
}

/// `HyperlinkAnnotator.getGoToDeclarationShortcutsText`: a mouse shortcut and a keyboard one, after a text.
fn with_shortcuts(text: &str, cx: &App) -> SharedString {
    let shortcuts = [ActionClickTexts::text("GotoDeclaration", cx), ActionShortcuts::text("GotoDeclaration", cx).map(String::from)];
    let shortcuts: Vec<_> = shortcuts.into_iter().flatten().map(|text| text.replace("Button1 ", "")).collect();
    if shortcuts.is_empty() { text.to_owned().into() } else { format!("{text} ({})", shortcuts.join(", ")).into() }
}

impl TextLink {
    /// `LspDocumentLink.tooltip`.
    fn text(&self, cx: &App) -> Option<SharedString> {
        self.tooltip.clone().or_else(|| self.is_web.then(|| open_in_browser(cx)))
    }
}

impl Editor {
    pub fn set_link_provider(&mut self, provider: Option<Rc<dyn LinkProvider>>) {
        self.links = Links { provider, ..Links::default() };
    }

    /// Asks again though the text is the same.
    pub fn refresh_links(&mut self, cx: &mut Context<Self>) {
        self.links.asking.restart();
        cx.notify();
    }

    pub(super) fn take_links(&mut self, source: &Self) {
        self.links.found = source.links.found.clone();
    }

    /// The links follow the text (their highlighters are range markers).
    pub(super) fn move_links(&mut self, change: &crate::DocumentChange) {
        if !self.links.found.is_empty() {
            Rc::make_mut(&mut self.links.found).retain_mut(|link| {
                let moved = crate::apply_change(link.range.clone(), change).filter(|range| !range.is_empty());
                link.range = moved.clone().unwrap_or_default();
                moved.is_some()
            });
        }
    }

    /// Asks about the text shown, if it isn't the one asked about before.
    pub(super) fn watch_links(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.links.provider.clone() else { return };
        let show = |this: &mut Self, links: Vec<TextLink>, cx: &mut Context<Self>| {
            if *this.links.found != links {
                this.links.found = Rc::new(links);
                cx.notify();
            }
        };
        self.ask_about_text(|this| &mut this.links.asking, move |cx| provider.links(cx), show, cx);
    }

    /// The web address at an offset, or right before it.
    pub(super) fn web_link_at(&self, offset: usize) -> Option<WebLink> {
        let mut links = self.web_links(near(&self.document, offset..offset)).into_iter();
        links.find(|link| (link.range.start..=link.range.end).contains(&offset))
    }

    /// The provider's link at an offset, or right before it.
    pub(super) fn known_link_at(&self, offset: usize) -> Option<&TextLink> {
        self.links.found.iter().find(|link| (link.range.start..=link.range.end).contains(&offset))
    }

    /// What the popup says over a link, and the characters it is for.
    pub(super) fn link_tooltip_at(&self, offset: usize, cx: &App) -> Option<(Range<usize>, SharedString)> {
        if self.kind == EditorKind::Console {
            return None;
        }
        if let Some(link) = self.web_link_at(offset) {
            return Some((link.range, with_shortcuts(&open_in_browser(cx), cx)));
        }
        let link = self.known_link_at(offset)?;
        Some((link.range.clone(), with_shortcuts(&link.text(cx)?, cx)))
    }

    /// The web address that an action follows from an offset, and what says so before (`computeDocumentationHint`).
    pub(super) fn web_target(&self, action: &str, offset: usize, cx: &App) -> Option<(Range<usize>, SharedString)> {
        let link = follows_links(action).then(|| self.web_link_at(offset))??;
        Some((link.range, open_in_browser(cx)))
    }

    /// The same of the provider's links; there is nothing to say of one to a file.
    pub(super) fn known_target(&self, action: &str, offset: usize, cx: &App) -> Option<(Range<usize>, Option<SharedString>)> {
        let link = follows_links(action).then(|| self.known_link_at(offset))??;
        Some((link.range.clone(), link.text(cx).filter(|_| link.is_web)))
    }

    /// Follows the provider's link at the caret. Whether there is one.
    pub(super) fn follow_known_link(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = self.known_link_at(self.caret_offset()).map(|link| link.id);
        let Some((id, provider)) = id.zip(self.links.provider.clone()) else { return false };
        let followed = provider.open(id, window, cx);
        cx.spawn(async move |this, cx| {
            if !followed.await {
                this.update(cx, |this, cx| this.no_declaration(cx)).ok();
            }
        })
        .detach();
        true
    }

    /// The web addresses in the characters `range`: whole lines, or [`near`] what shows of very long ones.
    pub(super) fn web_links(&self, range: Range<usize>) -> Vec<WebLink> {
        if self.kind == EditorKind::Console { console_links(&self.document, range) } else { web_links(&self.document, range) }
    }

    /// The links in the lines shown, under everything else.
    pub(super) fn painted_links(&self, place: diagnostics::Place, cx: &App) -> Vec<diagnostics::PaintedDiagnostic> {
        let theme = cx.theme();
        let inactive = theme.scheme_attributes("INACTIVE_HYPERLINK_ATTRIBUTES");
        // `MarkdownHighlighterColors.AUTO_LINK`.
        let colored = theme.scheme_attributes("MARKDOWN_AUTO_LINK").or_else(|| theme.scheme_attributes("HYPERLINK_ATTRIBUTES"));
        let shown = self.shown_characters(cx);
        let own = shown.iter().flat_map(|characters| self.web_links(characters.clone())).map(|link| {
            let console = self.console_link_key(&link).and_then(|key| theme.scheme_attributes(key));
            let attributes = console.or(if link.is_colored { colored } else { inactive });
            (link.range, attributes)
        });
        let is_shown = |range: &Range<usize>| shown.iter().any(|shown| range.start < shown.end && shown.start < range.end);
        let known = self.links.found.iter().filter(|link| is_shown(&link.range));
        let links = own.chain(known.map(|link| (link.range.clone(), inactive)));
        let painted = links
            .filter_map(|(range, attributes)| diagnostics::PaintedDiagnostic::new(&range, diagnostics::Folded::Hidden, attributes?, place));
        painted.collect()
    }

    /// The characters that show, with those [`near`] them, in order.
    fn shown_characters(&self, cx: &App) -> Vec<Range<usize>> {
        let metrics = self.metrics(cx);
        let line_height = metrics.line_height_px();
        let bounds = self.painted.get();
        // Before it is first painted, more than it will show.
        let height = if bounds.size.height > px(0.) { bounds.size.height } else { UNKNOWN_HEIGHT };
        let view = self.projection(cx);
        let shown = view.as_ref().map_or(&self.document, |view| &view.doc);
        let last = shown.line_count() - 1;
        let row = |y: Pixels| ((y / line_height).floor().max(0.) as usize).min(last);
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for row in row(self.scroll.y)..=row(self.scroll.y + height) {
            let (start, len) = (shown.char_index(row, 0), shown.line_len(row));
            let (from, to) = shown_columns(len, self.scroll.x, self.view_width(), &metrics);
            let characters = start + from.min(len)..start + to.min(len);
            let characters = view.as_ref().map_or(characters.clone(), |view| view.source_range(characters));
            let characters = near(&self.document, characters);
            match ranges.last_mut() {
                // With the line breaks between them.
                Some(last) if characters.start <= last.end + 2 => last.end = last.end.max(characters.end),
                _ => ranges.push(characters),
            }
        }
        ranges
    }
}

/// More than a screen's height.
const UNKNOWN_HEIGHT: Pixels = px(4000.);
