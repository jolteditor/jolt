// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/IdeUpdateToolbarWidget.kt.

//! The main toolbar's update button (`IdeUpdateToolbarWidget`): it tells of a new version, then of its download, then offers to
//! restart. Its popup has what can be done with the version.

use std::rc::Rc;

use gpui::{App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, Window, div, px};
use jolt_theme::Insets;
use jolt_ui::list_popup::{CustomRow, ListEntry, ListItem, PopupChain};
use jolt_ui::pill_button::PillButton;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme as _, FontMetrics};

use super::{AppUpdate, Status};

/// `UpdateButtonWrapper`'s gaps beside the button.
const BUTTON_GAP: f32 = 10.;
/// `DownloadUpdateRenderer`: the panel's border above and below, and the icon with its gap.
const ROW_BORDER: f32 = 6.;
const ICON: f32 = 16.;
const ROW_ICON: &str = "expui/general/pluginUpdate.svg";
const ICON_GAP: f32 = 6.;

pub(crate) const DOWNLOAD: &str = "IdeUpdateToolbarWidget.DownloadUpdate";
pub(crate) const WHATS_NEW: &str = "IdeUpdateToolbarWidget.WhatsNew";
const OPTIONS: &str = "IdeUpdateToolbarWidget.Options";
pub(crate) const SKIP: &str = "IdeUpdateToolbarWidget.SkipThisUpdate";
pub(crate) const CONFIGURE: &str = "IdeUpdateToolbarWidget.ConfigureUpdates";
pub(crate) const REMIND_LATER: &str = "IdeUpdateToolbarWidget.RemindMeLater";

pub(crate) fn ide(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default()
}

fn action(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.ActionsBundle", key, &[], cx).unwrap_or_default()
}

/// `Status.buttonText`.
fn button_text(status: Status, product: &str, cx: &App) -> SharedString {
    match status {
        Status::None => SharedString::default(),
        Status::Available => ide("update.toolbar.widget.text", &[product], cx),
        Status::Downloading => ide("update.toolbar.widget.downloading.text", &[], cx),
        Status::Restart => ide("update.toolbar.widget.restart.text", &[], cx),
    }
}

/// The button's width with the gaps beside it, if it shows.
pub(crate) fn button_width(window: &Window, cx: &App) -> Option<f32> {
    let updates = AppUpdate::get(cx)?;
    let updates = updates.read(cx);
    let texts = [Status::Available, Status::Downloading, Status::Restart].map(|status| button_text(status, updates.product(), cx));
    (updates.status() != Status::None).then(|| PillButton::width(&texts, window, cx) + 2. * BUTTON_GAP)
}

