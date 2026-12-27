// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/codeInsight/daemon/impl/HighlightInfo.java
// - platform/analysis-impl/src/com/intellij/codeInsight/daemon/impl/UpdateHighlightersUtil.java (getLayer)
// - platform/analysis-impl/src/com/intellij/codeInsight/daemon/impl/BackgroundUpdateHighlightersUtil.java (getRangeToCreateHighlighter)
// - platform/analysis-api/src/com/intellij/lang/annotation/Annotation.java (getTextAttributes)
// - platform/analysis-api/src/com/intellij/codeHighlighting/HighlightDisplayLevel.kt
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/GotoNextErrorHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/TrafficLightRenderer.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorMarkupModelImpl.kt (TrafficLightButton, NavigationGroup, StatusComponentLayout)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorInspectionsActionToolbar.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorPainter.java (paintTextEffect, addHighlighterAfterEndOfLine)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/IterationState.java (LayerComparator)

//! The problems a language server found in the text: how they look in it, their marks in the error
//! stripe, their counts in the inspection widget, and going from one to the next.

use std::ops::Range;

use gpui::AnyElement;
use jolt_theme::{EffectType, TextAttributes};
use jolt_ui::ActionButton;
use jolt_ui::text_effect::{self, Effect};

use super::inspection_popup::{HighlightLevel, InspectionWidget};
use super::*;

/// How bad a problem is (`HighlightSeverity`), the least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// `TEXT_ATTRIBUTES`.
    Consideration,
    /// `GENERIC_SERVER_ERROR_OR_WARNING`.
    ServerProblem,
    WeakWarning,
    Warning,
    Error,
}

impl Severity {
    pub const DESCENDING: [Self; 5] = [Self::Error, Self::Warning, Self::WeakWarning, Self::ServerProblem, Self::Consideration];

    /// `HighlightSeverity.getName`, which settings are kept by.
    pub fn id(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
            Self::WeakWarning => "WEAK WARNING",
            Self::ServerProblem => "SERVER PROBLEM",
            Self::Consideration => "TEXT ATTRIBUTES",
        }
    }

    pub fn of_id(id: &str) -> Option<Self> {
        Self::DESCENDING.into_iter().find(|severity| severity.id() == id)
    }

    /// `getDisplayCapitalizedName`: `InspectionsBundle`'s `*.severity.capitalized`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::WeakWarning => "Weak Warning",
            Self::ServerProblem => "Server Problem",
            Self::Consideration => "Consideration",
        }
    }

    /// `getCountMessage`: `InspectionsBundle`'s `*.severity.count.message`.
    pub(super) fn count_message(self, count: usize) -> String {
        let name = self.name().to_lowercase();
        let plural = if count == 1 || self == Self::Consideration { "" } else { "s" };
        format!("{count} {name}{plural}")
    }

    /// Its text attributes' key (`HighlightInfoType`, `CodeInsightColors`).
    fn key(self) -> &'static str {
        match self {
            Self::Error => "ERRORS_ATTRIBUTES",
            Self::Warning => "WARNING_ATTRIBUTES",
            // `WEAK_WARNING_ATTRIBUTES`.
            Self::WeakWarning => "INFO_ATTRIBUTES",
            Self::ServerProblem => "GENERIC_SERVER_ERROR_OR_WARNING",
            Self::Consideration => "CONSIDERATION_ATTRIBUTES",
        }
    }

    /// `UpdateHighlightersUtil.getLayer`, `HighlighterLayer`.
    fn layer(self) -> i32 {
        match self {
            Self::Error => 5000,
            Self::Warning => 4000,
            Self::WeakWarning | Self::Consideration => 3750,
            Self::ServerProblem => 3000,
        }
    }

    /// `HighlightDisplayLevel`'s icon,
    /// or its outline where the text isn't fully analysed (`getRendererIconBySeverity`). A consideration has none.
    pub fn icon(self, full: bool) -> Option<&'static str> {
        Some(match (self, full) {
            (Self::Consideration, _) => return None,
            (Self::Error, true) => "expui/general/inspections/inspectionsError.svg",
            (Self::Error, false) => "expui/general/inspections/inspectionsErrorEmpty.svg",
            (_, true) => "expui/general/inspections/inspectionsWarning.svg",
            (_, false) => "expui/general/inspections/inspectionsWarningEmpty.svg",
        })
    }

    /// The icon's color (`HighlightDisplayLevelColorizedIcon.getColorFromAttributes`).
    pub fn icon_color(self, theme: &Theme) -> Hsla {
        theme
            .scheme_attributes(self.key())
            .and_then(|attributes| {
                attributes.error_stripe.or(attributes.effect_color).or(attributes.foreground).or(attributes.background).map(hsla)
            })
            .unwrap_or_else(gpui::black)
    }
}

/// What a problem says about its text besides its severity (`ProblemHighlightType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Unused,
    Deprecated,
}

