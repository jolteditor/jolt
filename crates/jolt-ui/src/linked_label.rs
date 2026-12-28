// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBLabel.java (setCopyable, setIconWithAlignment)
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanelUi.java (createWarningHtmlText)

//! A label with an icon at its top and lines of text with links in them (a `JBLabel` with HTML).

use std::rc::Rc;

use gpui::{App, ClickEvent, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::selectable_text::{Selectable, SelectableKind};
use crate::wrapped_text::{Run, WrappedText, natural_width};
use crate::{ActiveTheme as _, icon};

/// The icon's size, and `JLabel.getIconTextGap`.
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 4.;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A part of a line.
pub enum LabelPart {
    Text(SharedString),
    Link(SharedString, ClickHandler),
}

#[derive(IntoElement)]
pub struct LinkedLabel {
    id: SharedString,
    icon: SharedString,
    lines: Vec<Vec<LabelPart>>,
}

impl LinkedLabel {
    pub fn new(id: impl Into<SharedString>, icon: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon: icon.into(), lines: Vec::new() }
    }

    pub fn line(mut self, parts: Vec<LabelPart>) -> Self {
        self.lines.push(parts);
        self
    }

    /// The width it needs to show its lines whole.
    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        ICON_SIZE + ICON_GAP + Self::text_width(&self.runs(cx), window, cx)
    }

    /// With the pixel that a text pane has for its caret.
    fn text_width(runs: &[Run], window: &Window, cx: &App) -> f32 {
        natural_width(runs, cx.theme().ui_font_size, window, cx) + 1.
    }

    /// Its text, a run for each part and for each line's end.
    fn runs(&self, cx: &App) -> Vec<Run> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let text = theme.color_or("Label.foreground", 0xD1D3D9);
        let link = theme.color_or("Link.activeForeground", 0x548AF7);
        let mut runs = Vec::new();
        for parts in &self.lines {
            if !runs.is_empty() {
                runs.push(Run::new("\n", font.clone(), text));
            }
            runs.extend(parts.iter().map(|part| match part {
                LabelPart::Text(shown) => Run::new(shown.clone(), font.clone(), text),
                LabelPart::Link(shown, _) => Run::new(shown.clone(), font.clone(), link),
            }));
        }
        runs
    }
}

impl LabelPart {
    pub fn link(text: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self::Link(text.into(), Box::new(on_click))
    }

    /// A message (`IdeBundle.message`) with its `{0}`, `{1}`… replaced by parts.
    pub fn message(text: &str, mut arguments: Vec<Vec<LabelPart>>) -> Vec<LabelPart> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some((index, after)) = rest[start + 1..].split_once('}') else { break };
            let Some(argument) = index.parse::<usize>().ok().and_then(|index| arguments.get_mut(index)) else { break };
            if start > 0 {
                parts.push(Self::Text(rest[..start].to_owned().into()));
            }
            parts.append(argument);
            rest = after;
        }
        if !rest.is_empty() {
            parts.push(Self::Text(rest.to_owned().into()));
        }
        parts
    }
}

impl RenderOnce for LinkedLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = cx.theme().ui_font_size;
        let runs = self.runs(cx);
        let width = Self::text_width(&runs, window, cx);
        // A link for each run, told by its place.
        let mut links = Vec::new();
        let mut handlers = Vec::new();
        for (line, parts) in self.lines.into_iter().enumerate() {
            if line > 0 {
                links.push(None);
            }
            for part in parts {
                links.push(match part {
                    LabelPart::Text(_) => None,
                    LabelPart::Link(_, on_click) => {
                        handlers.push(on_click);
                        Some(SharedString::from((handlers.len() - 1).to_string()))
                    }
                });
            }
        }
        let open = move |link: &SharedString, window: &mut Window, cx: &mut App| {
            if let Some(handler) = link.parse::<usize>().ok().and_then(|index| handlers.get(index)) {
                handler(&ClickEvent::default(), window, cx);
            }
        };
        let text = WrappedText::new(runs, width, size)
            .links(links, Rc::new(open))
            .selectable(Selectable::new(SharedString::from(format!("{}-text", self.id)), SelectableKind::Label));
        div()
            .flex_none()
            .flex()
            .gap(px(ICON_GAP))
            .child(div().flex_none().size(px(ICON_SIZE)).child(icon(self.icon)))
            // The text's view clips what a line drawn at its left edge covers outside it.
            .child(div().flex_none().overflow_hidden().child(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_links_into_a_message() {
        let link = |text: &'static str| LabelPart::link(text, |_, _, _| {});
        let text = |parts: Vec<LabelPart>| -> Vec<String> {
            let text = |part| match part {
                LabelPart::Text(text) => text.to_string(),
                LabelPart::Link(text, _) => format!("<{text}>"),
            };
            parts.into_iter().map(text).collect()
        };
        let parts =
            LabelPart::message("{0} and {1} clash.", vec![vec![link("A"), LabelPart::Text(", ".into()), link("B")], vec![link("2 more")]]);
        assert_eq!(text(parts), ["<A>", ", ", "<B>", " and ", "<2 more>", " clash."]);
        assert_eq!(text(LabelPart::message("None {x}", Vec::new())), ["None {x}"]);
    }

    struct Shown {
        followed: Vec<&'static str>,
    }

    impl gpui::Render for Shown {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let link = |name: &'static str| LabelPart::link(name, cx.listener(move |this, _, _, _| this.followed.push(name)));
            let first = vec![LabelPart::Text("Both ".into()), link("Generate"), LabelPart::Text(" and ".into()), link("Extract")];
            LinkedLabel::new("label", "expui/status/warning.svg").line(first).line(vec![link("Settings")])
        }
    }

    #[gpui::test]
    fn follows_links_and_copies_text(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let (shown, mut cx) = cx.add_window_view(|_, _| Shown { followed: Vec::new() });
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        for (x, y) in [(60., 8.), (30., 8.), (165., 8.), (40., 25.)] {
            cx.simulate_click(gpui::point(px(x), px(y)), Default::default());
            cx.run_until_parked_with_frame();
        }
        assert_eq!(shown.read_with(cx, |shown, _| shown.followed.clone()), ["Generate", "Extract", "Settings"]);
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a cmd-c" } else { "ctrl-a ctrl-c" });
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some("Both Generate and Extract\nSettings"));
    }
}
