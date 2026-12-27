//! The platform that Jolt and its component gallery run on: gpui's own, with the text system that lays UI text out as
//! IntelliJ's UI does (see `jolt_ui::integer_metrics`) and native resize handling on macOS.

#[cfg(any(target_os = "linux", target_os = "freebsd", test))]
mod rounded_scene;
mod scaled_window;
#[cfg(target_os = "macos")]
mod window_buttons;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod window_cell;
#[cfg(target_os = "windows")]
mod windows_frame;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{
    Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, ClipboardItem, ClipboardReadError,
    CursorStyle, ForegroundExecutor, GraphicalEnvironment, Keymap, Menu, MenuItem, OwnedMenu, PathPromptOptions, Platform, PlatformDisplay,
    PlatformGestures, PlatformInfo, PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, PowerMode,
    ScreenCaptureSource, SystemNotification, SystemNotificationResponse, Task, ThermalState, WindowAppearance, WindowButtonLayout,
    WindowParams, WindowingRequest,
};
use smallvec::SmallVec;

#[cfg(feature = "debug-port")]
thread_local! {
    /// The answer that a test has for the next file chooser: a path, or none as if it was cancelled.
    pub static CHOSEN_PATH: std::cell::Cell<Option<Option<PathBuf>>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// What a test instance has on its own clipboard.
    static CLIPBOARD: std::cell::RefCell<Option<ClipboardItem>> = const { std::cell::RefCell::new(None) };
}

/// What differs between the programs that run on it.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformOptions {
    /// The windows' application id: by it a Linux desktop finds the `.desktop` file, and with it the icon and the name.
    pub app_id: &'static str,
    /// From one of macOS's window buttons to the next, in title bars of the app's own; the system's distance without it.
    pub window_button_spacing: Option<f32>,
    /// Windows draw as active whether they are or not, for captures made in the background.
    pub always_active: bool,
    /// The user's browser, Finder and clipboard stay as they are, and file dialogs end without a file: for runs that press everything.
    pub isolated: bool,
}

pub struct JoltPlatform {
    inner: Rc<dyn Platform>,
    text_system: Arc<dyn PlatformTextSystem>,
    options: PlatformOptions,
}

impl JoltPlatform {
    pub fn new(inner: Rc<dyn Platform>, options: PlatformOptions) -> Self {
        // The UI's text metrics depend on the default screen, as IntelliJ sets them up at start.
        jolt_ui::fonts::detect_ui_fractional_metrics();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        jolt_ui::popup_window::set_linux_popups(jolt_ui::popup_window::LinuxPopups {
            frame_of: window_cell::frame_of,
            round_corners: window_cell::round_corners,
        });
        let text_system = Arc::new(jolt_ui::integer_metrics::IntegerMetricsTextSystem::new(inner.text_system()));
        Self { inner, text_system, options }
    }
}

/// Whether this is a test instance, which must leave the user's browser, Finder and clipboard alone.
pub fn is_test_instance() -> bool {
    cfg!(feature = "debug-port") && std::env::var_os("JOLT_LOG_LINKS").is_some()
}

impl JoltPlatform {
    fn is_isolated(&self) -> bool {
        self.options.isolated || is_test_instance()
    }

    /// Whether what would open in another program is only logged: in tests.
    fn only_logs(&self, opened: impl std::fmt::Display) -> bool {
        let only_logs = self.is_isolated();
        if only_logs {
            log::info!("Not opening {opened}");
        }
        only_logs
    }
}

/// The answer of a file dialog that was closed without a choice.
fn no_choice<T: 'static>() -> oneshot::Receiver<Result<Option<T>>> {
    let (sender, receiver) = oneshot::channel();
    sender.send(Ok(None)).ok();
    receiver
}

