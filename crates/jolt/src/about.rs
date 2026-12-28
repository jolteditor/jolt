// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/AboutAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/AboutDialog.java

//! The About dialog: which Jolt this is, when and from what it was built, and what it runs on. What it copies says more.
//!
//! IntelliJ's names a build number, the Java runtime and the license it was bought with, of which there is nothing here.

mod libraries;

use chrono::{Datelike as _, Local, TimeZone as _};
use gpui::{
    App, AppContext as _, Context, FontWeight, IntoElement, Keystroke, ParentElement as _, Pixels, Render, SharedString, Styled as _,
    Window, div, img, px, size,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::hyperlink_label::HyperlinkLabel;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::selectable_text::{Selectable, SelectableKind};
use jolt_ui::text_metrics::{FontMetrics, TEXT_PANE_CARET_WIDTH};
use jolt_ui::wrapped_text::{self, Run, WrappedText};

use crate::updates;

/// `AppUIUtil.loadApplicationIcon`.
const ICON_SIZE: f32 = 60.;
/// The borders of `createCenterPanel`: `empty(20, 12, 0, 24)` around the icon and `empty(20, 0, 0, 20)` around the text.
const TOP: f32 = 20.;
const ICON_LEFT: f32 = 12.;
const ICON_RIGHT: f32 = 24.;
const TEXT_RIGHT: f32 = 20.;
/// The strut under the name, and `addEmptyLine`.
const NAME_GAP: f32 = 10.;
const EMPTY_LINE: f32 = 18.;
/// `JBFont.h3` is the label's font 3 bigger, and `JBFont.medium` 1 smaller.
const NAME_BIGGER: f32 = 3.;
const TEXT_SMALLER: f32 = 1.;

/// As in the NOTICE file.
const COPYRIGHT_START: i32 = 2026;
const COPYRIGHT_OWNER: &str = "The Jolt authors";
const WEBSITE: &str = "https://jolteditor.com";

fn message(key: &str, arguments: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, arguments, cx).unwrap_or_default()
}

/// `getBuildInfo`: the date, as the locale of English texts writes it, and of a canary the time too, as of a snapshot.
fn built(time: Option<i64>, with_time: bool) -> String {
    let Some(time) = time.and_then(|time| Local.timestamp_opt(time, 0).single()) else { return "Built from source".into() };
    time.format(if with_time { "Built on %B %-d, %Y at %H:%M" } else { "Built on %B %-d, %Y" }).to_string()
}

/// The lines under the name; the empty ones separate them.
fn lines(revision: Option<&str>, cx: &App) -> Vec<SharedString> {
    let mut lines = vec![built(updates::build_time(), updates::is_canary()).into()];
    lines.extend(revision.map(|revision| message("about.box.build.revision", &[revision], cx)));
    lines.push(SharedString::default());
    lines.push(format!("System: {}", crate::system::name()).into());
    lines.push(format!("Architecture: {}", crate::system::architecture()).into());
    lines
}

/// `getExtendedAboutText`: what the button copies.
fn extended_text(window: &Window, cx: &App) -> String {
    let revision = updates::short_commit().map(|_| updates::COMMIT);
    let mut text = vec![name().to_string()];
    text.extend(lines(revision, cx).into_iter().filter(|line| !line.is_empty()).map(String::from));
    text.extend(window.gpu_specs().map(|specs| graphics(&specs)));
    text.push(format!("Cores: {}", std::thread::available_parallelism().map_or(0, usize::from)));
    if cfg!(all(unix, not(target_os = "macos"))) {
        let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| "Undefined".into());
        text.push(format!("Current Desktop: {} ({})", variable("XDG_CURRENT_DESKTOP"), variable("XDG_SESSION_TYPE")));
    }
    text.push(String::new());
    text.join("\n")
}

/// What draws the windows, and its driver.
fn graphics(specs: &gpui::GpuSpecs) -> String {
    // Metal's is the version of macOS.
    let version = if cfg!(target_os = "macos") { "" } else { specs.driver_info.trim() };
    let driver = [specs.driver_name.trim(), version];
    let driver = driver.into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ");
    let software = if specs.is_software_emulated { ", without a graphics card" } else { "" };
    format!("Graphics: {} ({driver}{software})", specs.device_name)
}

/// `getFullApplicationName`.
fn name() -> SharedString {
    format!("{} {}", updates::product(), updates::VERSION).into()
}

fn icon() -> (&'static str, &'static [u8]) {
    if updates::is_canary() {
        ("jolt-canary", include_bytes!("../../../packaging/icon/jolt-canary.svg"))
    } else {
        ("jolt", include_bytes!("../../../packaging/icon/jolt.svg"))
    }
}

struct About {
    lines: Vec<SharedString>,
}

impl About {
    /// The name's font size, and that of the rest.
    fn font_sizes(cx: &App) -> (Pixels, Pixels) {
        let label = cx.theme().ui_font_size;
        (label + px(NAME_BIGGER), label - px(TEXT_SMALLER))
    }

