// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/platform/lang/lsWidget/impl/LanguageServiceWidget.kt
// - platform/lang-api/src/com/intellij/platform/lang/lsWidget/LanguageServiceWidgetItem.kt
// - platform/lsp/src/api/lsWidget/LspClientWidgetItem.kt
// - platform/lsp-impl/src/impl/lsWidget/LspWidgetInternalServiceImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/TextPanel.kt (WithIconAndArrows)

//! The status bar's widget for language servers: an icon for each one of the current file, with a
//! dot for its state, and a popup that lists them all and restarts or stops them.

use std::rc::Rc;

use gpui::{
    App, Bounds, Context, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Styled as _, Window, div, px,
};
use jolt_lsp::State;

use jolt_ui::icons::{file_types, nodes};
use jolt_ui::list_popup::{InlineButton, ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};
use jolt_ui::{ActiveTheme as _, FontMetrics, IconRow, icon, icon_row, live_indicator, warning_badge};

use crate::language_servers::{Service, lang_message};
use crate::status_bar::{framed, text_at_baseline, widget_insets};
use crate::workbench::Workbench;

/// `maxIconsInStatusBar`.
const MAX_ICONS: usize = 4;
/// The `EmptyIcon` between two icons.
const ICON_SEPARATOR: f32 = 3.;
/// `WithIconAndArrows.GAP`.
const ICON_TEXT_GAP: f32 = 2.;
/// The popup's minimum width.
const MIN_WIDTH: f32 = 300.;

/// The widget in the status bar.
pub(crate) struct StatusIcon {
    /// Whether each icon shown is of a crashed server.
    icons: Vec<bool>,
    badge: Option<Hsla>,
    text: String,
    tooltip: String,
    on_click: Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>,
}

/// The dot for a state (`addLivenessBadge`): one that isn't ready yet wins over one that runs.
fn badge<'a>(services: impl Iterator<Item = &'a Service> + Clone, cx: &App) -> Option<Hsla> {
    let any = |state| services.clone().any(|service| service.state == state);
    if any(State::Initializing) {
        Some(warning_badge(cx.theme()))
    } else if any(State::Running) {
        Some(live_indicator(cx.theme()))
    } else {
        None
    }
}

impl StatusIcon {
    /// `WithIconAndArrows.paintComponent`, its text and icon centered.
    pub(crate) fn render(
        self,
        id: impl Into<ElementId>,
        height: i32,
        metrics: &FontMetrics,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::AnyElement {
        let theme = cx.theme();
        let foreground = jolt_ui::current_theme::status_bar::widget_foreground(theme);
        // Dark enough icons would be too noisy in light themes.
        let color = if theme.is_dark() { foreground } else { jolt_ui::color_util::shift(foreground, 1. / 0.7) };
        let icons =
            self.icons.iter().map(|&crashed| icon(file_types::JSON_OBJECT).tint(color).marked(crashed.then_some(nodes::ERROR_MARK)));
        let icons: IconRow = icon_row(icons.collect(), px(ICON_SEPARATOR)).badge(self.badge);
        let size = icons.size(cx).map(f32::from);
        // Without a text the icon starts at the inset; beside one, both are centered around it.
        let (icon_x, text_x) = if self.text.is_empty() {
            (0., 0.)
        } else {
            let half = ((size.width + ICON_TEXT_GAP) / 2.).floor();
            ((size.width / 2.).floor() - half, (size.width / 2.).floor() + half)
        };
        let insets = widget_insets(theme);
        let insets = (insets.left + insets.right) as f32;
        let text_width =
            jolt_ui::text_metrics::java_string_width(&self.text, &window.text_style().font(), crate::status_bar::font(cx).0, window);
        let width = (insets + f32::from(text_width) + size.width).max(height as f32) - insets;
        let content = div()
            .relative()
            .w(px(width))
            .h_full()
            .child(div().absolute().left(px(icon_x)).top(px((height / 2) as f32 - (size.height / 2.).floor())).child(icons))
            .child(div().absolute().left(px(text_x)).top_0().child(text_at_baseline(self.text.into(), metrics.string_y(height), metrics)));
        let on_click = self.on_click;
        let id = id.into();
        let item = jolt_ui::with_bounds(div(), move |bounds, window, cx| on_click(*bounds, window, cx)).id(id.clone());
        let item = jolt_ui::help_tooltip::HelpTooltip::new(self.tooltip).install_on(item, id, window, cx);
        framed(item, height, content.into_any_element(), cx).into_any_element()
    }
}

/// What the popup's rows and buttons do, by the run of the server.
fn choice(what: &str, run: usize) -> String {
    format!("{what}:{run}")
}

/// The servers as rows (`createActionGroup`).
fn rows(services: &[Service], cx: &App) -> Vec<ListEntry> {
    let lsp = |key: &str| ActionTexts::message("messages.LspBundle", key, &[], cx).unwrap_or_default();
    let row = |service: &Service| {
        let text = match service.state {
            State::Initializing => lang_message("language.services.widget.item.initializing", &[&service.name], cx),
            State::Running => service.name.clone().into(),
            State::ShutdownNormally => lang_message("language.services.widget.item.shutdown.normally", &[&service.name], cx),
            State::ShutdownUnexpectedly => lang_message("language.services.widget.item.shutdown.unexpectedly", &[&service.name], cx),
        };
        let crashed = service.state == State::ShutdownUnexpectedly;
        let button = |what: &str, key: &str, icon: &'static str| InlineButton {
            id: choice(what, service.run).into(),
            text: lsp(key),
            icon: icon.into(),
            more: Vec::new(),
        };
        let mut buttons = Vec::new();
        if crashed && service.has_error_output {
            buttons.push(button("errors", "action.OpenLspErrorOutputAction.text", "expui/status/error.svg"));
        }
        // `createStopOrRestartAction`: another file's server is stopped.
        buttons.push(if service.for_file || crashed {
            button("restart", "action.RestartLspServerAction.text", "actions/stopAndRestart.svg")
        } else {
            button("stop", "action.StopLspServerAction.text", "actions/stopAndRestart.svg")
        });
        ListEntry::Item(ListItem {
            badge: badge(std::iter::once(service), cx),
            mark: crashed.then_some(nodes::ERROR_MARK),
            buttons,
            ..ListItem::new(choice("service", service.run), text).icon(file_types::JSON_OBJECT)
        })
    };
    let (current, others): (Vec<_>, Vec<_>) = services.iter().partition(|service| service.for_file);
    let mut rows = vec![ListEntry::Header(lang_message("language.services.widget.section.running.on.current.file", &[], cx))];
    if current.is_empty() {
        rows.push(ListEntry::Item(ListItem::new("none", lang_message("language.services.widget.no.services", &[], cx)).enabled(false)));
    }
    rows.extend(current.into_iter().map(row));
    if !others.is_empty() {
        rows.push(ListEntry::Header(lang_message("language.services.widget.section.running.on.other.files", &[], cx)));
        rows.extend(others.into_iter().map(row));
    }
    rows.push(ListEntry::Separator);
    // It would search the plugins that can be installed, which Jolt has none of yet.
    let more = ListItem::new("more", lang_message("language.services.widget.more.languages", &[], cx));
    rows.push(ListEntry::Item(more.unported()));
    rows
}

