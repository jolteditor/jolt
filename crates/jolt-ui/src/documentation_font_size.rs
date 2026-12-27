// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationFontSize.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/DocumentationFontSizeModel.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/FontSizeMouseWheelListener.kt
// - platform/lang-impl/src/com/intellij/ui/FontSizePopup.kt
// - platform/editor-ui-api/src/com/intellij/openapi/options/FontSize.java

//! The font size of documentation, which is the same in all of its popups: a few sizes from 10 to 24. The wheel changes it with
//! the key that zooms in the editor, where the settings let it, and so does the slider of a small popup ([`FontSizePopup`]).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, DispatchPhase, Entity, Focusable as _, FontWeight, Global, HitboxBehavior,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, ScrollEvent, Styled as _, Subscription, Window,
    canvas, div, point, px, size,
};

use crate::popup_menu::ActionTexts;
use crate::popup_window::{self, FocusedByPress, PopupHost};
use crate::slider::{Slider, SliderEvent};
use crate::wheel::Wheel;
use crate::{ActiveTheme as _, FontMetrics};

/// `FontSize`: the names it is saved by, and the sizes.
const SIZES: [(&str, f32); 7] =
    [("XX_SMALL", 10.), ("X_SMALL", 12.), ("SMALL", 13.), ("MEDIUM", 14.), ("LARGE", 16.), ("X_LARGE", 18.), ("XX_LARGE", 24.)];

/// The interface font's usual size (`LafManagerImpl.INTER_SIZE`).
const INTERFACE_SIZE: Pixels = px(13.);

/// `DocumentationFontSizeModel`: one of the sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentationFontSize(usize);

impl Global for DocumentationFontSize {}

impl Default for DocumentationFontSize {
    /// `getDefaultFontSize`.
    fn default() -> Self {
        Self(2)
    }
}

impl DocumentationFontSize {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// Sets it in all popups that show documentation.
    pub fn set(self, cx: &mut App) {
        if self != Self::get(cx) {
            cx.set_global(self);
        }
    }

    pub fn pixels(self) -> Pixels {
        px(SIZES[self.0].1)
    }

    /// `DocumentationEditorPane.applyFontProps`: larger with a larger interface font, in quarters (`JBUIScale.discreteScale`).
    pub(crate) fn scaled(self, cx: &App) -> Pixels {
        const RESOLUTION: f32 = 0.25;
        let scale = (cx.theme().ui_font_size / INTERFACE_SIZE / RESOLUTION).round() * RESOLUTION;
        (self.pixels() * scale).round()
    }

    /// What it is saved as.
    pub fn name(self) -> &'static str {
        SIZES[self.0].0
    }

    pub fn named(name: &str) -> Option<Self> {
        SIZES.iter().position(|(own, _)| *own == name).map(Self)
    }

    /// `mouseWheelMoved`: a size larger for each turn up, and smaller for each one down.
    fn turned(self, turns: i32) -> Self {
        Self((self.0 as i32 - turns).clamp(0, SIZES.len() as i32 - 1) as usize)
    }
}

/// Whether the wheel changes font sizes (`EditorSettingsExternalizable.isWheelFontChangeEnabled`), where the application has it.
pub struct WheelChangesFontSize(pub fn(&App) -> bool);

impl Global for WheelChangesFontSize {}

/// Over documentation: the wheel changes the font size with the key for it, and doesn't scroll then.
/// `turns` is the part of a turn left from before.
pub(crate) fn changed_by_wheel(turns: Rc<Cell<Wheel>>) -> impl IntoElement {
    let listen = move |_: Bounds<Pixels>, over: gpui::Hitbox, window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            // `EditorUtil.isChangeFontSize`.
            let held = gpui::Modifiers::secondary_key(cx);
            let changes = cx.try_global::<WheelChangesFontSize>().is_some_and(|source| source.0(cx));
            if phase != DispatchPhase::Capture || !changes || event.modifiers != held || !over.should_handle_scroll(window) {
                return;
            }
            cx.stop_propagation();
            let mut wheel = turns.get();
            let turned = wheel.turn(&event.delta);
            turns.set(wheel);
            DocumentationFontSize::get(cx).turned(turned).set(cx);
        });
    };
    canvas(|bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal), listen).absolute().top_0().left_0().size_full()
}

