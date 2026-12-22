// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/ide-core/src/com/intellij/ui/SpinningProgressIcon.kt
// - platform/ide-core/src/com/intellij/ui/AnimatedIcon.java (Default)

//! The spinning progress icon (`AnimatedIcon.Default`): eight bars around a circle, their
//! opacities going round.

use std::time::Duration;

use gpui::{Context, IntoElement, Render, Task, Window};

use crate::ActiveTheme;

const BARS: [&str; 8] = [
    r#"x="7" y="1" width="2" height="4" rx="1""#,
    r#"x="2.34961" y="3.76416" width="2" height="4" rx="1" transform="rotate(-45 2.34961 3.76416)""#,
    r#"x="1" y="7" width="4" height="2" rx="1""#,
    r#"x="5.17871" y="9.40991" width="2" height="4" rx="1" transform="rotate(45 5.17871 9.40991)""#,
    r#"x="7" y="11" width="2" height="4" rx="1""#,
    r#"x="9.41016" y="10.8242" width="2" height="4" rx="1" transform="rotate(-45 9.41016 10.8242)""#,
    r#"x="11" y="7" width="4" height="2" rx="1""#,
    r#"x="12.2383" y="2.3501" width="2" height="4" rx="1" transform="rotate(45 12.2383 2.3501)""#,
];
const OPACITIES: [f32; 8] = [1.0, 0.93, 0.78, 0.69, 0.62, 0.48, 0.38, 0.3];

/// The icon path a frame is drawn under (`icon`).
const PATH_PREFIX: &str = "spinning-progress/";

/// The SVG of the frame an icon path names, if it names one, in `ProgressIcon.color`.
pub(crate) fn frame_svg(path: &str, theme: &crate::Theme) -> Option<String> {
    let frame: usize = path.strip_prefix(PATH_PREFIX)?.parse().ok()?;
    let color = theme.color_or("ProgressIcon.color", if theme.is_dark() { 0x6F737A } else { 0xA8ADBD }).to_rgb();
    let hex = |channel: f32| (channel * 255.).round() as u8;
    let fill = format!("#{:02x}{:02x}{:02x}", hex(color.r), hex(color.g), hex(color.b));
    let mut svg = String::from(r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">"#);
    for (index, bar) in BARS.iter().enumerate() {
        let opacity = OPACITIES[(index + frame) % OPACITIES.len()];
        svg.push_str(&format!(r#"<rect fill="{fill}" opacity="{opacity}" {bar} />"#));
    }
    svg.push_str("</svg>");
    Some(svg)
}

/// The icon, which turns while it is shown.
#[derive(Default)]
pub struct SpinningIcon {
    frame: usize,
    /// The wait for the next frame, begun by a paint, so that a hidden icon stops.
    next: Option<Task<()>>,
}

impl Render for SpinningIcon {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.next.is_none() {
            let delay = Duration::from_millis(cx.theme().int("ProgressIcon.delay", 125).max(1) as u64);
            self.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |this, cx| {
                    this.frame = (this.frame + 1) % BARS.len();
                    this.next = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        crate::icon::icon(format!("{PATH_PREFIX}{}", self.frame))
    }
}
