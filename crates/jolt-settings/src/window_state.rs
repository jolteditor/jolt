// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/util/WindowStateServiceImpl.java
// - platform/platform-api/src/com/intellij/openapi/util/DimensionService.java
// - platform/util/ui/src/com/intellij/ui/ScreenUtil.java

//! Where a window of a project was last and how large (`DimensionService` over
//! `WindowStateService`): by the screens there were and the one the project's frame was on, else
//! moved and scaled from the last screen to the frame's; and for a project that hasn't had the
//! window, as the last project left it on such a screen.
//!
//! GPUI's window coordinates are a display's own, so a place names its display too. They are kept in the system's units, as
//! IntelliJ's are, whatever the UI's scale.

use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, Bounds, DisplayId, Pixels, PlatformDisplay, Window, point, px, size};
use jolt_ui::dialog::DialogPlace;
use jolt_ui::ide_scale::{IdeScale, area_from_screen, area_to_screen};
use jolt_util::machine_path::MachinePath;
use serde_json::{Value, json};

use crate::storage::{AppProperties, ProjectProperties};

/// The saved states' property.
const KEY: &str = "window.state";
/// `loadState` ignores states older than this.
const KEPT: Duration = Duration::from_secs(100 * 24 * 60 * 60);

type Area = Bounds<f32>;

/// A display: its id for good, its bounds, and those less the menu bar and the like
/// (`ScreenUtil.getScreenRectangle`).
#[derive(Clone)]
struct Screen {
    id: String,
    bounds: Area,
    visible: Area,
}

impl Screen {
    fn new(display: &dyn PlatformDisplay) -> Self {
        let id = display.uuid().map_or_else(|_| format!("{:?}", display.id()), |id| id.to_string());
        let on_screen = |area| area_to_screen(area).map(|side| f32::from(side).round());
        let (bounds, visible) = (on_screen(display.bounds()), on_screen(display.visible_bounds()));
        Self { id, bounds, visible }
    }
}

/// The last place of the window `key` of the project at `root`, whose frame is `frame`.
pub fn restore(root: &MachinePath, key: &str, frame: &Window, cx: &App) -> Option<(DisplayId, Bounds<Pixels>)> {
    let displays = displays(cx);
    let screens: Vec<_> = displays.iter().map(|display| Screen::new(display.as_ref())).collect();
    let own = Screen::new(display_of(frame, cx)?.as_ref());
    let states = ProjectProperties::get(root, KEY).unwrap_or_default();
    let (in_mode, scaled) = keys(key, IdeScale::get(cx));
    let (area, id) = find(&states, &scaled, &screens, &own, now())
        .or_else(|| find(&states, &in_mode, &screens, &own, now()))
        .or_else(|| find_shared(&AppProperties::get(KEY).unwrap_or_default(), key, &screens, &own))?;
    let index = screens.iter().position(|screen| screen.id == id)?;
    Some((displays[index].id(), area_from_screen(area.map(px))))
}

/// Remembers `window` as the window `key` of the project at `root`, whose frame is `frame`.
pub fn store(root: &MachinePath, key: &str, window: &Window, frame: &Window, cx: &App) {
    let Some(display) = display_of(window, cx) else { return };
    store_bounds(root, key, window.bounds(), display.as_ref(), frame, cx);
}

/// Remembers `bounds` on `display` as those of the window `key`, as [`store`] does. A window whose
/// own size isn't to be kept (`putSize` with none) has an empty one, and comes back with that.
pub fn store_bounds(root: &MachinePath, key: &str, bounds: Bounds<Pixels>, display: &dyn PlatformDisplay, frame: &Window, cx: &App) {
    let Some(own) = display_of(frame, cx) else { return };
    store_between(root, key, bounds, display, own.as_ref(), cx);
}

/// What is kept of a window with `bounds` on `screen`.
fn state_of(bounds: Bounds<Pixels>, screen: &Screen) -> Value {
    json!({
        "bounds": save_area(area_to_screen(bounds).map(f32::from)),
        "display": screen.id,
        "screen": save_area(screen.visible),
        "timestamp": now(),
    })
}