/// The panel's gaps between the text, the slider and its sides (`FlowLayout`), inside a line around it.
const GAP: f32 = 3.;
const LINE: f32 = 1.;

/// `showFontSizePopup`: the popup with a slider for the size that a popup with documentation shows from its menu. It opens without
/// the focus, and has it from a press on.
#[derive(Default)]
pub struct FontSizePopup(Option<PopupHost>);

impl FontSizePopup {
    /// `AdjustFontSizeAction`: shows it with its middle at the pointer, for `this` in `window`, which has it in `slot`. `close`
    /// closes `this` once the focus has gone elsewhere from both.
    pub fn show<T: 'static>(
        this: &mut T,
        slot: impl Fn(&mut T) -> &mut Self + 'static,
        close: impl Fn(&mut T, &mut Context<T>) + 'static,
        window: &Window,
        cx: &mut Context<T>,
    ) {
        slot(this).close(cx);
        let slot = Rc::new(slot);
        let pointer = crate::list_popup::chosen_at().unwrap_or(window.bounds().origin + window.mouse_position());
        let (owner, own) = (cx.weak_entity(), window.window_handle());
        let shown_in = slot.clone();
        let ended = move |by: End, cx: &mut App| {
            owner
                .update(cx, |this, cx| {
                    let shown = std::mem::take(shown_in(this));
                    match by {
                        End::Escape if shown.has_focus(cx) => {
                            cx.defer(move |cx| drop(own.update(cx, |_, window, _| window.activate_window())));
                        }
                        End::Escape => {}
                        End::FocusLost if cx.active_window() == Some(own) => {}
                        End::FocusLost => close(this, cx),
                    }
                    shown.0.inspect(|host| host.close(cx));
                })
                .ok();
        };
        slot(this).0 = Some(Panel::open(pointer, Rc::new(ended), window, cx));
    }

    /// Closes it, if it shows.
    pub fn close(&mut self, cx: &mut App) -> bool {
        self.0.take().inspect(|host| host.close(cx)).is_some()
    }

    /// Whether `window` is its window.
    pub fn is_in(&self, window: AnyWindowHandle) -> bool {
        self.0.as_ref().and_then(PopupHost::window) == Some(window)
    }

    /// Whether a press has brought it the focus.
    pub fn has_focus(&self, cx: &App) -> bool {
        cx.active_window().is_some_and(|window| self.is_in(window))
    }
}

/// What ends the popup by itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum End {
    Escape,
    FocusLost,
}

type OnEnd = Rc<dyn Fn(End, &mut App)>;

struct Panel {
    slider: Entity<Slider>,
    focused: FocusedByPress,
    on_end: OnEnd,
    _subscriptions: [Subscription; 3],
}

impl Panel {
    fn open(pointer: Point<Pixels>, on_end: OnEnd, owner: &Window, cx: &mut App) -> PopupHost {
        let panel = cx.new(|cx| Self::new(owner, on_end, cx));
        let (width, height) = Self::size(&panel, owner, cx);
        let border = popup_window::default_content_border(cx);
        let inset = 2. * popup_window::border_inset(border);
        // Half of its size in whole pixels.
        let origin = pointer - point(px((width / 2.).trunc()), px((height / 2.).trunc()));
        let size = size(width + inset, height + inset);
        let origin = popup_window::fitted(popup_window::shown_at(origin, border), size, owner, cx);
        PopupHost::open_focusable(panel, Bounds::new(origin, size.map(px)), Some(owner.window_handle()), cx)
    }