/// A problem in the text (`HighlightInfo`).
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    /// Characters of the text.
    pub range: Range<usize>,
    pub severity: Severity,
    pub tag: Option<Tag>,
    /// HTML.
    pub tooltip: SharedString,
    /// `HighlightInfo.getDescription`.
    pub message: SharedString,
}

/// A problem of a file as a whole, which a banner tells of.
pub struct FileProblem {
    pub severity: Severity,
    pub fixes: Vec<crate::ContextAction>,
}

impl Diagnostic {
    /// `Annotation.getTextAttributes`.
    fn attributes<'a>(&self, theme: &'a Theme) -> Option<&'a TextAttributes> {
        theme.scheme_attributes(match self.tag {
            Some(Tag::Unused) => "NOT_USED_ELEMENT_ATTRIBUTES",
            Some(Tag::Deprecated) => "DEPRECATED_ATTRIBUTES",
            None => self.severity.key(),
        })
    }

    /// `HighlightInfo.getErrorStripeMarkColor`.
    fn stripe_color(&self, theme: &Theme) -> Option<Hsla> {
        let of = |attributes: Option<&TextAttributes>| attributes.and_then(|attributes| attributes.error_stripe);
        of(self.attributes(theme)).or_else(|| of(theme.scheme_attributes(self.severity.key()))).map(hsla)
    }

    /// `LspDiagnosticsSupport.createAnnotation`: an empty one at a line's end shows after it.
    fn after_end_of_line(&self, document: &Document) -> bool {
        let (line, column) = document.position_of(self.range.start.min(document.len_chars()));
        self.range.is_empty() && column == document.line_len(line)
    }

    /// The characters it highlights, or none at the end of the text (`getRangeToCreateHighlighter`):
    /// an empty one highlights the next character.
    fn highlighted(&self, document: &Document) -> Option<Range<usize>> {
        let len = document.len_chars();
        let (start, end) = (self.range.start.min(len), self.range.end.min(len));
        if start < end || self.after_end_of_line(document) {
            return Some(start..end);
        }
        (end < len).then_some(start..end + 1)
    }
}

/// Whether a highlighter shows on the placeholder if all of it is folded (`RangeHighlighterEx.isVisibleIfFolded`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Folded {
    Shown,
    Hidden,
}

/// Where characters show, and whether that is on a placeholder; or none if they don't.
pub(super) type Place<'a> = &'a dyn Fn(&Range<usize>, Folded) -> Option<(Span, bool)>;

/// A problem as a frame paints it, at visual positions.
#[derive(Clone)]
pub(super) struct PaintedDiagnostic {
    pub(super) span: Span,
    pub(super) after_end_of_line: bool,
    /// All of it is folded, so it changes the placeholder's look (`EditorPainter.getInnerHighlighterAttributes`). The
    /// others don't, even if they go on at both sides.
    on_placeholder: bool,
    pub(super) attributes: TextAttributes,
}

impl PaintedDiagnostic {
    /// Where it has a frame, and its color (`EffectType.BOXED`).
    pub(super) fn boxed(&self) -> Option<([Span; 1], Hsla)> {
        let is_boxed = self.attributes.effect_type == EffectType::Boxed && !self.on_placeholder && !self.after_end_of_line;
        Some(([self.span], hsla(self.attributes.effect_color.filter(|_| is_boxed)?)))
    }

    /// `attributes` over the characters `range`.
    pub(super) fn new(range: &Range<usize>, folded: Folded, attributes: &TextAttributes, place: Place) -> Option<Self> {
        let (span, on_placeholder) = place(range, folded)?;
        Some(Self { span, after_end_of_line: false, on_placeholder, attributes: attributes.clone() })
    }
}

/// Part of a line with an effect, in columns.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Segment {
    from: usize,
    to: usize,
    effect: Effect,
    color: Hsla,
}

/// `TextAttributesEffectsBuilder.EffectSlot`: a place shows one underline and one strikeout.
fn effect_of(effect_type: EffectType) -> Option<Effect> {
    Some(match effect_type {
        EffectType::LineUnderscore => Effect::LineUnderscore,
        EffectType::BoldLineUnderscore => Effect::BoldLineUnderscore,
        EffectType::WaveUnderscore => Effect::WaveUnderscore,
        EffectType::BoldDottedLine => Effect::BoldDottedUnderscore,
        EffectType::Strikeout => Effect::StrikeThrough,
        EffectType::Boxed | EffectType::Faded => return None,
    })
}

/// Adds `segment` where `segments`, those above it, leave its slot free (`slipUnder`), and outside of the columns `not_in`.
fn slip_under(segments: &mut Vec<Segment>, segment: Segment, not_in: &[Range<usize>]) {
    let strikes = |effect| effect == Effect::StrikeThrough;
    let above = segments.iter().filter(|other| strikes(other.effect) == strikes(segment.effect)).map(|other| (other.from, other.to));
    let mut taken: Vec<_> = above.chain(not_in.iter().map(|columns| (columns.start, columns.end))).collect();
    taken.sort_unstable();
    let mut from = segment.from;
    for (start, end) in taken.into_iter().chain([(segment.to, segment.to)]) {
        let to = start.min(segment.to);
        if from < to {
            segments.push(Segment { from, to, ..segment });
        }
        from = from.max(end);
    }
}