/// The button, if there is an update. `on_dark` is for a light theme's dark toolbar; `on_click` gets the button's bounds.
pub(crate) fn button(
    on_dark: bool,
    on_click: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Option<gpui::AnyElement> {
    let updates = AppUpdate::get(cx)?;
    let (status, product) = (updates.read(cx).status(), updates.read(cx).product().clone());
    // `Status.buttonTooltip`.
    let tooltip = match status {
        Status::None => return None,
        Status::Available => Some("update.toolbar.widget.tooltip"),
        Status::Downloading => None,
        Status::Restart => Some("update.toolbar.widget.restart.tooltip"),
    };
    let text = |status| button_text(status, &product, cx);
    let button = PillButton::new("app-update", text(status))
        .prototypes([Status::Available, Status::Downloading, Status::Restart].map(text))
        .enabled(status != Status::Downloading)
        .on_dark(on_dark)
        .on_click(on_click);
    let area = div().id("app-update-area").flex_none().mx(px(BUTTON_GAP)).child(button);
    let tooltip = tooltip.map(|key| ide(key, &[], cx));
    Some(match tooltip {
        // The button's own (`setToolTipText`).
        Some(text) => {
            let tooltip = jolt_ui::help_tooltip::HelpTooltip::by_place(move |_, _| Some(text.clone().into()));
            tooltip.install_on(area, "app-update-tooltip", window, cx).into_any_element()
        }
        None => area.into_any_element(),
    })
}

/// Opens the popup with its top left at `origin` on the screen; `perform` gets the action chosen.
pub(crate) fn open(
    origin: gpui::Point<Pixels>,
    window: &Window,
    perform: impl Fn(&str, &mut App) + 'static,
    cx: &mut App,
) -> Option<PopupChain> {
    let updates = AppUpdate::get(cx)?;
    let updates = updates.read(cx);
    let versions = ide("update.toolbar.widget.download.versions", &[updates.version(), &updates.found()?.version.to_string()], cx);
    let download = download_row(versions, window, cx);
    let entries = move |group: Option<&str>, cx: &App| {
        let item = |id: &'static str, kind: &str| ListItem::new(id, action(&format!("{kind}.{id}.text"), cx));
        match group {
            Some(_) => vec![ListEntry::Item(item(SKIP, "action")), ListEntry::Separator, ListEntry::Item(item(CONFIGURE, "action"))],
            None => vec![
                ListEntry::Item(download.clone()),
                ListEntry::Item(item(WHATS_NEW, "action")),
                ListEntry::Item(item(OPTIONS, "group").submenu(true)),
                ListEntry::Item(item(REMIND_LATER, "action")),
            ],
        }
    };
    Some(PopupChain::open_groups(entries, origin, window, move |id, cx| perform(&id, cx), cx))
}

/// `DownloadUpdateRenderer`: the action's icon and text, and the versions under it.
fn download_row(versions: SharedString, window: &Window, cx: &App) -> ListItem {
    let theme = cx.theme();
    let title: SharedString = ide("updates.download.patch.button", &[], cx).replace('&', "").into();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    // `configListRendererFlexibleHeight`.
    let inner = theme.insets("Popup.Selection.innerInsets", Insets::new(0, 8, 0, 8));
    let side = f32::from(theme.px("Popup.Selection.leftRightInset", 8));
    let (left, right) = (side + f32::from(inner.left), side + f32::from(inner.right));
    let top = f32::from(inner.top) + ROW_BORDER;
    let line = metrics.height as f32;
    let text_width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
    let render = {
        let title = title.clone();
        let versions = versions.clone();
        move |selected: bool, _: &mut Window, cx: &mut App| {
            let theme = cx.theme();
            let name =
                if selected { theme.color_or("List.selectionForeground", 0xD1D3D9) } else { theme.color_or("List.foreground", 0xD1D3D9) };
            // `ContextHelp.FOREGROUND`.
            let info = theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91);
            let text = |text: &SharedString, y: f32, color: gpui::Hsla| {
                let top = px(y) + metrics.top_for_baseline(metrics.ascent);
                let line = div().absolute().left(px(left + ICON + ICON_GAP)).top(top).line_height(metrics.line_height());
                line.text_size(theme.ui_font_size).whitespace_nowrap().text_color(color).child(text.clone())
            };
            let icon = div().absolute().left(px(left)).top(px(top)).child(jolt_ui::icon(ROW_ICON));
            div()
                .relative()
                .size_full()
                .child(icon)
                .child(text(&title, top, name))
                .child(text(&versions, top + line, info))
                .into_any_element()
        }
    };
    let custom = CustomRow {
        height: top + 2. * line + ROW_BORDER + f32::from(inner.bottom),
        width: left + ICON + ICON_GAP + text_width(&title).max(text_width(&versions)) + right,
        // `List.selectionBackground`, as the list has it.
        selection: None,
        inset: None,
        background: None,
        render: Rc::new(render),
    };
    // With an icon of its own (`IdeUpdateToolbarWidget.DownloadUpdate`), for which the other rows keep room.
    ListItem { custom: Some(custom), ..ListItem::new(DOWNLOAD, title) }.icon(ROW_ICON)
}
