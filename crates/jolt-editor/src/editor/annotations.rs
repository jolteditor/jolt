// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (getProviderAtPoint, mouseMoved,
//   fireEventToTextAnnotationListeners, processClose, updateCursorAtMousePointer)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/InlineDiffFromAnnotation.java (mouseMoved, removeDiff)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateActionGroup.java (revalidateMarkupInAllEditors)

//! The mouse over the annotations in the gutter, and the editors that show some.

use std::any::Any;
use std::rc::Rc;

use gpui::{
    App, Context, Div, Entity, Global, Modifiers, MouseButton, MouseUpEvent, Pixels, Point, Styled as _, WeakEntity, Window, div, px,
};

use super::{Editor, EditorEvent};
use crate::annotation::{AnnotatedLine, AnnotationProvider};
use crate::gutter::{GutterArea, GutterLayout};
use crate::markup::RangeHighlighter;

/// The editors that show annotations from a provider.
#[derive(Default)]
struct AnnotatedEditors(Vec<WeakEntity<Editor>>);

impl Global for AnnotatedEditors {}

/// The editors that show annotations from a provider (`EditorFactory.getAllEditors` with `getAnnotationPresentation`).
pub fn annotated_editors(cx: &mut App) -> Vec<Entity<Editor>> {
    let mut editors = std::mem::take(&mut cx.default_global::<AnnotatedEditors>().0);
    editors.retain(|editor| editor.upgrade().is_some_and(|editor| editor.read(cx).annotation_provider().is_some()));
    let shown = editors.iter().filter_map(WeakEntity::upgrade).collect();
    cx.default_global::<AnnotatedEditors>().0 = editors;
    shown
}

/// What the mouse over the annotations marks in the text.
#[derive(Default)]
pub(super) struct AnnotationHover {
    /// `myCurrentLine`.
    line: Option<usize>,
    /// Whether the mouse is over a line's texts, which can be clicked.
    on_text: bool,
    marks: Vec<RangeHighlighter>,
}

impl Editor {
    /// Shows what a provider tells about the lines in the gutter.
    pub fn annotate(&mut self, provider: Rc<dyn AnnotationProvider>, cx: &mut Context<Self>) {
        let annotation = provider.annotation(cx);
        self.set_annotation(Some(annotation), cx);
        if let Some(shown) = &mut self.annotation {
            shown.provider = Some(provider);
        }
        self.register_annotated(cx);
    }

    /// Notes the editor for [`annotated_editors`].
    pub(super) fn register_annotated(&self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let editors = &mut cx.default_global::<AnnotatedEditors>().0;
        if !editors.contains(&this) {
            editors.push(this);
        }
    }

    pub fn annotation_provider(&self) -> Option<Rc<dyn AnnotationProvider>> {
        self.annotation.as_ref()?.provider.clone()
    }

    /// The provider, if it is a `T`.
    pub fn annotated_by<T: AnnotationProvider>(&self) -> Option<Rc<T>> {
        let provider: Rc<dyn Any> = self.annotation_provider()?;
        provider.downcast().ok()
    }

    /// Asks the provider again what the columns show (`revalidateMarkup`).
    pub fn refresh_annotation(&mut self, cx: &mut Context<Self>) {
        if let Some(provider) = self.annotation_provider() {
            self.annotate(provider, cx);
        }
    }

    /// The annotated line that a line shown is, if it is one (`AnnotationPresentation.getAnnotationLine`).
    fn annotated_line(&self, line: usize) -> Option<usize> {
        self.annotation.as_ref().and_then(|shown| shown.annotated_line(line))
    }

    /// How far a point over the gutter is from where the first column would start if the gutter weren't mirrored: IntelliJ
    /// takes the mouse's place as it is (`getProviderAtPoint`, `mouseIsInsideAnnotationArea`).
    fn annotations_x(&self, at: Point<Pixels>, cx: &App) -> Option<f32> {
        self.gutter_area(at, cx)?;
        let bounds = self.painted.get();
        let left = if self.mirrored { bounds.right() - px(self.gutter(cx).width) } else { bounds.origin.x };
        Some(f32::from(at.x - left))
    }