    fn texts(&self, cx: &App) -> [Vec<Run>; 2] {
        let theme = cx.theme();
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: FontWeight::BOLD, ..font.clone() };
        [vec![Run::new(name(), bold, color)], vec![Run::new(self.lines.join("\n"), font, color)]]
    }

    fn powered_by(cx: &App) -> SharedString {
        message("about.box.powered.by", &[], cx)
    }

    fn copyright(cx: &App) -> SharedString {
        let (start, year) = (COPYRIGHT_START.to_string(), Local::now().year().to_string());
        let text = message("about.box.copyright", &[&start, &year, COPYRIGHT_OWNER], cx);
        // Not "2026–2026".
        if start == year { text.replace(&format!("{start}\u{2013}{year}"), &year).into() } else { text }
    }

    /// The width of the texts beside the icon, of which the widest gives the box its own, and the height of everything.
    fn size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let (name_size, text_size) = Self::font_sizes(cx);
        let [name, text] = self.texts(cx);
        let label = |runs: &[Run], size| wrapped_text::natural_width(runs, size, window, cx).ceil() + TEXT_PANE_CARET_WIDTH;
        let link = |text: SharedString| HyperlinkLabel::width_within(&text, text_size, window, cx);
        let widths = [label(&name, name_size), label(&text, text_size), link(Self::powered_by(cx)), link(Self::copyright(cx))];
        let family = &cx.theme().ui_font_family;
        let name_line = FontMetrics::new(family, name_size, FontWeight::BOLD, cx).height as f32;
        let line = FontMetrics::new(family, text_size, FontWeight::NORMAL, cx).height as f32;
        let height = name_line + NAME_GAP + self.lines.len() as f32 * line + EMPTY_LINE + 2. * line + EMPTY_LINE;
        (widths.into_iter().fold(0., f32::max), TOP + height.max(ICON_SIZE))
    }
}

impl Render for About {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, _) = self.size(window, cx);
        let (name_size, text_size) = Self::font_sizes(cx);
        let (name, svg) = icon();
        let icon = jolt_ui::drawing(name, svg, px(ICON_SIZE), window, cx).map(|icon| img(icon).size(px(ICON_SIZE)));
        let label =
            |id: &'static str, runs, size| WrappedText::new(runs, width, size).selectable(Selectable::new(id, SelectableKind::Label));
        let [name, text] = self.texts(cx);
        let powered_by = HyperlinkLabel::within("about-software", &Self::powered_by(cx)).font_size(text_size);
        let copyright = HyperlinkLabel::within("about-copyright", &Self::copyright(cx)).font_size(text_size);
        div()
            .size_full()
            .flex()
            .items_start()
            .pt(px(TOP))
            .child(div().flex_none().w(px(ICON_LEFT + ICON_SIZE + ICON_RIGHT)).pl(px(ICON_LEFT)).children(icon))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(label("about-name", name, name_size))
                    .child(div().flex_none().h(px(NAME_GAP)))
                    .child(label("about-text", text, text_size))
                    .child(div().flex_none().h(px(EMPTY_LINE)))
                    .child(powered_by.on_click(|_, window, cx| libraries::show(window, cx)))
                    .child(copyright.on_click(|_, _, cx| cx.open_url(WEBSITE))),
            )
    }
}

/// `AboutAction.perform`: over the active window. There is only one such dialog.
pub fn show(cx: &mut App) {
    let shown = cx.windows().into_iter().find(|window| {
        let title = window.downcast::<DialogWrapper>().and_then(|dialog| Some(dialog.read(cx).ok()?.title().clone()));
        title == Some(title_text(cx))
    });
    if let Some(shown) = shown {
        shown.update(cx, |_, window, _| window.activate_window()).ok();
        return;
    }
    // The window that the action came from is busy with it.
    cx.defer(|cx| {
        let parent = cx.active_window().or_else(|| cx.windows().first().copied());
        let opened = parent.and_then(|parent| parent.update(cx, |_, window, cx| open(window, cx)).ok());
        if opened.is_none() {
            log::error!("there is no window to show the About dialog over");
        }
    });
}

fn title_text(cx: &App) -> SharedString {
    message("about.popup.about.app", &[updates::product()], cx)
}

fn open(parent: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| About { lines: lines(updates::short_commit(), cx) });
    let (width, height) = view.read(cx).size(parent, cx);
    let copied = extended_text(parent, cx);
    let button = |text: SharedString| jolt_ui::mnemonic::replace_mnemonic_ampersand(&text.replace('_', "&"));
    let close = DialogButton::new(button(message("action.close", &[], cx)));
    let copy = DialogButton::default(button(message("button.copy.and.close", &[], cx)));
    let copy = copy.tooltip(message("description.copy.text.to.clipboard", &[], cx));
    const COPY: DialogResult = DialogResult::Button(1);
    // Only there, since the texts above have keys to copy what is selected in them (`createSouthPanel`).
    let copies = |key: &Keystroke| {
        let modifiers = key.modifiers;
        let is_one = modifiers.number_of_modifiers() == 1 && (modifiers.control || modifiers.platform);
        (key.key == "c" && is_one).then_some(COPY)
    };
    let options = DialogOptions {
        buttons: vec![close, copy],
        resizable: false,
        south_key: Some(std::rc::Rc::new(copies)),
        ..DialogOptions::new(title_text(cx), view, size(ICON_LEFT + ICON_SIZE + ICON_RIGHT + width + TEXT_RIGHT, height))
    };
    let closed = move |result: DialogResult, cx: &mut App| {
        if result == COPY {
            jolt_ui::clipboard::write(copied, cx);
        }
    };
    DialogWrapper::open(options, parent, closed, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_has_its_date() {
        let time = Local.with_ymd_and_hms(2026, 12, 7, 9, 5, 0).unwrap().timestamp();
        assert_eq!(built(Some(time), true), "Built on December 7, 2026 at 09:05");
        assert_eq!(built(Some(time), false), "Built on December 7, 2026");
        assert_eq!(built(None, true), "Built from source");
    }

    #[test]
    fn the_graphics_have_a_driver() {
        let specs = gpui::GpuSpecs {
            is_software_emulated: true,
            device_name: "llvmpipe".into(),
            driver_name: "llvmpipe".into(),
            driver_info: String::new(),
        };
        assert_eq!(graphics(&specs), "Graphics: llvmpipe (llvmpipe, without a graphics card)");
    }
}