/// `states` with `state` as that of `keys`.
fn with_state(mut states: Value, keys: &[String], state: &Value) -> Value {
    if !states.is_object() {
        states = json!({});
    }
    for key in keys {
        states[key] = state.clone();
    }
    states
}

/// [`store_bounds`] for a frame on the display `own`.
fn store_between(
    root: &MachinePath,
    key: &str,
    bounds: Bounds<Pixels>,
    display: &dyn PlatformDisplay,
    own: &dyn PlatformDisplay,
    cx: &App,
) {
    let screens: Vec<_> = displays(cx).iter().map(|display| Screen::new(display.as_ref())).collect();
    let (screen, own) = (Screen::new(display), Screen::new(own));
    let state = state_of(bounds, &screen);
    let put = |states: Value, keys: &[String]| with_state(states, keys, &state);
    let (_, scaled) = keys(key, IdeScale::get(cx));
    let keys = [absolute_key(&scaled, &screens, &own), scaled];
    ProjectProperties::set(root, KEY, put(ProjectProperties::get(root, KEY).unwrap_or_default(), &keys));
    AppProperties::set(KEY, put(AppProperties::get(KEY).unwrap_or_default(), &[screen_key(key, &own)]));
}

/// The place of the window `key` that is the same in every project (`setDimensionServiceKey` without a project), opened over `parent`.
pub(crate) fn app_place(key: &'static str, parent: &Window, cx: &App) -> DialogPlace {
    let own = display_of(parent, cx);
    let displays = displays(cx);
    let screens: Vec<_> = displays.iter().map(|display| Screen::new(display.as_ref())).collect();
    let last = own.as_ref().and_then(|own| {
        let states = AppProperties::get(KEY).unwrap_or_default();
        let (in_mode, scaled) = keys(key, IdeScale::get(cx));
        let own = Screen::new(own.as_ref());
        let (area, id) = find(&states, &scaled, &screens, &own, now()).or_else(|| find(&states, &in_mode, &screens, &own, now()))?;
        let index = screens.iter().position(|screen| screen.id == id)?;
        Some((displays[index].id(), area_from_screen(area.map(px))))
    });
    let keep = move |bounds: Bounds<Pixels>, window: &Window, cx: &App| {
        let (Some(display), Some(own)) = (display_of(window, cx), &own) else { return };
        let screens: Vec<_> = self::displays(cx).iter().map(|display| Screen::new(display.as_ref())).collect();
        let state = state_of(bounds, &Screen::new(display.as_ref()));
        let (_, scaled) = keys(key, IdeScale::get(cx));
        let keys = [absolute_key(&scaled, &screens, &Screen::new(own.as_ref())), scaled];
        AppProperties::set(KEY, with_state(AppProperties::get(KEY).unwrap_or_default(), &keys, &state));
    };
    DialogPlace { last, keep: Rc::new(keep) }
}

/// The place of the dialog `key` of the project at `root`, opened over `parent` (`DialogWrapper.getDimensionServiceKey`).
pub fn dialog_place(root: &MachinePath, key: &str, parent: &Window, cx: &App) -> DialogPlace {
    let (root, key, own) = (root.to_owned(), key.to_owned(), display_of(parent, cx));
    DialogPlace {
        last: restore(&root, &key, parent, cx),
        keep: Rc::new(move |bounds, window, cx| {
            if let (Some(display), Some(own)) = (display_of(window, cx), &own) {
                store_between(&root, &key, bounds, display.as_ref(), own.as_ref(), cx);
            }
        }),
    }
}

/// [`dialog_place`] for a dialog of the Settings window, whose project it is.
pub(crate) fn project_place(key: &str, parent: &Window, cx: &App) -> Option<DialogPlace> {
    let root = cx.try_global::<crate::ProjectRoot>()?.0.as_ref()?;
    Some(dialog_place(root, key, parent, cx))
}

