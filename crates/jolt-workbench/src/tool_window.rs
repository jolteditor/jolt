// Copyright 2000-2022 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/toolWindow/defaultToolWindowlayoutProvider.kt.

//! Tool window descriptions and the default New UI layout.

use gpui::SharedString;
use jolt_ui::icons::toolwindows;

/// The side of the frame a tool window docks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Left,
    Right,
    Bottom,
}

impl Anchor {
    pub const ALL: [Anchor; 3] = [Anchor::Left, Anchor::Right, Anchor::Bottom];
}

/// `WindowInfoImpl.DEFAULT_WEIGHT`.
pub const DEFAULT_WEIGHT: f32 = 0.33;

#[derive(Clone, Debug)]
pub struct ToolWindowInfo {
    pub id: &'static str,
    pub title: SharedString,
    /// Its 20 pixel icon.
    pub icon: &'static str,
    pub anchor: Anchor,
    /// Shares the docking area with the other tool window of the same anchor (the second half).
    pub split: bool,
    pub visible: bool,
    /// Text shown while the tool window has no content.
    pub empty_text: SharedString,
    /// Its content starts with a toolbar of its own (`ToolWindow.hasTopToolbar`), which the
    /// header's bottom line divides from the header.
    pub top_toolbar: bool,
    /// Its button is on a stripe (`isShowStripeButton`); the others are listed under the stripe's
    /// More button until they are shown.
    pub on_stripe: bool,
    /// It shows in a window of its own (`ToolWindowType.FLOATING`), whether shown or hidden.
    pub floating: bool,
    /// Where its floating window was last (`WindowInfo.floatingBounds`).
    pub floating_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    /// The part of the frame its docked area takes (`WindowInfo.weight`), and its part of an area it shares
    /// (`WindowInfo.sideWeight`).
    pub weight: f32,
    pub side_weight: f32,
}

impl ToolWindowInfo {
    fn new(id: &'static str, title: &'static str, icon: &'static str, anchor: Anchor) -> Self {
        Self {
            id,
            title: title.into(),
            icon,
            anchor,
            split: false,
            visible: false,
            empty_text: "Nothing to show".into(),
            top_toolbar: false,
            on_stripe: true,
            floating: false,
            floating_bounds: None,
            weight: DEFAULT_WEIGHT,
            side_weight: 0.5,
        }
    }

    /// A quarter of the frame, as the default layout gives those at the sides.
    fn quarter(mut self) -> Self {
        self.weight = 0.25;
        self
    }

    /// Registered without a stripe button (`isShowStripeButton` false in the default layout).
    fn off_stripe(mut self) -> Self {
        self.on_stripe = false;
        self
    }

    fn top_toolbar(mut self) -> Self {
        self.top_toolbar = true;
        self
    }

    fn split(mut self) -> Self {
        self.split = true;
        self
    }

    /// Its 16 pixel icon, which lists show.
    pub fn small_icon(&self) -> SharedString {
        icon_of_size(self.icon, 16)
    }

    fn visible(mut self) -> Self {
        self.visible = true;
        self
    }

    fn empty_text(mut self, text: &'static str) -> Self {
        self.empty_text = text.into();
        self
    }
}

/// `loadIconCustomVersionOrScale`: `icon`, a 20 pixel one, for a place `size` pixels large. Its 16 pixel version is the plain one,
/// which other sizes are scaled from.
pub fn icon_of_size(icon: &'static str, size: i32) -> SharedString {
    if size == 20 { icon.into() } else { icon.replace("@20x20", "").into() }
}

pub const PROJECT: &str = "Project";
/// `ToolWindowId.FIND`.
pub const FIND: &str = "Find";

/// `ToolWindowId.HIERARCHY`.
pub const HIERARCHY: &str = "Hierarchy";

/// `ToolWindowId.PROBLEMS_VIEW`.
pub const PROBLEMS: &str = "Problems View";

/// `ToolWindowId.STRUCTURE_VIEW`.
pub const STRUCTURE: &str = "Structure";

/// Whether Jolt has a tool window's content; the others show their empty text.
pub fn has_content(id: &str) -> bool {
    matches!(id, PROJECT | "Commit" | "Version Control" | FIND | HIERARCHY | PROBLEMS | STRUCTURE)
}

/// The default New UI layout (`addPlatformDefaultsV2`), limited to the tool windows that ship
/// with the platform.
pub fn default_layout() -> Vec<ToolWindowInfo> {
    use Anchor::*;
    vec![
        ToolWindowInfo::new(PROJECT, "Project", toolwindows::PROJECT, Left).quarter().visible(),
        ToolWindowInfo::new("Commit", "Commit", toolwindows::COMMIT, Left).quarter().empty_text("No changes").top_toolbar(),
        ToolWindowInfo::new(STRUCTURE, "Structure", toolwindows::STRUCTURE, Left).quarter().split(),
        ToolWindowInfo::new("Notifications", "Notifications", toolwindows::NOTIFICATIONS, Right).quarter().empty_text("No notifications"),
        ToolWindowInfo::new("Version Control", "Git", toolwindows::VCS, Bottom).empty_text("No commits"),
        ToolWindowInfo::new(PROBLEMS, "Problems", toolwindows::PROBLEMS, Bottom),
        ToolWindowInfo::new("Terminal", "Terminal", toolwindows::TERMINAL, Bottom),
        ToolWindowInfo::new("Services", "Services", toolwindows::SERVICES, Bottom).empty_text("No services configured"),
        // The platform's tool windows without a stripe button until shown: their contents are
        // not ported yet.
        ToolWindowInfo::new("Bookmarks", "Bookmarks", "expui/toolwindows/bookmarks@20x20.svg", Left).off_stripe(),
        ToolWindowInfo::new(FIND, "Find", "expui/toolwindows/find@20x20.svg", Bottom).off_stripe(),
        // `HierarchyBrowserManager` registers it.
        ToolWindowInfo::new(HIERARCHY, "Hierarchy", "expui/toolwindows/hierarchy@20x20.svg", Right).off_stripe().top_toolbar(),
        ToolWindowInfo::new("Run", "Run", "expui/toolwindows/run@20x20.svg", Bottom).off_stripe(),
        ToolWindowInfo::new("Debug", "Debug", "expui/toolwindows/debug@20x20.svg", Bottom).off_stripe(),
        ToolWindowInfo::new("TODO", "TODO", "expui/toolwindows/todo@20x20.svg", Bottom).off_stripe(),
    ]
}
