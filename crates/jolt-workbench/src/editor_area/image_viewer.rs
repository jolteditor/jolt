// Copyright 2004-2005 Alexey Efimov
// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - images/src/org/intellij/images/editor/impl/ImageEditorUI.java
// - images/src/org/intellij/images/editor/impl/ImageFileEditorProvider.java
// - images/src/org/intellij/images/editor/impl/ImageFileEditorImpl.java
// - images/src/org/intellij/images/editor/ImageZoomModel.java
// - images/src/org/intellij/images/options/ZoomOptions.java
// - images/src/org/intellij/images/options/TransparencyChessboardOptions.java
// - images/src/org/intellij/images/options/GridOptions.java
// - images/src/org/intellij/images/ui/ImageComponent.java
// - images/src/org/intellij/images/ui/ImageComponentUI.java
// - images/jcef/src/com/intellij/platform/images/jcef/JCefImageViewer.kt
// - images/jcef/resources/com/intellij/platform/images/jcef/resources/image_viewer.html
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/ChangePreviewLayoutAction.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/TextEditorWithPreview.kt
// - images/resources/META-INF/plugin.xml
// - images/resources/messages/ImagesBundle.properties
// - platform/platform-impl/src/com/intellij/ui/ShowColorPickerAction.java

//! The image file editor, also the preview of an SVG text editor.

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, ImageFrame, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, Render, RenderImage, RenderOnce, ScrollHandle, SharedString, Size, Styled,
    Task, Window, canvas, div, fill, point, px, size,
};
use image::{AnimationDecoder, DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};
use jolt_editor::{Editor, EditorEvent};
use jolt_settings::AppProperties;
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::color_chooser::ColorChooserOptions;
use jolt_ui::current_theme::editor;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::popup_menu::{ActionShortcuts, ContextMenu, MenuIcon, MenuItem};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::splitter::Splitter;
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics, PerformAction};
use jolt_util::strings::format_int;
use std::sync::Arc;
use std::time::Duration;
use std::{cell::RefCell, rc::Rc};

const SHOW_CHESSBOARD: &str = "ide.images.show.chessboard";
const IMAGE_INSETS: f32 = 2.;
// JCefImageViewer.updateState and image_viewer.html (setZoom, getFitToViewportScale).
const SVG_INSET: f32 = 5.;
const SVG_STEP: f64 = 1.2;
const SVG_MAX_ZOOM: f64 = 150.;
const SVG_MIN_SIZE: f64 = 5.;
const SVG_TOLERANCE: f64 = 0.05;
const PREFERRED_SIZE: f64 = 128.;
const MACRO_RATIO: f64 = 2.;
const MICRO_RATIO: f64 = 1.5;
const MAX_ZOOM: f64 = 32.; // MACRO_ZOOM_RATIO ^ MACRO_ZOOM_POWER_LIMIT
const GRID_LINE_ZOOM: f32 = 3.;
const CELL_SIZE: usize = 5;

/// End time of each composited frame in one pass. Seek by elapsed time
/// so a late redraw never stretches the following frames.
struct Timeline {
    ends: Vec<Duration>,
    passes: Option<u32>,
}

impl Timeline {
    fn at(&self, elapsed: Duration) -> (usize, Option<Duration>) {
        let duration = *self.ends.last().unwrap();
        if self.passes.is_some_and(|n| elapsed >= duration.saturating_mul(n)) {
            return (self.ends.len() - 1, None);
        }
        let time = Duration::from_nanos((elapsed.as_nanos() % duration.as_nanos()) as u64);
        let index = self.ends.partition_point(|end| *end <= time);
        (index, Some(self.ends[index] - time))
    }
}

#[derive(Clone)]
struct Picture {
    timeline: Option<Arc<Timeline>>,
    frame: usize,
    data: Arc<RenderImage>,
    info: SharedString,
    transparent: bool,
    vector: bool,
}

impl Picture {
    fn raster(bytes: &[u8]) -> Option<Self> {
        let reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
        let reader_format = reader.format()?;
        let format = match reader_format {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Gif => "GIF",
            ImageFormat::Ico => "ICO",
            ImageFormat::Bmp => "BMP",
            ImageFormat::WebP => "WEBP",
            _ => return None,
        };
        let mut decoder = reader.into_decoder().ok()?;
        let (w, h) = decoder.dimensions();
        let limit = gpui::ImageDecodeLimits::default().max_image_bytes;
        if decoder.total_bytes() > limit || u64::from(w) * u64::from(h) > limit / 4 {
            return None;
        }
        let color = decoder.color_type();
        let orientation = decoder.orientation().ok()?;
        let input = || std::io::Cursor::new(bytes);
        let animation = match reader_format {
            ImageFormat::Gif => {
                // GIF counts repeats after the first pass. image's loop_count
                // treats a missing loop extension like an infinite repeat.
                let passes = match gif::DecodeOptions::new().read_info(input()).ok()?.repeat() {
                    gif::Repeat::Infinite => None,
                    gif::Repeat::Finite(n) => Some(u32::from(n) + 1),
                };
                Some((image::codecs::gif::GifDecoder::new(input()).ok()?.into_frames(), passes))
            }
            ImageFormat::WebP => {
                let webp = image::codecs::webp::WebPDecoder::new(input()).ok()?;
                let passes = match webp.loop_count() {
                    image::metadata::LoopCount::Infinite => None,
                    image::metadata::LoopCount::Finite(n) => Some(n.get()),
                };
                webp.has_animation().then(|| (webp.into_frames(), passes))
            }
            _ => None,
        };
        let (data, timeline) = if let Some((frames, passes)) = animation {
            drop(decoder);
            let mut images = Vec::new();
            let mut ends = Vec::new();
            let mut elapsed = Duration::ZERO;
            let frame_bytes = u64::from(w) * u64::from(h) * 4;
            let mut remaining = limit;
            if frame_bytes > gpui::ImageDecodeLimits::default().max_frame_bytes {
                return None;
            }
            for frame in frames {
                // Charge a minimum per frame to bound metadata for tiny images.
                remaining = remaining.checked_sub(frame_bytes.max(8192))?;
                let frame = frame.ok()?;
                let delay = Duration::from(frame.delay()).max(Duration::from_millis(10));
                let mut decoded = DynamicImage::ImageRgba8(frame.into_buffer());
                decoded.apply_orientation(orientation);
                images.push(ImageFrame::from_rgba(decoded.into_rgba8(), delay).ok()?);
                elapsed += delay;
                ends.push(elapsed);
            }
            if images.is_empty() {
                return None;
            }
            let timeline = (images.len() > 1).then(|| Arc::new(Timeline { ends, passes }));
            (RenderImage::from_frames(images), timeline)
        } else {
            let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
            decoded.apply_orientation(orientation);
            let frame = ImageFrame::from_rgba(decoded.into_rgba8(), Duration::ZERO).ok()?;
            (RenderImage::from_frames([frame]), None)
        };
        let size = data.size(0);
        let (w, h) = (size.width.0, size.height.0);
        let bits = color.bits_per_pixel();
        let (w, h) = (format_int(w as usize), format_int(h as usize));
        let length = crate::project_view::file_size(bytes.len() as u64);
        Some(Self {
            data: Arc::new(data),
            timeline,
            frame: 0,
            info: format!("{w}x{h} {format} ({bits}-bit color) {length}").into(),
            transparent: color.has_alpha(),
            vector: false,
        })
    }