/// The inspection widget's sizes: `TrafficLightButton`'s `LEFT_RIGHT_INDENT` and
/// `INTER_GROUP_OFFSET`, its labels' gap between icon and text, and how much smaller their font is.
const LEFT_RIGHT_INDENT: f32 = 5.;
const INTER_GROUP_OFFSET: f32 = 6.;
const ICON_TEXT_GAP: f32 = 1.;
const FONT_SIZE_DELTA: f32 = if cfg!(windows) { 0. } else { 2. };
/// `ToolbarActionButton.getInsets`: the Previous button's left and right, and the Next button's.
const PREVIOUS_INSETS: (f32, f32) = (1., 2.);
const NEXT_INSETS: (f32, f32) = (1., 1.);

/// The border around a placeholder with a problem's background (`EditorPainter.paintFoldingBackground`).
const PLACEHOLDER_BORDER: Pixels = px(2.);

/// `iw.status.off`.
const STATUS_OFF: &str = "OFF";

impl Editor {
    /// Replaces the problems the text shows.
    pub fn set_diagnostics(&mut self, mut diagnostics: Vec<Diagnostic>, cx: &mut Context<Self>) {
        diagnostics.extend(self.own_diagnostics.iter().cloned());
        // `LayerComparator.HIGHER_FIRST`: the higher layer first, then the shorter.
        diagnostics.sort_by_key(|diagnostic| (std::cmp::Reverse(diagnostic.severity), diagnostic.range.len()));
        if *self.diagnostics != diagnostics {
            self.diagnostics = Rc::new(diagnostics);
            cx.notify();
        }
    }

    /// Replaces the problems that no language server found, which show with those of [`Self::set_diagnostics`].
    /// `fix` is for each of them.
    pub fn set_own_diagnostics(&mut self, own: Vec<Diagnostic>, fix: crate::ContextAction, cx: &mut Context<Self>) {
        self.own_fix = Some(fix);
        if own != self.own_diagnostics {
            let before = std::mem::replace(&mut self.own_diagnostics, own);
            let others = self.diagnostics.iter().filter(|diagnostic| !before.contains(diagnostic)).cloned().collect();
            self.set_diagnostics(others, cx);
        }
    }

    /// Sets the problems of the file as a whole (`HighlightInfo.isFileLevelAnnotation`): the widget counts them too, and their
    /// fixes can be chosen everywhere in the text.
    pub fn set_file_problems(&mut self, problems: Vec<FileProblem>, cx: &mut Context<Self>) {
        let is_same = |(a, b): (&FileProblem, &FileProblem)| {
            a.severity == b.severity && a.fixes.iter().map(|fix| &fix.text).eq(b.fixes.iter().map(|fix| &fix.text))
        };
        if self.file_problems.len() != problems.len() || !self.file_problems.iter().zip(&problems).all(is_same) {
            self.file_problems = problems;
            self.look_for_actions_again();
            cx.notify();
        }
    }

    /// The problems the text shows, the worst first.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// The same problems, whose place tells whether they have changed.
    pub fn shared_diagnostics(&self) -> Rc<Vec<Diagnostic>> {
        self.diagnostics.clone()
    }

    /// The problems follow the text (their highlighters are range markers).
    pub(super) fn move_diagnostics(&mut self, change: &crate::DocumentChange) {
        let follow = |diagnostic: &mut Diagnostic| {
            let moved = crate::apply_change(diagnostic.range.clone(), change);
            if let Some(range) = &moved {
                diagnostic.range = range.clone();
            }
            moved.is_some_and(|range| !range.is_empty() || diagnostic.range.is_empty())
        };
        if !self.diagnostics.is_empty() {
            Rc::make_mut(&mut self.diagnostics).retain_mut(follow);
            self.own_diagnostics.retain_mut(follow);
        }
    }