    /// The annotated line whose texts are at a point, if they can be clicked.
    pub(super) fn annotation_under(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        let x = self.annotations_x(at, cx)?;
        let mut edge = 0.;
        let shown = self.annotation.as_ref().filter(|shown| shown.provider.is_some())?;
        let (column, _) = shown.columns().find(|(_, width)| {
            edge += width;
            x <= edge
        })?;
        (column.filler.is_none() && !column.is_inert).then(|| self.line_at(at.y, cx)).flatten().and_then(|line| self.annotated_line(line))
    }

    /// A right click on the annotations (`invokePopup`).
    pub(super) fn annotation_popup(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let is_on = self.annotation_provider().is_some() && self.gutter_area(position, cx) == Some(GutterArea::Annotations);
        if is_on {
            let annotated = |line| self.annotated_line(line).map_or(AnnotatedLine::Changed, AnnotatedLine::Line);
            let line = self.line_at(position.y, cx).map_or(AnnotatedLine::None, annotated);
            cx.emit(EditorEvent::AnnotationPopup { position, line });
        }
        is_on
    }

    /// A press that closes the annotations it is on (`UIUtil.isCloseClick`): with the middle button, or the left one and Shift.
    pub(super) fn close_pressed_annotation(&mut self, button: MouseButton, modifiers: Modifiers, cx: &mut Context<Self>) -> bool {
        let closes = button == MouseButton::Middle || button == MouseButton::Left && modifiers.shift;
        if closes && self.annotation_provider().is_some() {
            self.set_annotation(None, cx);
            return true;
        }
        false
    }

    /// The left button is released over the annotations (`EditorGutterAction.doAction`).
    pub(super) fn click_annotation(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        // `isActionClick`.
        if self.gutter_press.is_none_or(|press| press.area != GutterArea::Annotations) || event.modifiers.shift {
            return;
        }
        // `fireEventToTextAnnotationListeners`.
        if self.gutter_area(event.position, cx) != Some(GutterArea::Annotations) {
            return;
        }
        if let Some((provider, line)) = self.annotation_provider().zip(self.annotation_under(event.position, cx)) {
            provider.click(line, window, cx);
        }
    }

    /// The mouse moved to a point, or left the editor.
    pub(super) fn hover_annotation(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let at = at.filter(|at| !self.is_under_icon_tooltip(*at));
        let on_text = at.is_some_and(|at| self.annotation_under(at, cx).is_some());
        if on_text != std::mem::replace(&mut self.annotation_hover.on_text, on_text) {
            cx.notify();
        }
        // Not in the gap after the columns.
        let width = self.annotation.as_ref().map_or(0., |shown| shown.widths.iter().sum());
        let at = at.filter(|at| self.annotations_x(*at, cx).is_some_and(|x| (0. ..width).contains(&x)));
        let line = at.and_then(|at| self.line_at(at.y, cx));
        if line.is_some() && line == self.annotation_hover.line {
            return;
        }
        self.leave_annotation(cx);
        if let Some((provider, line)) = self.annotation_provider().zip(line)
            && let Some(annotated) = self.annotated_line(line)
        {
            self.annotation_hover.line = Some(line);
            provider.hover(line, annotated, cx);
        }
    }

    /// The hand over a line's texts (`LineAnnotationAspectAdapter.getCursor`), all over the gutter: the mouse is at one place.
    pub(super) fn annotation_cursor(&self, gutter: &GutterLayout) -> Option<Div> {
        let area = div().absolute().top_0().h_full().w(px(gutter.width)).cursor_pointer();
        self.annotation_hover.on_text.then(|| if self.mirrored { area.right_0() } else { area.left_0() })
    }

    /// `removeDiff`.
    pub(super) fn leave_annotation(&mut self, cx: &mut Context<Self>) {
        self.annotation_hover.line = None;
        if !std::mem::take(&mut self.annotation_hover.marks).is_empty() {
            cx.notify();
        }
    }

    /// The line whose annotation the mouse is over.
    pub fn hovered_annotation(&self) -> Option<usize> {
        self.annotation_hover.line
    }

    /// Marks something in the text while the mouse stays over the annotation of a line.
    pub fn mark_hovered_annotation(&mut self, mut marks: Vec<RangeHighlighter>, cx: &mut Context<Self>) {
        marks.sort_by_key(|mark| mark.layer);
        self.annotation_hover.marks = marks;
        cx.notify();
    }

    pub(super) fn annotation_marks(&self) -> &[RangeHighlighter] {
        &self.annotation_hover.marks
    }
}