impl Platform for JoltPlatform {
    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }

    fn background_executor(&self) -> BackgroundExecutor {
        self.inner.background_executor()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        self.inner.run(on_finish_launching)
    }

    fn quit(&self) {
        self.inner.quit()
    }

    fn set_initial_windowing(&self, request: WindowingRequest) {
        self.inner.set_initial_windowing(request)
    }

    fn request_windowing(&self, request: WindowingRequest) -> Task<anyhow::Result<()>> {
        self.inner.request_windowing(request)
    }

    fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>) {
        self.inner.restart(binary_path, arguments)
    }

    fn activate(&self, ignoring_other_apps: bool) {
        self.inner.activate(ignoring_other_apps)
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) {
        self.inner.set_activation_policy(policy)
    }

    fn hide(&self) {
        self.inner.hide()
    }

    fn hide_other_apps(&self) {
        self.inner.hide_other_apps()
    }

    fn unhide_other_apps(&self) {
        self.inner.unhide_other_apps()
    }

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.inner.displays().into_iter().map(scaled_window::ScaledDisplay::of).collect()
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.primary_display().map(scaled_window::ScaledDisplay::of)
    }

    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_displays_changed(callback)
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        let active = self.inner.active_window();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let active = active.map(window_cell::focused);
        active
    }

    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        self.inner.window_stack()
    }

    fn is_screen_capture_supported(&self) -> bool {
        self.inner.is_screen_capture_supported()
    }

    fn screen_capture_sources(&self) -> oneshot::Receiver<anyhow::Result<Vec<Rc<dyn ScreenCaptureSource>>>> {
        self.inner.screen_capture_sources()
    }

    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let places_buttons = options.titlebar.as_ref().is_some_and(|titlebar| titlebar.traffic_light_position.is_some());
        #[cfg(target_os = "windows")]
        let (is_popup, own_title_bar) =
            (options.kind == gpui::WindowKind::PopUp, options.titlebar.as_ref().is_none_or(|titlebar| titlebar.appears_transparent));
        #[cfg(target_os = "windows")]
        let cloak = is_popup.then(windows_frame::CloakAsShown::new);
        #[allow(unused_mut)]
        let mut options = scaled_window::window_params(options, self.options.app_id);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let (owner, focusable) = {
            let owner = if let gpui::WindowKind::AnchoredPopup(popup) = &options.kind { Some(popup.parent) } else { None };
            if self.inner.compositor_name() == "Wayland" {
                window_cell::anchor(&mut options);
            } else if owner.is_some() {
                // X11 has it where its bounds are.
                options.kind = gpui::WindowKind::PopUp;
            }
            (owner, options.focus)
        };
        #[allow(unused_mut)]
        let mut window = self.inner.open_window(handle, options)?;
        // Only Wayland's windows take it from the parameters. Without it the desktop shows an X11 window as "Unknown", with no icon.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        window.set_app_id(self.options.app_id);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let window = window_cell::WindowCell::new(window, handle, owner, focusable, self.foreground_executor());
        #[cfg(target_os = "windows")]
        drop(cloak);
        #[cfg(target_os = "macos")]
        if let Some(view) = native_view(window.as_ref()) {
            // gpui_platform_macos uses NSViewLayerContentsRedrawDuringViewResize.
            // While Metal is preparing a replacement drawable, AppKit's default
            // ScaleAxesIndependently stretches the previous frame to the new bounds.
            // Keep that frame at its original scale and origin so fixed controls
            // (especially the project widget) don't move between submissions.
            view.setLayerContentsPlacement(objc2_app_kit::NSViewLayerContentsPlacement::TopLeft);
        }
        #[allow(unused_mut)]
        let mut window = scaled_window::ScaledWindow::new(window, places_buttons, self.options, self.foreground_executor());
        #[cfg(target_os = "windows")]
        window.correct_frame(is_popup, own_title_bar);
        Ok(Box::new(window))
    }

    fn window_appearance(&self) -> WindowAppearance {
        self.inner.window_appearance()
    }

    fn set_window_appearance(&self, appearance: Option<WindowAppearance>) {
        self.inner.set_window_appearance(appearance)
    }

    fn button_layout(&self) -> Option<WindowButtonLayout> {
        self.inner.button_layout()
    }

    fn text_scale_factor(&self) -> f32 {
        self.inner.text_scale_factor()
    }

    fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_text_scale_factor_change(callback)
    }

    fn open_url(&self, url: &str) {
        if !self.only_logs(url) {
            self.inner.open_url(url)
        }
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.inner.on_open_urls(callback)
    }

    fn register_url_scheme(&self, url: &str) -> Task<Result<()>> {
        self.inner.register_url_scheme(url)
    }

    fn prompt_for_paths(&self, options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        #[cfg(feature = "debug-port")]
        if let Some(answer) = CHOSEN_PATH.take() {
            let (sender, receiver) = oneshot::channel();
            sender.send(Ok(answer.map(|path| vec![path]))).ok();
            return receiver;
        }
        if self.options.isolated {
            return no_choice();
        }
        self.inner.prompt_for_paths(options)
    }

    fn prompt_for_new_path(&self, directory: &Path, suggested_name: Option<&str>) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        #[cfg(feature = "debug-port")]
        if let Some(answer) = CHOSEN_PATH.take() {
            log::info!("Asked for a new file in {} called {suggested_name:?}", directory.display());
            let (sender, receiver) = oneshot::channel();
            sender.send(Ok(answer)).ok();
            return receiver;
        }
        if self.options.isolated {
            return no_choice();
        }
        self.inner.prompt_for_new_path(directory, suggested_name)
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.inner.can_select_mixed_files_and_dirs()
    }

    fn reveal_path(&self, path: &Path) {
        if !self.only_logs(path.display()) {
            self.inner.reveal_path(path)
        }
    }

    fn open_with_system(&self, path: &Path) {
        if !self.only_logs(path.display()) {
            self.inner.open_with_system(path)
        }
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_quit(callback)
    }

    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_reopen(callback)
    }

    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_sleep(callback)
    }

    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_wake(callback)
    }

    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.inner.on_app_lifecycle(callback)
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_memory_warning(callback)
    }

    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        self.inner.gestures()
    }

    fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        self.inner.set_menus(menus, keymap)
    }

    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.inner.get_menus()
    }

    fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
        self.inner.set_dock_menu(menu, keymap)
    }

    fn perform_dock_menu_action(&self, action: usize) {
        self.inner.perform_dock_menu_action(action)
    }

    fn add_recent_document(&self, path: &Path) {
        self.inner.add_recent_document(path)
    }

    fn update_jump_list(&self, menus: Vec<MenuItem>, entries: Vec<SmallVec<[PathBuf; 2]>>) -> Task<Vec<SmallVec<[PathBuf; 2]>>> {
        self.inner.update_jump_list(menus, entries)
    }

    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.inner.on_app_menu_action(callback)
    }

    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_will_open_app_menu(callback)
    }

    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.inner.on_validate_app_menu_command(callback)
    }

    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }

    fn thermal_state(&self) -> ThermalState {
        self.inner.thermal_state()
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_thermal_state_change(callback)
    }

    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }

    fn power_mode(&self) -> PowerMode {
        self.inner.power_mode()
    }

    fn on_power_mode_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_power_mode_change(callback)
    }

    fn set_app_identity(&self, identifier: &str, name: &str) {
        self.inner.set_app_identity(identifier, name)
    }

    fn show_system_notification(&self, notification: SystemNotification) {
        self.inner.show_system_notification(notification)
    }

    fn dismiss_system_notification(&self, tag: &str) -> Task<()> {
        self.inner.dismiss_system_notification(tag)
    }

    fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>) {
        self.inner.on_system_notification_response(callback)
    }

    fn compositor_name(&self) -> &'static str {
        self.inner.compositor_name()
    }

    fn graphical_environment(&self) -> Option<GraphicalEnvironment> {
        self.inner.graphical_environment()
    }

    fn app_path(&self) -> Result<PathBuf> {
        self.inner.app_path()
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        self.inner.set_cursor_style(style)
    }

    fn hide_cursor_until_mouse_moves(&self) {
        self.inner.hide_cursor_until_mouse_moves()
    }

    fn is_cursor_visible(&self) -> bool {
        self.inner.is_cursor_visible()
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        self.inner.should_auto_hide_scrollbars()
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        if self.is_isolated() {
            return CLIPBOARD.with_borrow(Clone::clone);
        }
        self.inner.read_from_clipboard()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        if self.is_isolated() {
            return CLIPBOARD.set(Some(item));
        }
        self.inner.write_to_clipboard(item)
    }

    fn read_from_clipboard_async(&self) -> Task<Result<Option<ClipboardItem>, ClipboardReadError>> {
        if self.is_isolated() {
            return Task::ready(Ok(self.read_from_clipboard()));
        }
        self.inner.read_from_clipboard_async()
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn read_from_primary(&self) -> Option<ClipboardItem> {
        self.inner.read_from_primary()
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn write_to_primary(&self, item: ClipboardItem) {
        self.inner.write_to_primary(item)
    }

    #[cfg(target_os = "macos")]
    fn read_from_find_pasteboard(&self) -> Option<ClipboardItem> {
        self.inner.read_from_find_pasteboard()
    }

    #[cfg(target_os = "macos")]
    fn write_to_find_pasteboard(&self, item: ClipboardItem) {
        self.inner.write_to_find_pasteboard(item)
    }

    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        self.inner.write_credentials(url, username, password)
    }

    #[cfg(target_os = "macos")]
    fn write_credentials_if_not_exists(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<bool>> {
        self.inner.write_credentials_if_not_exists(url, username, password)
    }

    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }

    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.inner.delete_credentials(url)
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }

    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_keyboard_layout_change(callback)
    }
}