    fn new(owner: &Window, on_end: OnEnd, cx: &mut Context<Self>) -> Self {
        let shown = DocumentationFontSize::get(cx).0 as i32;
        let slider = cx.new(|cx| Slider::new(0, SIZES.len() as i32 - 1, shown, cx).with_ticks(1, 0).snapping());
        let changed = cx.subscribe(&slider, |_, _, event: &SliderEvent, cx| {
            let SliderEvent::Changed(value) = event;
            DocumentationFontSize(*value as usize).set(cx);
        });
        // The wheel may change it too.
        let set = cx.observe_global::<DocumentationFontSize>(|this, cx| {
            let value = DocumentationFontSize::get(cx).0 as i32;
            this.slider.update(cx, |slider, cx| {
                if slider.value() != value {
                    slider.set_value(value, cx);
                }
            });
        });
        let this = cx.weak_entity();
        let escape = cx.intercept_keystrokes(move |event, window, cx| {
            let closes = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
            let Some(this) = this.upgrade().filter(|_| closes) else { return };
            if this.read(cx).slider.focus_handle(cx).is_focused(window) || this.read(cx).focused.focus.is_focused(window) {
                cx.stop_propagation();
                (this.read(cx).on_end.clone())(End::Escape, cx);
            }
        });
        let focused = FocusedByPress::new(owner.window_handle().window_id(), cx);
        Self { slider, focused, on_end, _subscriptions: [changed, set, escape] }
    }

    fn metrics(cx: &App) -> FontMetrics {
        let theme = cx.theme();
        FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
    }

    fn label(cx: &App) -> String {
        ActionTexts::message("messages.ApplicationBundle", "label.font.size", &[], cx).unwrap_or_default().to_string()
    }

    fn label_width(window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        crate::text_metrics::java_string_width(&Self::label(cx), &font, theme.ui_font_size, window).into()
    }

