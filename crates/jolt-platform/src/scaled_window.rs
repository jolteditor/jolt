//! Windows and displays in the units of the zoomed UI (see `jolt_ui::ide_scale`).

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use crate::PlatformOptions;
use anyhow::Result;
use futures::channel::oneshot;
use gpui::{
    A11yCallbacks, Bounds, Capslock, Decorations, DispatchEventResult, DisplayId, DrawOutcome, ExternalDragPayload, FileDropEvent,
    ForegroundExecutor, GpuSpecs, KeyDownEvent, KeybindingKeystroke, Modifiers, NativeViewId, Pixels, PlatformAtlas, PlatformDisplay,
    PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel, RequestFrameOptions, ResizeEdge, Scene,
    ScrollDelta, Size, TextDrag, TextInputConfiguration, TextInputStateChange, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowControls, WindowInsets, WindowParams, WindowVisibility, px,
};
use jolt_ui::application_activation::WindowActivation;
use jolt_ui::ide_scale::{self, area_to_screen, factor, from_screen, to_screen};
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle};

type Resized = Box<dyn FnMut(Size<Pixels>, f32)>;

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
type Inner = Box<dyn PlatformWindow>;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
type Inner = Rc<crate::window_cell::WindowCell>;

pub(super) struct ScaledWindow {
    inner: Inner,
    resized: Rc<OnResize>,
    /// Kept for `ide_scale::on_change`.
    _rescaled: Rc<dyn Fn()>,
    /// Whether the window says it is in full screen, for tests, which are to leave the user's screen alone
    /// (`JOLT_FAKE_FULL_SCREEN`).
    fake_full_screen: Option<Cell<bool>>,
    /// Whether the app places the system's window buttons, in a title bar of its own.
    places_buttons: bool,
    options: PlatformOptions,
    executor: ForegroundExecutor,
    activation: WindowActivation,
}

/// gpui's callback, and the window's own size and scale.
struct OnResize {
    callback: RefCell<Option<Resized>>,
    size: Cell<(Size<Pixels>, f32)>,
}

impl OnResize {
    fn call(&self) {
        // It may come here again.
        let Some(mut callback) = self.callback.take() else { return };
        let (size, scale) = self.size.get();
        callback(unscaled(size), scale * factor());
        self.callback.borrow_mut().get_or_insert(callback);
    }
}

fn unscaled(size: Size<Pixels>) -> Size<Pixels> {
    size.map(|value| value / factor())
}

fn unscaled_bounds(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    bounds.map(|value| value / factor())
}

/// In whole units of the system, which are all it has for windows; no less than what the contents need.
fn screen_size(size: Size<Pixels>) -> Size<Pixels> {
    if factor() == 1. { size } else { size.map(|value| px((f32::from(value) * factor() - 0.01).ceil())) }
}

/// At a whole position, as all of AWT's are: AppKit makes a new window at a fraction larger, up to the next whole one.
fn screen_bounds(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::new(to_screen(bounds.origin).map(|value| value.round()), screen_size(bounds.size))
}

fn unscaled_window_bounds(bounds: WindowBounds) -> WindowBounds {
    match bounds {
        WindowBounds::Windowed(bounds) => WindowBounds::Windowed(unscaled_bounds(bounds)),
        WindowBounds::Maximized(bounds) => WindowBounds::Maximized(unscaled_bounds(bounds)),
        WindowBounds::Fullscreen(bounds) => WindowBounds::Fullscreen(unscaled_bounds(bounds)),
    }
}

pub(super) fn window_params(mut params: WindowParams, app_id: &str) -> WindowParams {
    params.window_bounds = match params.window_bounds {
        WindowBounds::Windowed(bounds) => WindowBounds::Windowed(screen_bounds(bounds)),
        WindowBounds::Maximized(bounds) => WindowBounds::Maximized(screen_bounds(bounds)),
        WindowBounds::Fullscreen(bounds) => WindowBounds::Fullscreen(screen_bounds(bounds)),
    };
    params.window_min_size = params.window_min_size.map(screen_size);
    params.app_id = Some(app_id.to_owned());
    params
}

/// A window's content, at the bottom of its frame.
#[cfg(any(target_os = "macos", test))]
fn below_title_bar(frame: Bounds<Pixels>, content: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::new(gpui::point(frame.origin.x, frame.bottom() - content.height), content)
}