    /// The problems as they are painted, the topmost first. `folded_matches` are the placeholders with what was searched for.
    pub(super) fn painted_diagnostics(&self, folded_matches: Vec<Span>, place: Place, cx: &App) -> Vec<PaintedDiagnostic> {
        if let Some(sample) = &self.sample {
            return self.painted_marks(sample, place, cx);
        }
        if let Some(bold) = self.painted_bold(place) {
            return bold;
        }
        let found = cx.theme().scheme_attributes("TEXT_SEARCH_RESULT_ATTRIBUTES");
        let folded_matches = folded_matches.into_iter().filter_map(|span| {
            Some(PaintedDiagnostic { span, after_end_of_line: false, on_placeholder: true, attributes: found?.clone() })
        });
        // The link (`EditorColors.REFERENCE_HYPERLINK_COLOR` in `HighlighterLayer.HYPERLINK`) is above
        // the problems.
        let link = self
            .link()
            .and_then(|range| PaintedDiagnostic::new(&range, Folded::Hidden, cx.theme().scheme_attributes("CTRL_CLICKABLE")?, place));
        let problems = self.diagnostics.iter().filter_map(|diagnostic| {
            let range = diagnostic.highlighted(&self.document).filter(|range| !self.is_of_command(range))?;
            // `HighlightInfoType.VISIBLE_IF_FOLDED`.
            let is_shown = diagnostic.tag.is_none() && diagnostic.severity >= Severity::Warning && !range.is_empty();
            let folded = if is_shown { Folded::Shown } else { Folded::Hidden };
            let painted = PaintedDiagnostic::new(&range, folded, diagnostic.attributes(cx.theme())?, place)?;
            Some(PaintedDiagnostic { after_end_of_line: range.is_empty(), ..painted })
        });
        // The brackets are above all (`HighlighterLayer.LAST + 1`), the occurrences between the link and the problems.
        let occurrences = self.painted_occurrences(place, cx).into_iter().chain(self.painted_tags(place, cx));
        self.painted_braces(place, cx)
            .into_iter()
            .chain(folded_matches)
            .chain(link)
            .chain(occurrences)
            .chain(problems)
            .chain(self.painted_links(place, cx))
            .collect()
    }

    /// The problems that have marks: their characters, colors, layers and tooltips.
    #[allow(clippy::type_complexity)]
    pub(super) fn diagnostic_marks(&self, cx: &App) -> Vec<(Range<usize>, Hsla, i32, (Severity, SharedString))> {
        self.diagnostics
            .iter()
            .filter_map(|diagnostic| {
                let range = diagnostic.highlighted(&self.document)?;
                let problem = (diagnostic.severity, diagnostic.tooltip.clone());
                Some((range, diagnostic.stripe_color(cx.theme())?, diagnostic.severity.layer(), problem))
            })
            .collect()
    }

    /// `TrafficLightRenderer.getErrorCounts`: the severities that problems have, the worst first.
    pub(super) fn severity_counts(&self) -> Vec<(Severity, usize)> {
        let all = || {
            self.diagnostics.iter().map(|diagnostic| diagnostic.severity).chain(self.file_problems.iter().map(|problem| problem.severity))
        };
        let count = |severity| all().filter(|other| *other == severity).count();
        Severity::DESCENDING.into_iter().map(|severity| (severity, count(severity))).filter(|(_, count)| *count > 0).collect()
    }

    /// Whether a field has the inspection widget: only for problems worse than a typo (`ConditionalTrafficLightRenderer`).
    pub(super) fn field_has_status(&self) -> bool {
        self.field_bars && self.diagnostics.iter().any(|diagnostic| diagnostic.severity > Severity::Consideration)
    }

