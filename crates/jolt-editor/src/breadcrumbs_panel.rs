// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsPanel.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsXmlWrapper.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/PsiBreadcrumbs.java
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/PsiCrumb.java
// - platform/platform-api/src/com/intellij/ui/components/breadcrumbs/Crumb.java (moveEditorCaretTo, select)
// - json/backend/src/com/intellij/json/breadcrumbs/JsonBreadcrumbsProvider.java (getContextActions)
// - plugins/yaml/backend/src/breadcrumbs/YAMLBreadcrumbsInfoProvider.java (getContextActions)
// - xml/impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeBreadcrumbsPresentationProvider.java

//! The bar above or below an editor with what its caret is in.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{Context, Entity, MouseButton, MouseDownEvent, SharedString, Subscription, Task, WeakEntity, Window, div, px};
use jolt_syntax::{Crumb, CrumbPart, json_name, json_pointer, yaml_name};
use jolt_ui::ActiveTheme as _;
use jolt_ui::breadcrumbs::{self, Breadcrumbs};
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuItem};

use crate::{Editor, EditorSettings};

/// How long the caret and the text rest before the crumbs follow (`myQueue`).
const DELAY: Duration = Duration::from_millis(200);

const COPY_NAME: &str = "copyQualifiedName";
const COPY_POINTER: &str = "copyJsonPointer";
const COPY_KEY: &str = "copyKey";

/// `BreadcrumbsXmlWrapper`.
pub struct BreadcrumbsPanel {
    editor: WeakEntity<Editor>,
    crumbs: Vec<Crumb>,
    /// How often they were set: the mouse isn't over new ones before it moves.
    times_set: usize,
    /// The one last pressed (`Breadcrumbs.selected`).
    selected: Option<usize>,
    /// Whether they follow the caret's next move (`myUserCaretChange`). A click leaves this off when its release finds the
    /// caret where the press put it.
    follows_caret: bool,
    /// The caret and the version of the text's tree that they were last asked for.
    seen: (usize, Option<(u64, bool)>),
    update: Option<Task<()>>,
    menu: ContextMenu,
    _subscriptions: [Subscription; 2],
}

