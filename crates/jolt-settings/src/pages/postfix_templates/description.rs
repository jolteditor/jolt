// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixDescriptionPanel.kt.

//! What the selected template does: a sentence, and code before and after it.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px, size};
use jolt_editor::Editor;
use jolt_editor::postfix::{Description, Example};
use jolt_ui::documentation_pane::HtmlText;
use jolt_ui::form::text_at;
use jolt_ui::splitter::Splitter;
use jolt_ui::{ActiveTheme, FontMetrics};
use serde_json::json;

use crate::storage::AppProperties;
use crate::text::message;

const BUNDLE: &str = "messages.CodeInsightBundle";
/// The key and default of the divider's place.
const PROPORTION_KEY: &str = "PostfixDescriptionPanel.VERTICAL_DIVIDER_PROPORTION";
const PROPORTION: f32 = 0.25;
/// The gaps of a row (`SpacingConfiguration.verticalComponentGap`), which are around the text and over a label.
const ROW_GAP: f32 = 6.;
/// `UIUtil.LARGE_VGAP`: over each example.
const EXAMPLE_TOP: f32 = 12.;
/// `minimumSize = Dimension(-1, 60)`, and the splitter's.
const MINIMUM: f32 = 60.;
/// The border of the code.
const BORDER: f32 = 1.;

struct Code {
    editor: Entity<Editor>,
    /// The size that shows all of it, with its border.
    whole: Size<f32>,
}

/// `PostfixDescriptionPanel`.
#[derive(Default)]
pub(super) struct DescriptionPanel {
    text: SharedString,
    examples: Vec<Code>,
}

fn line_height(cx: &App) -> f32 {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32
}

/// `GridBagLayout`: the heights of the two examples in `area`, theirs if everything fits, else the least ones, with half of
/// what is left for each.
fn shared_out(area: Size<f32>, preferred: [Size<f32>; 2]) -> [f32; 2] {
    let fits = preferred.iter().all(|size| size.width <= area.width) && preferred[0].height + preferred[1].height <= area.height;
    let base = if fits { preferred.map(|size| size.height) } else { [EXAMPLE_TOP + MINIMUM; 2] };
    let share = ((area.height - base[0] - base[1]) / 2.).trunc();
    base.map(|height| (height + share).max(0.))
}

impl DescriptionPanel {
    /// `reset`: shows a template's, or what is there to see if there is none.
    pub fn show(&mut self, description: Option<Description>, window: &mut Window, cx: &mut Context<Self>) {
        let empty = |part: &str, cx: &mut App| message(BUNDLE, &format!("templates.postfix.settings.category.{part}"), cx).to_string();
        let description = description.unwrap_or_else(|| Description {
            text: empty("text", cx),
            before: Example::parse(&empty("before", cx), "before.txt"),
            after: Example::parse(&empty("after", cx), "after.txt"),
        });
        self.examples = [description.before, description.after]
            .iter()
            .map(|example| {
                let editor = cx.new(|cx| Editor::usage_example(example, window, cx));
                let text = editor.read(cx).whole_size(cx);
                let around = size(f32::from(jolt_ui::scrollbar::THICKNESS) + 2. * BORDER, 2. * BORDER);
                Code { editor, whole: text + around }
            })
            .collect();
        self.text = description.text.into();
        cx.notify();
    }

    /// The least size of both parts, one over the other.
    fn minimum_heights(cx: &App) -> (f32, f32) {
        (2. * ROW_GAP + line_height(cx), 2. * (EXAMPLE_TOP + MINIMUM))
    }

    /// Its preferred size (`Splitter.getPreferredSize`), with the text on one line.
    pub fn preferred_size(&self, cx: &App) -> Size<f32> {
        let above = Self::example_top(cx);
        let width = self.examples.iter().map(|code| code.whole.width).fold(MINIMUM, f32::max);
        let height = self.examples.iter().map(|code| above + code.whole.height).sum::<f32>();
        size(width, Self::minimum_heights(cx).0 + 1. + height)
    }

    /// What is over the code of an example, with its label.
    fn example_top(cx: &App) -> f32 {
        EXAMPLE_TOP + ROW_GAP + line_height(cx)
    }

    fn render_examples(&self, area: Size<f32>, cx: &mut App) -> gpui::AnyElement {
        let [before, after] = self.examples.as_slice() else { return div().into_any_element() };
        let labels = ["border.title.before", "border.title.after"].map(|key| message(BUNDLE, key, cx));
        let theme = cx.theme();
        let above = Self::example_top(cx);
        let heights = shared_out(area, [before, after].map(|code| size(code.whole.width, above + code.whole.height)));
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline((EXAMPLE_TOP + ROW_GAP) as i32, metrics.height);
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let border = theme.color_or("Borders.color", 0x26282C);
        let background = jolt_ui::hsla(theme.editor_scheme().default_background());
        let examples = [before, after].into_iter().zip(labels).zip(heights).map(|((code, label), height)| {
            let code = div()
                .absolute()
                .top(px(above))
                .left_0()
                .w_full()
                .h(px((height - above).max(0.)))
                .border_1()
                .border_color(border)
                .bg(background)
                .child(code.editor.clone());
            let label = text_at(label, 0., baseline, theme.ui_font_size, color, cx);
            div().relative().flex_none().w_full().h(px(height)).overflow_hidden().child(label).child(code)
        });
        div().size_full().flex().flex_col().children(examples).into_any_element()
    }
}

impl Render for DescriptionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = cx.theme().color_or("Panel.background", 0x191A1C);
        let text = self.text.clone();
        let text = jolt_ui::size_aware(move |area, _: &mut Window, _: &mut App| {
            let text = HtmlText::new(text.clone(), f32::from(area.width), background);
            div().size_full().overflow_hidden().pt(px(ROW_GAP)).child(text).into_any_element()
        });
        let this = cx.weak_entity();
        let examples = jolt_ui::size_aware(move |area, _: &mut Window, cx: &mut App| {
            let area = area.map(f32::from);
            this.upgrade().map_or_else(|| div().into_any_element(), |this| this.update(cx, |this, cx| this.render_examples(area, cx)))
        });
        let proportion = AppProperties::get(PROPORTION_KEY).and_then(|value| value.as_f64()).map_or(PROPORTION, |value| value as f32);
        let (first, second) = Self::minimum_heights(cx);
        Splitter::new("postfix-description", true, proportion, text, examples)
            .minimum_sizes(first, second)
            .on_moved(|proportion, _| AppProperties::set(PROPORTION_KEY, json!(proportion)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_share_the_height() {
        // The reference's: five lines each, then five and seven.
        let of_lines = |lines: f32, width: f32| size(width, 35. + 22. * lines + 2.);
        assert_eq!(shared_out(size(299., 345.), [of_lines(5., 233.), of_lines(5., 225.)]), [172., 172.]);
        assert_eq!(shared_out(size(299., 345.), [of_lines(5., 225.), of_lines(7., 225.)]), [150., 194.]);
        assert_eq!(shared_out(size(200., 345.), [of_lines(5., 225.), of_lines(7., 225.)]), [172., 172.]);
        assert_eq!(shared_out(size(299., 300.), [of_lines(5., 225.), of_lines(7., 225.)]), [150., 150.]);
    }
}