fn unscaled_input(mut input: PlatformInput) -> PlatformInput {
    let position = match &mut input {
        PlatformInput::MouseDown(event) => &mut event.position,
        PlatformInput::MouseUp(event) => &mut event.position,
        PlatformInput::MousePressure(event) => &mut event.position,
        PlatformInput::MouseMove(event) => &mut event.position,
        PlatformInput::MouseExited(event) => &mut event.position,
        PlatformInput::Scroll(event) => {
            if let ScrollDelta::Pixels(delta) = &mut event.delta {
                *delta = from_screen(*delta);
            }
            &mut event.position
        }
        PlatformInput::Pinch(event) => &mut event.position,
        PlatformInput::Touch(event) => {
            event.predicted_position = event.predicted_position.map(from_screen);
            &mut event.position
        }
        PlatformInput::FileDrop(
            FileDropEvent::Entered { position, .. }
            | FileDropEvent::TextEntered { position, .. }
            | FileDropEvent::Pending { position }
            | FileDropEvent::Submit { position },
        ) => position,
        _ => return input,
    };
    *position = from_screen(*position);
    input
}

impl ScaledWindow {
    pub fn new(inner: Inner, places_buttons: bool, options: PlatformOptions, executor: ForegroundExecutor) -> Self {
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let window = &inner;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let window = inner.window();
        let size = Cell::new((window.content_size(), window.scale_factor()));
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        drop(window);
        let resized = Rc::new(OnResize { callback: RefCell::new(None), size });
        let rescaled: Rc<dyn Fn()> = Rc::new({
            let resized = resized.clone();
            move || resized.call()
        });
        ide_scale::on_change(&rescaled);
        let fakes = cfg!(feature = "debug-port") && std::env::var_os("JOLT_FAKE_FULL_SCREEN").is_some();
        Self {
            inner,
            resized,
            _rescaled: rescaled,
            fake_full_screen: fakes.then(Cell::default),
            places_buttons,
            options,
            executor,
            activation: Default::default(),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn inner(&self) -> &Inner {
        &self.inner
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn inner_mut(&mut self) -> &mut Inner {
        &mut self.inner
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn inner(&self) -> std::cell::Ref<'_, Box<dyn PlatformWindow>> {
        self.inner.window()
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn inner_mut(&mut self) -> std::cell::RefMut<'_, Box<dyn PlatformWindow>> {
        self.inner.window_mut()
    }

    /// Where the content is, in the system's units. gpui has what is around it in its bounds on macOS and Windows.
    fn content_bounds(&self) -> Bounds<Pixels> {
        let bounds = self.inner().bounds();
        #[cfg(target_os = "macos")]
        let bounds = below_title_bar(bounds, self.inner().content_size());
        #[cfg(target_os = "windows")]
        let bounds = crate::windows_frame::content_bounds(self.inner().as_ref()).unwrap_or(bounds);
        bounds
    }

    /// Keeps the window buttons where the app has them, except in full screen, where they are in the system's own bar.
    fn space_buttons(&self) {
        #[cfg(target_os = "macos")]
        if let Some(spacing) = self.options.window_button_spacing
            && self.places_buttons
            && !self.inner().is_fullscreen()
        {
            super::window_buttons::space(self.inner().as_ref(), f64::from(spacing));
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
impl HasWindowHandle for ScaledWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.inner().window_handle()
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl HasWindowHandle for ScaledWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = self.inner().window_handle()?.as_raw();
        // SAFETY: the system's window that it names lives as long as gpui's, which `self` keeps.
        Ok(unsafe { WindowHandle::borrow_raw(handle) })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
impl HasDisplayHandle for ScaledWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.inner().display_handle()
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl HasDisplayHandle for ScaledWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let handle = self.inner().display_handle()?.as_raw();
        // SAFETY: as for the window.
        Ok(unsafe { DisplayHandle::borrow_raw(handle) })
    }
}

/// Methods without anything to scale.
macro_rules! forward {
    ($($(#[$meta:meta])* fn $name:ident(&self $(, $arg:ident: $ty:ty)*) $(-> $ret:ty)?;)*) => {
        $($(#[$meta])* fn $name(&self $(, $arg: $ty)*) $(-> $ret)? { self.inner().$name($($arg),*) })*
    };
}

macro_rules! forward_mut {
    ($(fn $name:ident(&mut self $(, $arg:ident: $ty:ty)*) $(-> $ret:ty)?;)*) => {
        $(fn $name(&mut self $(, $arg: $ty)*) $(-> $ret)? { self.inner_mut().$name($($arg),*) })*
    };
}

impl PlatformWindow for ScaledWindow {
    /// Where the content is, for a place in it to be found on the screen.
    fn bounds(&self) -> Bounds<Pixels> {
        unscaled_bounds(self.content_bounds())
    }

    fn window_bounds(&self) -> WindowBounds {
        let bounds = unscaled_window_bounds(match self.inner().window_bounds() {
            // It opens there again (`windows_frame::make_room`).
            WindowBounds::Windowed(_) if cfg!(target_os = "windows") => WindowBounds::Windowed(self.content_bounds()),
            bounds => bounds,
        });
        if self.fake_full_screen.is_some() && self.is_fullscreen() { WindowBounds::Fullscreen(bounds.get_bounds()) } else { bounds }
    }

    fn toggle_fullscreen(&self) {
        match &self.fake_full_screen {
            Some(full_screen) => {
                full_screen.set(!full_screen.get());
                // The app is busy with the window now.
                let resized = self.resized.clone();
                self.executor.spawn(async move { resized.call() }).detach();
            }
            None => self.inner().toggle_fullscreen(),
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.fake_full_screen.as_ref().map_or_else(|| self.inner().is_fullscreen(), Cell::get)
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        unscaled_window_bounds(self.inner().inner_window_bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        unscaled(self.inner().content_size())
    }

    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        unscaled_bounds(self.inner().visual_viewport_bounds())
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.inner.resize(screen_size(size))
    }

    fn scale_factor(&self) -> f32 {
        self.inner().scale_factor() * factor()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner().display().map(ScaledDisplay::of)
    }

    fn mouse_position(&self) -> Point<Pixels> {
        from_screen(self.inner().mouse_position())
    }

    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.inner.on_input(Box::new(move |input| {
            if let PlatformInput::ModifiersChanged(event) = &input {
                jolt_ui::menu_bar::modifiers_changed(event.modifiers);
            }
            callback(unscaled_input(input))
        }))
    }

    fn on_resize(&self, callback: Resized) {
        *self.resized.callback.borrow_mut() = Some(callback);
        let resized = self.resized.clone();
        self.inner().on_resize(Box::new(move |size, scale| {
            resized.size.set((size, scale));
            resized.call();
        }))
    }

    fn on_hit_test_native_view(&self, mut callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>) {
        self.inner().on_hit_test_native_view(Box::new(move |at| callback(from_screen(at))))
    }

    fn start_window_move(&self) {
        self.inner.start_window_move()
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.on_request_frame(callback)
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.inner().on_close(callback)
    }

    fn is_active(&self) -> bool {
        self.options.always_active || self.inner().is_active()
    }

    fn on_active_status_change(&self, mut callback: Box<dyn FnMut(bool)>) {
        let always = self.options.always_active;
        let set = self.activation.setter();
        self.inner().on_active_status_change(Box::new(move |active| {
            let active = always || active;
            set(active);
            jolt_ui::menu_bar::activation_changed();
            callback(active);
        }))
    }

    fn set_input_handler(&mut self, handler: PlatformInputHandler) {
        self.inner_mut().set_input_handler(handler)
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner_mut().take_input_handler()
    }

    // In the system's units already (`ide_scale::handle_input`).
    fn start_external_drag(&self, payload: &ExternalDragPayload) -> bool {
        let mut payload = payload.clone();
        if let ExternalDragPayload::Text(TextDrag { image: Some(image), .. }) = &mut payload {
            image.bounds = area_to_screen(image.bounds);
        }
        self.inner().start_external_drag(&payload)
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.inner().update_ime_position(bounds)
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        self.inner().show_window_menu(to_screen(position))
    }

    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        let region = region.map(|region| region.iter().map(|bounds| bounds.map(|value| value * factor())).collect::<Vec<_>>());
        self.inner().set_input_region(region.as_deref())
    }

    // The system may lay its title bar out for each of these, and in between.
    fn draw(&self, scene: &Scene) -> DrawOutcome {
        self.space_buttons();
        self.inner.draw(scene)
    }

    fn activate(&self) {
        jolt_ui::menu_bar::window_comes_to_front();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.inner.activate_frame();
        self.inner().activate();
    }

    fn set_title(&mut self, title: &str) {
        self.inner_mut().set_title(title);
        self.space_buttons();
    }

    #[cfg(target_os = "macos")]
    fn set_edited(&mut self, edited: bool) {
        self.inner_mut().set_edited(edited);
        self.space_buttons();
    }

    #[cfg(target_os = "macos")]
    fn set_document_path(&self, path: Option<&Path>) {
        self.inner().set_document_path(path);
        self.space_buttons();
    }

    // The buttons are the system's, whose size stays.
    #[cfg(target_os = "macos")]
    fn set_traffic_light_position(&self, position: Point<Pixels>) {
        self.inner().set_traffic_light_position(position);
        self.space_buttons();
    }

    fn set_client_inset(&self, inset: Pixels) {
        self.inner().set_client_inset(inset * factor())
    }

    gpui::if_x11! {
        fn map_window(&mut self) -> Result<()> {
            self.inner_mut().map_window()
        }
    }

    gpui::if_wayland! {
        fn set_exclusive_zone(&self, zone: Pixels) {
            self.inner().set_exclusive_zone(zone * factor())
        }

        fn set_exclusive_edge(&self, edge: gpui::layer_shell::Anchor) {
            self.inner().set_exclusive_edge(edge)
        }

        fn set_client_corner_radii(&self, radii: gpui::Corners<Pixels>) {
            self.inner().set_client_corner_radii(radii.map(|radius| *radius * factor()))
        }
    }

    // SAFETY: the caller keeps the inner window's contract.
    unsafe fn attach_native_view(&self, id: NativeViewId, view: std::ptr::NonNull<std::ffi::c_void>) -> Option<Box<dyn std::any::Any>> {
        unsafe { self.inner().attach_native_view(id, view) }
    }

    forward! {
        fn is_maximized(&self) -> bool;
        fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>);
        fn prepare_frame(&self) -> bool;
        fn appearance(&self) -> WindowAppearance;
        fn modifiers(&self) -> Modifiers;
        fn capslock(&self) -> Capslock;
        fn prompt(&self, level: PromptLevel, message: &str, detail: Option<&str>, answers: &[PromptButton]) -> Option<oneshot::Receiver<usize>>;
        fn request_attention(&self);
        fn visibility(&self) -> WindowVisibility;
        fn is_hovered(&self) -> bool;
        fn background_appearance(&self) -> WindowBackgroundAppearance;
        fn set_background_appearance(&self, appearance: WindowBackgroundAppearance);
        fn minimize(&self);
        fn zoom(&self);
        fn debug_state(&self) -> serde_json::Value;
        fn frame_waker(&self) -> Option<Rc<dyn Fn()>>;
        fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>);
        fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn on_moved(&self, callback: Box<dyn FnMut()>);
        fn on_display_changed(&self, callback: Box<dyn FnMut()>);
        fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>);
        fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>);
        fn set_focused_native_view(&self, id: Option<NativeViewId>);
        fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>);
        fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(KeyDownEvent) -> bool>);
        fn on_appearance_changed(&self, callback: Box<dyn FnMut()>);
        fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>);
        fn schedule_frame(&self);
        fn sprite_atlas(&self) -> Rc<dyn PlatformAtlas>;
        fn is_subpixel_rendering_supported(&self) -> bool;
        fn get_title(&self) -> String;
        #[cfg(target_os = "macos")]
        fn tabbed_windows(&self) -> Option<Vec<gpui::SystemWindowTab>>;
        #[cfg(target_os = "macos")]
        fn tab_bar_visible(&self) -> bool;
        fn can_preview_files(&self) -> bool;
        fn preview_file(&self, path: &Path, dismiss: Vec<KeybindingKeystroke>);
        #[cfg(target_os = "macos")]
        fn toggle_simple_fullscreen(&self);
        #[cfg(target_os = "macos")]
        fn is_simple_fullscreen(&self) -> bool;
        fn set_native_titlebar_visibility(&self, visible: bool);
        #[cfg(target_os = "macos")]
        fn show_character_palette(&self);
        fn titlebar_double_click(&self, is_resizable: bool, is_minimizable: bool);
        #[cfg(target_os = "macos")]
        fn on_move_tab_to_new_window(&self, callback: Box<dyn FnMut()>);
        #[cfg(target_os = "macos")]
        fn on_merge_all_windows(&self, callback: Box<dyn FnMut()>);
        #[cfg(target_os = "macos")]
        fn on_select_previous_tab(&self, callback: Box<dyn FnMut()>);
        #[cfg(target_os = "macos")]
        fn on_select_next_tab(&self, callback: Box<dyn FnMut()>);
        #[cfg(target_os = "macos")]
        fn on_toggle_tab_bar(&self, callback: Box<dyn FnMut()>);
        #[cfg(target_os = "macos")]
        fn merge_all_windows(&self);
        #[cfg(target_os = "macos")]
        fn move_tab_to_new_window(&self);
        #[cfg(target_os = "macos")]
        fn toggle_window_tab_overview(&self);
        #[cfg(target_os = "macos")]
        fn set_tabbing_identifier(&self, identifier: Option<String>);
        fn native_window_state(&self) -> Option<Vec<u8>>;
        fn restore_native_window_state(&self, state: &[u8]);
        #[cfg(target_os = "windows")]
        fn get_raw_handle(&self) -> windows::Win32::Foundation::HWND;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        fn request_decorations(&self, decorations: gpui::WindowDecorations);
        fn can_start_external_drag(&self) -> bool;
        fn start_window_resize(&self, edge: ResizeEdge);
        fn window_decorations(&self) -> Decorations;
        fn window_controls(&self) -> WindowControls;
        fn gpu_specs(&self) -> Option<GpuSpecs>;
        fn insets(&self) -> WindowInsets;
        fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>);
        fn set_back_handler(&self, callback: Box<dyn FnMut()>);
        fn set_back_enabled(&self, enabled: bool);
        fn show_soft_keyboard(&self);
        fn hide_soft_keyboard(&self);
        fn text_input_state_changed(&self, change: TextInputStateChange);
        fn play_system_bell(&self);
        fn a11y_init(&self, callbacks: A11yCallbacks);
        fn a11y_tree_update(&self, update: gpui::accesskit::TreeUpdate);
        fn a11y_update_window_bounds(&self);
        #[cfg(feature = "debug-port")]
        fn render_to_image(&self, scene: &Scene) -> Result<gpui::BgraImage>;
    }

    forward_mut! {
        fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration);
        fn set_app_id(&mut self, app_id: &str);
    }
}