impl BreadcrumbsPanel {
    pub fn new(editor: &Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(editor, |this, editor, cx| this.editor_changed(&editor, cx)),
            cx.observe_global::<EditorSettings>(Self::queue_update),
        ];
        let mut panel = Self {
            editor: editor.downgrade(),
            crumbs: Vec::new(),
            times_set: 0,
            selected: None,
            follows_caret: true,
            seen: Self::state_of(editor.read(cx)),
            update: None,
            menu: ContextMenu::default(),
            _subscriptions: subscriptions,
        };
        panel.queue_update(cx);
        panel
    }

    fn state_of(editor: &Editor) -> (usize, Option<(u64, bool)>) {
        (editor.caret_offset(), editor.document().syntax().map(jolt_syntax::Syntax::version))
    }

    fn editor_changed(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (caret, version) = Self::state_of(editor.read(cx));
        let before = std::mem::replace(&mut self.seen, (caret, version));
        let follows = before.0 != caret && std::mem::replace(&mut self.follows_caret, true);
        if follows || before.1 != version {
            self.queue_update(cx);
        }
    }

    /// `queueUpdate`: sets them anew once nothing has changed for a while.
    pub fn queue_update(&mut self, cx: &mut Context<Self>) {
        self.update = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let found = this.update(cx, |this, cx| {
                let editor = this.editor.upgrade()?;
                let editor = editor.read(cx);
                let (document, caret) = (editor.document().clone(), editor.caret_offset());
                // The editor tells when the tree is there.
                (!document.needs_parsing()).then(|| cx.background_spawn(async move { document.crumbs(caret) }))
            });
            let Ok(Some(found)) = found else { return };
            let found = found.await;
            this.update(cx, |this, cx| this.set_crumbs(found, cx)).ok();
        }));
    }

    /// `setCrumbs`.
    fn set_crumbs(&mut self, crumbs: Vec<Crumb>, cx: &mut Context<Self>) {
        self.crumbs = crumbs;
        self.selected = None;
        self.times_set += 1;
        cx.notify();
    }

    /// The texts shown, with the one that was pressed, for the debug port.
    pub fn shown(&self) -> (Vec<String>, Option<usize>) {
        (self.crumbs.iter().map(text_of).collect(), self.selected)
    }

    /// `itemSelected`, for the press of a button and for its release.
    fn select(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(crumb) = self.crumbs.get(index) else { return };
        self.selected = Some(index);
        let modifiers = window.modifiers();
        let selection = (modifiers.shift || modifiers.platform).then(|| crumb.range.clone());
        let caret = self.editor.update(cx, |editor, cx| {
            editor.go_to_crumb(crumb.start, selection, cx);
            editor.caret_offset()
        });
        // `caretPositionChanged` only comes if it moved.
        let caret = caret.unwrap_or(self.seen.0);
        self.follows_caret = std::mem::replace(&mut self.seen.0, caret) != caret;
        cx.notify();
    }

    /// `Crumb.getContextActions`: what a crumb of a JSON or YAML file copies, by the item.
    fn copied(&self, index: usize, cx: &gpui::App) -> Vec<(&'static str, String)> {
        let Some(language) = self.editor.upgrade().and_then(|editor| Some(editor.read(cx).document().syntax()?.language().name)) else {
            return Vec::new();
        };
        let parts: Vec<CrumbPart> = self.crumbs[..=index].iter().map(|crumb| crumb.part.clone()).collect();
        if !matches!(parts[index], CrumbPart::Key(_) | CrumbPart::Item(_)) {
            return Vec::new();
        }
        match language {
            "json" => vec![(COPY_NAME, json_name(&parts)), (COPY_POINTER, json_pointer(&parts))],
            "yaml" => Some(yaml_name(&parts)).filter(|name| !name.is_empty()).map(|name| (COPY_KEY, name)).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// Shows the menu of a crumb if it has one.
    fn show_menu(&mut self, index: usize, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let copied = self.copied(index, cx);
        let entries = copied.iter().map(|&(id, _)| {
            // `json.copy.to.clipboard` with `JsonQualifiedNameKind`, `YAMLBreadcrumbsInfoProvider.copy.key.to.clipboard`.
            let text = match id {
                COPY_NAME => "Copy qualified name to clipboard",
                COPY_POINTER => "Copy JSON pointer to clipboard",
                _ => "Copy key to clipboard",
            };
            MenuEntry::Item(MenuItem { enabled: true, unported: false, ..MenuItem::new(id, text) })
        });
        let entries: Vec<MenuEntry> = entries.collect();
        if entries.is_empty() {
            return false;
        }
        let choose = move |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if let Some((_, name)) = copied.iter().find(|(item, _)| *item == id.as_ref()) {
                jolt_ui::clipboard::write(name.clone(), cx);
            }
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, at, choose, window, cx);
        true
    }

    /// The bar, above the editor or below it.
    pub fn bar(panel: &Entity<Self>, above: bool, cx: &gpui::App) -> impl IntoElement + use<> {
        let line = cx.theme().scheme_color("BREADCRUMBS_BORDER_COLOR").unwrap_or_default();
        let bar = div().w_full().flex_none().border_color(line).child(panel.clone());
        if above { bar.border_b_1() } else { bar.border_t_1() }
    }
}

/// The text without line breaks, which aren't drawn.
fn text_of(crumb: &Crumb) -> String {
    crumb.text.replace(['\n', '\r'], "")
}

impl Render for BreadcrumbsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tags: Vec<Option<&str>> = self
            .crumbs
            .iter()
            .map(|crumb| match &crumb.part {
                CrumbPart::Tag(tag) => Some(tag.as_str()),
                _ => None,
            })
            .collect();
        let mut colors = crate::editor::tag_crumb_colors(&tags, cx).into_iter();
        let look = breadcrumbs::editor_look(cx.theme());
        let crumbs = self.crumbs.iter().map(|crumb| {
            let mut shown = breadcrumbs::Crumb::new(text_of(crumb));
            if let Some(tooltip) = &crumb.tooltip {
                shown = shown.tooltip(tooltip.clone());
            }
            match colors.next().flatten() {
                Some(color) => shown.look(color.look(look.clone())),
                None => shown,
            }
        });
        let (pressed, asked) = (cx.weak_entity(), cx.weak_entity());
        let row = Breadcrumbs::new(("breadcrumbs", self.times_set), crumbs.collect())
            .editor_colors(cx.theme())
            .selected(self.selected)
            .on_select(move |index, window, cx| _ = pressed.update(cx, |this, cx| this.select(index, window, cx)))
            .on_context_menu(move |index, at, window, cx| {
                asked.update(cx, |this, cx| this.show_menu(index, at, window, cx)).unwrap_or_default()
            });
        div()
            .id("breadcrumbs-bar")
            .w_full()
            .flex()
            .overflow_x_scroll()
            // Only a wheel or swipe sideways scrolls it: there is no bar for the other direction (`JBMouseWheelListener`).
            .restrict_scroll_to_axis()
            // The gutter hears of the rest (`MouseEventAdapter`).
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let position = event.position;
                    this.editor.update(cx, |editor, cx| editor.popup_beside_gutter(position, window, cx)).ok();
                    cx.stop_propagation();
                }),
            )
            .child(row)
            .children(self.menu.render(window))
            .min_h(px(0.))
    }
}
