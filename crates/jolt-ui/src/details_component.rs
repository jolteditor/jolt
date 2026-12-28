// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/DetailsComponent.java
// - platform/platform-api/src/com/intellij/openapi/ui/Banner.java

//! A page with the details of something chosen elsewhere (`DetailsComponent`). It can have a banner, which says in bold where the page
//! is and has links at its right. While nothing is chosen a text is in the middle instead.

use std::rc::Rc;

use gpui::{
    AnyView, App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};

use crate::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use crate::named_page::NamedPage;
use crate::text_metrics::{centered, java_string_width};
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme as _, FontMetrics};

/// The banner's border, from the top, left, bottom and right.
const BANNER: (f32, f32, f32, f32) = (2., 12., 2., 4.);
/// What is at the right of each of its words.
const WORD_GAP: f32 = 5.;
/// The gaps around the links (`FlowLayout`).
const LINK_GAP: f32 = 2.;
/// `RelativeFont.HUGE`: twice larger.
const HUGE: f32 = 1.09 * 1.09;
/// `UIUtil.PANEL_REGULAR_INSETS`, over and under the content, and at its sides.
const CONTENT_INSETS: (f32, f32) = (8., 12.);

/// A link in the banner (`Action`).
#[derive(Clone)]
pub struct BannerAction {
    pub text: SharedString,
    pub tooltip: Option<SharedString>,
    /// It shows only while it is.
    pub enabled: bool,
    run: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl BannerAction {
    pub fn new(text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { text: text.into(), tooltip: None, enabled: true, run: Rc::new(run) }
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

pub struct DetailsComponent {
    /// Whether it has the banner, and the insets around the content that go with it (`setDetailsModeEnabled`).
    has_banner: bool,
    prefix: Vec<SharedString>,
    text: Vec<SharedString>,
    actions: Vec<BannerAction>,
    least_banner_height: f32,
    content: Option<AnyView>,
    empty_text: SharedString,
}

impl DetailsComponent {
    pub fn new(has_banner: bool) -> Self {
        Self {
            has_banner,
            prefix: Vec::new(),
            text: Vec::new(),
            actions: Vec::new(),
            least_banner_height: 0.,
            content: None,
            empty_text: SharedString::default(),
        }
    }

    /// The words before those of the content (`setPrefix`).
    pub fn set_prefix(&mut self, prefix: Vec<SharedString>, cx: &mut Context<Self>) {
        self.prefix = prefix;
        cx.notify();
    }

    /// Where the content is, a word for each step.
    pub fn set_text(&mut self, text: Vec<SharedString>, cx: &mut Context<Self>) {
        self.text = text;
        cx.notify();
    }

    pub fn set_actions(&mut self, actions: Vec<BannerAction>, cx: &mut Context<Self>) {
        self.actions = actions;
        cx.notify();
    }

    /// What it shows, none for the text that says there is nothing.
    pub fn set_content(&mut self, content: Option<AnyView>, cx: &mut Context<Self>) {
        self.content = content;
        cx.notify();
    }

    pub fn content(&self) -> Option<&AnyView> {
        self.content.as_ref()
    }

    pub fn set_empty_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.empty_text = text.into();
        cx.notify();
    }

    /// `setBannerMinHeight`.
    pub fn set_least_banner_height(&mut self, height: f32, cx: &mut Context<Self>) {
        self.least_banner_height = height;
        cx.notify();
    }

    fn banner(&self, window: &Window, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let family = &theme.ui_font_family;
        let bold = FontWeight::BOLD;
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let words: Vec<&SharedString> = self.prefix.iter().chain(&self.text).filter(|_| self.content.is_some()).collect();
        // Each word and each step between two of them: the text, its size and weight.
        let sign = SharedString::from("\u{203A}");
        let labels: Vec<(SharedString, gpui::Pixels, FontWeight)> = words
            .iter()
            .enumerate()
            .flat_map(|(index, word)| {
                let step = (index > 0).then(|| (sign.clone(), theme.ui_font_size * HUGE, FontWeight::NORMAL));
                step.into_iter().chain([((*word).clone(), theme.ui_font_size, bold)])
            })
            .collect();
        let metrics = |size, weight| FontMetrics::new(family, size, weight, cx);
        // The panel with the words takes its least height from its last one, as they are all in the center of its `BorderLayout`.
        let text_height = labels.last().map_or(0, |(_, size, weight)| metrics(*size, *weight).height) as f32;
        let shown: Vec<&BannerAction> = self.actions.iter().filter(|action| action.enabled).collect();
        let link_height = metrics(theme.ui_font_size, bold).height as f32;
        let links_height = 2. * LINK_GAP + if shown.is_empty() { 0. } else { link_height };
        let height = (text_height.max(links_height) + BANNER.0 + BANNER.2).max(self.least_banner_height);
        let room = height - BANNER.0 - BANNER.2;
        let mut x = BANNER.1;
        let labels = labels.into_iter().map(|(text, size, weight)| {
            let metrics = metrics(size, weight);
            let font = gpui::Font { weight, ..crate::fonts::ui_font(family) };
            let width = f32::from(java_string_width(&text, &font, size, window));
            let label = div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(metrics.label_baseline(BANNER.0 as i32, room as i32)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(font)
                .text_size(size)
                .text_color(color)
                .child(text);
            x += width + WORD_GAP;
            label
        });
        let labels: Vec<_> = labels.collect();
        let links = shown.into_iter().enumerate().map(|(index, action)| {
            let run = action.run.clone();
            let id = SharedString::from(format!("banner-action-{index}"));
            let link = LinkLabel::new(id.clone(), action.text.clone()).action().bold().on_click(move |_, window, cx| run(window, cx));
            let link = div().flex_none().ml(px(LINK_GAP)).px(px(ACTION_FOCUS_INSET)).child(link);
            match action.tooltip.clone() {
                Some(tooltip) => crate::help_tooltip::tipped(id, tooltip, link).into_any_element(),
                None => link.into_any_element(),
            }
        });
        let links = div().absolute().right(px(BANNER.3 + LINK_GAP)).top(px(BANNER.0 + LINK_GAP)).flex().children(links);
        div().relative().flex_none().w_full().h(px(height)).overflow_hidden().children(labels).child(links)
    }

    /// The width it needs at least, as far as is known (`getMinimumSize`): a [`NamedPage`]'s, or that of the longest word of the text
    /// shown while there is no page.
    pub fn least_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let word = |word: &str| f32::from(java_string_width(word, &font, theme.ui_font_size, window));
        let content = match &self.content {
            Some(page) => match page.clone().downcast::<NamedPage>() {
                Ok(page) => page.read(cx).least_width(window, cx),
                Err(page) => page.downcast::<Self>().map_or(0., |page| page.read(cx).least_width(window, cx)),
            },
            None => self.empty_text.split_whitespace().map(word).fold(0., f32::max),
        };
        content + if self.has_banner { 2. * CONTENT_INSETS.1 } else { 0. }
    }

    /// The text in the middle, whose lines break where there is no room for them.
    fn nothing(&self) -> impl IntoElement + use<> {
        let text = self.empty_text.clone();
        crate::size_aware(move |size, window, cx| {
            let theme = cx.theme();
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            let runs = vec![Run::new(text, font, theme.color_or("Label.foreground", 0xD1D3D9))];
            let font_size = theme.ui_font_size;
            let (width, height) = (f32::from(size.width), f32::from(size.height));
            let mut lines = wrapped_text::layout(&runs, width, font_size, false, window, cx);
            let top = centered(height, wrapped_text::height(&lines));
            for line in &mut lines {
                let left = centered(width, line.natural_width());
                line.pieces.iter_mut().for_each(|piece| piece.x += left);
            }
            let text = WrappedText::new(runs, width, font_size).laid_out(lines);
            div().relative().size_full().overflow_hidden().child(div().absolute().left_0().top(px(top)).child(text))
        })
    }
}

impl Render for DetailsComponent {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.content.clone() {
            Some(content) => content.into_any_element(),
            None => self.nothing().into_any_element(),
        };
        let content = div().flex_1().min_h_0().w_full().child(content);
        let content = content.when(self.has_banner, |content| content.py(px(CONTENT_INSETS.0)).px(px(CONTENT_INSETS.1)));
        let banner = self.has_banner.then(|| self.banner(window, cx));
        div().size_full().flex().flex_col().children(banner).child(content).debug_selector(|| "details-component".into())
    }
}
