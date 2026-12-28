// Copyright 2000-2022 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/JBSplitter.java.

//! A splitter that keeps where its divider is.

use gpui::{ElementId, IntoElement};
use jolt_ui::splitter::Splitter;

use crate::AppProperties;

/// `JBSplitter.loadProportion`: where the divider of the splitter with this key was left, or its default.
pub fn kept_proportion(key: &str, default: f32) -> f32 {
    AppProperties::get(key).and_then(|value| value.as_f64()).map_or(default, |value| value as f32)
}

/// A splitter with a proportion `key` and its default (`JBSplitter`).
pub fn kept_splitter(
    id: impl Into<ElementId>,
    vertical: bool,
    (key, default): (&str, f32),
    first: impl IntoElement,
    second: impl IntoElement,
) -> Splitter {
    let kept = key.to_owned();
    Splitter::new(id, vertical, kept_proportion(key, default), first, second)
        .on_moved(move |proportion, _| AppProperties::set(&kept, proportion.into()))
}
