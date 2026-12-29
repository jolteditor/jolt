// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/DialogWrapper.java
// - platform/platform-impl/src/com/intellij/openapi/ui/impl/DialogWrapperPeerImpl.java
// - platform/platform-impl/src/com/intellij/util/ui/OwnerOptional.java

//! A dialog (`DialogWrapper`): a window centered over the window it belongs to, its title in the
//! title bar, its content inside the content pane's insets, and the south panel under it: the help
//! button at the left and the actions at the right, in the order macOS gives them (the default
//! action last). Escape cancels; Enter performs the default action.

use std::cell::Cell;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Pixels, Render, SharedString, Size, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, actions,
    div, point, px, size,
};

use crate::button::Button;
use crate::help_tooltip::tipped;
use crate::help_topics::HelpTopics;
use crate::{ActiveTheme, button};

/// The title bar's height on macOS, where the content fills the window under a transparent title
/// bar: `UIUtil.getTransparentTitleBarHeight`, `macOSWindow.Title.height`'s default since Big Sur,
/// which `MacSystemTitleBarBorder` keeps as the root pane's top inset.
const TITLE_BAR_HEIGHT: f32 = 29.;

/// That of the system's is part of the window only on macOS, and doesn't change with the UI's size.
fn title_bar_height(cx: &App) -> f32 {
    if is_mac_like(cx) { TITLE_BAR_HEIGHT / crate::ide_scale::factor() } else { crate::window_header::expected_titled_height(cx).into() }
}

/// The content pane's border (`createContentPaneBorder`: `UIUtil.PANEL_REGULAR_INSETS`).
pub const INSET_X: f32 = 12.;
pub const INSET_Y: f32 = 8.;
/// `SouthPanel`'s top inset, and the gap between its buttons.
const SOUTH_TOP: f32 = 8.;
const BUTTON_GAP: f32 = 6.;
/// The help button's width (`createHelpButton`: a 28 pixel square in the buttons' height).
const HELP_WIDTH: f32 = button::HELP_SIZE;
/// The error text's label insets (`ErrorText.createErrorTextBorder`: 16 above, 8 below, 1 each side).
const ERROR_TOP: f32 = 16.;
const ERROR_BOTTOM: f32 = 8.;
const ERROR_SIDE: f32 = 1.;

actions!(dialog, [CancelDialog, ConfirmDialog, FocusNextComponent, FocusPreviousComponent, ShowOptions]);

const KEY_CONTEXT: &str = "Dialog";

thread_local! {
    /// The modal dialogs open, each one a modality level (`LaterInvocator`'s modal entities).
    static MODAL_DIALOGS: Cell<usize> = const { Cell::new(0) };
    /// Those of them that block the other windows, which Settings doesn't (`SettingsNonModalDialog`).
    static BLOCKING_DIALOGS: Cell<usize> = const { Cell::new(0) };
}

/// Whether the dialog that closed last was gone through with.
static COMPLETED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a dialog has closed since this was last asked, and not by cancelling it (`DialogWrapper.getExitCode`).
pub fn take_completed() -> bool {
    COMPLETED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// How many modal dialogs are open: the modality a component made now belongs to
/// (`ModalityState.defaultModalityState`).
pub fn modal_dialogs() -> usize {
    MODAL_DIALOGS.get()
}

/// A modal dialog's place in the modality count, taken before its content's window opens (a
/// `DialogWrapper` builds its content in `init`, before `show` enters the modality) and given up
/// when the dialog goes.
pub struct ModalGuard {
    blocks: bool,
}

impl ModalGuard {
    pub fn new() -> Self {
        BLOCKING_DIALOGS.set(BLOCKING_DIALOGS.get() + 1);
        MODAL_DIALOGS.set(MODAL_DIALOGS.get() + 1);
        Self { blocks: true }
    }

    /// Of a dialog that leaves the other windows usable.
    pub fn not_blocking() -> Self {
        MODAL_DIALOGS.set(MODAL_DIALOGS.get() + 1);
        Self { blocks: false }
    }

    /// Keeps the dialog modal for as long as `dialog` lives.
    pub fn hold_for<T: 'static>(self, dialog: &Entity<T>, cx: &mut App) {
        cx.observe_release(dialog, move |_, cx| {
            drop(self);
            if !is_blocked() {
                for task in std::mem::take(&mut cx.default_global::<AfterModal>().0) {
                    cx.defer(task);
                }
            }
        })
        .detach();
    }
}

/// What waits for the last modal dialog to close.
#[derive(Default)]
struct AfterModal(Vec<Box<dyn FnOnce(&mut App)>>);

impl gpui::Global for AfterModal {}

fn is_blocked() -> bool {
    BLOCKING_DIALOGS.get() > 0
}

/// Runs `task` after what goes on now, and not before every modal dialog has closed (`invokeLater` with `ModalityState.nonModal`).
pub fn later_not_modal(task: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    cx.defer(move |cx| {
        if !is_blocked() {
            task(cx);
        } else {
            cx.default_global::<AfterModal>().0.push(Box::new(task));
        }
    });
}

impl Default for ModalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ModalGuard {
    fn drop(&mut self) {
        MODAL_DIALOGS.set(MODAL_DIALOGS.get() - 1);
        if self.blocks {
            BLOCKING_DIALOGS.set(BLOCKING_DIALOGS.get() - 1);
        }
    }
}

/// The windows of the modal dialogs open, the last opened last: each blocks every window but its
/// own and those opened over it (`IdeModalityType.IDE`, an application-modal `JDialog`).
#[derive(Default)]
struct ModalWindows(Vec<gpui::AnyWindowHandle>);

impl gpui::Global for ModalWindows {}

/// The windows of the dialogs open that aren't modal, each with the window that owns it.
#[derive(Default)]
struct ModelessWindows(Vec<Modeless>);

struct Modeless {
    owner: gpui::AnyWindowHandle,
    dialog: gpui::AnyWindowHandle,
    /// Whether dialogs opened from it are its own (`UIUtil.markAsPossibleOwner`).
    is_possible_owner: bool,
}

impl gpui::Global for ModelessWindows {}

/// The dialogs of a window that aren't modal, which stay above it (`IdeModalityType.MODELESS`).
pub fn modeless_dialogs(owner: &Window, cx: &App) -> Vec<gpui::AnyWindowHandle> {
    let owner = owner.window_handle();
    let windows = cx.try_global::<ModelessWindows>().map(|windows| windows.0.as_slice()).unwrap_or_default();
    windows.iter().filter(|window| window.owner == owner).map(|window| window.dialog).collect()
}

/// Has a window that isn't modal stay above `owner`, as an owned one that can own dialogs itself, or be one of its own again
/// (`NonModalWindowWrapper.switchWindowMode`). Windows and Linux only do so for a window that was opened so.
pub fn set_floating(owner: gpui::AnyWindowHandle, window: &mut Window, floating: bool, cx: &mut App) {
    let dialog = window.window_handle();
    let windows = &mut cx.default_global::<ModelessWindows>().0;
    windows.retain(|window| window.dialog != dialog);
    if floating {
        windows.push(Modeless { owner, dialog, is_possible_owner: true });
    }
    // Only a frame can be minimized, a dialog can't.
    crate::owned_window::set_minimizable(window, !floating);
}

/// Where the window is that a dialog opened from another one belongs to: its handle, bounds and display.
struct Owner {
    window: gpui::AnyWindowHandle,
    bounds: Bounds<Pixels>,
    display: Option<std::rc::Rc<dyn gpui::PlatformDisplay>>,
}

impl Owner {
    fn new(window: &Window, cx: &App) -> Self {
        // macOS tells no window's display while they sleep. Dialogs open then too, as at the end of a long task.
        let display = window.display(cx).or_else(|| cx.primary_display());
        Self { window: window.window_handle(), bounds: window.bounds(), display }
    }