    fn svg(text: &str, renderer: gpui::SvgRenderer) -> Option<Self> {
        let data = renderer.render_single_frame(text.as_bytes(), 1. / gpui::SMOOTH_SVG_SCALE_FACTOR).ok()?;
        let s = data.size(0).map(|v| format_int(v.0 as usize));
        let length = crate::project_view::file_size(text.len() as u64);
        Some(Self {
            timeline: None,
            frame: 0,
            data,
            info: format!("{}x{} SVG {length}", s.width, s.height).into(),
            transparent: true,
            vector: true,
        })
    }

    fn dimensions(&self) -> Size<f32> {
        self.data.size(0).map(|v| v.0 as f32)
    }

    fn initial_zoom(&self, viewport: Size<f32>) -> f64 {
        let inset = if self.vector { SVG_INSET } else { IMAGE_INSETS };
        let factor = smart_zoom(self.dimensions(), viewport, inset);
        if self.vector { self.constrain(factor) } else { factor }
    }

    fn svg_fit(&self, viewport: Size<f32>) -> f64 {
        let s = self.dimensions();
        f64::from(((viewport.width - SVG_INSET) / s.width).min((viewport.height - SVG_INSET) / s.height))
    }

    fn minimum(&self) -> f64 {
        let s = self.dimensions();
        if self.vector { SVG_MIN_SIZE / f64::from(s.width.min(s.height)) } else { min_zoom(s.width) }
    }

    fn maximum(&self) -> f64 {
        if self.vector { SVG_MAX_ZOOM } else { MAX_ZOOM }
    }

    fn constrain(&self, factor: f64) -> f64 {
        let factor = factor.clamp(self.minimum(), self.maximum());
        if self.vector && (factor - 1.).abs() < SVG_TOLERANCE { 1. } else { factor }
    }

    fn step(&self, factor: f64, zoom_in: bool) -> f64 {
        if self.vector {
            self.constrain(if zoom_in { factor * SVG_STEP } else { factor / SVG_STEP })
        } else {
            step(factor, zoom_in, self.dimensions().width)
        }
    }

    fn copy(&self, cx: &mut App) {
        let image = self.data.clone();
        let frame = self.frame;
        let encode = cx.background_spawn(async move {
            let s = image.size(0);
            let mut pixels = image.as_bytes(frame)?.to_vec();
            for p in pixels.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::write_buffer_with_format(
                &mut bytes,
                &pixels,
                s.width.0 as u32,
                s.height.0 as u32,
                image::ExtendedColorType::Rgba8,
                ImageFormat::Png,
            )
            .ok()?;
            Some(gpui::Image::from_bytes(gpui::ImageFormat::PNG, bytes.into_inner()))
        });
        cx.spawn(async move |cx| {
            if let Some(image) = encode.await {
                cx.update(|cx| jolt_ui::clipboard::write_image(&image, cx));
            }
        })
        .detach();
    }
}

/// ZoomOptions.getSmartZoomFactor: small icons use the mean of both ratios, rounded up.
fn smart_zoom(image: Size<f32>, viewport: Size<f32>, inset: f32) -> f64 {
    let (w, h) = (image.width as f64, image.height as f64);
    if w < PREFERRED_SIZE && h < PREFERRED_SIZE {
        return ((PREFERRED_SIZE / w + PREFERRED_SIZE / h) / 2.).ceil();
    }
    let available = viewport.map(|dim| f64::from(dim - inset * 2.));
    if available.width <= 0. || available.height <= 0. {
        return 1.;
    }
    (available.width / w).min(available.height / h).min(1.)
}

fn min_zoom(width: f32) -> f64 {
    (1. / width as f64).max(MICRO_RATIO.powi(-8))
}

fn step(factor: f64, zoom_in: bool, width: f32) -> f64 {
    if zoom_in {
        if factor >= 1. { (factor * MACRO_RATIO).min(MAX_ZOOM) } else { (factor * MICRO_RATIO).min(1.) }
    } else {
        let next = if factor > 1. { (factor / MACRO_RATIO).max(1.) } else { factor / MICRO_RATIO };
        next.max(min_zoom(width))
    }
}

#[derive(Clone, Copy)]
struct View {
    manual: Option<f64>,
    chessboard: bool,
    grid: bool,
    border: bool,
}