#[cfg(target_os = "macos")]
pub fn native_view(window: &(impl raw_window_handle::HasWindowHandle + ?Sized)) -> Option<&objc2_app_kit::NSView> {
    let raw_window_handle::RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else { return None };
    // SAFETY: gpui's MacWindow::window_handle provides the live NSView owned by the
    // window. Called on the AppKit main thread with the window borrowed.
    Some(unsafe { handle.ns_view.cast().as_ref() })
}

/// The native item of the submenu at `path` in the menu bar, by the titles.
#[cfg(target_os = "macos")]
fn native_submenu(path: &[&str]) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    // SAFETY: AppKit's documented methods of `NSApplication`, `NSMenu` and `NSMenuItem`, called on the main thread, which is
    // the only one that runs the app's code; every object is checked for nil and retained.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        let mut menu: Option<Retained<AnyObject>> = msg_send![&*app?, mainMenu];
        let mut item = None;
        for title in path {
            let title = objc2_foundation::NSString::from_str(title);
            let parent = menu?;
            let index: isize = msg_send![&*parent, indexOfItemWithTitle: &*title];
            if index < 0 {
                return None;
            }
            let found: Option<Retained<AnyObject>> = msg_send![&*parent, itemAtIndex: index];
            let found = found?;
            menu = msg_send![&*found, submenu];
            item = Some(found);
        }
        item
    }
}

/// Checks the submenu at `path` in the menu bar. gpui's menus have check marks on actions only.
pub fn check_submenu(path: &[&str]) {
    #[cfg(target_os = "macos")]
    if let Some(item) = native_submenu(path) {
        // SAFETY: `NSMenuItem.state` takes an `NSControlStateValue`, a word, here `NSControlStateValueOn`.
        let _: () = unsafe { objc2::msg_send![&*item, setState: 1isize] };
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

/// Whether the submenu at `path` in the menu bar is checked.
#[cfg(feature = "debug-port")]
pub fn is_submenu_checked(path: &[&str]) -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: as in `check_submenu`.
        native_submenu(path).is_some_and(|item| unsafe {
            let state: isize = objc2::msg_send![&*item, state];
            state == 1
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}