    /// That of a dialog opened from `parent`. Dialogs that aren't modal own no others, so it's the window behind them
    /// (`OwnerOptional.findOwner`).
    fn of(parent: &Window, cx: &mut App) -> Self {
        let mut owner = parent.window_handle();
        let behind = |dialog, cx: &App| {
            let window = cx.try_global::<ModelessWindows>()?.0.iter().find(|window| window.dialog == dialog)?;
            (!window.is_possible_owner).then_some(window.owner)
        };
        while let Some(behind) = behind(owner, cx) {
            owner = behind;
        }
        let behind = (owner != parent.window_handle()).then(|| owner.update(cx, |_, window, cx| Self::new(window, cx)).ok());
        behind.flatten().unwrap_or_else(|| Self::new(parent, cx))
    }
}

/// Keeps `window` as a dialog of `owner` for as long as `dialog`, its root, lives; it closes with it.
fn enter_modeless<T: 'static>(owner: gpui::AnyWindowHandle, window: &Window, dialog: &Entity<T>, cx: &mut App) {
    let own = window.window_handle();
    cx.default_global::<ModelessWindows>().0.push(Modeless { owner, dialog: own, is_possible_owner: false });
    crate::popup_window::close_with(owner, window, dialog, cx);
    cx.observe_release(dialog, move |_, cx| leave_modeless(own, cx)).detach();
}

/// The dialog of `window` has closed.
pub fn leave_modeless(window: gpui::AnyWindowHandle, cx: &mut App) {
    cx.default_global::<ModelessWindows>().0.retain(|modeless| modeless.dialog != window);
}

/// Makes `window` the topmost modal dialog for as long as `dialog`, its root, lives.
pub fn enter_modal<T: 'static>(window: &Window, dialog: &Entity<T>, cx: &mut App) {
    let own = window.window_handle();
    cx.default_global::<ModalWindows>().0.push(own);
    cx.observe_release(dialog, move |_, cx| {
        cx.default_global::<ModalWindows>().0.retain(|handle| *handle != own);
        cx.refresh_windows();
    })
    .detach();
    // The blocked windows take their blockers.
    cx.refresh_windows();
}

/// Whether `window` is a modal dialog (`PlatformCoreDataKeys.IS_MODAL_CONTEXT`).
pub fn is_modal(window: &Window, cx: &App) -> bool {
    cx.try_global::<ModalWindows>().is_some_and(|windows| windows.0.contains(&window.window_handle()))
}

/// Whether a modal dialog is open (`LaterInvocator.isInModalContext`).
pub fn has_modal(cx: &App) -> bool {
    cx.try_global::<ModalWindows>().is_some_and(|windows| !windows.0.is_empty())
}

/// The modal dialog that blocks the window of this handle, if one does.
pub(crate) fn blocker_of(window: gpui::AnyWindowHandle, cx: &App) -> Option<gpui::AnyWindowHandle> {
    let top = *cx.try_global::<ModalWindows>()?.0.last()?;
    (top != window).then_some(top)
}

/// The modal dialog that blocks `window`, if one does.
fn modal_blocker(window: &Window, cx: &App) -> Option<gpui::AnyWindowHandle> {
    blocker_of(window.window_handle(), cx)
}

/// What a window a modal dialog blocks has over its content: it takes the mouse input, and gives
/// the window's activation to the dialog, which comes to the front above it (a click on a window
/// a modal `JDialog` blocks activates the dialog). It goes last in the root of every window that
/// can be blocked, positioned.
pub fn input_blocker(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let blocker = modal_blocker(window, cx)?;
    // GPUI draws a window again as its activation changes.
    if window.is_window_active() {
        cx.defer(move |cx| {
            blocker.update(cx, |_, window, _| window.activate_window()).ok();
        });
    }
    Some(div().absolute().inset_0().occlude().cursor_default())
}

/// A press on what can't have the focus, a panel or a label, leaves it where it is, as in Swing. For the box around a dialog's
/// content, whose handle gets its keys while nothing in it has the focus.
pub fn keep_focus(content: &FocusHandle) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + use<> {
    let content = content.clone();
    move |_, window, cx| {
        if content.contains_focused(window, cx) {
            window.prevent_default();
        }
    }
}

/// Escape and Enter in a dialog (`DialogWrapper.registerKeyboardShortcuts`, the default button),
/// and Tab and Shift+Tab, which move the focus through the dialog's components in their order
/// (the focus traversal keys, with `LayoutFocusTraversalPolicy`'s order: the components as laid
/// out, top to bottom and left to right).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelDialog, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", ConfirmDialog, Some(KEY_CONTEXT)),
        // macOS (`RootPane.defaultButtonWindowKeyBindings`): Ctrl+Enter and Cmd+Enter too.
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-enter", ConfirmDialog, Some(KEY_CONTEXT)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-enter", ConfirmDialog, Some(KEY_CONTEXT)),
        // `JBOptionButton.getDefaultShowPopupShortcut`.
        KeyBinding::new("alt-shift-enter", ShowOptions, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", FocusNextComponent, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPreviousComponent, Some(KEY_CONTEXT)),
        // Swing's other keys for them, for a component that takes Tab itself, such as a table.
        KeyBinding::new("ctrl-tab", FocusNextComponent, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", FocusPreviousComponent, Some(KEY_CONTEXT)),
    ]);
}

/// Whether `keystroke` closes the active window (`CommonShortcuts.getCloseActiveWindow`), which cancels a dialog as Escape does
/// (`DialogWrapper.registerKeyboardShortcuts`).
pub fn closes_window(keystroke: &gpui::Keystroke, cx: &App) -> bool {
    crate::popup_menu::ActionKeystrokes::matches("CloseContent", keystroke, cx)
}

/// An action of the south panel (`createActions`).
#[derive(Clone)]
pub struct DialogButton {
    pub label: SharedString,
    /// The default action (`DEFAULT_ACTION`), filled, and performed by Enter.
    pub default: bool,
    /// Whether the action is enabled, read as the dialog renders (`Action.setEnabled`).
    enabled: Option<std::rc::Rc<EnabledCheck>>,
    /// The options of an `OptionAction`, which make the button a `JBOptionButton`.
    options: Vec<DialogButtonOption>,
    /// The options as the content's state has them, over `options`.
    options_now: Option<std::rc::Rc<OptionsCheck>>,
    /// The text as the content's state sets it (`setOKButtonText`), over `label`.
    text: Option<std::rc::Rc<LabelCheck>>,
    /// Shown but not working yet (`crate::unported`).
    unported: bool,
    /// Where the button is, told as it draws.
    bounds: Option<ButtonBounds>,
    /// `Action.SHORT_DESCRIPTION`.
    tooltip: Option<std::rc::Rc<TooltipCheck>>,
    /// `FOCUSED_ACTION`.
    is_focused: bool,
}

/// Where a dialog's button is in its window.
pub type ButtonBounds = std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>;

type LabelCheck = dyn Fn(&App) -> SharedString;
type TooltipCheck = dyn Fn(&App) -> Option<SharedString>;
type OptionsCheck = dyn Fn(&App) -> Vec<DialogButtonOption>;

/// One of an option button's options: its text, whether it is enabled and what it does.
#[derive(Clone)]
pub struct DialogButtonOption {
    pub label: SharedString,
    enabled: Option<std::rc::Rc<EnabledCheck>>,
    tooltip: Option<SharedString>,
}

impl DialogButtonOption {
    pub fn new(label: impl Into<SharedString>, enabled: bool, tooltip: Option<SharedString>) -> Self {
        Self { label: label.into(), enabled: Some(std::rc::Rc::new(move |_| enabled)), tooltip }
    }
}

type EnabledCheck = dyn Fn(&App) -> bool;
/// What a key does while a button of the dialog has the focus: the result to close with, if the key is for that.
pub type SouthKey = dyn Fn(&gpui::Keystroke) -> Option<DialogResult>;
/// What is wrong with the dialog's input, read as it renders (`setErrorText`).
pub type ErrorCheck = dyn Fn(&App) -> Option<SharedString>;
/// The content's preferred size, read as the dialog renders (`pack` after the content changes).
pub type PackCheck = dyn Fn(&App) -> Size<f32>;