pub(super) struct ImageViewer {
    focus: FocusHandle,
    picture: Option<Picture>,
    started: Option<std::time::Instant>,
    next_frame: Option<Task<()>>,
    svg_preview: bool,
    source: Option<Arc<[u8]>>,
    loading: Option<Task<()>>,
    view: View,
    fitted: Rc<std::cell::Cell<Option<(Size<Pixels>, f64)>>>,
    scroll: ScrollHandle,
    vertical: Entity<Scrollbar>,
    horizontal: Entity<Scrollbar>,
    menu: ContextMenu,
    pattern: Arc<RenderImage>,
    magnified: Rc<RefCell<Magnified>>,
}

impl Focusable for ImageViewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ImageViewer {
    fn empty(cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        let chessboard = AppProperties::get(SHOW_CHESSBOARD).and_then(|v| v.as_bool()).unwrap_or(false);
        cx.on_release(|this, cx| {
            if let Some(picture) = this.picture.take() {
                cx.drop_image(picture.data, None);
            }
            cx.drop_image(this.pattern.clone(), None);
            for tile in this.magnified.borrow_mut().tiles.drain().map(|(_, tile)| tile) {
                cx.drop_image(tile, None);
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            picture: None,
            started: None,
            next_frame: None,
            svg_preview: false,
            source: None,
            loading: None,
            fitted: Default::default(),
            view: View {
                manual: None,
                grid: false,
                border: AppProperties::get(BORDER_KEY).and_then(|v| v.as_bool()).unwrap_or(false),
                chessboard,
            },
            vertical: scrollbar::for_handle(&scroll, cx),
            horizontal: scrollbar::for_handle_horizontal(&scroll, cx),
            scroll,
            menu: ContextMenu::default(),
            pattern: chessboard_tile(),
            magnified: Default::default(),
        }
    }

    pub(super) fn new(bytes: Arc<[u8]>, cx: &mut Context<Self>) -> Self {
        let mut viewer = Self::empty(cx);
        viewer.reload(bytes, cx);
        viewer
    }

    pub(super) fn mirror(viewer: &Entity<Self>, cx: &mut App) -> Entity<Self> {
        let viewer = viewer.read(cx);
        let (view, picture, source) = (viewer.view, viewer.picture.clone(), viewer.source.clone());
        cx.new(|cx| {
            let mut copy = Self::empty(cx);
            copy.view = view;
            copy.picture = picture;
            if let Some(bytes) = source {
                copy.reload(bytes, cx);
            }
            copy
        })
    }

    pub(super) fn reload(&mut self, bytes: Arc<[u8]>, cx: &mut Context<Self>) {
        self.source = Some(bytes.clone());
        self.load(cx.background_spawn(async move { Picture::raster(&bytes) }), cx);
    }

    fn preview(&mut self, editor: &Entity<Editor>, delay: Duration, cx: &mut Context<Self>) {
        let doc = editor.read(cx).document().clone();
        let renderer = cx.svg_renderer();
        let timer = cx.background_executor().timer(delay);
        self.load(
            cx.background_spawn(async move {
                timer.await;
                Picture::svg(&doc.text(0, doc.len_chars()), renderer)
            }),
            cx,
        );
    }

    fn load(&mut self, task: Task<Option<Picture>>, cx: &mut Context<Self>) {
        // Replacing the task cancels the old result, including an outstanding SVG edit.
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Some(old) = this.picture.take() {
                    cx.drop_image(old.data, None);
                }
                this.source = None;
                this.fitted.set(None);
                this.started = None;
                this.next_frame = None;
                this.picture = result;
                this.loading = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn zoom(&self) -> f64 {
        self.view
            .manual
            .or_else(|| self.fitted.get().map(|(_, zoom)| zoom))
            .unwrap_or_else(|| self.picture.as_ref().map_or(1., |p| p.initial_zoom(self.scroll.bounds().size.map(f32::from))))
    }

    fn magnify(&mut self, factor: f64, at: Point<Pixels>, cx: &mut Context<Self>) {
        // ImageWheelAdapter keeps the viewport's position relative to the pointer.
        let ratio = (factor / self.zoom()) as f32;
        let at = at - self.scroll.bounds().origin;
        self.scroll.set_offset(((self.scroll.offset() - at) * ratio + at).map(|v| v.ceil().min(px(0.))));
        self.view.manual = Some(factor);
        cx.notify();
    }
}

#[derive(IntoElement)]
struct SvgEditor(Entity<Editor>, Layout);

impl RenderOnce for SvgEditor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let editor = self.0;
        let preview = window.use_keyed_state(("svg", editor.entity_id()), cx, |_, cx| {
            let mut viewer = ImageViewer::empty(cx);
            viewer.svg_preview = true;
            viewer.preview(&editor, Duration::ZERO, cx);
            cx.subscribe(&editor, |viewer, editor, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::DocumentChanged(_)) {
                    viewer.preview(&editor, Duration::from_millis(500), cx);
                }
            })
            .detach();
            viewer
        });
        if self.1 == Layout::Editor {
            editor.into_any_element()
        } else if self.1 == Layout::Preview {
            if editor.focus_handle(cx).is_focused(window) {
                window.focus(&preview.focus_handle(cx), cx);
            }
            preview.into_any_element()
        } else {
            Splitter::new(("svg-split", editor.entity_id()), self.1 == Layout::Stacked, 0.5, editor, preview).into_any_element()
        }
    }
}