/// The displays; the primary one alone while they sleep, when macOS has none active.
fn displays(cx: &App) -> Vec<Rc<dyn PlatformDisplay>> {
    let displays = cx.displays();
    if displays.is_empty() { cx.primary_display().into_iter().collect() } else { displays }
}

fn display_of(window: &Window, cx: &App) -> Option<Rc<dyn PlatformDisplay>> {
    window.display(cx).or_else(|| cx.primary_display())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn save_area(area: Area) -> Value {
    json!([area.origin.x, area.origin.y, area.size.width, area.size.height])
}

fn read_area(value: &Value) -> Option<Area> {
    let [x, y, width, height] = serde_json::from_value(value.clone()).ok()?;
    Some(Bounds::new(point(x, y), size(width, height)))
}

/// `PRESENTATION_MODE_MODE_KEY_SUFFIX` and `withAppendedIdeScale`: the key in the mode the UI is in, and that at its scale.
fn keys(key: &str, scale: IdeScale) -> (String, String) {
    let in_mode = if scale.presentation_mode { format!("{key}.inPresentationMode") } else { key.to_owned() };
    let is_default = scale.current() == scale.current_default();
    let scaled = if is_default { in_mode.clone() } else { format!("{in_mode}.ideScale={}", scale.current()) };
    (in_mode, scaled)
}

/// `getAbsoluteKey`: the key with every screen, and the frame's.
fn absolute_key(key: &str, screens: &[Screen], own: &Screen) -> String {
    let text = |area: Area| format!("{}.{}.{}.{}", area.origin.x, area.origin.y, area.size.width, area.size.height);
    let all: String = screens.iter().map(|screen| format!("/{}", text(screen.visible))).collect();
    format!("{key}{all}@{}", text(own.visible))
}

/// `DimensionService.keyPair`: the key with the frame's screen.
fn screen_key(key: &str, own: &Screen) -> String {
    let area = own.bounds;
    format!("{key}.{}.{}.{}.{}", area.origin.x, area.origin.y, area.size.width, area.size.height)
}

/// `synchronizedGetFor`: the bounds and their display.
fn find(states: &Value, key: &str, screens: &[Screen], own: &Screen, now: u64) -> Option<(Area, String)> {
    let recent = |state: &&Value| now.saturating_sub(state["timestamp"].as_u64().unwrap_or(now)) < KEPT.as_secs();
    if let Some(state) = states.get(absolute_key(key, screens, own)).filter(recent)
        && let Some((area, screen)) = saved(state, screens)
        && is_visible(area, screen)
    {
        return Some((area, screen.id.clone()));
    }
    let state = states.get(key).filter(recent)?;
    let area = move_and_scale(read_area(&state["bounds"])?, read_area(&state["screen"])?, own.visible)?;
    is_visible(area, own).then(|| (area, own.id.clone()))
}

/// `DimensionService.getLocation` and `getSize`, whose location must be on its screen.
fn find_shared(states: &Value, key: &str, screens: &[Screen], own: &Screen) -> Option<(Area, String)> {
    let (area, screen) = saved(states.get(screen_key(key, own))?, screens)?;
    screen.visible.contains(&area.origin).then(|| (area, screen.id.clone()))
}

fn saved<'a>(state: &Value, screens: &'a [Screen]) -> Option<(Area, &'a Screen)> {
    let id = state["display"].as_str()?;
    Some((read_area(&state["bounds"])?, screens.iter().find(|screen| screen.id == id)?))
}

/// `isVisible`: the window's top left is on the screen, or over a tenth of the window is.
fn is_visible(area: Area, screen: &Screen) -> bool {
    let square = |area: Area| area.size.width.max(0.) * area.size.height.max(0.);
    screen.visible.contains(&area.origin) || square(screen.visible.intersect(&area)) > 0.1 * square(area)
}