/// What a dialog's content packs the window around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packed {
    /// How often it has asked for it.
    pub times: usize,
    pub size: Size<f32>,
    /// Whether the window keeps its width where it is wider: the content's preferred width is a part of its width.
    pub keeps_width: bool,
}

/// How a dialog's window follows its content's size as that changes.
#[derive(Clone)]
pub enum Follow {
    /// To the content's preferred size, each time it asks for it (`pack`).
    Preferred(std::rc::Rc<dyn Fn(&App) -> Packed>),
    /// Only up to the content's minimum size, as every dialog's root pane has it
    /// (`DialogRootPane.validate`, `Window.setMinimumSize`): it grows to it and never shrinks back.
    Minimum(std::rc::Rc<PackCheck>),
}

/// Whether the dialog may close with a result, asked before it does (`doOKAction` keeping the
/// dialog open); it gets the dialog's window.
pub type CloseCheck = dyn Fn(DialogResult, &mut Window, &mut App) -> bool;

impl DialogButton {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            default: false,
            enabled: None,
            options: Vec::new(),
            options_now: None,
            text: None,
            unported: false,
            bounds: None,
            tooltip: None,
            is_focused: false,
        }
    }

    pub fn default(label: impl Into<SharedString>) -> Self {
        Self { default: true, ..Self::new(label) }
    }

    /// Adds an option, chosen from the popup under the button's arrow (`OptionAction.getOptions`),
    /// enabled while `enabled` holds.
    pub fn option(mut self, label: impl Into<SharedString>, enabled: impl Fn(&App) -> bool + 'static) -> Self {
        self.options.push(DialogButtonOption { label: label.into(), enabled: Some(std::rc::Rc::new(enabled)), tooltip: None });
        self
    }

    /// Takes its options from `options` as the content's state changes (`JBOptionButton.setOptions`).
    pub fn options_when(mut self, options: impl Fn(&App) -> Vec<DialogButtonOption> + 'static) -> Self {
        self.options_now = Some(std::rc::Rc::new(options));
        self
    }

    fn options(&self, cx: &App) -> Vec<DialogButtonOption> {
        self.options_now.as_ref().map_or_else(|| self.options.clone(), |options| options(cx))
    }

    /// Enabled while `enabled` holds, as the content's state changes.
    pub fn enabled_when(mut self, enabled: impl Fn(&App) -> bool + 'static) -> Self {
        self.enabled = Some(std::rc::Rc::new(enabled));
        self
    }

    /// Marks the button as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    /// Keeps where the button is in `bounds`, for a balloon at it.
    pub fn bounds_in(mut self, bounds: ButtonBounds) -> Self {
        self.bounds = Some(bounds);
        self
    }

    /// What it does, in a tooltip (`Action.SHORT_DESCRIPTION`).
    pub fn tooltip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip_when(move |_| Some(text.clone()))
    }

    /// The same as the content's state changes.
    pub fn tooltip_when(mut self, text: impl Fn(&App) -> Option<SharedString> + 'static) -> Self {
        self.tooltip = Some(std::rc::Rc::new(text));
        self
    }

    fn tooltip_text(&self, cx: &App) -> Option<SharedString> {
        self.tooltip.as_ref().and_then(|text| text(cx))
    }

    /// Has it take the focus on macOS, if the content doesn't (`FOCUSED_ACTION`). Elsewhere that stays with the default button
    /// (`DialogWrapper.getPreferredFocusedComponent`).
    pub fn focused(mut self) -> Self {
        self.is_focused = true;
        self
    }

    /// Takes its text from `text` as the content's state changes (`setOKButtonText`).
    pub fn label_when(mut self, text: impl Fn(&App) -> SharedString + 'static) -> Self {
        self.text = Some(std::rc::Rc::new(text));
        self
    }

    /// The text shown now.
    pub fn text(&self, cx: &App) -> SharedString {
        self.text.as_ref().map_or_else(|| self.label.clone(), |text| text(cx))
    }

    /// The button's element, telling where it is.
    fn recorded(&self, element: impl IntoElement) -> gpui::AnyElement {
        let Some(kept) = self.bounds.clone() else { return element.into_any_element() };
        let recorder = gpui::canvas(move |bounds, _, _| kept.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        div().relative().flex_none().child(element).child(recorder).into_any_element()
    }

    fn is_enabled(&self, cx: &App) -> bool {
        self.enabled.as_ref().is_none_or(|enabled| enabled(cx))
    }
}

/// How a dialog closed: by one of its buttons (its index), or cancelled (`CANCEL_EXIT_CODE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogResult {
    Button(usize),
    /// A left-side button (`createLeftSideActions`), by its index.
    Left(usize),
    /// An option of a button: the button's index and the option's.
    Option(usize, usize),
    Cancel,
}

/// The "do not ask" check box at the south panel's left (`setDoNotAskOption`): its text, and its
/// state, which the dialog's owner reads once it closes.
#[derive(Clone)]
pub struct DoNotAsk {
    pub text: SharedString,
    pub checked: std::rc::Rc<std::cell::Cell<bool>>,
}

/// The room after the "do not ask" check box and after the left-side buttons
/// (`createSouthPanel`: `emptyRight(20)`).
const SOUTH_GROUP_GAP: f32 = 20.;

/// A panel at the south panel's left, after the help button (`createSouthAdditionalPanel`): its
/// width, its height where it is more than the buttons', and how it renders.
#[derive(Clone)]
pub struct SouthAdditional {
    pub width: f32,
    pub height: f32,
    pub render: std::rc::Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyElement>,
}

type CloseHandler = Box<dyn FnOnce(DialogResult, &mut App)>;

pub struct DialogWrapper {
    /// The buttons' indices from left to right.
    button_order: Vec<usize>,
    title: SharedString,
    content: AnyView,
    /// The window it opened over.
    owner: Option<gpui::AnyWindowHandle>,
    buttons: Vec<DialogButton>,
    help: Option<&'static str>,
    content_border: bool,
    south_insets: SouthInsets,
    south_additional: Option<SouthAdditional>,
    do_not_ask: Option<DoNotAsk>,
    left_buttons: Vec<DialogButton>,
    /// Whether it has a south panel (`createSouthPanel`).
    has_south: bool,
    /// How often the content has packed the window.
    packed: usize,
    pack: Option<Follow>,
    /// The window's least size without an error, and the one it was last given (`myLastMinimumSize`).
    min_size: Size<Pixels>,
    set_min_size: Size<Pixels>,
    /// Whether that least size is the dialog's own, whatever its content's (`isAutoAdjustable`).
    fixed_min_size: bool,
    /// The open options popup of an option button: the button's index.
    options_popup: crate::popup_menu::ContextMenu,
    got_it_tooltips: Entity<crate::got_it_tooltip::GotItTooltips>,
    /// Where the option buttons' arrows are, by the button's index, and the button whose options the keyboard showed last
    /// (`myCurrentOptionsButtonIndex`).
    option_arrows: std::collections::HashMap<usize, ButtonBounds>,
    options_shown: Option<usize>,
    error: Option<std::rc::Rc<ErrorCheck>>,
    before_close: Option<std::rc::Rc<CloseCheck>>,
    south_key: Option<std::rc::Rc<SouthKey>>,
    keep_place: Option<KeptPlace>,
    /// The south panel's width with its insets, the least the dialog's can be.
    min_width: Pixels,
    /// The window's size without an error (`myActualSize`), and whether it has grown to show one.
    size: Size<Pixels>,
    error_shown: bool,
    /// The window's size when the dialog asked for another, and that one, until it has changed (`myResizeInProgress`).
    resizing: Option<(Size<Pixels>, Size<Pixels>)>,
    on_close: Option<CloseHandler>,
    focus_handle: FocusHandle,
    /// The south panel's buttons' focus handles: the left side's, then the right side's.
    button_focus: Vec<FocusHandle>,
}

/// What a dialog knows of its place as it closes.
struct KeptPlace {
    keep: std::rc::Rc<dyn Fn(Bounds<Pixels>, &Window, &App)>,
    /// `myInitialSize`: the size it opened with.
    initial_size: Size<Pixels>,
    last_size: Option<Size<Pixels>>,
}