pub(super) fn with_preview(editor: &Entity<Editor>, layout: Option<Layout>) -> AnyElement {
    match layout {
        None => editor.clone().into_any_element(),
        Some(layout) => SvgEditor(editor.clone(), layout).into_any_element(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Editor,
    Both,
    Stacked,
    Preview,
}

const SVG_LAYOUT: &str = "SvgEditorLayout";
impl Layout {
    pub(super) fn initial(path: &jolt_util::machine_path::MachinePath) -> Self {
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("svg")) {
            return Self::Both;
        }
        match AppProperties::get(SVG_LAYOUT).as_ref().and_then(|v| v.as_str()) {
            Some("Preview only") => Self::Preview,
            Some("Editor only") => Self::Editor,
            _ => Self::Both,
        }
    }
}

impl super::EditorArea {
    pub(super) fn svg_layout(&self, side: usize) -> Option<Layout> {
        let tab = &self.tabs[self.selected(side)?];
        tab.editor_in(side)?;
        (crate::file_type::of_file(&tab.path).name == "SVG").then_some(tab.svg_layout)
    }

    pub(super) fn svg_actions_width(&self, side: usize) -> Pixels {
        if self.svg_layout(side).is_some() { px(3. * action_toolbar::BUTTON_WIDTH + action_toolbar::SEPARATOR_WIDTH) } else { px(0.) }
    }

    pub(super) fn svg_actions(&self, side: usize, entry: ActionButton, cx: &Context<Self>) -> AnyElement {
        let Some(layout) = self.svg_layout(side) else { return entry.into_any_element() };
        let mut toolbar = ActionToolbar::new("svg-layout").insets(Default::default()).height(action_toolbar::BUTTON_HEIGHT);
        let pressed = cx.theme().color_or("ActionButton.pressedBackground", 0x4E5157);
        let both_icon =
            if layout == Layout::Stacked { "expui/general/editorPreviewVertical.svg" } else { "expui/general/editorPreview.svg" };
        for (target, key, icon) in [
            (Layout::Editor, "tab.title.editor.only", "expui/general/editorOnly.svg"),
            (Layout::Both, "tab.title.editor.and.preview", both_icon),
            (Layout::Preview, "tab.title.preview.only", "expui/general/previewOnly.svg"),
        ] {
            let selected = layout == target || (target == Layout::Both && layout == Layout::Stacked);
            let title = crate::main_menu::message("messages.IdeBundle", key, &[], cx);
            toolbar = toolbar.button(ActionButton::new(key, icon).tooltip(title).selected(selected, pressed, None).on_click(cx.listener(
                move |this, _, window, cx| {
                    let Some(index) = this.selected(side) else { return };
                    let tab = &mut this.tabs[index];
                    // ChangePreviewLayoutAction.setSelected flips the split on a second click.
                    tab.svg_layout = if target == Layout::Both && tab.svg_layout == Layout::Both { Layout::Stacked } else { target };
                    let value = match target {
                        Layout::Editor => "Editor only",
                        Layout::Preview => "Preview only",
                        _ => "Editor and Preview",
                    };
                    AppProperties::set(SVG_LAYOUT, value.into());
                    if let Some(editor) = tab.editor_in(side) {
                        window.focus(&editor.focus_handle(cx), cx);
                    }
                    cx.notify();
                },
            )));
        }
        div()
            .w(self.svg_actions_width(side) + px(action_toolbar::BUTTON_WIDTH))
            .h(px(action_toolbar::BUTTON_HEIGHT))
            .child(toolbar.separator().button(entry))
            .into_any_element()
    }
}

pub(crate) const KEY_CONTEXT: &str = "ImageEditor";
pub(crate) const ACTIONS: &[&str] = &[BOARD, GRID, ZOOM_IN, ZOOM_OUT, ACTUAL, FIT, PICKER, BORDER, "$Copy", "Images.EditExternally"];
const BOARD: &str = "Images.ToggleTransparencyChessboard";
const GRID: &str = "Images.Editor.ToggleGrid";
const ZOOM_IN: &str = "Images.Editor.ZoomIn";
const ZOOM_OUT: &str = "Images.Editor.ZoomOut";
const ACTUAL: &str = "Images.Editor.ActualSize";
const FIT: &str = "Images.Editor.FitZoomToWindow";
const PICKER: &str = "ShowColorPicker";
const BORDER: &str = "Images.ShowBorder";
const BORDER_KEY: &str = "ImagePlugin.borderVisible";
const BUTTONS: [(&str, &str); 7] = [
    (BOARD, "plugins/images/expui/chessboard.svg"),
    (GRID, "expui/image/grid.svg"),
    (ZOOM_IN, "expui/image/zoomIn.svg"),
    (ZOOM_OUT, "expui/image/zoomOut.svg"),
    (ACTUAL, "expui/image/actualZoom.svg"),
    (FIT, "expui/image/fitContent.svg"),
    (PICKER, "expui/image/colorPicker.svg"),
];

impl ImageViewer {
    fn enabled(&self, id: &str) -> bool {
        match id {
            ACTUAL => self.picture.is_none() || self.zoom() != 1.,
            FIT => match &self.picture {
                Some(p) if p.vector => (self.zoom() - p.svg_fit(self.scroll.bounds().size.map(f32::from))).abs() >= SVG_TOLERANCE,
                _ => self.view.manual.is_some(),
            },
            ZOOM_IN => self.picture.as_ref().is_none_or(|p| self.zoom() < p.maximum()),
            ZOOM_OUT => self.picture.as_ref().is_some_and(|p| self.zoom() - 1e-14 > p.minimum()),
            "$Copy" => self.picture.is_some(),
            _ => true,
        }
    }

    fn toggle(&self, id: &str) -> Option<bool> {
        match id {
            BOARD => Some(self.view.chessboard),
            GRID => Some(self.view.grid),
            BORDER => Some(self.view.border),
            _ => None,
        }
    }

    fn title(&self, id: &str, cx: &App) -> SharedString {
        let key = match id {
            BOARD if self.view.chessboard => "action.text.hide.chessboard",
            BOARD => "action.text.show.chessboard",
            GRID if self.view.grid => "action.text.hide.grid",
            GRID => "action.text.show.grid",
            _ => return jolt_ui::popup_menu::ActionTexts::text(id, None, cx).unwrap_or_default(),
        };
        crate::main_menu::message("messages.IdeBundle", key, &[], cx).into()
    }

    fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.enabled(id) {
            return true;
        }
        match id {
            BOARD => {
                self.view.chessboard = !self.view.chessboard;
                AppProperties::set(SHOW_CHESSBOARD, self.view.chessboard.into());
            }
            GRID => self.view.grid = !self.view.grid,
            BORDER => {
                self.view.border = !self.view.border;
                AppProperties::set(BORDER_KEY, self.view.border.into());
            }
            ACTUAL => self.view.manual = Some(1.),
            FIT => {
                self.fitted.set(None);
                self.view.manual =
                    self.picture.as_ref().filter(|p| p.vector).map(|p| p.constrain(p.svg_fit(self.scroll.bounds().size.map(f32::from))))
            }
            ZOOM_IN | ZOOM_OUT => {
                if let Some(p) = &self.picture {
                    self.view.manual = Some(p.step(self.zoom(), id == ZOOM_IN));
                }
            }
            PICKER => {
                let title = crate::main_menu::message("messages.IdeBundle", "dialog.title.color.picker", &[], cx);
                let mut options = ColorChooserOptions::new(title, None);
                options.with_opacity = true;
                options.copies = true;
                options.show(window, |_, _| {}, |_, _| {}, cx);
            }
            "$Copy" => {
                if let Some(p) = &self.picture {
                    p.copy(cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn show_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::popup_menu::{ActionGroups, ActionTexts, MenuEntry, present};
        let entries = present(ActionGroups::entries_at("Images.EditorPopupMenu", "Images.Editor", cx), &|item: &mut MenuItem| {
            let id = item.id.clone();
            if let Some((_, icon)) = BUTTONS.iter().find(|(key, _)| *key == id.as_ref()) {
                item.set_enabled(self.enabled(&id));
                item.text = self.title(&id, cx);
                item.icon = self.toggle(&id).map_or_else(|| MenuIcon::Path((*icon).into()), MenuIcon::toggle);
                return true;
            }
            match id.as_ref() {
                BORDER => {
                    item.icon = MenuIcon::toggle(self.view.border);
                    item.set_enabled(true);
                }
                "$Copy" => item.set_enabled(self.picture.is_some()),
                "PasteGroup" => {
                    if let Some(paste) = crate::context_menus::paste_action(item) {
                        (item.shortcut, item.icon) = (paste.shortcut, paste.icon);
                    }
                    item.submenu = None;
                    item.id = "$Paste".into();
                    item.set_enabled(false);
                }
                "CopyReferencePopupGroup" => {
                    item.submenu = None;
                    item.text = "Copy Path/Reference…".into();
                    item.set_enabled(true);
                }
                "Move" | "CopyElement" => {
                    item.set_enabled(!self.svg_preview);
                    item.text = if id == "Move" { "Move File…" } else { "Copy File…" }.into();
                }
                "RefactoringMenu" => {
                    item.set_enabled(!self.svg_preview);
                    if let Some(children) = &mut item.submenu
                        && !children.iter().any(|e| matches!(e,MenuEntry::Item(i) if i.id=="RenameFile"))
                        && let Some(index) = children.iter().position(|e| matches!(e,MenuEntry::Item(i) if i.id=="RenameElement"))
                        && let Some(text) = ActionTexts::text("RenameFile", None, cx)
                    {
                        children.insert(index + 1, MenuEntry::Item(MenuItem::new("RenameFile", text)));
                    }
                }
                "$Cut" | "RenameElement" | "RenameFile" | "Images.EditExternally" => {
                    item.set_enabled(!self.svg_preview);
                }
                "Inline" => item.set_enabled(false),
                "FindUsages"
                | "SafeDelete"
                | "Images.SetBackgroundImage"
                | "LocalHistory"
                | "LocalHistory.ShowHistory"
                | "LocalHistory.ShowProjectHistory"
                | "RecentChanges"
                | "LocalHistory.PutLabel"
                | "Images.EditExternalEditorPath" => {}
                _ => return false,
            }
            true
        });
        ContextMenu::show(
            self,
            |this| &mut this.menu,
            entries,
            at,
            |this, id, window, cx| {
                if !this.perform(&id, window, cx) {
                    window.dispatch_action(Box::new(PerformAction { id }), cx);
                }
            },
            window,
            cx,
        );
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let height = action_toolbar::height(theme);
        let pressed = theme.color_or("ActionButton.pressedBackground", 0x4E5157);
        let mut toolbar = ActionToolbar::new("image-editor");
        for (id, icon) in BUTTONS {
            if id == ZOOM_IN {
                toolbar = toolbar.separator();
            }
            let help = HelpTooltip::new(self.title(id, cx)).shortcut(ActionShortcuts::text(id, cx));
            toolbar = toolbar.button(
                ActionButton::new(id, icon)
                    .help(help)
                    .disabled(!self.enabled(id))
                    .selected(self.toggle(id).unwrap_or(false), pressed, None)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.perform(id, window, cx);
                    })),
            );
        }
        let info = self.picture.as_ref().map(|p| p.info.clone()).unwrap_or_default();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let width = jolt_ui::text_metrics::java_string_width(&info, &gpui::font(theme.ui_font_family.clone()), theme.ui_font_size, window);
        let label = jolt_ui::form::label_at(
            info,
            0.,
            metrics.label_baseline(0, height as i32),
            jolt_ui::current_theme::window::foreground(theme),
            cx,
        );
        div()
            .flex()
            .flex_none()
            .w_full()
            .h(px(height))
            .child(div().flex_1().min_w_0().h_full().child(toolbar))
            // ImageEditorUI.infoLabel: JBUI.Borders.emptyRight(2).
            .child(div().relative().flex_none().w(width + px(2.)).h_full().child(label))
    }
}

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = cx.theme().scheme_color("PREVIEW_BACKGROUND").unwrap_or_else(|| editor::background(cx.theme()));
        if let Some(picture) = &mut self.picture
            && let Some(timeline) = &picture.timeline
        {
            let elapsed = self.started.get_or_insert_with(std::time::Instant::now).elapsed();
            let (frame, next) = timeline.at(elapsed);
            picture.frame = frame;
            // Only a render arms the next wakeup. Hidden tabs stop scheduling
            // work and resume at the correct frame when shown again.
            if self.next_frame.is_none()
                && let Some(delay) = next
            {
                let timer = cx.background_executor().timer(delay);
                self.next_frame = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| {
                        this.next_frame = None;
                        cx.notify();
                    });
                }));
            }
        }
        let toolbar = self.toolbar(window, cx);
        let handle = self.focus.clone();
        let content = if let Some(picture) = self.picture.clone() {
            let view = self.view;
            let fitted = self.fitted.clone();
            let pattern = self.pattern.clone();
            let tiles = self.magnified.clone();
            let this = cx.entity();
            let (vertical, horizontal, scroll) = (self.vertical.clone(), self.horizontal.clone(), self.scroll.clone());
            let focus = self.focus.clone();
            jolt_ui::size_aware::size_aware(move |mut viewport, _, cx| {
                let pane = viewport;
                if vertical.read(cx).takes_space(cx) {
                    viewport.width -= scrollbar::THICKNESS;
                }
                if horizontal.read(cx).takes_space(cx) {
                    viewport.height -= scrollbar::THICKNESS;
                }
                // ImageEditorUI listens for resizes of the scroll pane. Fit uses the
                // viewport at that instant, before the old scrollbars disappear.
                let zoom = view.manual.unwrap_or_else(|| {
                    if picture.vector {
                        return picture.initial_zoom(viewport.map(f32::from));
                    }
                    let mut available = viewport;
                    if let Some((previous, factor)) = fitted.get() {
                        if previous == pane {
                            return factor;
                        }
                        available = pane;
                        if scrollbar::style(cx) == scrollbar::Style::Legacy {
                            let old = picture.dimensions().map(|v| px((f64::from(v) * factor).ceil() as f32 + 2. * IMAGE_INSETS));
                            if old.height > pane.height {
                                available.width -= scrollbar::THICKNESS;
                            }
                            if old.width > available.width {
                                available.height -= scrollbar::THICKNESS;
                                if old.height > available.height {
                                    available.width = pane.width - scrollbar::THICKNESS;
                                }
                            }
                        }
                    }
                    let factor = picture.initial_zoom(available.map(f32::from));
                    fitted.set(Some((pane, factor)));
                    factor
                });
                // JCefImageViewer only applies smart zoom on the first load. The HTML
                // ResizeObserver keeps the current zoom when changing the split.
                if picture.vector && view.manual.is_none() && viewport.width > px(0.) && viewport.height > px(0.) {
                    let viewer = this.downgrade();
                    cx.defer(move |cx| {
                        let _ = viewer.update(cx, |viewer, cx| {
                            if viewer.view.manual.is_none() {
                                viewer.view.manual = Some(zoom);
                                cx.notify();
                            }
                        });
                    });
                }
                let extent = picture.dimensions().map(|length| {
                    let length = length as f64 * zoom;
                    if picture.vector { px(length.round() as f32) } else { px(length.ceil() as f32 + 2. * IMAGE_INSETS) }
                });
                let paint = canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        paint_image(&picture, view, &pattern, &mut tiles.borrow_mut(), bounds, extent, window, cx);
                    },
                )
                .size_full();
                let content = div()
                    .flex_none()
                    .w(extent.width.max(viewport.width))
                    .h(extent.height.max(viewport.height))
                    .on_scroll(move |event, _, cx| {
                        if event.modifiers.control {
                            let y = event.delta.pixel_delta(px(1.), viewport).y;
                            this.update(cx, |this, cx| {
                                if y != px(0.)
                                    && let Some(p) = &this.picture
                                {
                                    let zoom = p.step(this.zoom(), y > px(0.));
                                    this.magnify(zoom, event.position, cx);
                                }
                            });
                            cx.stop_propagation();
                        }
                    })
                    .child(paint);
                scrollbar::scroll_pane("image-scroll", content, &scroll, &vertical, &horizontal, cx).track_focus(&focus).size_full()
            })
            .into_any_element()
        } else if self.loading.is_some() {
            div().size_full().track_focus(&self.focus).into_any_element()
        } else {
            broken(cx).track_focus(&self.focus).into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .key_context(KEY_CONTEXT)
            .bg(background)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&handle, cx))
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                if !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            this.show_menu(event.position, window, cx);
                        }),
                    )
                    .on_pinch(cx.listener(|this, event: &gpui::PinchEvent, _, cx| {
                        if let Some(p) = &this.picture {
                            let zoom = p.constrain(this.zoom() * (1. + event.delta as f64));
                            this.magnify(zoom, event.position, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(content),
            )
            .children(self.menu.render(window))
    }
}

fn broken(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let error = "expui/general/errorDialog.svg";
    let width = jolt_icons::size(error).unwrap().0;
    div()
        .size_full()
        .bg(theme.color_or("Panel.background", 0x2B2D30))
        .text_color(jolt_ui::current_theme::window::foreground(theme))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .child(jolt_ui::icon(error).size(px(width)))
        .child(
            div()
                .flex()
                .flex_col()
                .text_size(theme.ui_font_size)
                .line_height(px(metrics.height as f32))
                .child(div().font_weight(FontWeight::BOLD).child("Image not loaded"))
                .child("Try to open it externally to fix format problem"),
        )
}

/// ImageComponentUI.paintChessboard: a repeating square of two cells in either direction.
fn chessboard_tile() -> Arc<RenderImage> {
    const SIDE: usize = CELL_SIZE * 2 * 16;
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let c = if (x / CELL_SIZE + y / CELL_SIZE) % 2 == 0 { 255 } else { 192 };
            pixels.extend([c, c, c, 255]);
        }
    }
    Arc::new(RenderImage::from_frames([ImageFrame::from_bgra(SIDE as u32, SIDE as u32, pixels, Duration::ZERO).unwrap()]))
}