    /// The inspection widget (`EditorMarkupModelImpl.statusToolbar`) at the top of the stripe's side,
    /// or its icon alone while the caret is under it (`doUpdateTrafficLightVisibility`). Without
    /// problems it shows `InspectionsOK`: the analysis finished.
    pub(super) fn status_panel(&self, colors: StatusColors, gutter_width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let counts = self.severity_counts();
        let off = self.level == HighlightLevel::None;
        let full = self.inspected == Inspected::Fully && self.level == HighlightLevel::All;
        let icon_of = |severity: Severity| severity.icon(full).map(|icon| jolt_ui::icon(icon).stroke(severity.icon_color(theme)));
        let ok = if full { "expui/general/inspections/inspectionsOK.svg" } else { "expui/general/inspections/inspectionsOKEmpty.svg" };
        let mirrored = self.mirrored;
        let panel = div().absolute().top_0().when(mirrored, |d| d.left_0()).when(!mirrored, |d| d.right_0());

        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let font_size = theme.ui_font_size - px(FONT_SIZE_DELTA);
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx);
        let text_width = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, font_size, window)).ceil();
        let icon_size = f32::from(SMALL_STATUS_ICON);
        let height = f32::from(STATUS_ICON_SIZE);
        let labels: Vec<_> = counts.iter().map(|(severity, count)| (*severity, SharedString::from(count.to_string()))).collect();
        let content = if off {
            // Its status is a text alone (`withTextStatus`).
            2. * LEFT_RIGHT_INDENT + text_width(STATUS_OFF)
        } else if labels.is_empty() {
            height
        } else {
            let icon = |severity: Severity| if severity.icon(full).is_some() { icon_size } else { 0. };
            let labels: f32 = labels.iter().map(|(severity, text)| icon(*severity) + ICON_TEXT_GAP + text_width(text)).sum();
            2. * LEFT_RIGHT_INDENT + labels + INTER_GROUP_OFFSET * (counts.len() - 1) as f32
        };
        let (border, inset) = (f32::from(STATUS_TOOLBAR_BORDER), f32::from(STATUS_BUTTON_INSETS));
        // A field's has none (`AnalyzerStatus.withNavigation(false)`).
        let navigation = !counts.is_empty() && self.embedded.is_none();
        let buttons = if navigation { 2. * height + PREVIOUS_INSETS.0 + PREVIOUS_INSETS.1 + NEXT_INSETS.0 + NEXT_INSETS.1 } else { inset };
        let width = 2. * border + inset + content + buttons;

        // A diff editor's shows no toolbar (`isToolbarEnabled` off).
        let small = self.kind == EditorKind::Diff || InspectionWidget::get(cx).compact || {
            let bounds = self.painted.get();
            let caret = self.shown_caret(self.projection(cx).as_deref());
            let y = f32::from(self.metrics(cx).line_height_px()) * caret.line as f32 - f32::from(self.scroll.y);
            let text_left = if mirrored { f32::from(mirrored_text_inset(cx)) } else { gutter_width };
            let hints = self.hints_width_before(caret, cx);
            let x = text_left + self.metrics(cx).space_width * caret.column as f32 + hints - f32::from(self.scroll.x);
            let left = if mirrored { 0. } else { f32::from(bounds.size.width) - width };
            bounds.size.width > px(0.) && (0. ..height + 2. * (border + inset)).contains(&y) && (left..left + width).contains(&x)
        };
        if small {
            let icon = match counts.first() {
                _ if off => Some(jolt_ui::icon("expui/general/inspections/inspectionsTrafficOff.svg")),
                Some((severity, _)) => icon_of(*severity),
                None => Some(jolt_ui::icon(ok)),
            };
            let label = div().id("traffic-light").w(SMALL_STATUS_ICON).h(STATUS_ICON_SIZE).flex().items_center().children(icon);
            return panel.occlude().cursor_default().child(self.with_popup(label, px(0.), cx)).into_any_element();
        }

        let foreground =
            theme.scheme_color("ActionButton.iconTextForeground").unwrap_or_else(|| theme.color_or("Label.infoForeground", 0x808080));
        let baseline = metrics.label_baseline(0, height as i32);
        let look = div()
            .id("traffic-light-look")
            .h_full()
            .w(px(content))
            .flex()
            .flex_none()
            .rounded(colors.radius)
            .group_hover("traffic-light", move |style| style.bg(colors.hover))
            .group_active("traffic-light", move |style| style.bg(colors.pressed));
        let text_look = |text: SharedString| {
            div()
                .w(px(text_width(&text)))
                .flex_none()
                .whitespace_nowrap()
                .mt(metrics.top_for_baseline(baseline))
                .font_family(theme.ui_font_family.clone())
                .text_size(font_size)
                .line_height(metrics.line_height())
                .text_color(foreground)
                .child(text)
        };
        let look = if off {
            look.pl(px(LEFT_RIGHT_INDENT)).child(text_look(STATUS_OFF.into()))
        } else if labels.is_empty() {
            look.items_center().justify_center().child(jolt_ui::icon(ok))
        } else {
            look.pl(px(LEFT_RIGHT_INDENT)).gap(px(INTER_GROUP_OFFSET)).children(labels.into_iter().map(|(severity, text)| {
                div()
                    .flex()
                    .flex_none()
                    .h_full()
                    .gap(px(ICON_TEXT_GAP))
                    .child(div().h_full().flex().items_center().children(icon_of(severity)))
                    .child(text_look(text))
            }))
        };
        let button = |id: &'static str, icon: &'static str, forward: bool, insets: (f32, f32), cx: &mut Context<Self>| {
            div().flex_none().pl(px(insets.0)).pr(px(insets.1)).child(
                ActionButton::new(id, icon)
                    .size(STATUS_ICON_SIZE)
                    .radius(colors.radius)
                    .hover_background(colors.hover)
                    .pressed_background(colors.pressed)
                    .action(if forward { "GotoNextError" } else { "GotoPreviousError" }, Some("EditorInspectionsToolbar"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_handle.focus(window, cx);
                        this.goto_diagnostic(forward, window, cx);
                    })),
            )
        };
        panel
            .w(px(width))
            .h(STATUS_PANEL_SIZE)
            .p(STATUS_TOOLBAR_BORDER)
            .flex()
            .occlude()
            .cursor_default()
            .child(
                // `EditorInspectionsActionToolbar.paintComponent`: inside its border, over the caret
                // row and the text.
                div().absolute().inset(STATUS_TOOLBAR_BORDER).rounded(colors.radius).bg(colors.background),
            )
            .child(
                self.with_popup(div().id("traffic-light"), if navigation { px(0.) } else { STATUS_BUTTON_INSETS }, cx)
                    .group("traffic-light")
                    .flex_none()
                    .h_full()
                    .p(STATUS_BUTTON_INSETS)
                    .when(navigation, |d| d.pr_0())
                    .child(look),
            )
            .when(navigation, |panel| {
                panel.child(
                    div()
                        .flex()
                        .h_full()
                        .py(STATUS_BUTTON_INSETS)
                        .child(button("previous-error", "expui/general/chevronUp.svg", false, PREVIOUS_INSETS, cx))
                        .child(button("next-error", "expui/general/chevronDown.svg", true, NEXT_INSETS, cx)),
                )
            })
            .into_any_element()
    }

    /// The widget's hover and click on `label`, whose right inset is `right`: its popup.
    fn with_popup(&self, label: gpui::Stateful<gpui::Div>, right: Pixels, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let anchor = self.inspection.anchor.clone();
        let (this, shown) = (cx.weak_entity(), self.shows_inspection_popup());
        let watch = gpui::canvas(
            move |bounds, _, _| anchor.set(Bounds::new(bounds.origin, bounds.size - gpui::size(right, px(0.)))),
            move |_, _, window, _| {
                if shown {
                    // `cancelOnClickOutside`.
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            this.update(cx, |this, cx| this.hide_inspection_popup(cx)).ok();
                        }
                    });
                }
            },
        );
        label
            .relative()
            .child(watch.absolute().top_0().left_0().size_full())
            .on_hover(cx.listener(|this, inside: &bool, window, cx| this.on_inspection_hover(*inside, window, cx)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.hide_inspection_popup(cx);
                cx.emit(EditorEvent::ToggleProblems);
            }))
    }

    /// `GotoNextErrorHandler`: to the next or previous problem, the errors before anything milder
    /// (`isNextErrorActionGoesToErrorsFirst`), and round the text's end.
    pub(super) fn goto_diagnostic(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let caret = self.caret_offset();
        let len = self.document.len_chars();
        let all = [Severity::Consideration];
        let severities: &[Severity] = if InspectionWidget::get(cx).errors_first { &Severity::DESCENDING } else { &all };
        let found = severities.iter().find_map(|&least| {
            let positions = self.diagnostics.iter().filter(|diagnostic| diagnostic.severity >= least).map(|diagnostic| {
                let start = diagnostic.range.start.min(len);
                (start, diagnostic.range.end.min(len))
            });
            next_position(positions, caret, forward)
        });
        let Some((start, end)) = found else { return };
        self.secondary.clear();
        self.anchor = None;
        self.column_mode = false;
        if start != caret {
            self.caret = self.position_of(start);
            self.desired_x = None;
            self.layout.reveal(start);
            self.scroll_toward(self.caret, start > caret, cx);
        }
        for offset in [end, start] {
            let end = self.position_of(offset);
            let caret = std::mem::replace(&mut self.caret, end);
            self.scroll_to_caret(cx);
            self.caret = caret;
        }
        self.restart_blink(cx);
        cx.notify();
        // `error.navigation.show.tooltip`: all the problems at the caret, not only the one gone to.
        self.show_error_description(window, cx);
        // `ProblemsView.selectHighlighterIfVisible`.
        let at = |diagnostic: &&Diagnostic| (diagnostic.range.start.min(len), diagnostic.range.end.min(len)) == (start, end);
        if let Some(diagnostic) = self.diagnostics.iter().find(at) {
            cx.emit(EditorEvent::WentToProblem(diagnostic.clone()));
        }
    }

    /// The worst severity of the problems at `offset`, their ends included.
    pub(super) fn severity_at(&self, offset: usize) -> Option<Severity> {
        let at = |diagnostic: &&Diagnostic| {
            diagnostic.highlighted(&self.document).is_some_and(|range| (range.start..=range.end).contains(&offset))
        };
        self.diagnostics.iter().filter(at).map(|diagnostic| diagnostic.severity).max()
    }

    /// `DaemonCodeAnalyzerImpl.findHighlightsByOffset`: the problems at `offset`, their ends
    /// included, that are as bad as the worst there (`ide.tooltip.showAllSeverities` is off), as one
    /// (`HighlightInfo.createComposite`): the first's range and the tooltips, each once. A link there counts as less than any.
    pub(super) fn problem_at(&self, offset: usize, cx: &App) -> Option<(Range<usize>, SharedString)> {
        let at = |diagnostic: &&Diagnostic| {
            diagnostic.highlighted(&self.document).is_some_and(|range| (range.start..=range.end).contains(&offset))
        };
        let Some(worst) = self.severity_at(offset) else { return self.link_tooltip_at(offset, cx) };
        let mut found = self.diagnostics.iter().filter(at).filter(|diagnostic| diagnostic.severity == worst);
        let first = found.next()?;
        let mut tooltips = vec![first.tooltip.clone()];
        for diagnostic in found {
            if !tooltips.contains(&diagnostic.tooltip) {
                tooltips.push(diagnostic.tooltip.clone());
            }
        }
        Some((first.highlighted(&self.document)?, tooltips.join(jolt_ui::highlight_hover_popup::BORDER_LINE).into()))
    }
}

