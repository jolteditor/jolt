// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/project/impl/IdeProjectFrameAllocator.kt
// - platform/project-frame/src/com/intellij/openapi/wm/impl/FrameBoundsConverter.java
//! Where a project's window opens.

use gpui::{Bounds, Pixels, point, px, size};

use crate::MIN_FRAME_SIZE;

/// `IdeProjectFrameAllocator.setDefaultSize`, in the middle of the `screen` (`setLocationRelativeTo(null)`): where a project's window
/// opens for the first time.
pub fn first(screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size((screen.size.width - px(20.)).min(px(1400.)), (screen.size.height - px(40.)).min(px(1000.)));
    let mut bounds = Bounds::centered_at(screen.center(), size.max(&gpui::size(px(MIN_FRAME_SIZE.0), px(MIN_FRAME_SIZE.1))));
    // A fractional origin makes the window a pixel taller once macOS rounds its frame.
    bounds.origin = bounds.origin.map(|value| value.round());
    bounds
}

/// `FrameBoundsConverter.convertFromDeviceSpaceAndFitToScreen`: where a saved `frame` opens, on the one of the `screens` that has its
/// middle, and no larger than what windows may cover of it. None if that screen is gone.
pub fn fit_to_screen(frame: Bounds<Pixels>, screens: impl IntoIterator<Item = (Bounds<Pixels>, Bounds<Pixels>)>) -> Option<Bounds<Pixels>> {
    /// `FrameBoundsConverter.MIN_WIDTH` and `MIN_HEIGHT`: "Protect against incorrectly saved meaningless values."
    const LEAST: (f32, f32) = (350., 150.);
    /// `ide.project.frame.screen.bounds.tolerance`: "allow for the invisible parts of the frame (border drag zones) to be placed
    /// slightly outside".
    const TOLERANCE: Pixels = px(10.);
    let frame = Bounds::new(frame.origin, frame.size.max(&size(px(LEAST.0), px(LEAST.1))));
    let (_, area) = screens.into_iter().find(|(screen, _)| screen.contains(&frame.center()))?;
    let origin = frame.origin.max(&(area.origin - point(TOLERANCE, TOLERANCE)));
    Some(Bounds::new(origin, frame.size.min(&(area.size + size(TOLERANCE, TOLERANCE)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_window_fits_the_screen() {
        let bounds = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        assert_eq!(first(bounds(0., 25., 1280., 775.)), bounds(10., 45., 1260., 735.));
        assert_eq!(first(bounds(0., 0., 2560., 1440.)), bounds(580., 220., 1400., 1000.));
    }

    #[test]
    fn a_saved_frame_fits_its_screen() {
        let bounds = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // With a bar of 25 at the top of the first.
        let screens = [
            (bounds(0., 0., 1280., 800.), bounds(0., 25., 1280., 775.)),
            (bounds(1280., 0., 1920., 1080.), bounds(1280., 0., 1920., 1080.)),
        ];
        let fit = |frame| fit_to_screen(frame, screens);
        assert_eq!(fit(bounds(100., 80., 900., 600.)), Some(bounds(100., 80., 900., 600.)));
        // It was saved on a larger screen.
        assert_eq!(fit(bounds(0., 0., 1440., 900.)), Some(bounds(0., 15., 1290., 785.)));
        assert_eq!(fit(bounds(-300., -40., 1000., 700.)), Some(bounds(-10., 15., 1000., 700.)));
        assert_eq!(fit(bounds(1400., 10., 2200., 900.)), Some(bounds(1400., 10., 1930., 900.)));
        assert_eq!(fit(bounds(20., 40., 1., 1.)), Some(bounds(20., 40., 350., 150.)));
        // Its screen is gone.
        assert_eq!(fit(bounds(4000., 100., 900., 600.)), None);
    }
}