/// `ScreenUtil.moveAndScale` from one screen to another, then `moveToFit`, cropping.
fn move_and_scale(area: Area, from: Area, to: Area) -> Option<Area> {
    if from.size.width <= 0. || from.size.height <= 0. {
        return None;
    }
    let (kw, kh) = (to.size.width / from.size.width, to.size.height / from.size.height);
    let fit = |start: f32, length: f32, low: f32, room: f32| {
        // A location alone goes to the middle of a screen it isn't on (`CachedState.get`).
        if area.size == Default::default() {
            return (if (low..low + room).contains(&start) { start } else { low + room / 2. }.round(), 0.);
        }
        let start = start.min(low + room - length).max(low);
        (start.round(), length.min(low + room - start).round())
    };
    let (x, width) = fit(to.origin.x + (area.origin.x - from.origin.x) * kw, area.size.width * kw, to.origin.x, to.size.width);
    let (y, height) = fit(to.origin.y + (area.origin.y - from.origin.y) * kh, area.size.height * kh, to.origin.y, to.size.height);
    Some(Bounds::new(point(x, y), size(width, height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f32, y: f32, width: f32, height: f32) -> Area {
        Bounds::new(point(x, y), size(width, height))
    }

    fn screen(id: &str, width: f32, height: f32) -> Screen {
        Screen { id: id.into(), bounds: area(0., 0., width, height), visible: area(0., 30., width, height - 30.) }
    }

    fn state(bounds: Area, screen: &Screen, timestamp: u64) -> Value {
        json!({ "bounds": save_area(bounds), "display": screen.id, "screen": save_area(screen.visible), "timestamp": timestamp })
    }

    #[test]
    fn places_come_back_on_their_screens() {
        let (small, large) = (screen("small", 1000., 830.), screen("large", 2000., 1630.));
        let both = [small.clone(), large.clone()];
        let place = area(500., 430., 400., 300.);
        // With the same screens: the same place on the same display.
        let mut states = json!({});
        states[absolute_key("w", &both, &small)] = state(place, &large, 0);
        states["w"] = state(place, &large, 0);
        assert_eq!(find(&states, "w", &both, &small, 1), Some((place, "large".into())));
        // Without the large one: moved and scaled to the frame's.
        assert_eq!(find(&states, "w", &both[..1], &small, 1), Some((area(250., 230., 200., 150.), "small".into())));
        // A location alone.
        let mut unsized_states = json!({});
        unsized_states["w"] = state(area(500., 430., 0., 0.), &large, 0);
        assert_eq!(find(&unsized_states, "w", &both[..1], &small, 1), Some((area(250., 230., 0., 0.), "small".into())));
        // Too old.
        assert_eq!(find(&states, "w", &both, &small, KEPT.as_secs()), None);
        // Off the screen: only the scaled one, moved to fit.
        states[absolute_key("w", &both, &small)] = state(area(1990., 1700., 400., 300.), &large, 0);
        states["w"] = state(area(1990., 1700., 400., 300.), &large, 0);
        assert_eq!(find(&states, "w", &both, &small, 1), Some((area(800., 680., 200., 150.), "small".into())));
    }

    #[test]
    fn places_are_kept_apart_by_scale_and_mode() {
        let shown = |ide, presentation_mode| {
            let (in_mode, scaled) = keys("w", IdeScale { ide, presentation_mode, ..IdeScale::default() });
            [in_mode, scaled].join(" ")
        };
        assert_eq!(shown(100, false), "w w");
        assert_eq!(shown(150, false), "w w.ideScale=150");
        assert_eq!(shown(150, true), "w.inPresentationMode w.inPresentationMode");
    }

    #[test]
    fn another_project_takes_the_last_place_on_such_a_screen() {
        let (small, large) = (screen("small", 1000., 830.), screen("large", 2000., 1630.));
        let place = area(500., 430., 400., 300.);
        let mut states = json!({});
        states[screen_key("w", &small)] = state(place, &small, 0);
        let both = [small.clone(), large.clone()];
        assert_eq!(find_shared(&states, "w", &both, &small), Some((place, "small".into())));
        assert_eq!(find_shared(&states, "w", &both, &large), None);
    }
}
