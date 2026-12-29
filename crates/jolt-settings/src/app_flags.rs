//! Options of all projects that are on or off, stored one by one.

use gpui::{App, Global};

use crate::AppProperties;

/// An option that is on or off in all projects.
pub trait AppFlag: Copy + PartialEq + 'static {
    const ALL: &'static [Self];

    /// What it is stored under.
    fn key(self) -> &'static str;

    /// Whether it is on unless it was turned off.
    fn is_on_at_first(self) -> bool;
}

/// Those that are on, for whoever follows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppFlags<T>(Vec<T>);

impl<T: AppFlag> Default for AppFlags<T> {
    fn default() -> Self {
        Self(T::ALL.iter().copied().filter(|flag| flag.is_on_at_first()).collect())
    }
}

impl<T: 'static> Global for AppFlags<T> {}

pub(crate) fn is_on<T: AppFlag>(flag: T, cx: &App) -> bool {
    cx.try_global::<AppFlags<T>>().map_or_else(|| flag.is_on_at_first(), |flags| flags.0.contains(&flag))
}

pub(crate) fn set<T: AppFlag>(flag: T, on: bool, cx: &mut App) {
    let flags = cx.try_global::<AppFlags<T>>().cloned().unwrap_or_default();
    let is_on = |other: &T| if *other == flag { on } else { flags.0.contains(other) };
    cx.set_global(AppFlags(T::ALL.iter().copied().filter(is_on).collect()));
}

/// Reads the options, and stores them when they change.
pub(crate) fn load<T: AppFlag>(cx: &mut App) {
    let stored = |flag: &T| AppProperties::get(flag.key()).and_then(|value| value.as_bool()).unwrap_or(flag.is_on_at_first());
    let mut known = AppFlags(T::ALL.iter().copied().filter(stored).collect());
    cx.set_global(known.clone());
    cx.observe_global::<AppFlags<T>>(move |cx| {
        let flags = cx.global::<AppFlags<T>>().clone();
        for &flag in T::ALL {
            let on = flags.0.contains(&flag);
            if on != known.0.contains(&flag) {
                AppProperties::set(flag.key(), on.into());
            }
        }
        known = flags;
    })
    .detach();
}