#[derive(Debug)]
pub(super) struct ScaledDisplay(Rc<dyn PlatformDisplay>);

impl ScaledDisplay {
    pub fn of(display: Rc<dyn PlatformDisplay>) -> Rc<dyn PlatformDisplay> {
        Rc::new(Self(display))
    }
}

impl PlatformDisplay for ScaledDisplay {
    fn id(&self) -> DisplayId {
        self.0.id()
    }

    fn uuid(&self) -> Result<uuid::Uuid> {
        self.0.uuid()
    }

    fn bounds(&self) -> Bounds<Pixels> {
        unscaled_bounds(self.0.bounds())
    }

    fn refresh_interval(&self) -> Option<std::time::Duration> {
        self.0.refresh_interval()
    }

    fn visible_bounds(&self) -> Bounds<Pixels> {
        unscaled_bounds(self.0.visible_bounds())
    }

    fn default_bounds(&self) -> Bounds<Pixels> {
        unscaled_bounds(self.0.default_bounds())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_is_at_a_whole_position() {
        let size = gpui::size(px(256.), px(268.));
        let at = |x, y| Bounds::new(gpui::point(px(x), px(y)), size);
        assert_eq!(screen_bounds(at(100.4, 300.5)), at(100., 301.));
        assert_eq!(screen_bounds(at(-100.4, 300.)), at(-100., 300.));
    }

    #[test]
    fn the_content_is_below_the_title_bar() {
        let frame = Bounds::new(gpui::point(px(100.), px(50.)), gpui::size(px(800.), px(632.)));
        let content = Bounds::new(gpui::point(px(100.), px(82.)), gpui::size(px(800.), px(600.)));
        assert_eq!(below_title_bar(frame, content.size), content);
        // Under a title bar, or in full screen, it is all of the window.
        assert_eq!(below_title_bar(frame, frame.size), frame);
    }
}