impl KeptPlace {
    /// `MyWindowListener.saveSize`: the location, and the size once the user has changed it.
    fn save(&self, size: Size<Pixels>, window: &Window, cx: &App) {
        let mut bounds = Bounds::new(window.bounds().origin, size);
        if bounds.size == self.initial_size {
            bounds.size = self.last_size.unwrap_or_default();
        }
        (self.keep)(bounds, window, cx);
    }
}

impl Focusable for DialogWrapper {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The room around what the south panel holds (its border).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SouthInsets {
    pub top: f32,
    pub side: f32,
    pub bottom: f32,
    /// Whether a line goes over it, from side to side.
    pub line: bool,
}

impl SouthInsets {
    /// That of a dialog whose content goes to its edges (`DialogStyle.COMPACT`).
    pub const COMPACT: Self = Self { top: SOUTH_TOP, side: INSET_X, bottom: INSET_Y, line: true };

    fn line_height(self) -> f32 {
        if self.line { 1. } else { 0. }
    }
}

impl Default for SouthInsets {
    fn default() -> Self {
        Self { top: SOUTH_TOP, side: INSET_X, bottom: INSET_Y, line: false }
    }
}

/// Where Windows and Linux have a dialog's buttons, whose order is macOS's (`sortActionsOnMac`): the cancel button first and the
/// default one last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonOrder {
    /// The default one first, as `createActions` has them.
    #[default]
    DefaultFirst,
    /// The other way around, where `createActions` reverses them itself for macOS (`RefactoringDialog`).
    Reversed,
    /// The order is the system's already.
    AsGiven,
}

impl ButtonOrder {
    /// The indices of `buttons` from left to right.
    fn from_left(self, buttons: &[DialogButton], cx: &App) -> Vec<usize> {
        let defaults: Vec<_> = buttons.iter().map(|button| button.default).collect();
        if is_mac_like(cx) { (0..buttons.len()).collect() } else { self.elsewhere(&defaults) }
    }

    fn elsewhere(self, defaults: &[bool]) -> Vec<usize> {
        let mut order: Vec<_> = (0..defaults.len()).collect();
        match self {
            Self::DefaultFirst => order.sort_by_key(|&index| !defaults[index]),
            Self::Reversed => order.reverse(),
            Self::AsGiven => {}
        }
        order
    }
}

/// Whether dialogs have their buttons as macOS does.
pub fn is_mac_like(cx: &App) -> bool {
    cfg!(target_os = "macos") && !crate::window_header::imitates(cx)
}

/// What a dialog shows.
pub struct DialogOptions {
    pub title: SharedString,
    pub content: AnyView,
    /// The content's preferred size (`getPreferredSize` of the north and center panels), which
    /// the dialog packs around.
    pub content_size: Size<f32>,
    /// The window's size when the dialog has none of its own yet (`getInitialSize`); none packs around the content.
    pub initial_size: Option<Size<f32>>,
    /// The content's minimum size (`getMinimumSize`), which sets the dialog's least size; none
    /// keeps the dialog from shrinking below the size it opens at.
    pub content_min_size: Option<Size<f32>>,
    /// The window's own least size (`Window.setMinimumSize`), of a dialog that isn't auto-adjustable; it goes before its
    /// content's.
    pub window_min_size: Option<Size<f32>>,
    /// In macOS's order, but for the dialogs whose `button_order` says otherwise.
    pub buttons: Vec<DialogButton>,
    pub button_order: ButtonOrder,
    /// The topic of its help (`getHelpId`); with one it has a help button.
    pub help: Option<&'static str>,
    /// Whether the content sits inside the content pane's insets (`createContentPaneBorder`), or
    /// fills the dialog's sides and top as it does when that border is null.
    pub content_border: bool,
    pub south_insets: SouthInsets,
    pub south_additional: Option<SouthAdditional>,
    pub do_not_ask: Option<DoNotAsk>,
    /// The buttons at the south panel's left (`createLeftSideActions`).
    pub left_buttons: Vec<DialogButton>,
    /// The content's size as it changes, which the dialog follows; none keeps the size it opened at.
    pub pack: Option<Follow>,
    /// The component that has the focus when the dialog opens (`getPreferredFocusedComponent`).
    pub focus: Option<FocusHandle>,
    /// The error to show above the buttons, if any; the dialog grows to show it.
    pub error: Option<std::rc::Rc<ErrorCheck>>,
    /// Asked before the dialog closes; it stays open when this says no.
    pub before_close: Option<std::rc::Rc<CloseCheck>>,
    /// Where it was the last time (`getDimensionServiceKey`); none opens it over its parent each time.
    pub place: Option<DialogPlace>,
    /// Whether it blocks the other windows (`IdeModalityType.IDE`).
    pub modal: bool,
    /// Whether the user can change its size (`setResizable`).
    pub resizable: bool,
    /// The shortcuts of the south panel (`registerCustomShortcutSet` with it).
    pub south_key: Option<std::rc::Rc<SouthKey>>,
}

impl DialogOptions {
    /// A dialog without buttons, which packs around its content once; see the fields for the rest.
    pub fn new(title: impl Into<SharedString>, content: impl Into<AnyView>, content_size: Size<f32>) -> Self {
        Self {
            title: title.into(),
            content: content.into(),
            content_size,
            initial_size: None,
            content_min_size: None,
            window_min_size: None,
            buttons: Vec::new(),
            button_order: ButtonOrder::default(),
            help: None,
            content_border: true,
            south_insets: SouthInsets::default(),
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            focus: None,
            error: None,
            before_close: None,
            place: None,
            modal: true,
            resizable: true,
            south_key: None,
        }
    }

    /// Whether the dialog has anything for a south panel (`createSouthPanel`).
    fn has_south(&self) -> bool {
        !self.buttons.is_empty()
            || !self.left_buttons.is_empty()
            || self.help.is_some()
            || self.south_additional.is_some()
            || self.do_not_ask.is_some()
    }
}

/// The last place of a dialog (`WindowStateService`), and what keeps the next one.
pub struct DialogPlace {
    /// The display and the bounds there; empty ones have a location only, as the user never changed the size.
    pub last: Option<(gpui::DisplayId, Bounds<Pixels>)>,
    /// Keeps the bounds of the window as it closes, such ones too.
    pub keep: std::rc::Rc<dyn Fn(Bounds<Pixels>, &Window, &App)>,
}

impl DialogWrapper {
    /// The size of what the south panel holds, for [`window_size_for`].
    fn south_size(&self) -> Option<Size<f32>> {
        let height = self.south_additional.as_ref().map_or(0., |panel| panel.height);
        self.has_south.then(|| size(f32::from(self.min_width) - 2. * self.south_insets.side, height))
    }

    /// Opens a dialog over `parent` (`DialogWrapper.show`); `on_close` runs once it closes.
    pub fn open(options: DialogOptions, parent: &Window, on_close: impl FnOnce(DialogResult, &mut App) + 'static, cx: &mut App) {
        Self::open_over(options, Some(parent), on_close, cx);
    }

    /// Opens a dialog in the middle of the screen, where there is no window to open it over (`setLocationRelativeTo(null)`).
    pub fn open_alone(options: DialogOptions, on_close: impl FnOnce(DialogResult, &mut App) + 'static, cx: &mut App) {
        Self::open_over(options, None, on_close, cx);
    }