/// `GotoNextErrorHandler.isBetterThan`: the nearest of `positions` past `caret`, or the farthest
/// one the other way when there is none.
fn next_position(positions: impl Iterator<Item = (usize, usize)>, caret: usize, forward: bool) -> Option<(usize, usize)> {
    if forward {
        positions.min_by_key(|&(start, _)| (start <= caret, start))
    } else {
        positions.min_by_key(|&(start, _)| (start >= caret, std::cmp::Reverse(start)))
    }
}

/// The widget's colors (`EditorToolbarButtonLook`) and its buttons' radius.
#[derive(Clone, Copy)]
pub(super) struct StatusColors {
    pub background: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub radius: Pixels,
}

impl Frame {
    /// The problems on the placeholders of folded text, or the others, the topmost last.
    fn problems(&self, on_placeholders: bool) -> impl Iterator<Item = &PaintedDiagnostic> {
        self.diagnostics.iter().rev().filter(move |painted| painted.on_placeholder == on_placeholders)
    }

    /// `styles` with these problems' text colors, the topmost problem's over the others'.
    pub(super) fn with_diagnostic_colors(
        &self,
        mut styles: Vec<highlighting::Styled>,
        lines: Range<usize>,
        on_placeholders: bool,
    ) -> Vec<highlighting::Styled> {
        for painted in self.problems(on_placeholders) {
            let (start, end) = painted.span;
            let color = painted.attributes.foreground.map(hsla);
            let font_style = painted.attributes.font_style;
            let is_faded = highlighting::is_faded(&painted.attributes);
            if (color.is_some() || font_style != jolt_theme::FontStyle::Plain || is_faded)
                && start.line < lines.end
                && end.line >= lines.start
            {
                let index = |at: Position| self.document.char_index(at.line, at.column);
                styles = highlighting::restyled(styles, std::iter::once(index(start)..index(end)), color, font_style, is_faded);
            }
        }
        styles
    }

