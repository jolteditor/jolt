// Copyright 2000-2021 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/GitRebaseHelpPopupPanel.kt
// - plugins/git4idea/backend/src/rebase/GitRebaseDialog.kt (createOntoHelpButton, showRebaseHelpPopup)
// - platform/platform-api/src/com/intellij/ui/components/BrowserLink.kt

//! What `--onto` does, in a popup under the Rebase dialog (`GitRebaseHelpPopupPanel`): a picture of the branches before and
//! after, and a link to git's documentation, which Space opens.

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render, RenderImage, SharedString, Size, Styled as _, Window, div, img,
    point, px, size,
};
use jolt_ui::form_layout::COMPONENT_GAP;
use jolt_ui::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme as _, FontMetrics};

/// `GitBundle`'s texts.
const EXPLANATION: &str = "Rebase a branch based on one branch to another:";
const LINK_TEXT: &str = "git rebase on git-scm.com";
const AD_TEXT: &str = "Press Space to open external link";
const LINK: &str = "https://git-scm.com/docs/git-rebase";
/// `loadImage`'s size.
const IMAGE_SIZE: Size<f32> = Size { width: 274., height: 140. };
/// The gaps of the panel's own layout around its content (`FlowLayout`'s).
const FLOW_GAP: f32 = 5.;

/// `REBASE_BRANCH_IMG` in a light and a dark theme, each for a plain and for a HiDPI screen (`chooseImage`).
const IMAGES: [[&[u8]; 2]; 2] = [
    [include_bytes!("../images/rebase-branch.png"), include_bytes!("../images/rebase-branch@2x.png")],
    [include_bytes!("../images/rebase-branch-dark.png"), include_bytes!("../images/rebase-branch-dark@2x.png")],
];

/// The context menu of a `BrowserLink`.
const OPEN_LINK: &str = "OpenLinkInBrowser";
const COPY_LINK: &str = "CopyLinkAction";

struct Closed;

struct RebaseHelp {
    focus: FocusHandle,
    menu: ContextMenu,
    /// The picture, by its index in [`IMAGES`].
    image: RefCell<Option<([usize; 2], Option<Arc<RenderImage>>)>>,
    _keys: gpui::Subscription,
}

impl EventEmitter<Closed> for RebaseHelp {}

impl Focusable for RebaseHelp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `showRebaseHelpPopup`: under the dialog `parent`, whose texts its own start with (`showUnderneathOf(rootPane)`).
pub(crate) fn show(parent: &mut Window, cx: &mut App) {
    let help = cx.new(RebaseHelp::new);
    let content = RebaseHelp::size(parent, cx);
    let border = jolt_ui::popup_window::default_content_border(cx);
    let inset = 2. * jolt_ui::popup_window::border_inset(border);
    let content = size(content.width + inset, content.height + inset);
    // `calcHorizontalAlignment`: a component without insets.
    let theme = cx.theme();
    let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
    let left = theme.int("Popup.Selection.leftRightInset", 8) as f32 + f32::from(inner.left);
    let owner = parent.bounds();
    let origin = jolt_ui::popup_window::shown_at(point(owner.left() - px(left), owner.bottom()), border);
    let popup = jolt_ui::component_popup::ComponentPopup {
        bounds: Bounds::new(jolt_ui::popup_window::fitted(origin, content, parent, cx), content.map(px)),
        stays_when_inactive: false,
        dismissed: || Closed,
        closes: |_| true,
    };
    jolt_ui::component_popup::show(help, popup, parent, cx);
}