    fn open_over(options: DialogOptions, parent: Option<&Window>, on_close: impl FnOnce(DialogResult, &mut App) + 'static, cx: &mut App) {
        let button_width = |button: &DialogButton| button_width(button, &*cx, cx);
        let content_size = options.content_size;
        let left_buttons_width = if options.left_buttons.is_empty() {
            0.
        } else {
            options.left_buttons.iter().map(button_width).sum::<f32>()
                + BUTTON_GAP * (options.left_buttons.len() - 1) as f32
                + SOUTH_GROUP_GAP
        };
        let south_width = (if options.help.is_some() { HELP_WIDTH } else { 0. })
            + options.do_not_ask.as_ref().map_or(0., |option| crate::checkbox::CheckBox::width(&option.text, &*cx, cx) + SOUTH_GROUP_GAP)
            + left_buttons_width
            + options.south_additional.as_ref().map_or(0., |panel| panel.width)
            + options.buttons.iter().map(button_width).sum::<f32>()
            + BUTTON_GAP * options.buttons.len().saturating_sub(1) as f32;
        // `pack`: the content pane's preferred size, under the title bar. Without the content
        // pane's border the south panel keeps the same insets of its own (`VcsPushDialog`'s
        // `createSouthPanel`, `JBUI.Borders.empty(8, 12)`).
        let south = size(south_width, options.south_additional.as_ref().map_or(0., |panel| panel.height));
        let south = options.has_south().then_some(south);
        let window_size = window_size_for(content_size, options.content_border, south, options.south_insets, cx);
        // The dialog's least size: its content pane's minimum (`BorderLayout.minimumLayoutSize`),
        // the content's minimum or the south panel's, whichever is wider.
        let min_size = match (options.window_min_size, options.content_min_size) {
            (Some(min), _) => min.map(px),
            (None, Some(min)) => window_size_for(min, options.content_border, south, options.south_insets, cx),
            (None, None) => window_size,
        };
        let window_size = options.initial_size.map_or(window_size, |initial| initial.map(px).max(&min_size));
        // Centered over the parent window (`DialogWrapperPeerImpl.setLocationRelativeTo`,
        // `Window.setLocationRelativeTo`): half the room left, or half of what the dialog is larger, without its fraction.
        let owner = parent.map(|parent| Owner::of(parent, cx));
        let screen = || cx.primary_display().map(|display| display.visible_bounds()).unwrap_or_default();
        let parent_bounds = owner.as_ref().map_or_else(screen, |owner| owner.bounds);
        let beside = |room: Pixels| px((f32::from(room) / 2.).trunc());
        let mut bounds = Bounds::new(
            point(
                parent_bounds.origin.x + beside(parent_bounds.size.width - window_size.width),
                parent_bounds.origin.y + beside(parent_bounds.size.height - window_size.height),
            ),
            window_size,
        );
        // `DialogWrapperPeerImpl.show`: the last location, and the last size if there is one.
        let last = options.place.as_ref().and_then(|place| place.last);
        let display = last
            .and_then(|(display, _)| cx.find_display(display))
            .or_else(|| owner.as_ref().map_or_else(|| cx.primary_display(), |owner| owner.display.clone()));
        let last_size = last.map(|(_, last)| last.size).filter(|size| *size != Default::default());
        if let Some((_, last)) = last {
            bounds = Bounds::new(last.origin, last_size.map_or(window_size, |size| size.max(&min_size)));
        }
        let initial_size = bounds.size;
        if let Some(display) = &display {
            crate::help_tooltip::fit_to_screen(&mut bounds, display.visible_bounds());
        }
        let window_size = bounds.size;
        let min_size = least_on_screen(min_size, display.as_deref());
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(options.title.clone()),
                appears_transparent: true,
                // The system places the window buttons, as it does in a dialog's title bar row.
                traffic_light_position: None,
            }),
            window_min_size: Some(min_size),
            display_id: display.map(|display| display.id()),
            is_minimizable: false,
            is_resizable: options.resizable,
            kind: crate::owned_window::kind(),
            ..Default::default()
        };
        let DialogOptions {
            title,
            content,
            buttons,
            button_order,
            help,
            content_border,
            south_insets,
            south_additional,
            do_not_ask,
            left_buttons,
            pack,
            focus,
            error,
            before_close,
            place,
            south_key,
            ..
        } = options;
        let has_south = south.is_some();
        let keep_place = place.map(|place| KeptPlace { keep: place.keep, initial_size, last_size });
        let on_close: CloseHandler = Box::new(on_close);
        let (left_count, right_count) = (left_buttons.len(), buttons.len());
        let modal = options.modal.then(ModalGuard::new);
        let owner = owner.map(|owner| owner.window);
        cx.open_window(window_options, move |window, cx| {
            show_native_title(window);
            crate::owned_window::decorate_window_header(window, cx);
            let header = crate::window_header::expect_titled(window, cx);
            let [window_size, min_size] = [window_size, min_size].map(|least| size(least.width, least.height + header));
            let dialog = cx.new(|cx| Self {
                title,
                content,
                owner,
                button_order: button_order.from_left(&buttons, cx),
                buttons,
                help,
                content_border,
                south_insets,
                south_additional,
                do_not_ask,
                left_buttons,
                has_south,
                packed: 0,
                pack,
                min_size,
                set_min_size: min_size,
                fixed_min_size: options.window_min_size.is_some(),
                options_popup: Default::default(),
                got_it_tooltips: cx.new(|cx| crate::got_it_tooltip::GotItTooltips::new(window, cx)),
                option_arrows: Default::default(),
                options_shown: None,
                error,
                before_close,
                south_key,
                keep_place,
                min_width: px(south_width + 2. * south_insets.side),
                size: window_size,
                error_shown: false,
                resizing: None,
                on_close: Some(on_close),
                focus_handle: cx.focus_handle(),
                button_focus: (0..left_count + right_count).map(|_| cx.focus_handle()).collect(),
            });
            // `DialogWrapperPeerImpl`: the preferred component, else the root pane's default
            // button, if enabled.
            let focus = focus.or_else(|| {
                let dialog = dialog.read(cx);
                let focused = dialog.buttons.iter().position(|button| button.is_focused).filter(|_| cfg!(target_os = "macos"));
                let default = || dialog.buttons.iter().position(|button| button.default && button.is_enabled(cx));
                Some(dialog.button_focus[left_count + focused.or_else(default)?].clone())
            });
            let focus = focus.unwrap_or_else(|| dialog.focus_handle(cx));
            window.focus(&focus, cx);
            // `MyWindowListener.windowClosing`: the window's close button cancels.
            let closing = dialog.downgrade();
            crate::window_header::on_close(window, cx, move |window, cx| {
                closing.update(cx, |dialog, cx| dialog.close(DialogResult::Cancel, window, cx)).is_err()
            });
            match modal {
                Some(modal) => {
                    modal.hold_for(&dialog, cx);
                    enter_modal(window, &dialog, cx);
                }
                None => {
                    if let Some(owner) = owner {
                        enter_modeless(owner, window, &dialog, cx);
                    }
                }
            }
            dialog
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn content_view(&self) -> AnyView {
        self.content.clone()
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }

    /// The window of the dialog showing `content`; not while that window is being updated.
    pub fn window_of(content: gpui::EntityId, cx: &App) -> Option<gpui::AnyWindowHandle> {
        cx.windows().into_iter().find(|window| {
            let dialog = window.downcast::<Self>().and_then(|dialog| dialog.read(cx).ok());
            dialog.is_some_and(|dialog| dialog.content.entity_id() == content)
        })
    }

    /// Gives the dialog whose window this is another title (`DialogWrapper.setTitle`).
    pub fn set_title(title: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let title = title.into();
        window.set_window_title(&title);
        if let Some(Some(dialog)) = window.root::<Self>() {
            dialog.update(cx, |dialog, cx| {
                dialog.title = title;
                cx.notify();
            });
        }
    }

    /// Closes the dialog whose window this is with a result, as its content does once its own
    /// checks pass (`DialogWrapper.close` from `doOKAction`).
    pub fn close_window(result: DialogResult, window: &mut Window, cx: &mut App) {
        if let Some(Some(dialog)) = window.root::<Self>() {
            dialog.update(cx, |dialog, cx| dialog.close(result, window, cx));
        }
    }

    /// Cancels the dialog in `window` and those it opened over, up to the first window that isn't one, or to one that stays
    /// (`DiffUtil.closeWindow` with `recursive`).
    pub fn cancel_with_owners(window: gpui::AnyWindowHandle, cx: &mut App) {
        let mut next = Some(window);
        while let Some(dialog) = next.take().and_then(|window| window.downcast::<Self>()) {
            let closed = dialog.update(cx, |dialog, window, cx| (dialog.closes(DialogResult::Cancel, window, cx), dialog.owner));
            if let Ok((true, owner)) = closed {
                next = owner;
            }
        }
    }

    /// Closes the dialog with a result (`DialogWrapper.close`).
    pub fn close(&mut self, result: DialogResult, window: &mut Window, cx: &mut Context<Self>) {
        self.closes(result, window, cx);
    }

    /// Closes the dialog unless it has a reason not to: whether it did.
    fn closes(&mut self, result: DialogResult, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(before_close) = self.before_close.clone()
            && !before_close(result, window, cx)
        {
            return false;
        }
        let cancelled = match result {
            DialogResult::Cancel => true,
            // It says "Close" once the changes have been applied.
            DialogResult::Button(index) => {
                self.buttons.get(index).is_some_and(|button| crate::mnemonic::without_marker(&button.label) == "Cancel")
            }
            _ => false,
        };
        COMPLETED.store(!cancelled, std::sync::atomic::Ordering::Relaxed);
        if let Some(place) = &self.keep_place {
            place.save(self.size, window, cx);
        }
        if let Some(on_close) = self.on_close.take() {
            on_close(result, cx);
        }
        window.remove_window();
        true
    }

    /// Shows an option button's options (`OptionButton::list_place`): a popup here stays inside the dialog's window, where
    /// IntelliJ's goes below it, outside. Choosing one closes the dialog with it.
    fn show_options(&mut self, index: usize, arrow: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(button) = self.buttons.get(index) else { return };
        let (position, style) = crate::button::OptionButton::list_place(&button.text(cx), arrow, window, cx);
        let entries = crate::button::OptionButton::list_entries(button.options(cx).into_iter().enumerate().map(|(option, entry)| {
            let enabled = entry.enabled.as_ref().is_none_or(|enabled| enabled(cx));
            let item = crate::list_popup::ListItem::new(SharedString::from(option.to_string()), entry.label).enabled(enabled);
            crate::list_popup::ListItem { tooltip: entry.tooltip, ..item }
        }));
        crate::popup_menu::ContextMenu::show_list_styled(
            self,
            |this| &mut this.options_popup,
            entries,
            position,
            style,
            move |this, chosen, window, cx| {
                if let Ok(option) = chosen.parse() {
                    this.close(DialogResult::Option(index, option), window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// `expandNextOptionButton`: shows the options of the next enabled button that has some.
    fn show_next_options(&mut self, _: &ShowOptions, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.buttons.len();
        let first = self.options_shown.map_or(0, |shown| shown + 1);
        let has_options = |index: &usize| !self.buttons[*index].options(cx).is_empty() && self.buttons[*index].is_enabled(cx);
        self.options_shown = (0..count).map(|by| (first + by) % count).find(has_options);
        if let Some(index) = self.options_shown
            && let Some(arrow) = self.option_arrows.get(&index).map(|arrow| arrow.get())
        {
            self.show_options(index, arrow, window, cx);
        }
    }

    /// `registerKeyboardShortcuts`: the keys that nothing in the dialog took.
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        HelpTopics::key(self.help, event, cx);
        if closes_window(&event.keystroke, cx) {
            cx.stop_propagation();
            return self.close(DialogResult::Cancel, window, cx);
        }
        let in_south = self.button_focus.iter().any(|button| button.is_focused(window));
        if let Some(result) = self.south_key.as_ref().filter(|_| in_south).and_then(|key| key(&event.keystroke)) {
            cx.stop_propagation();
            return self.close(result, window, cx);
        }
        let next = match event.keystroke.key.as_str() {
            "left" => false,
            "right" => true,
            _ => return,
        };
        if event.keystroke.modifiers.modified() {
            return;
        }
        // `focusButton`, among the enabled ones in the order they show.
        let left = self.left_buttons.iter().enumerate();
        let shown = left.chain(self.button_order.iter().map(|&index| (self.left_buttons.len() + index, &self.buttons[index])));
        let buttons: Vec<_> = shown.filter(|(_, button)| button.is_enabled(cx)).map(|(at, _)| self.button_focus[at].clone()).collect();
        crate::alert_dialog::focus_button(&buttons, next, window, cx);
    }

    fn cancel(&mut self, _: &CancelDialog, window: &mut Window, cx: &mut Context<Self>) {
        self.close(DialogResult::Cancel, window, cx);
    }

    fn confirm(&mut self, _: &ConfirmDialog, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.buttons.iter().position(|button| button.default && button.is_enabled(cx)) {
            self.close(DialogResult::Button(index), window, cx);
        }
    }
}

/// A dialog's title bar. On macOS it is the room for the system's (`MacSystemTitleBarBorder`), which macOS draws over the
/// content: the window buttons and the title, see [`show_native_title`]. The border fills the row with the panel background,
/// which the dialog's own background already is. Elsewhere it is a [header](crate::window_header::titled), if the system has
/// none.
pub fn title_bar(title: SharedString, window: &mut Window, cx: &mut App) -> gpui::AnyElement {
    match crate::window_header::titled(title, false, window, cx) {
        Some(header) => header.into_any_element(),
        None => div().h(px(title_bar_height(cx))).w_full().flex_none().into_any_element(),
    }
}

/// Where a window's content pane starts (`getContentPane().getLocationOnScreen()`): below a
/// dialog's title bar row, at the top of other windows.
pub fn content_top(window: &Window, cx: &App) -> f32 {
    match window.root::<DialogWrapper>() {
        Some(Some(_)) => title_bar_height(cx),
        _ => 0.,
    }
}

/// Shows the window title that macOS draws in the title bar row. A dialog's title bar is
/// transparent and its content fills the window (`ToolbarServiceImpl.setTransparentTitleBar`), but
/// unless content is merged into the row (`MacWindowTitleBar.merge`) the system keeps drawing the
/// title (`apple.awt.windowTitleVisible`); gpui hides it for a transparent title bar.
pub fn show_native_title(window: &Window) {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        use objc2_app_kit::NSWindowTitleVisibility;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        // SAFETY: the handle's view is the window's live content view, on the main thread.
        unsafe {
            let native: *mut AnyObject = msg_send![view, window];
            if let Some(native) = native.as_ref() {
                let _: () = msg_send![native, setTitleVisibility: NSWindowTitleVisibility::Visible];
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// A dialog window's size around content of a size, no narrower than its south panel.
/// The window around a content of this size; `south` is the size of what the south panel holds, whose height the buttons
/// give when they are higher, or none without a south panel.
fn window_size_for(content: Size<f32>, border: bool, south: Option<Size<f32>>, insets: SouthInsets, cx: &App) -> Size<Pixels> {
    let (inset_x, inset_y) = if border { (INSET_X, INSET_Y) } else { (0., 0.) };
    let south = south.map_or(size(0., if border { INSET_Y } else { 0. }), |south| {
        size(south.width + 2. * insets.side, insets.line_height() + insets.top + button::height(cx).max(south.height) + insets.bottom)
    });
    let width = (content.width + 2. * inset_x).max(south.width);
    let height = title_bar_height(cx) + inset_y + content.height + south.height;
    size(px(width.ceil()), px(height.ceil()))
}

/// `DialogRootPane.validate`: a dialog's least size is no larger than the screen.
pub fn least_on_screen(least: Size<Pixels>, display: Option<&dyn gpui::PlatformDisplay>) -> Size<Pixels> {
    display.map_or(least, |display| least.min(&display.visible_bounds().size))
}

/// Changes the least size the user can give an open window. gpui sets it only as a window opens, so
/// off macOS the window keeps the one it opened with.
fn set_min_size(window: &Window, min: Size<Pixels>) {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        let min = min.map(|value| f64::from((f32::from(value) * crate::ide_scale::factor()).ceil()));
        let min = objc2_foundation::NSSize::new(min.width, min.height);
        // SAFETY: the handle's view is the window's live content view, on the main thread.
        unsafe {
            let native: *mut AnyObject = msg_send![view, window];
            if let Some(native) = native.as_ref() {
                let _: () = msg_send![native, setContentMinSize: min];
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, min);
}

impl Render for DialogWrapper {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title_bar = title_bar(self.title.clone(), window, cx);
        let resize = crate::window_header::resize_handler(self.set_min_size, window, cx);
        let error = self.error.as_ref().and_then(|error| error(cx));
        let metrics = {
            let theme = cx.theme();
            crate::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
        };
        let error_height = ERROR_TOP + metrics.height as f32 + ERROR_BOTTOM;
        let grown = |shown: bool| if shown { px(error_height) } else { px(0.) };
        // `myResizeListener`: the user resized the window, unless the dialog did.
        let window_size = window.viewport_size();
        match self.resizing {
            Some((from, _)) if from == window_size => {}
            Some((_, to)) if to == window_size => self.resizing = None,
            _ => {
                self.resizing = None;
                self.size = size(window_size.width, window_size.height - grown(self.error_shown));
            }
        }
        // `pack`: the window follows the content's preferred size.
        if let Some(Follow::Preferred(pack)) = self.pack.clone() {
            let packed = pack(cx);
            if packed.times != self.packed {
                self.packed = packed.times;
                let width = self.size.width;
                self.size = window_size_for(packed.size, self.content_border, self.south_size(), self.south_insets, cx);
                if packed.keeps_width {
                    self.size.width = self.size.width.max(width);
                }
                if !self.fixed_min_size {
                    self.min_size = self.size;
                }
            }
        }
        if let Some(Follow::Minimum(minimum)) = self.pack.clone() {
            self.min_size = window_size_for(minimum(cx), self.content_border, self.south_size(), self.south_insets, cx);
            self.size = self.size.max(&self.min_size);
        }
        // The dialog grows by the error's height while it shows one (`ErrorText`'s listener).
        self.error_shown = error.is_some();
        let least = size(self.min_size.width, self.min_size.height + grown(self.error_shown && !self.fixed_min_size));
        if least != self.set_min_size {
            self.set_min_size = least;
            window.defer(cx, move |window, cx| {
                let least = least_on_screen(least, window.display(cx).as_deref());
                set_min_size(window, least);
            });
        }
        let wanted = size(self.size.width, self.size.height + grown(self.error_shown));
        if wanted != window_size && self.resizing.is_none() {
            self.resizing = Some((window_size, wanted));
            window.defer(cx, move |window, _| window.resize(wanted));
        }
        let blocker = input_blocker(window, cx);
        let south_additional = self.south_additional.clone().map(|panel| (panel.render)(window, cx));
        // `createDoNotAskCheckbox`: its border replaced by the gap after it, centered in the row.
        let do_not_ask = self.do_not_ask.clone().map(|option| {
            let checked = option.checked.clone();
            let entity = cx.weak_entity();
            // Without its border's insets, the icon is centered in the row and the text on it.
            div()
                .flex_none()
                .h(px(button::height(cx)))
                .pr(px(SOUTH_GROUP_GAP))
                .pt(px(((button::height(cx) - crate::checkbox::ICON_SIZE) / 2.).floor()))
                .child(crate::checkbox::CheckBox::new("dialog-do-not-ask", option.text.clone(), option.checked.get()).on_toggle(
                    move |value, _, cx| {
                        checked.set(value);
                        entity.update(cx, |_, cx| cx.notify()).ok();
                    },
                ))
        });
        let left_buttons: Vec<_> = self
            .left_buttons
            .iter()
            .enumerate()
            .flat_map(|(index, button)| {
                let gap = (index > 0).then(|| div().w(px(BUTTON_GAP)).flex_none().into_any_element());
                let element = Button::new(("dialog-left-button", index), button.text(cx))
                    .focus_handle(self.button_focus[index].clone())
                    .enabled(button.is_enabled(cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.close(DialogResult::Left(index), window, cx)));
                let element = match button.tooltip_text(cx) {
                    Some(tooltip) => tipped(("dialog-left-button-tooltip", index), tooltip, element).into_any_element(),
                    None => element.into_any_element(),
                };
                let element = button.recorded(element);
                gap.into_iter().chain(std::iter::once(element))
            })
            .collect();
        let left_buttons = (!left_buttons.is_empty()).then(|| div().flex_none().flex().pr(px(SOUTH_GROUP_GAP)).children(left_buttons));
        let theme = cx.theme();
        let background = theme.color_or("Panel.background", 0x191A1C);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let buttons: Vec<_> = self
            .button_order
            .iter()
            .enumerate()
            .flat_map(|(position, &index)| {
                let button = &self.buttons[index];
                let gap = (position > 0).then(|| div().w(px(BUTTON_GAP)).flex_none().into_any_element());
                let element = if button.options(cx).is_empty() {
                    let element = Button::new(("dialog-button", index), button.text(cx))
                        .focus_handle(self.button_focus[self.left_buttons.len() + index].clone());
                    let element = if button.unported { element.unported() } else { element };
                    let element = element
                        .default_button(button.default)
                        .enabled(button.is_enabled(cx))
                        .on_click(cx.listener(move |this, _, window, cx| this.close(DialogResult::Button(index), window, cx)));
                    match button.tooltip_text(cx) {
                        Some(tooltip) => tipped(("dialog-button-tooltip", index), tooltip, element).into_any_element(),
                        None => element.into_any_element(),
                    }
                } else {
                    crate::button::OptionButton::new(("dialog-button", index), button.text(cx))
                        .focus_handle(self.button_focus[self.left_buttons.len() + index].clone())
                        .default_button(button.default)
                        .enabled(button.is_enabled(cx))
                        .tooltip(crate::button::OptionButton::default_tooltip(cx))
                        .main_tooltip(button.tooltip_text(cx))
                        .arrow_place(self.option_arrows.entry(index).or_default().clone())
                        .on_click(cx.listener(move |this, _, window, cx| this.close(DialogResult::Button(index), window, cx)))
                        .on_arrow({
                            let dialog = cx.weak_entity();
                            move |bounds, window, cx| {
                                dialog.update(cx, |this, cx| this.show_options(index, bounds, window, cx)).ok();
                            }
                        })
                        .into_any_element()
                };
                let element = button.recorded(element);
                gap.into_iter().chain(std::iter::once(element))
            })
            .collect();
        let options_popup = self.options_popup.render(window);
        let south_insets = self.south_insets;
        let line = theme.color_chain(&["DialogWrapper.southPanelDivider", "OnePixelDivider.background"], 0x26282C);
        let south_height = button::height(cx).max(self.south_size().map_or(0., |south| south.height));
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_any_mouse_down(keep_focus(&self.focus_handle))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::show_next_options))
            .on_action(|_: &FocusNextComponent, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPreviousComponent, window, cx| window.focus_prev(cx))
            .on_modifiers_changed(|_, window, cx| {
                _ = crate::menu_bar::alt_alone(cx);
                crate::mnemonic::keys_changed(window, cx);
            })
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .font(font)
            .text_size(size)
            .child(title_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(self.content_border, |content| content.px(px(INSET_X)).pt(px(INSET_Y)))
                    .child(self.content.clone()),
            )
            .children(error.map(|error| {
                div().flex_none().h(px(error_height)).relative().child(
                    div()
                        .absolute()
                        .left(px(INSET_X + ERROR_SIDE))
                        .top(metrics.top_for_baseline(metrics.label_baseline(ERROR_TOP as i32, metrics.height)))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(theme.color_or("Label.errorForeground", 0xF0717A))
                        .child(error),
                )
            }))
            // `SouthPanel`: the help button at the left (its 28 pixels centered in the row), the actions at the right.
            .children(self.has_south.then(|| {
                div()
                    .flex_none()
                    .flex()
                    .min_h(px(south_insets.line_height() + south_insets.top + south_height + south_insets.bottom))
                    .when(south_insets.line, |south| south.border_t_1().border_color(line))
                    .pt(px(south_insets.top))
                    .pb(px(south_insets.bottom))
                    .px(px(south_insets.side))
                    .children(
                        self.help.map(|topic| {
                            div().pt(px((south_height - HELP_WIDTH) / 2.)).child(HelpTopics::button("dialog-help", topic, cx))
                        }),
                    )
                    .children(do_not_ask)
                    .children(south_additional)
                    .children(left_buttons)
                    .child(div().flex_1())
                    .children(buttons)
            }))
            .child(self.got_it_tooltips.clone())
            .children(options_popup)
            .children(blocker)
            .map(|dialog| crate::window_header::bordered(dialog, window, cx))
            .children(resize)
    }
}

/// A button's preferred width: an option button's with its arrow.
fn button_width(button: &DialogButton, window: &impl crate::text_metrics::TextSource, cx: &App) -> f32 {
    if button.options(cx).is_empty() {
        Button::width(&button.text(cx), window, cx)
    } else {
        crate::button::OptionButton::width(&button.text(cx), window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_and_linux_have_the_default_button_first() {
        // Cancel, Apply and OK.
        assert_eq!(ButtonOrder::DefaultFirst.elsewhere(&[false, false, true]), [2, 0, 1]);
        // Cancel, Preview and Refactor.
        assert_eq!(ButtonOrder::Reversed.elsewhere(&[false, false, true]), [2, 1, 0]);
        assert_eq!(ButtonOrder::AsGiven.elsewhere(&[false, false, true]), [0, 1, 2]);
        assert_eq!(ButtonOrder::DefaultFirst.elsewhere(&[false, false]), [0, 1]);
    }

    struct Content;

    impl gpui::Render for Content {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn a_floating_window_stays_with_its_owner_until_it_is_let_go(cx: &mut gpui::TestAppContext) {
        let [frame, dialog] = [(); 2].map(|_| cx.add_window(|_, _| Content));
        let mut owned = |floating: bool| {
            dialog.update(cx, |_, window, cx| set_floating(frame.into(), window, floating, cx)).expect("the dialog");
            // Dialogs opened from it are its own, either way.
            let owner = dialog.update(cx, |_, window, cx| Owner::of(window, cx).window).expect("the dialog");
            assert_eq!(owner, dialog.into());
            frame.update(cx, |_, window, cx| modeless_dialogs(window, cx)).expect("the frame")
        };
        assert_eq!(owned(true), [dialog.into()]);
        assert_eq!(owned(true), [dialog.into()]);
        assert!(owned(false).is_empty());
        assert_eq!(owned(true), [dialog.into()]);
        cx.update(|cx| leave_modeless(dialog.into(), cx));
        assert!(frame.update(cx, |_, window, cx| modeless_dialogs(window, cx)).expect("the frame").is_empty());
    }

    #[gpui::test]
    fn letters_and_the_close_shortcut_choose(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            let close = |id: &str| if id == "CloseContent" { vec!["ctrl-f4".to_owned()] } else { Vec::new() };
            cx.set_global(crate::popup_menu::ActionKeystrokes(std::rc::Rc::new(close)));
        });
        let answer = |keys: &str, cx: &mut gpui::TestAppContext| {
            let chosen = std::rc::Rc::new(std::cell::Cell::new(None));
            let result = chosen.clone();
            cx.update(|cx| {
                let skip = DialogButton::new(crate::mnemonic::replace_mnemonic_ampersand("&Skip"));
                let buttons = vec![DialogButton::new("Cancel"), skip, DialogButton::default("OK")];
                let content = cx.new(|_| Content);
                let options = DialogOptions { buttons, ..DialogOptions::new("Edit", content, size(340., 60.)) };
                DialogWrapper::open_alone(options, move |closed, _| result.set(Some(closed)), cx);
            });
            cx.run_until_parked();
            let mut input = gpui::VisualTestContext::from_window(cx.windows()[0], cx);
            input.run_until_parked_with_frame();
            input.simulate_keystrokes(keys);
            input.run_until_parked();
            chosen.get()
        };
        assert_eq!(answer("ctrl-f4", cx), Some(DialogResult::Cancel));
        // Not a letter alone, as in message dialogs.
        assert_eq!(answer("s alt-s", cx), Some(DialogResult::Button(1)));
    }

    #[gpui::test]
    fn a_dialog_from_one_that_is_not_modal_belongs_to_the_window_behind_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let frame = cx.add_window(|_, _| Content);
        let mut open_from = |from: gpui::AnyWindowHandle, modal: bool| {
            let before = cx.windows();
            from.update(cx, |_, window, cx| {
                let size = size(300., 100.);
                let options = DialogOptions {
                    modal,
                    buttons: vec![DialogButton::default("OK")],
                    ..DialogOptions::new("Test", cx.new(|_| Content), size)
                };
                DialogWrapper::open(options, window, |_, _| {}, cx);
            })
            .unwrap();
            cx.run_until_parked();
            let opened = cx.windows().into_iter().find(|window| !before.contains(window)).expect("a dialog");
            let owner = opened.downcast::<DialogWrapper>().unwrap().update(cx, |dialog, _, _| dialog.owner).unwrap();
            (opened, owner)
        };
        let (modeless, owner) = open_from(frame.into(), false);
        assert_eq!(owner, Some(frame.into()));
        let (_, owner) = open_from(modeless, false);
        assert_eq!(owner, Some(frame.into()));
        let (modal, owner) = open_from(modeless, true);
        assert_eq!(owner, Some(frame.into()));
        let (_, owner) = open_from(modal, true);
        assert_eq!(owner, Some(modal));
    }

    #[gpui::test]
    fn some_things_wait_for_modal_dialogs_to_close(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let frame = cx.add_window(|_, _| Content);
        let open = |modal: bool, cx: &mut gpui::TestAppContext| {
            frame.update(cx, |_, window, cx| {
                let size = size(300., 100.);
                let buttons = vec![DialogButton::default("OK")];
                let options = DialogOptions { modal, buttons, ..DialogOptions::new("Test", cx.new(|_| Content), size) };
                DialogWrapper::open(options, window, |_, _| {}, cx);
            })
        };
        let ran = std::rc::Rc::new(std::cell::Cell::new(0));
        let run = |cx: &mut gpui::TestAppContext| {
            let ran = ran.clone();
            cx.update(|cx| later_not_modal(move |_| ran.set(ran.get() + 1), cx));
            cx.run_until_parked();
        };
        open(false, cx).unwrap();
        run(cx);
        assert_eq!(ran.get(), 1);
        let before = cx.windows();
        open(true, cx).unwrap();
        run(cx);
        run(cx);
        assert_eq!(ran.get(), 1);
        let dialog = cx.windows().into_iter().find(|window| !before.contains(window)).expect("a dialog");
        dialog.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(ran.get(), 3);
    }

    #[gpui::test]
    fn the_keyboard_shows_a_buttons_options(cx: &mut gpui::TestAppContext) {
        let chosen = std::rc::Rc::new(std::cell::Cell::new(None));
        let result = chosen.clone();
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            let ok = DialogButton::default("OK").option("OK and Fetch", |_| true).option("OK and Push", |_| true);
            let content = cx.new(|_| Content);
            let options =
                DialogOptions { buttons: vec![DialogButton::new("Cancel"), ok], ..DialogOptions::new("Edit", content, size(340., 60.)) };
            DialogWrapper::open_alone(options, move |closed, _| result.set(Some(closed)), cx);
        });
        cx.run_until_parked();
        let dialog = cx.windows()[0];
        let mut input = gpui::VisualTestContext::from_window(dialog, cx);
        input.simulate_keystrokes("alt-shift-enter");
        input.run_until_parked();
        assert_eq!((input.windows().len(), chosen.get()), (2, None));
        // The first option is selected; the popup has the keyboard.
        let popup = input.windows().into_iter().find(|window| *window != dialog).expect("the options");
        gpui::VisualTestContext::from_window(popup, &input).simulate_keystrokes("down enter");
        input.run_until_parked();
        assert_eq!(chosen.get(), Some(DialogResult::Option(1, 1)));
    }
}
