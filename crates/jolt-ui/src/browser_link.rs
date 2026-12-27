// Copyright 2000-2021 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/BrowserLink.kt.

//! A link to a page on the web, with an arrow after its text. Its context menu opens the page or copies its address.

use gpui::{
    App, ClickEvent, Context, ElementId, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Point, RenderOnce, SharedString, Styled as _, Window, div,
};

use crate::link_label::LinkLabel;
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};

const OPEN: &str = "OpenLinkInBrowser";
const COPY: &str = "CopyLinkAction";

/// Shows the menu of a link to `url`, which `menu` of `view` holds.
pub fn show_menu<V: 'static>(
    view: &mut V,
    menu: fn(&mut V) -> &mut ContextMenu,
    url: SharedString,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let item = |id: &'static str, key: &str, text: &'static str, icon: &'static str| {
        let text = ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or(text.into());
        MenuEntry::Item(MenuItem { icon: MenuIcon::Path(icon.into()), ..MenuItem::new(id, text) })
    };
    let entries = vec![
        item(OPEN, "action.text.open.link.in.browser", "Open Link in Browser", "expui/nodes/ppWeb.svg"),
        item(COPY, "action.text.copy.link.address", "Copy Link Address", "expui/general/copy.svg"),
    ];
    let chosen = move |_: &mut V, id: SharedString, _: &mut Window, cx: &mut Context<V>| match id.as_ref() {
        OPEN => cx.open_url(&url),
        _ => crate::clipboard::write(url.to_string(), cx),
    };
    ContextMenu::show(view, menu, entries, at, chosen, window, cx);
}

#[derive(IntoElement)]
pub struct BrowserLink {
    id: ElementId,
    text: SharedString,
    url: SharedString,
}

impl BrowserLink {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, url: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), url: url.into() }
    }

    /// The link itself, without its menu.
    pub fn label(id: impl Into<ElementId>, text: impl Into<SharedString>, url: impl Into<SharedString>) -> LinkLabel {
        let url = url.into();
        let open = move |_: &ClickEvent, _: &mut Window, cx: &mut App| cx.open_url(&url);
        LinkLabel::new(id, text).action().icon_after("expui/ide/externalLink.svg").on_click(open)
    }
}

impl RenderOnce for BrowserLink {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let menu = window.use_keyed_state((self.id.clone(), "menu"), cx, |_, _| ContextMenu::default());
        let url = self.url.clone();
        let shown = menu.read(cx).render(window);
        div()
            .flex_none()
            .child(Self::label(self.id, self.text, self.url))
            .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
                menu.update(cx, |menu, cx| show_menu(menu, |menu| menu, url.clone(), event.position, window, cx));
            })
            .children(shown)
    }
}