    /// The backgrounds of those of `placeholders` that have problems, the topmost one's (`paintFoldingBackground`). Gives
    /// the others.
    pub(super) fn paint_placeholder_problems(
        &self,
        mut placeholders: Vec<Row>,
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        (first, last): (usize, usize),
        window: &mut Window,
    ) -> Vec<Row> {
        let mut painted: Vec<Span> = Vec::new();
        for problem in self.diagnostics.iter().filter(|problem| problem.on_placeholder) {
            let Some(color) = problem.attributes.background.map(hsla) else { continue };
            let (start, end) = problem.span;
            let is_selected = self.selection.is_some_and(|selection| selection.0 <= start && end <= selection.1);
            if is_selected || painted.contains(&problem.span) || start.line > last || end.line < first {
                continue;
            }
            painted.push(problem.span);
            for row in self.rows(start, end, first, last, bounds, text_area, true, window) {
                placeholders.retain(|other| *other != row);
                let place = Bounds::from_corners(point(px(row.left), px(row.top)), point(px(row.right), px(row.bottom)));
                window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| {
                    window.paint_quad(fill(place, color));
                    if let Some(color) = self.scheme.color("FOLDED_TEXT_BORDER_COLOR").map(hsla) {
                        window.paint_quad(gpui::outline(place, color, gpui::BorderStyle::Solid).border_widths(PLACEHOLDER_BORDER));
                    }
                });
            }
        }
        placeholders
    }

    /// The backgrounds of the syntax and of the problems outside of placeholders, the topmost last.
    pub(super) fn paint_text_backgrounds(
        &self,
        syntax: &[highlighting::Styled],
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        first: usize,
        last: usize,
        window: &mut Window,
    ) {
        // One shape for each color (`HighlighterVisualModel`); a place after a line's end has its own.
        let mut styles: Vec<(Hsla, Vec<Row>)> = Vec::new();
        let mut after_ends = Vec::new();
        let mut add = |color: Hsla, rows: Vec<Row>| match styles.iter_mut().find(|(known, _)| *known == color) {
            Some((_, known)) => known.extend(rows),
            None => styles.push((color, rows)),
        };
        // The caret row goes over what a lexer tells (`HighlighterLayer.CARET_ROW`), but not over an annotator's, as Markdown's is.
        let is_annotated = self.source.syntax().is_some_and(|syntax| syntax.language().name.starts_with("markdown"));
        let covered = (self.colors.caret_row.is_some() && self.embedded.is_none() && !is_annotated).then_some(self.caret.line);
        for (range, color) in syntax.iter().filter_map(highlighting::Styled::filled) {
            let (start, end) = (self.document_position(range.start), self.document_position(range.end));
            let rows = self.rows(start, end, first, last, bounds, text_area, true, window);
            if covered != Some(start.line) || covered != Some(end.line) {
                add(color, rows);
            }
        }
        for painted in self.problems(false) {
            let Some(color) = painted.attributes.background.map(hsla) else { continue };
            let (start, end) = painted.span;
            if start.line > last || end.line < first {
                continue;
            }
            let mut rows = self.rows(start, end, first, last, bounds, text_area, true, window);
            if painted.after_end_of_line {
                rows.iter_mut().for_each(|row| row.right = row.left + self.metrics.space_width);
                after_ends.push((color, rows));
                continue;
            }
            add(color, rows);
        }
        for (color, rows) in styles.into_iter().chain(after_ends) {
            self.fill_rows(&rows, color, text_area, window);
        }
    }

    /// The effects of the problems and of `styles` on a line, under its text: `x_for_column` gives a column's place in
    /// the window (`EditorPainter.paintTextEffect`, at whole positions from the text area's left).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_effects(
        &self,
        problems: &[PaintedDiagnostic],
        styles: &[highlighting::Styled],
        line: usize,
        top: Pixels,
        text_x: Pixels,
        x_for_column: impl Fn(usize, bool) -> Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let len = self.document.line_len(line);
        let first = self.document.char_index(line, 0);
        // Only text has effects (`paintTextEffects` of a fragment), not a soft wrap's signs.
        let signs = self.wrap_columns(line);
        let mut placeholders: Vec<_> = self.placeholders(line..line + 1).into_iter().map(|at| at.start - first..at.end - first).collect();
        placeholders.extend(signs.iter().cloned());
        let mut segments = Vec::new();
        let mut after_end = Vec::new();
        for painted in problems {
            let (start, end) = painted.span;
            let Some((effect, color)) = effect_of(painted.attributes.effect_type).zip(painted.attributes.effect_color) else { continue };
            if start.line > line || end.line < line {
                continue;
            }
            let from = if start.line == line { start.column } else { 0 };
            let to = if end.line == line { end.column } else { len };
            let segment = Segment { from, to, effect, color: hsla(color) };
            if painted.after_end_of_line {
                after_end.push(segment);
            } else {
                slip_under(&mut segments, segment, if painted.on_placeholder { &signs } else { &placeholders });
            }
        }
        // The syntax's are the lowest.
        for (columns, kind, color) in highlighting::with_effects(styles, first, len) {
            if let Some(effect) = effect_of(kind) {
                slip_under(&mut segments, Segment { from: columns.start, to: columns.end, effect, color }, &placeholders);
            }
        }
        if segments.is_empty() && after_end.is_empty() {
            return;
        }
        let effect_metrics = text_effect::Metrics {
            family: &cx.theme().editor_font_family.clone(),
            font_size: self.font_size,
            font: self.metrics.font,
            descent: self.metrics.descent as f32,
        };
        let baseline = f32::from(top) as i32 as f32 + self.metrics.ascent as f32;
        let mut paint = |left: f32, right: f32, segment: Segment, window: &mut Window| {
            let (left, right) = (left.trunc(), right.trunc());
            let origin = f32::from(text_x);
            text_effect::paint(segment.effect, origin, left, right, baseline, segment.color, effect_metrics, window, cx);
        };
        for segment in segments {
            let left = f32::from(x_for_column(segment.from, segment.from < segment.to) - text_x);
            let right = f32::from(x_for_column(segment.to, false) - text_x);
            paint(left, right, segment, window);
        }
        // `paintEffectsAfterEndOfLine`.
        for segment in after_end {
            let left = f32::from(x_for_column(segment.from, true) - text_x);
            paint(left, left + self.metrics.space_width - 1., segment, window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_shows_where_none_above_it_does() {
        let of = |from, to, effect| Segment { from, to, effect, color: gpui::red() };
        let mut segments = Vec::new();
        slip_under(&mut segments, of(5, 8, Effect::WaveUnderscore), &[]);
        slip_under(&mut segments, of(10, 12, Effect::WaveUnderscore), &[]);
        slip_under(&mut segments, of(6, 11, Effect::StrikeThrough), &[]);
        slip_under(&mut segments, of(2, 14, Effect::LineUnderscore), &[]);
        let lines: Vec<_> = segments.iter().filter(|s| s.effect == Effect::LineUnderscore).map(|s| (s.from, s.to)).collect();
        assert_eq!(lines, [(2, 5), (8, 10), (12, 14)]);
        assert!(segments.contains(&of(6, 11, Effect::StrikeThrough)));
        slip_under(&mut segments, of(14, 20, Effect::LineUnderscore), &[13..15, 17..18]);
        let lines: Vec<_> = segments.iter().filter(|s| s.effect == Effect::LineUnderscore && s.from > 12).map(|s| (s.from, s.to)).collect();
        assert_eq!(lines, [(15, 17), (18, 20)]);
    }

    #[test]
    fn the_next_problem_is_past_the_caret_or_the_first() {
        let positions = || [(4, 6), (10, 12), (20, 25)].into_iter();
        assert_eq!(next_position(positions(), 4, true), Some((10, 12)));
        assert_eq!(next_position(positions(), 20, true), Some((4, 6)));
        assert_eq!(next_position(positions(), 10, false), Some((4, 6)));
        assert_eq!(next_position(positions(), 4, false), Some((20, 25)));
        assert_eq!(next_position(std::iter::empty(), 4, true), None);
    }
}
