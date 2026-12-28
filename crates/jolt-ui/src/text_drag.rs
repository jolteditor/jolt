// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorTransferHandler.java.

//! A text that is being dragged, which editors and text fields take.

use std::ops::Range;
use std::rc::Rc;

use gpui::{AnyWeakEntity, App, Bounds, CursorStyle, EntityId, Global, Modifiers, Pixels, Point, Subscription, Window};

use crate::drag_image::DragWindow;

type Told = Rc<dyn Fn(&mut App)>;
type Removes = Rc<dyn Fn(&mut Window, &mut App)>;

/// The text being dragged, whatever the mouse is over.
pub struct TextDrag {
    pub text: String,
    /// The component it comes from and which of its characters it is.
    pub source: AnyWeakEntity,
    pub range: Range<usize>,
    /// It can't be taken away from where it is: a viewer's, or a protected file's (`isCopy`).
    pub stays: bool,
    /// Takes it away from where it is (`exportDone`).
    pub remove: Removes,
    image: Option<DragImage>,
    /// What it has been over, which shows where it would go, and what each does once the drag has ended.
    over: Vec<(EntityId, Told)>,
    _keys: Subscription,
}

/// The outline that goes with the mouse, `offset` from it.
struct DragImage {
    window: Rc<DragWindow>,
    offset: Point<Pixels>,
    size: gpui::Size<Pixels>,
}

#[derive(Default)]
struct Dragging(Option<TextDrag>);

impl Global for Dragging {}

impl TextDrag {
    /// Starts to drag `text`, until [`take`] or [`end`], or Escape.
    pub fn start(
        text: String,
        source: AnyWeakEntity,
        range: Range<usize>,
        stays: bool,
        remove: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut App,
    ) {
        end(cx);
        let keys = cx.intercept_keystrokes(|event, _, cx| {
            if event.keystroke.key == "escape" {
                end(cx);
                cx.stop_propagation();
            }
        });
        let drag = Self { text, source, range, stays, remove: Rc::new(remove), image: None, over: Vec::new(), _keys: keys };
        cx.default_global::<Dragging>().0 = Some(drag);
    }

    /// Whether a drop takes it away from where it is.
    pub fn moves(&self, modifiers: Modifiers) -> bool {
        !self.stays && !copies(modifiers)
    }
}

/// Shows `window` with the mouse, which is at `pointer` over the `bounds` it opened with.
pub fn set_image(window: Option<Rc<DragWindow>>, bounds: Bounds<Pixels>, pointer: Point<Pixels>, cx: &mut App) {
    if let Some(drag) = cx.default_global::<Dragging>().0.as_mut() {
        drag.image = window.map(|window| DragImage { window, offset: bounds.origin - pointer, size: bounds.size });
    }
}

/// The mouse went to `pointer` on the window where the drag began.
pub fn move_image(pointer: Point<Pixels>, source: &Window, cx: &mut App) {
    let image = dragged(cx).and_then(|drag| drag.image.as_ref());
    if let Some((window, bounds)) = image.map(|image| (image.window.clone(), Bounds::new(pointer + image.offset, image.size))) {
        window.place(source, bounds, cx);
    }
}

/// The text being dragged now.
pub fn dragged(cx: &App) -> Option<&TextDrag> {
    cx.try_global::<Dragging>()?.0.as_ref()
}

/// The text is over the component `id`; `ended` is called when the drag ends, wherever that is.
pub fn is_over(id: EntityId, ended: impl Fn(&mut App) + 'static, cx: &mut App) {
    if let Some(drag) = cx.default_global::<Dragging>().0.as_mut().filter(|drag| drag.over.iter().all(|(over, _)| *over != id)) {
        drag.over.push((id, Rc::new(ended)));
    }
}

/// Ends the drag, for the component it is dropped on.
pub fn take(cx: &mut App) -> Option<TextDrag> {
    let drag = cx.default_global::<Dragging>().0.take()?;
    let over: Vec<_> = drag.over.iter().map(|(_, ended)| ended.clone()).collect();
    cx.defer(move |cx| over.iter().for_each(|ended| ended(cx)));
    Some(drag)
}

/// Ends the drag with the text where it was.
pub fn end(cx: &mut App) {
    take(cx);
}

/// Whether a drop copies the text (`UIUtil.isControlKeyDown`).
fn copies(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control }
}

/// The pointer while text is dragged.
pub fn cursor(window: &Window, cx: &App) -> Option<CursorStyle> {
    let drag = dragged(cx)?;
    Some(if drag.moves(window.modifiers()) { CursorStyle::Arrow } else { CursorStyle::DragCopy })
}