impl Workbench {
    fn language_services(&self, cx: &App) -> Vec<Service> {
        let file = self.editors.read(cx).active_file(cx);
        self.language_servers.read(cx).services(file.as_ref().filter(|file| file.local).map(|file| file.path.as_path()))
    }

    /// The widget (`getWidgetState`), if there are any servers.
    pub(crate) fn language_services_widget(&self, cx: &mut Context<Self>) -> Option<StatusIcon> {
        let services = self.language_services(cx);
        if services.is_empty() {
            return None;
        }
        let current: Vec<&Service> = services.iter().filter(|service| service.for_file).collect();
        let shown = if current.len() <= MAX_ICONS { current.len() } else { MAX_ICONS - 1 };
        let badge = if current.is_empty() { badge(services.iter(), cx) } else { badge(current.iter().copied(), cx) };
        let tooltip = if current.is_empty() {
            lang_message("language.services.widget", &[], cx).to_string()
        } else {
            let names: Vec<_> = current.iter().map(|service| format!("- {}", service.name)).collect();
            let text = lang_message("language.services.widget.tooltip.running.on.current.file.list", &[&names.join("<br>")], cx);
            text.trim_start_matches("<html>").trim_end_matches("</html>").to_owned()
        };
        let this = cx.weak_entity();
        Some(StatusIcon {
            icons: match current.is_empty() {
                true => vec![false],
                false => current[..shown].iter().map(|service| service.state == State::ShutdownUnexpectedly).collect(),
            },
            badge,
            text: if current.len() > MAX_ICONS { format!("+{}", current.len() - shown) } else { String::new() },
            tooltip,
            on_click: Rc::new(move |bounds, window, cx| {
                this.update(cx, |this, cx| this.show_language_services(bounds.origin, window, cx)).ok();
            }),
        })
    }

    fn show_language_services(&mut self, origin: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let rows = rows(&self.language_services(cx), cx);
        let title = lang_message("language.services.widget", &[], cx);
        let style = ListStyle { rises: true, speed_search: true, min_width: MIN_WIDTH, ..Default::default() };
        ContextMenu::show_list_with(
            self,
            |this| &mut this.context_menu,
            Some(title),
            rows,
            origin,
            style,
            |this, id, window, cx| {
                let Some((what, run)) = id.split_once(':').and_then(|(what, run)| Some((what, run.parse().ok()?))) else { return };
                match what {
                    "restart" => this.language_servers.update(cx, |servers, cx| servers.restart(run, cx)),
                    "stop" => this.language_servers.update(cx, |servers, cx| servers.stop(run, cx)),
                    "errors" => this.open_error_output(run, window, cx),
                    // Without a settings page of its own, a server's row does nothing.
                    _ => {}
                }
            },
            window,
            cx,
        );
    }

    /// `openLspServerErrorOutput`, in a temporary file rather than one that is only in memory.
    fn open_error_output(&mut self, run: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, output)) = self.language_servers.read(cx).error_output(run) else { return };
        let title = ActionTexts::message("messages.LspBundle", "server.error.output.editor.tab.name", &[&name], cx).unwrap_or_default();
        let folder = std::env::temp_dir().join("jolt");
        let file = folder.join(format!("{title}.txt"));
        match std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, output)) {
            Ok(()) => self.editors.update(cx, |editors, cx| editors.open(file, window, cx)),
            Err(error) => log::error!("cannot show the error output of {name}: {error}"),
        }
    }
}