    /// `FlowLayout.preferredLayoutSize`.
    fn size(this: &Entity<Self>, window: &Window, cx: &App) -> (f32, f32) {
        let slider = this.read(cx).slider.read(cx).size(window, cx);
        let height = slider.1.max(Self::metrics(cx).height as f32);
        (2. * LINE + 3. * GAP + Self::label_width(window, cx) + slider.0, 2. * LINE + height)
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (metrics, label_width) = (Self::metrics(cx), Self::label_width(window, cx));
        let slider = self.slider.read(cx).size(window, cx);
        // `FlowLayout.moveComponents`: each in the middle of the row, inside the line.
        let label_top = (slider.1 as i32 - metrics.height).max(0) / 2;
        let theme = cx.theme();
        let label = div()
            .absolute()
            .left(px(GAP))
            .top(metrics.top_for_baseline(label_top + metrics.ascent))
            .line_height(metrics.line_height())
            .font(crate::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(theme.color_or("Label.foreground", 0xDFE1E5))
            .whitespace_nowrap()
            .child(Self::label(cx));
        let content = div()
            .relative()
            .size_full()
            .bg(theme.color_or("Panel.background", 0x191A1C))
            .border(px(LINE))
            .border_color(theme.color_or("Borders.color", 0x26282C))
            .child(label)
            .child(div().absolute().left(px(2. * GAP + label_width)).top_0().w(px(slider.0)).h(px(slider.1)).child(self.slider.clone()));
        let pressed = cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
            this.focused.press(window, cx, |_, _| false, |this, cx| (this.on_end.clone())(End::FocusLost, cx));
        });
        div()
            .size_full()
            .track_focus(&self.focused.focus)
            .capture_any_mouse_down(pressed)
            .child(popup_window::bordered(popup_window::default_content_border(cx), content))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, ScrollDelta, TestAppContext, VisualTestContext};

    use super::*;

    /// Something with the wheel's listener over it.
    struct Pane(Rc<Cell<Wheel>>);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(changed_by_wheel(self.0.clone()))
        }
    }

    fn pane(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Pane(Rc::default()));
        cx.run_until_parked_with_frame();
        cx
    }

    fn size(cx: &mut VisualTestContext) -> f32 {
        cx.update(|_, cx| DocumentationFontSize::get(cx).pixels().into())
    }

    #[test]
    fn it_is_saved_by_name() {
        let named = |name| DocumentationFontSize::named(name).map(|size| (size.name(), f32::from(size.pixels())));
        assert_eq!(named("X_LARGE"), Some(("X_LARGE", 18.)));
        assert_eq!(named("HUGE"), None);
        assert_eq!(DocumentationFontSize::default().name(), "SMALL");
    }

    #[gpui::test]
    fn it_grows_with_the_interface_in_quarters(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            let mut scaled = |size: f32| {
                cx.global_mut::<crate::Theme>().ui_font_size = px(size);
                f32::from(DocumentationFontSize::default().scaled(cx))
            };
            assert_eq!([13., 14., 15., 18., 20.].map(&mut scaled), [13., 13., 16., 20., 20.]);
        });
    }

    #[gpui::test]
    fn the_wheel_changes_it_with_the_key_and_the_setting(cx: &mut TestAppContext) {
        let cx = &mut pane(cx);
        let turn = |up: f32, modifiers: Modifiers, cx: &mut VisualTestContext| {
            let delta = ScrollDelta::Pixels(point(px(0.), px(up * 10.)));
            cx.simulate_event(ScrollEvent { position: point(px(50.), px(50.)), delta, modifiers, ..Default::default() });
            size(cx)
        };
        let held = cx.update(|_, cx| Modifiers::secondary_key(cx));
        assert_eq!(turn(1., held, cx), 13., "the setting is off");
        cx.update(|_, cx| cx.set_global(WheelChangesFontSize(|_| true)));
        assert_eq!(turn(1., Modifiers::none(), cx), 13.);
        assert_eq!(turn(1., held, cx), 14.);
        assert_eq!(turn(2., held, cx), 18.);
        assert_eq!(turn(5., held, cx), 24., "the largest");
        assert_eq!(turn(-0.5, held, cx), 24., "half a turn");
        assert_eq!(turn(-0.5, held, cx), 18., "the other half");
        assert_eq!(turn(-9., held, cx), 10., "the smallest");
    }

    /// The popup's middle is at the pointer. It shows without the focus, and with it from a press on, and Escape closes it then.
    #[gpui::test]
    fn the_slider_changes_it(cx: &mut TestAppContext) {
        let cx = &mut pane(cx);
        let ends = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = ends.clone();
        let host = cx.update(|window, cx| {
            window.activate_window();
            Panel::open(point(px(400.), px(300.)), Rc::new(move |end, _| log.borrow_mut().push(end)), window, cx)
        });
        cx.run_until_parked();
        let bounds = host.bounds();
        assert!((f32::from(bounds.center().x) - 400.).abs() <= 1. && (f32::from(bounds.center().y) - 300.).abs() <= 1.);
        let own = host.window().expect("the popup's window");
        assert_ne!(cx.update(|_, cx| cx.active_window()), Some(own));
        let mut own = VisualTestContext::from_window(own, cx);
        // The right end of the slider.
        let end = point(bounds.size.width - px(12.), bounds.size.height / 2.);
        own.simulate_mouse_down(end, MouseButton::Left, Modifiers::none());
        own.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        own.run_until_parked();
        assert_eq!(own.update(|_, cx| cx.active_window()), host.window());
        assert!(size(cx) > 13.);
        own.simulate_keystrokes("home");
        assert_eq!(size(cx), 10.);
        own.simulate_keystrokes("right");
        assert_eq!(size(cx), 12.);
        own.simulate_keystrokes("escape");
        assert_eq!(*ends.borrow(), [End::Escape]);
    }
}