impl RebaseHelp {
    fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        // The panel's key listener, and the popup's Escape.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let Some(this) = this.upgrade() else { return };
            if !this.read(cx).focus.contains_focused(window, cx) || this.read(cx).menu.is_open() || event.keystroke.modifiers.modified() {
                return;
            }
            match event.keystroke.key.as_str() {
                "space" => cx.open_url(LINK),
                "tab" => window.focus_next(cx),
                "escape" => this.update(cx, |_, cx| cx.emit(Closed)),
                _ => return,
            }
            cx.stop_propagation();
        });
        Self { focus: cx.focus_handle(), menu: ContextMenu::default(), image: RefCell::default(), _keys: keys }
    }

    /// The rows' tops in the panel, each cell with the DSL's gap over and under it: the text, the picture and the link; then the
    /// panel's bottom.
    fn rows(window: &Window, cx: &App) -> [f32; 4] {
        let theme = cx.theme();
        let text = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
        let link = LinkLabel::size(LINK_TEXT, true, window, cx).1;
        let explanation = FLOW_GAP + COMPONENT_GAP;
        let image = explanation + text + 2. * COMPONENT_GAP;
        let below = image + IMAGE_SIZE.height + 2. * COMPONENT_GAP;
        [explanation, image, below, below + link + COMPONENT_GAP + FLOW_GAP]
    }

    fn size(window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let text = f32::from(java_string_width(EXPLANATION, &font, theme.ui_font_size, window));
        let link = LinkLabel::size(LINK_TEXT, true, window, cx).0 + 2. * ACTION_FOCUS_INSET;
        let width = text.max(link).max(IMAGE_SIZE.width) + 2. * FLOW_GAP;
        size(width, Self::rows(window, cx)[3] + jolt_ui::list_popup::ad_height(cx))
    }

    fn picture(&self, window: &Window, cx: &App) -> Option<Arc<RenderImage>> {
        let which = [usize::from(cx.theme().is_dark()), usize::from(window.scale_factor() > 1.)];
        let mut shown = self.image.borrow_mut();
        if shown.as_ref().is_none_or(|(shown, _)| *shown != which) {
            *shown = Some((which, jolt_ui::png_image(IMAGES[which[0]][which[1]])));
        }
        shown.as_ref().and_then(|(_, image)| image.clone())
    }

    /// `BrowserLink`'s menu.
    fn show_menu(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let item = |id: &'static str, text: &'static str, icon: &'static str| {
            MenuEntry::Item(MenuItem { icon: MenuIcon::Path(icon.into()), ..MenuItem::new(id, text) })
        };
        let entries = vec![
            item(OPEN_LINK, "Open Link in Browser", "expui/nodes/ppWeb.svg"),
            item(COPY_LINK, "Copy Link Address", "expui/general/copy.svg"),
        ];
        let chosen = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            OPEN_LINK => cx.open_url(LINK),
            _ => jolt_ui::clipboard::write(LINK.to_owned(), cx),
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, event.position, chosen, window, cx);
    }

    fn render_link(&self, top: f32, cx: &mut Context<Self>) -> AnyElement {
        let link = LinkLabel::new("git-rebase", LINK_TEXT).action().icon_after("expui/ide/externalLink.svg");
        div()
            .absolute()
            .left(px(FLOW_GAP + ACTION_FOCUS_INSET))
            .top(px(top))
            .child(link.on_click(|_: &ClickEvent, _, cx| cx.open_url(LINK)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, event, window, cx| this.show_menu(event, window, cx)))
            .into_any_element()
    }
}

impl Render for RebaseHelp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let [explanation, image, link, bottom] = Self::rows(window, cx);
        let width = Self::size(window, cx).width;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline(explanation as i32, metrics.height);
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let text = jolt_ui::form::text_at(EXPLANATION, FLOW_GAP, baseline, theme.ui_font_size, foreground, cx);
        let picture = self.picture(window, cx).map(|picture| {
            let (width, height) = (px(IMAGE_SIZE.width), px(IMAGE_SIZE.height));
            div().absolute().left(px(FLOW_GAP)).top(px(image)).child(img(picture).w(width).h(height))
        });
        let content = div()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .bg(theme.color_or("Panel.background", 0x191A1C))
            .child(text)
            .children(picture)
            .child(div().absolute().left_0().top(px(bottom)).child(jolt_ui::list_popup::render_ad(AD_TEXT.into(), width, cx)))
            .child(self.render_link(link, cx))
            .children(self.menu.render(window));
        jolt_ui::popup_window::bordered(jolt_ui::popup_window::default_content_border(cx), content)
    }
}