/// GPUI samples the atlas bilinearly. ImageComponentUI.paintImage switches to nearest
/// neighbour when magnifying. Only expand the tiles intersecting the viewport, never
/// the entire image (32x magnification would require 1024 times the memory).
#[derive(Default)]
struct Magnified {
    key: Option<(gpui::ImageId, usize, Size<u32>)>,
    tiles: std::collections::HashMap<(u32, u32), Arc<RenderImage>>,
}

impl Magnified {
    fn paint(&mut self, picture: &Picture, image: Bounds<Pixels>, clip: Bounds<Pixels>, window: &mut Window) {
        // Cache in device pixels so each texel maps to exactly one output pixel.
        const TILE: u32 = 512;
        let scale = window.scale_factor();
        let pixels = |v: Pixels| (f32::from(v) * scale).round() as u32;
        let logical = |v: u32| px(v as f32 / scale);
        let output = image.size.map(pixels);
        let first = (clip.origin - image.origin).map(|v| pixels(v) / TILE);
        let end = (clip.bottom_right() - image.origin).map(|v| pixels(v).div_ceil(TILE));
        let key = (picture.data.id, picture.frame, output);
        self.tiles.retain(|&(x, y), tile| {
            if self.key == Some(key) && (first.x..end.x).contains(&x) && (first.y..end.y).contains(&y) {
                return true;
            }
            let _ = window.drop_image(tile.clone());
            false
        });
        self.key = Some(key);
        for y in first.y..end.y.min(output.height.div_ceil(TILE)) {
            for x in first.x..end.x.min(output.width.div_ceil(TILE)) {
                let offset = point(x * TILE, y * TILE);
                let extent = size((output.width - offset.x).min(TILE), (output.height - offset.y).min(TILE));
                let tile = self.tiles.entry((x, y)).or_insert_with(|| nearest(&picture.data, picture.frame, output, offset, extent));
                let bounds = Bounds::new(image.origin + offset.map(logical), extent.map(logical));
                let _ = window.paint_image(bounds, bounds, Default::default(), tile.clone(), 0, false);
            }
        }
    }
}

fn nearest(data: &RenderImage, frame: usize, output: Size<u32>, offset: Point<u32>, extent: Size<u32>) -> Arc<RenderImage> {
    let source = data.as_bytes(frame).unwrap();
    let s = data.size(0).map(|v| v.0 as usize);
    let index = |pos: u32, input: usize, out: u32| ((2 * pos as u64 + 1) * input as u64 / (2 * out as u64)) as usize;
    let columns: Vec<_> = (offset.x..offset.x + extent.width).map(|x| index(x, s.width, output.width) * 4).collect();
    let stride = extent.width as usize * 4;
    let mut pixels = Vec::with_capacity(stride * extent.height as usize);
    let mut last = None;
    for y in offset.y..offset.y + extent.height {
        let row = index(y, s.height, output.height);
        if last == Some(row) {
            pixels.extend_from_within(pixels.len() - stride..);
        } else {
            let start = row * s.width * 4;
            let row = &source[start..start + s.width * 4];
            for &x in &columns {
                pixels.extend_from_slice(&row[x..x + 4]);
            }
        }
        last = Some(row);
    }
    let frame = ImageFrame::from_bgra(extent.width, extent.height, pixels, Duration::ZERO).unwrap();
    Arc::new(RenderImage::from_frames([frame]))
}

#[allow(clippy::too_many_arguments)]
fn paint_image(
    picture: &Picture,
    view: View,
    pattern: &Arc<RenderImage>,
    tiles: &mut Magnified,
    bounds: Bounds<Pixels>,
    extent: Size<Pixels>,
    window: &mut Window,
    cx: &App,
) {
    // ImageContainerPane.centerComponents uses integer division, including the insets.
    let origin =
        bounds.origin + point((bounds.size.width - extent.width) * 0.5, (bounds.size.height - extent.height) * 0.5).map(|v| v.floor());
    let frame = Bounds::new(origin, extent);
    let image = if picture.vector { frame } else { frame.inset(px(IMAGE_INSETS)) };
    let clip = window.content_mask().bounds.intersect(&image);
    if clip.is_empty() {
        return;
    }
    if view.border {
        window.paint_quad(gpui::outline(frame, gpui::rgb(0xC0C0C0), gpui::BorderStyle::Solid));
    }
    if view.chessboard && picture.transparent {
        let side = pattern.size(0).width.0 as f32;
        let start = (clip.origin - image.origin).map(|v| px((f32::from(v) / side).floor() * side));
        let mut y = image.top() + start.y;
        while y < clip.bottom() {
            let mut x = image.left() + start.x;
            while x < clip.right() {
                let tile = Bounds::new(point(x, y), size(px(side), px(side)));
                let _ = window.paint_image(image, tile, Default::default(), pattern.clone(), 0, false);
                x += px(side);
            }
            y += px(side);
        }
    }

    let s = picture.dimensions();
    let dx = f32::from(image.size.width) / s.width;
    let dy = f32::from(image.size.height) / s.height;
    if !picture.vector && dx > 1. && dy > 1. {
        tiles.paint(picture, image, clip, window);
    } else {
        for (_, tile) in tiles.tiles.drain() {
            let _ = window.drop_image(tile);
        }
        let _ = window.paint_image(image, image, Default::default(), picture.data.clone(), picture.frame, false);
    }
    if view.grid && (dx + dy) * 0.5 >= GRID_LINE_ZOOM {
        let color = cx
            .theme()
            .scheme_color("IMAGES_GRID_LINE_COLOR")
            .unwrap_or_else(|| gpui::rgb(if cx.theme().is_dark() { 0xC0C0C0 } else { 0x404040 }).into());
        let lines = |from: Pixels, to: Pixels, delta: f32, count: f32| {
            let first = (f32::from(from) / delta).floor().max(1.) as usize;
            let last = (f32::from(to) / delta).ceil().min(count) as usize;
            (first..last).map(move |i| px((i as f32 * delta).floor()))
        };
        for x in lines(clip.left() - image.left(), clip.right() - image.left(), dx, s.width) {
            window.paint_quad(fill(Bounds::new(point(image.left() + x, image.top()), size(px(1.), image.size.height)), color));
        }
        for y in lines(clip.top() - image.top(), clip.bottom() - image.top(), dy, s.height) {
            window.paint_quad(fill(Bounds::new(point(image.left(), image.top() + y), size(image.size.width, px(1.))), color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_centres_icons_and_leaves_insets_for_the_border() {
        let viewport = size(804., 604.);
        assert_eq!(smart_zoom(size(16., 16.), viewport, IMAGE_INSETS), 8.);
        assert_eq!(smart_zoom(size(48., 64.), viewport, IMAGE_INSETS), 3.);
        assert_eq!(smart_zoom(size(128., 64.), viewport, IMAGE_INSETS), 1.);
        assert_eq!(smart_zoom(size(1600., 800.), viewport, IMAGE_INSETS), 0.5);
        assert_eq!(smart_zoom(size(300., 2400.), viewport, IMAGE_INSETS), 0.25);
        assert_eq!(smart_zoom(size(300., 2400.), size(0., 0.), IMAGE_INSETS), 1.);
    }

    #[test]
    fn step_stops_at_actual_size_in_both_directions() {
        assert_eq!(step(0.8, true, 128.), 1.);
        assert_eq!(step(1.2, false, 128.), 1.);
        assert_eq!(step(1., true, 128.), 2.);
        assert_eq!(step(1., false, 128.), 1. / 1.5);
        assert_eq!(step(32., true, 128.), 32.);
        assert_eq!(step(0.5, false, 2.), 0.5);
        assert_eq!(step(min_zoom(128.), false, 128.), min_zoom(128.));
    }

    #[test]
    fn partial_tiles_sample_the_full_image_at_pixel_centres() {
        let bytes = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let frame = ImageFrame::from_bgra(2, 2, bytes, Duration::ZERO).unwrap();
        let image = RenderImage::from_frames([frame]);
        let tile = nearest(&image, 0, size(514, 6), point(512, 2), size(2, 3));
        let first_row = [5, 6, 7, 8].repeat(2);
        let last_rows = [13, 14, 15, 16].repeat(4);
        assert_eq!(tile.as_bytes(0).unwrap(), [first_row, last_rows].concat());
    }

    #[test]
    fn svg_fit_and_zoom_use_the_preview_viewport() {
        let mut image = Picture { timeline: None, frame: 0, data: chessboard_tile(), info: "".into(), transparent: true, vector: true };
        let s = image.dimensions();
        assert_eq!(image.initial_zoom(s.map(|v| v / 2. + 2. * SVG_INSET)), 0.5);
        assert_eq!(image.svg_fit(s.map(|v| v * 2. + SVG_INSET)), 2.);
        assert_eq!(image.step(1., true), 1.2);
        assert_eq!(image.step(1.18, false), 1.);
        image.vector = false;
        assert_eq!(image.step(1., true), 2.);
    }

    #[test]
    fn animated_formats_use_the_displayed_frame_even_when_magnified() {
        // Two solid frames, red for 500 ms and blue for 700 ms, looping forever.
        for bytes in [include_bytes!("../../tests/images/play.gif").as_slice(), include_bytes!("../../tests/images/play.webp").as_slice()] {
            let picture = Picture::raster(bytes).unwrap();
            let timeline = picture.timeline.unwrap();
            let ms = Duration::from_millis;
            assert_eq!(timeline.at(ms(0)), (0, Some(ms(500))));
            assert_eq!(timeline.at(ms(500)), (1, Some(ms(700))));
            assert_eq!(timeline.at(ms(2399)), (1, Some(ms(1))));
            assert_eq!(timeline.at(ms(2400)), (0, Some(ms(500))));
            assert_eq!(&picture.data.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
            let tile = nearest(&picture.data, 1, size(480, 280), point(200, 80), size(1, 1));
            assert_eq!(tile.as_bytes(0).unwrap(), &[255, 0, 0, 255]);
        }
    }

    #[test]
    fn finite_playback_stops_on_the_last_frame() {
        let ms = Duration::from_millis;
        let timeline = Timeline { ends: vec![ms(20), ms(50)], passes: Some(2) };
        assert_eq!(timeline.at(ms(50)), (0, Some(ms(20))));
        assert_eq!(timeline.at(ms(100)), (1, None));
        assert_eq!(timeline.at(ms(200)), (1, None));
    }

    #[test]
    fn raster_formats_keep_dimensions_and_color_channels() {
        let rgba = image::RgbaImage::from_pixel(16, 16, image::Rgba([241, 34, 12, 255]));
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP, ImageFormat::Bmp, ImageFormat::Gif, ImageFormat::Ico] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            let mut image = DynamicImage::ImageRgba8(rgba.clone());
            if format == ImageFormat::Jpeg {
                image = DynamicImage::ImageRgb8(image.into_rgb8());
            }
            image.write_to(&mut bytes, format).unwrap();
            let picture = Picture::raster(bytes.get_ref()).unwrap();
            assert_eq!(picture.dimensions(), size(16., 16.));
            let pixel = &picture.data.as_bytes(0).unwrap()[..4];
            assert!(pixel[2] > 225 && pixel[0] < 25 && pixel[3] == 255, "{format:?}: {pixel:?}");
        }
    }

    #[test]
    fn a_broken_image_cannot_be_opened_as_editable_text() {
        let bytes = b"corrupted";
        let opened = jolt_text::document::opened(bytes, jolt_util::machine_path::MachinePath::new("bad.PNG"));
        assert!(matches!(opened, jolt_text::document::Opened::Image(_)));
        assert!(Picture::raster(bytes).is_none());
    }
}
