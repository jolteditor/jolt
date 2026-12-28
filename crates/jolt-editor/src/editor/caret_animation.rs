// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community (under
// platform/platform-impl/src/com/intellij/openapi/editor/impl/caret):
// - EditorCaretMutator.kt
// - blink/CaretBlinkMachine.kt
// - blink/CaretBlinkPhase.kt
// - model/CaretEasing.kt
// - model/CaretFrameInterval.kt
// - model/CaretPlacement.kt
// - model/CaretSettings.kt
// - model/CaretTick.kt
// - motion/CaretMotionMachine.kt
// - motion/CaretMotionPhase.kt
// - motion/CaretTrajectory.kt
// - motion/Settling.kt
// - motion/Velocity.kt
// and platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorCaretPainter.java

//! How the carets glide to their places, and how they fade in and out.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Bounds, ContentMask, Context, Font, Pixels, TextAlign, TextRun, Window, fill, hsla, point, px, size};
use jolt_ui::ActiveTheme as _;
use jolt_ui::java2d;

use crate::letter_spacing::{self, Spacers};
use crate::special_characters::Brackets;

use super::{DisplayLine, Editor, Frame, LaidOut, Position, highlighting};
use crate::settings::{CaretEasing, EditorSettings};

/// `CaretFrameInterval.MOVEMENT`: how far apart the steps of a move are, whatever the display's frames are.
const MOVEMENT: Duration = Duration::from_millis(4);
/// `CaretFrameInterval.BLINK`.
const FADE_FRAME: Duration = Duration::from_millis(16);
/// `editor.smooth.caret.duration`.
const MOVE_DURATION: Duration = Duration::from_millis(120);
/// `MIN_BLINK_PERIOD`.
const MIN_BLINK_PERIOD: Duration = Duration::from_millis(10);
/// Drawing the steps of a fade takes at most one part in this many of the time.
const FRAME_COST_FACTOR: u32 = 10;
/// `VISUAL_BLINK_PERIOD_FACTOR`: a fade looks slower than a change at once.
const FADE_FACTOR: f64 = 1.2;

/// `SETTLE_TICKS`: how many steps a caret stays within `SETTLE_EPSILON` of its place before it is there.
const SETTLE_TICKS: u32 = 3;
const SETTLE_EPSILON: f64 = 0.25;
/// Two places this close together are the same pixel.
const VISUAL_EPSILON: f64 = 0.1;

/// A move that replaces one under way is more urgent than that one, up to a point.
const URGENCY_DECAY: f64 = 0.8;
const MIN_URGENCY: f64 = 0.2;

/// What is left of the speed after a step.
const VELOCITY_DAMPING: f64 = 0.75;

impl CaretEasing {
    /// How far a move is after a part of its time, both from 0 to 1.
    fn apply(self, progress: f64) -> f64 {
        match self {
            Self::Snappy => {
                let root = progress.cbrt();
                3. * root - 3. * root.powi(2) + progress
            }
            // Close to cubic-bezier(0.25, 0.1, 0.25, 1).
            Self::Gliding => progress * ((((-5.4 * progress + 17.6) * progress - 20.6) * progress + 9.) * progress + 0.4),
        }
    }

    /// The time constant of an exponential approach that is at 90 % when the curve is.
    fn time_constant(self) -> Duration {
        const MATCHED: f64 = 0.9;
        let steps = (MOVE_DURATION.as_millis() / MOVEMENT.as_millis()).max(8) as u32;
        let matched = (1..=steps).map(|step| f64::from(step) / f64::from(steps)).find(|progress| self.apply(*progress) >= MATCHED);
        (MOVE_DURATION.mul_f64(matched.unwrap_or(1.)).div_f64(-(1. - MATCHED).ln())).max(MOVEMENT)
    }
}

/// Where a caret belongs (`CaretPlacement`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placement {
    /// Its place in the text, and how far aside of that it is shown, beside a wrap or hints.
    pub place: Position,
    pub aside: usize,
    /// The column it is shown at.
    pub column: usize,
    /// Its pixel, from the text's start, however far that is scrolled. None across where its line isn't drawn.
    pub x: Option<f32>,
    pub y: f32,
}

impl Placement {
    /// `isSamePlace`: the same place in the text, wherever that is drawn.
    fn is_same_place(&self, other: &Self) -> bool {
        self.place == other.place && self.aside == other.aside
    }
}

type Pixel = (f64, f64);

/// `CaretTrajectory`.
#[derive(Clone, Copy, Debug)]
struct Trajectory {
    target: Placement,
    end: Pixel,
    position: Pixel,
    start: Pixel,
    velocity: Pixel,
}

impl Trajectory {
    fn resting(target: Placement, end: Pixel) -> Self {
        Self { target, end, position: end, start: end, velocity: (0., 0.) }
    }

    fn distance(&self) -> f64 {
        (self.end.0 - self.position.0).hypot(self.end.1 - self.position.1)
    }

    fn eased(&mut self, ease: f64) {
        let along = |from: f64, to: f64| if ease >= 1. { to } else { from + (to - from) * ease };
        let next = (along(self.start.0, self.end.0), along(self.start.1, self.end.1));
        self.velocity = (next.0 - self.position.0, next.1 - self.position.1);
        self.position = next;
    }

    /// Goes a part of what is left, with the speed it had, but not past its place.
    fn pursued(&mut self, factor: f64) {
        let step = |end: f64, from: f64, velocity: &mut f64| {
            *velocity *= VELOCITY_DAMPING;
            let next = from + (end - from) * factor + *velocity;
            if (end - from) * (end - next) < 0. {
                *velocity = 0.;
                return end;
            }
            next
        };
        self.position.0 = step(self.end.0, self.position.0, &mut self.velocity.0);
        self.position.1 = step(self.end.1, self.position.1, &mut self.velocity.1);
    }
}

/// `CaretMotionPhase`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Along one curve from where each caret rested, which ends after `MOVE_DURATION`.
    Easing(Instant),
    /// After a place that changed on the way.
    Pursuit,
}

/// `CaretMotionMachine`. The last caret is the main one.
#[derive(Debug)]
pub(super) struct Motion {
    trajectories: Vec<Trajectory>,
    phase: Phase,
    settling: u32,
    urgency: f64,
    /// The last step.
    at: Instant,
    /// The mouse drags the caret, which follows it at once (`mouseIsInDrag`).
    pub is_dragged: bool,
    /// The editor just got the focus: the caret appears where it belongs.
    pub gained_focus: bool,
}

impl Motion {
    pub fn new(now: Instant) -> Self {
        Self {
            trajectories: Vec::new(),
            phase: Phase::Pursuit,
            settling: SETTLE_TICKS,
            urgency: 1.,
            at: now,
            is_dragged: false,
            gained_focus: false,
        }
    }

    pub fn is_settled(&self) -> bool {
        self.settling >= SETTLE_TICKS
    }

    /// Which caret there was each of these is: IntelliJ's are objects of their own. As many as before are the same ones, moved;
    /// else those at the same places are.
    fn previous(&self, placements: &[Placement]) -> Vec<Option<Trajectory>> {
        if self.trajectories.len() == placements.len() {
            return self.trajectories.iter().copied().map(Some).collect();
        }
        let there: HashMap<Position, Trajectory> = self.trajectories.iter().map(|caret| (caret.target.place, *caret)).collect();
        let mut found: Vec<_> = placements.iter().map(|placement| there.get(&placement.place).copied()).collect();
        if found.iter().all(Option::is_none)
            && let Some(main) = found.last_mut()
        {
            *main = self.trajectories.last().copied();
        }
        found
    }

    /// Where the carets belong now (`retarget`; `snapTo` if they are to be there at once: `shouldSetCursorPositionImmediately`).
    /// `column` tells how wide a column is, for those out of the view.
    pub fn aim(&mut self, placements: &[Placement], is_smooth: bool, column: f32, now: Instant) {
        let at_once = std::mem::take(&mut self.gained_focus) || self.is_dragged || !is_smooth;
        let previous = self.previous(placements);
        let pixel = |(placement, previous): (&Placement, &Option<Trajectory>)| {
            let known = previous.filter(|previous| previous.target.is_same_place(placement)).map(|previous| previous.end.0);
            let x = placement.x.map(f64::from).or(known).unwrap_or_else(|| f64::from(column) * placement.column as f64);
            (x, f64::from(placement.y))
        };
        let ends: Vec<Pixel> = placements.iter().zip(&previous).map(pixel).collect();
        let was_settled = self.is_settled();
        let holds = |test: &dyn Fn(&Trajectory, &Placement, Pixel) -> bool| {
            let mut all = previous.iter().zip(placements.iter().zip(&ends));
            all.all(|(previous, (placement, end))| previous.is_some_and(|previous| test(&previous, placement, *end)))
        };
        let same_spots = holds(&|previous, _, end| (previous.end.0 - end.0).hypot(previous.end.1 - end.1) <= VISUAL_EPSILON);
        let same_places = !self.trajectories.is_empty() && holds(&|previous, placement, _| previous.target.is_same_place(placement));
        let same_targets = self.trajectories.len() == placements.len() && same_spots && same_places;
        if same_targets {
            return;
        }
        let snaps = at_once || was_settled && same_places;
        self.urgency = match snaps {
            true if at_once => 1.,
            true => self.urgency,
            false => (self.urgency * URGENCY_DECAY).max(MIN_URGENCY),
        };
        if same_spots {
            // Drawn where they belong already.
            let aimed = previous.into_iter().zip(placements.iter().zip(ends));
            let aimed = aimed.filter_map(|(previous, (target, end))| Some(Trajectory { target: *target, end, ..previous? }));
            self.trajectories = aimed.collect();
            return;
        }
        let rests = snaps || same_places;
        let aimed = previous.into_iter().zip(placements.iter().zip(ends)).map(|(previous, (target, end))| match previous {
            Some(previous) if !rests && was_settled => {
                Trajectory { target: *target, end, position: previous.position, start: previous.position, velocity: (0., 0.) }
            }
            Some(previous) if !rests => Trajectory { target: *target, end, ..previous },
            _ => Trajectory::resting(*target, end),
        });
        self.trajectories = aimed.collect();
        if rests {
            (self.settling, self.urgency) = (SETTLE_TICKS, 1.);
        } else if was_settled {
            (self.phase, self.settling, self.at) = (Phase::Easing(now), 0, now);
        } else {
            self.phase = Phase::Pursuit;
        }
    }

    /// Goes on to `now`, in steps of IntelliJ's length.
    pub fn advance(&mut self, easing: CaretEasing, now: Instant) {
        while !self.is_settled() && now.saturating_duration_since(self.at) >= MOVEMENT {
            self.at += MOVEMENT;
            let finished = match self.phase {
                Phase::Easing(start) => {
                    let elapsed = self.at.saturating_duration_since(start);
                    let progress = elapsed.div_duration_f64(MOVE_DURATION).min(1.);
                    self.trajectories.iter_mut().for_each(|caret| caret.eased(easing.apply(progress)));
                    elapsed >= MOVE_DURATION
                }
                Phase::Pursuit => {
                    let constant = easing.time_constant().mul_f64(self.urgency).max(MOVEMENT);
                    let factor = 1. - (-MOVEMENT.div_duration_f64(constant)).exp();
                    self.trajectories.iter_mut().for_each(|caret| caret.pursued(factor));
                    false
                }
            };
            let furthest = self.trajectories.iter().map(Trajectory::distance).fold(0., f64::max);
            self.settling = match (finished, furthest < SETTLE_EPSILON) {
                (true, _) => SETTLE_TICKS,
                (false, true) => self.settling + 1,
                (false, false) => 0,
            };
            if self.is_settled() {
                self.trajectories.iter_mut().for_each(|caret| caret.position = caret.end);
                self.urgency = 1.;
            }
        }
    }

    /// Where the carets are drawn, in the order they were given.
    pub fn positions(&self) -> impl Iterator<Item = (f32, f32)> {
        self.trajectories.iter().map(|caret| (caret.position.0 as f32, caret.position.1 as f32))
    }
}

/// `CaretBlinkPhase`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum BlinkPhase {
    Awake,
    Fading { shows: bool, since: Instant },
    Holding { shown: bool, since: Instant },
    Toggling { shown: bool, since: Instant },
}

/// `CaretBlinkMachine`, and the time of the caret's last move.
#[derive(Debug)]
pub(super) struct Blink {
    phase: BlinkPhase,
    active_at: Instant,
    opacity: f32,
}

impl Blink {
    pub fn new(now: Instant) -> Self {
        Self { phase: BlinkPhase::Awake, active_at: now, opacity: 1. }
    }

    /// The caret is on its way, after which it shows for a while (`withStep`).
    fn stay_awake(&mut self, now: Instant) {
        self.active_at = now;
    }

    /// The caret moved or appeared, which shows it for a while (`withActivityAt`, `showFullyOpaque`).
    pub fn wake(&mut self, now: Instant) {
        *self = Self::new(now);
    }

    /// Goes on to `now`. Gives when to do so again, if ever.
    pub fn advance(&mut self, settings: &EditorSettings, now: Instant) -> Option<Duration> {
        let period = Duration::from_millis(settings.blink_period_ms).max(MIN_BLINK_PERIOD);
        let fade = period.mul_f64(FADE_FACTOR / 2.);
        let quiet = period.saturating_sub(now.saturating_duration_since(self.active_at));
        let is_awake = !settings.blink_caret || !quiet.is_zero();
        let elapsed = |since: Instant| now.saturating_duration_since(since);
        self.phase = match self.phase {
            _ if is_awake => BlinkPhase::Awake,
            BlinkPhase::Awake if settings.smooth_blink => BlinkPhase::Fading { shows: false, since: now },
            BlinkPhase::Awake => BlinkPhase::Toggling { shown: false, since: now },
            BlinkPhase::Fading { .. } | BlinkPhase::Holding { .. } if !settings.smooth_blink => BlinkPhase::Awake,
            BlinkPhase::Toggling { .. } if settings.smooth_blink => BlinkPhase::Awake,
            BlinkPhase::Fading { shows, since } if elapsed(since) >= fade => BlinkPhase::Holding { shown: shows, since: now },
            BlinkPhase::Holding { shown, since } if elapsed(since) >= fade => BlinkPhase::Fading { shows: !shown, since: now },
            BlinkPhase::Toggling { shown, since } if elapsed(since) >= period => BlinkPhase::Toggling { shown: !shown, since: now },
            phase => phase,
        };
        let at = |shown: bool| if shown { 1. } else { 0. };
        let left = |length: Duration, since: Instant| Some(length.saturating_sub(elapsed(since)).max(FADE_FRAME));
        let (opacity, next) = match self.phase {
            BlinkPhase::Awake => (1., settings.blink_caret.then(|| quiet.max(MOVEMENT))),
            BlinkPhase::Fading { shows, since } => {
                let progress = elapsed(since).div_duration_f64(fade).min(1.);
                (if shows { ease_out_quint(progress) } else { 1. - ease_in_out_cubic(progress) }, Some(FADE_FRAME))
            }
            BlinkPhase::Holding { shown, since } => (at(shown), left(fade, since)),
            BlinkPhase::Toggling { shown, since } => (at(shown), left(period, since)),
        };
        self.opacity = opacity as f32;
        next
    }

    fn is_fading(&self) -> bool {
        matches!(self.phase, BlinkPhase::Fading { .. })
    }

    /// Its opacity in the steps that can be told apart (`opacityLevelOf`).
    pub fn level(&self) -> u8 {
        (self.opacity * 255.) as u8
    }
}

fn ease_out_quint(progress: f64) -> f64 {
    1. - (1. - progress).powi(5)
}

fn ease_in_out_cubic(progress: f64) -> f64 {
    if progress < 0.5 { 4. * progress.powi(3) } else { 1. - (2. - 2. * progress).powi(3) / 2. }
}

/// The settings of the caret, which neither glides nor fades in the simplified look (`EditorCaretMutator.shouldDisableAnimations`).
fn caret_settings(cx: &App) -> EditorSettings {
    let mut settings = EditorSettings::get(cx);
    if jolt_ui::UiSettings::get(cx).simplified {
        (settings.smooth_caret, settings.smooth_blink) = (false, false);
    }
    settings
}

/// Both, for one editor.
#[derive(Debug)]
pub(super) struct CaretAnimation {
    pub motion: Motion,
    pub blink: Blink,
    /// How long the window took to draw a step of a fade, and when it began to draw the one being measured.
    frame_cost: Duration,
    frame_start: Option<Instant>,
    /// A frame is asked for, to measure it. None comes while the display sleeps.
    awaits_frame: bool,
}

impl CaretAnimation {
    pub fn new(now: Instant) -> Self {
        Self { motion: Motion::new(now), blink: Blink::new(now), frame_cost: Duration::ZERO, frame_start: None, awaits_frame: false }
    }

    /// Takes the blink to `now`. Tells whether the caret looks different, and when to go on.
    ///
    /// IntelliJ repaints the caret alone, while the whole window is drawn here. So a fade has fewer steps the longer that takes.
    fn step(&mut self, settings: &EditorSettings, now: Instant) -> (bool, Option<Duration>) {
        let before = self.blink.level();
        let next = self.blink.advance(settings, now);
        let least = if self.blink.is_fading() { self.frame_cost * FRAME_COST_FACTOR } else { Duration::ZERO };
        (self.blink.level() != before, next.map(|next| next.max(least)))
    }
}

impl Editor {
    /// Shows the caret, which starts to blink after a while.
    pub(super) fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_animation.borrow_mut().blink.wake(cx.background_executor().now());
        self.blink_epoch += 1;
        let epoch = self.blink_epoch;
        cx.spawn(async move |this, cx| {
            while let Ok(Some(next)) = this.update(cx, |this, cx| if this.blink_epoch == epoch { this.step_blink(cx) } else { None }) {
                cx.background_executor().timer(next).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn step_blink(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let (settings, now) = (caret_settings(cx), cx.background_executor().now());
        let (changed, next) = self.caret_animation.borrow_mut().step(&settings, now);
        if changed {
            cx.notify();
            let animation = self.caret_animation.clone();
            let measures = animation.borrow().blink.is_fading() && !animation.borrow().awaits_frame;
            if measures {
                let id = cx.entity_id();
                cx.with_window(id, |window, _| {
                    animation.borrow_mut().awaits_frame = true;
                    window.on_next_frame(move |_, cx| {
                        let mut animation = animation.borrow_mut();
                        (animation.awaits_frame, animation.frame_start) = (false, Some(cx.background_executor().now()));
                    });
                });
            }
        }
        next
    }
}

/// `EditorCaretPainter.CARET_DIRECTION_MARK_SIZE`: the most the caret's ends round.
const CARET_DIRECTION_MARK_SIZE: f32 = 3.;
/// `CaretRectangle.MIN_WIDTH`.
const MIN_WIDTH: f32 = 2.;

/// The text under a block caret.
struct Covered {
    text: String,
    font: Font,
    /// It is the code of a character.
    is_code: bool,
}

/// A caret in a line that is drawn.
pub(super) struct DrawnCaret {
    pub shown: Position,
    pub x: Pixels,
    /// How wide a block is there, and what it covers.
    block: Option<(f32, Option<Covered>)>,
}

impl Frame {
    /// The caret at `shown`, `x` in the window.
    pub(super) fn drawn_caret(
        &self,
        shown: Position,
        x: Pixels,
        (display, shaped, styles): (&DisplayLine, &LaidOut, &[highlighting::Styled]),
    ) -> DrawnCaret {
        let block = self.block_caret.then(|| {
            let Position { line, column } = shown;
            let character = |column| self.document.char_at(line, column).filter(|character| !['\t', '\n', '\r'].contains(character));
            // `EditorCaretMutator.caretWidth`: to the next column, and no more than a space beside a hint.
            let to_next = character(column).map(|_| {
                f32::from(display.x_for_column(column + 1, shaped, &self.metrics) - display.x_past_hints(column, shaped, &self.metrics))
            });
            let beside_hint = display.gaps.iter().any(|gap| gap.column == column);
            let most = if beside_hint { self.metrics.space_width.ceil() } else { f32::INFINITY };
            let width = to_next.unwrap_or(self.metrics.space_width).min(most).max(MIN_WIDTH);
            let text = character(column).map(|_| {
                if let Some(code) = display.code_at(column) {
                    return Covered { text: code.to_owned(), font: self.font.clone(), is_code: true };
                }
                // With those drawn as one with it: accents, an emoji's skin tone.
                let after = |column| display.x_past_hints(column, shaped, &self.metrics);
                let joined = (column + 1..).take_while(|&next| character(next).is_some() && after(next + 1) == after(next));
                let text: String = std::iter::once(column).chain(joined).filter_map(character).collect();
                let offset = self.document.char_index(line, column);
                Covered { text, font: self.styled_font(styles.iter().find(|style| style.contains(offset))), is_code: false }
            });
            (width, text)
        });
        DrawnCaret { shown, x, block }
    }

    /// Paints the carets, on their way to where they belong (`EditorCaretPainter.paintCaret`). `drawn` are those in the lines in
    /// view, `origin` is where the text starts, scrolled.
    pub(super) fn paint_carets(
        &self,
        drawn: Vec<DrawnCaret>,
        origin: gpui::Point<Pixels>,
        clip: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // What is deferred runs once the frame is on its way to the screen.
        if let Some(start) = self.caret_animation.borrow_mut().frame_start.take() {
            let animation = self.caret_animation.clone();
            cx.defer(move |cx| animation.borrow_mut().frame_cost = cx.background_executor().now() - start);
        }
        if !self.caret_visible {
            return;
        }
        let settings = caret_settings(cx);
        let line_height = f32::from(self.line_height);
        let in_view: HashMap<Position, DrawnCaret> = drawn.into_iter().map(|caret| (caret.shown, caret)).collect();
        let shown: Vec<(Position, usize, Position)> = match self.block {
            Some(block) => (block.first..=block.last)
                .map(|line| crate::column::position(&self.document, line, block.lead))
                .map(|place| (place, 0, place))
                .collect(),
            None => {
                let shown = self.secondary.iter().map(|(place, _)| *place).chain([self.caret]);
                self.caret_places.iter().zip(shown).map(|(&(place, aside), shown)| (place, aside, shown)).collect()
            }
        };
        let place = |&(place, aside, shown): &(Position, usize, Position)| Placement {
            place,
            aside,
            column: shown.column,
            x: in_view.get(&shown).map(|caret| f32::from(caret.x - origin.x)),
            y: line_height * shown.line as f32,
        };
        let placements: Vec<_> = shown.iter().map(place).collect();
        let now = cx.background_executor().now();
        let (positions, opacity) = {
            let mut animation = self.caret_animation.borrow_mut();
            let CaretAnimation { motion, blink, .. } = &mut *animation;
            motion.aim(&placements, settings.smooth_caret, self.metrics.space_width, now);
            // Its last step counts as well.
            if !motion.is_settled() {
                blink.stay_awake(now);
            }
            motion.advance(settings.caret_easing, now);
            if !motion.is_settled() {
                window.request_animation_frame();
            }
            (motion.positions().collect::<Vec<_>>(), f32::from(blink.level()) / 255.)
        };
        if opacity == 0. {
            return;
        }

        let device = window.scale_factor();
        let text_metrics = self.metrics.font;
        let top_overhang = text_metrics.height - self.metrics.line_height + self.metrics.descent - text_metrics.descent;
        let full = settings.full_height && self.embedded.is_none();
        let (overhang, height) = if full { (0., line_height) } else { (top_overhang as f32, text_metrics.height as f32) };
        let caret_color = self.colors.caret.opacity(opacity);
        for ((x, y), (_, _, shown)) in positions.into_iter().zip(&shown) {
            let top = f32::from(origin.y) + y.trunc() - overhang;
            if top > f32::from(clip.bottom()) || top + height < f32::from(clip.top()) {
                continue;
            }
            let left = f32::from(origin.x) + x;
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                if let Some((width, text)) = in_view.get(shown).and_then(|caret| caret.block.as_ref()) {
                    let snapped = |x: f32| java2d::filled_edge(x * device) / device;
                    let bounds =
                        Bounds::from_corners(point(px(snapped(left)), px(top)), point(px(snapped(left + width)), px(top + height)));
                    window.paint_quad(fill(bounds, caret_color));
                    // `paintCaretText`: in black or white, as the caret isn't.
                    if let Some(Covered { text, font, is_code }) = text {
                        let lightness = if jolt_ui::color_util::is_dark(self.colors.caret) { 1. } else { 0. };
                        let color = hsla(0., 0., lightness, opacity);
                        let run = TextRun {
                            len: text.len(),
                            font: font.clone(),
                            color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let text = window.text_system().shape_line(text.clone().into(), self.font_size, &[run], None);
                        let spacing = self.metrics.letter_spacing;
                        let spaced =
                            (spacing != 0. && !is_code).then(|| letter_spacing::space_out(&text, spacing, &Spacers::default())).flatten();
                        let text = spaced.map_or(text, |spaced| spaced.drawn);
                        let baseline = (top + overhang) as i32 + self.metrics.ascent;
                        let origin = point(px(left), text_metrics.top_for_baseline(baseline));
                        text.paint(origin, text_metrics.line_height(), TextAlign::Left, None, window, cx).ok();
                        if *is_code {
                            Brackets::new(&self.metrics).paint(point(px(left), px(baseline as f32)), px(*width), color, window);
                        }
                    }
                    return;
                }
                // `paintCaretBar`: a wider bar is moved a device pixel left when not at the line start so it covers antialiased
                // pixels; in Islands its ends are rounded, quadratic curves filled with antialiasing.
                let width = self.caret_width * self.metrics.scale;
                let (x, y) = (if x > 0. && width > 1. { left - 1. / device } else { left }, top);
                let radius = if cx.theme().is_islands() { (width / 2.).min(CARET_DIRECTION_MARK_SIZE) } else { 0. };
                let path = [
                    java2d::Segment::Move(x, y + radius),
                    java2d::quad((x, y + radius), (x, y), (x + radius, y)),
                    java2d::Segment::Line(x + width - radius, y),
                    java2d::quad((x + width - radius, y), (x + width, y), (x + width, y + radius)),
                    java2d::Segment::Line(x + width, y + height - radius),
                    java2d::quad((x + width, y + height - radius), (x + width, y + height), (x + width - radius, y + height)),
                    java2d::Segment::Line(x + radius, y + height),
                    java2d::quad((x + radius, y + height), (x, y + height), (x, y + height - radius)),
                    java2d::Segment::Close,
                ];
                let paint = java2d::Paint { fill: Some(caret_color), stroke: None, normalize: java2d::StrokeControl::Pure };
                let bounds = Bounds::new(point(px(x.floor() - 1.), px(y.floor() - 1.)), size(px(width.ceil() + 2.), px(height + 2.)));
                java2d::paint_path(&path, paint, bounds, window, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> Placement {
        let place = Position { line, column };
        Placement { place, aside: 0, column, x: Some(column as f32 * 10.), y: line as f32 * 20. }
    }

    /// A caret that has been there for a while at `now`.
    fn resting(placement: Placement, now: Instant) -> Motion {
        let before = now.checked_sub(Duration::from_millis(50)).unwrap();
        let mut motion = Motion::new(before);
        motion.aim(&[placement], true, 10., before);
        motion.advance(CaretEasing::Snappy, now);
        assert!(motion.is_settled());
        motion
    }

    fn drawn(motion: &Motion) -> Vec<(i32, i32)> {
        motion.positions().map(|(x, y)| (x.round() as i32, y.round() as i32)).collect()
    }

    fn after(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn eases_to_a_place() {
        let start = Instant::now();
        let mut motion = resting(at(0, 0), start);
        assert_eq!(drawn(&motion), [(0, 0)]);
        motion.aim(&[at(0, 10)], true, 10., start);
        assert_eq!(drawn(&motion), [(0, 0)]);
        // The curves at half the time.
        motion.advance(CaretEasing::Snappy, after(start, 60));
        assert_eq!(drawn(&motion), [(99, 0)]);
        assert!(!motion.is_settled());
        motion.advance(CaretEasing::Snappy, after(start, 120));
        assert!(motion.is_settled() && drawn(&motion) == [(100, 0)]);
        motion.aim(&[at(1, 10)], true, 10., after(start, 200));
        motion.advance(CaretEasing::Gliding, after(start, 260));
        assert_eq!(drawn(&motion), [(100, 16)]);
        motion.aim(&[at(0, 10)], false, 10., after(start, 260));
        assert!(motion.is_settled() && drawn(&motion) == [(100, 0)]);
    }

    #[test]
    fn bends_to_a_new_place_on_the_way() {
        let start = Instant::now();
        let mut motion = resting(at(0, 0), start);
        motion.aim(&[at(0, 10)], true, 10., start);
        motion.advance(CaretEasing::Gliding, after(start, 40));
        let (x, _) = drawn(&motion)[0];
        motion.aim(&[at(0, 20)], true, 10., after(start, 40));
        // It goes on from there, never past its place.
        let mut last = x;
        for millis in (44..400).step_by(4) {
            motion.advance(CaretEasing::Gliding, after(start, millis));
            let (x, _) = drawn(&motion)[0];
            assert!((last..=200).contains(&x), "{last} {x}");
            last = x;
        }
        assert!(motion.is_settled() && last == 200);
        // The display's frames don't change the way.
        let way = |step: usize| {
            let mut motion = resting(at(0, 0), start);
            motion.aim(&[at(0, 10)], true, 10., start);
            motion.advance(CaretEasing::Snappy, after(start, 8));
            motion.aim(&[at(3, 2)], true, 10., after(start, 8));
            (8..=56).step_by(step).for_each(|millis| motion.advance(CaretEasing::Snappy, after(start, millis)));
            drawn(&motion)
        };
        assert_eq!(way(4), way(16));
    }

    #[test]
    fn carets_that_come_and_go() {
        let start = Instant::now();
        let mut motion = resting(at(0, 5), start);
        // A caret added is at its place; the one there stays.
        motion.aim(&[at(0, 5), at(1, 5)], true, 10., start);
        assert_eq!(drawn(&motion), [(50, 0), (50, 20)]);
        assert!(!motion.is_settled());
        motion.advance(CaretEasing::Snappy, after(start, 12));
        assert!(motion.is_settled());
        // Both move at once.
        motion.aim(&[at(0, 6), at(1, 6)], true, 10., after(start, 20));
        assert_eq!(drawn(&motion), [(50, 0), (50, 20)]);
        motion.advance(CaretEasing::Snappy, after(start, 200));
        assert_eq!(drawn(&motion), [(60, 0), (60, 20)]);
        // One left, moved: it is the main one.
        motion.aim(&[at(1, 9)], true, 10., after(start, 200));
        assert_eq!(drawn(&motion), [(60, 20)]);
    }

    #[test]
    fn changed_layout_moves_nothing() {
        let start = Instant::now();
        let mut motion = resting(at(2, 5), start);
        let shifted = Placement { y: 77., ..at(2, 5) };
        motion.aim(&[shifted], true, 10., start);
        assert!(motion.is_settled() && drawn(&motion) == [(50, 77)]);
        // Out of the view its column stays.
        motion.aim(&[Placement { x: None, ..shifted }], true, 10., start);
        assert_eq!(drawn(&motion), [(50, 77)]);
    }

    #[test]
    fn blinks() {
        let start = Instant::now();
        let mut settings = EditorSettings { smooth_blink: false, ..Default::default() };
        let mut blink = Blink::new(start);
        let step = |blink: &mut Blink, settings: &EditorSettings, millis| {
            let next = blink.advance(settings, after(start, millis)).map(|next| next.as_millis());
            (blink.opacity, next)
        };
        assert_eq!(step(&mut blink, &settings, 0), (1., Some(500)));
        assert_eq!(step(&mut blink, &settings, 500), (0., Some(500)));
        assert_eq!(step(&mut blink, &settings, 700), (0., Some(300)));
        assert_eq!(step(&mut blink, &settings, 1000), (1., Some(500)));
        // Fades take 300 ms, and as long until the next one.
        settings.smooth_blink = true;
        blink.wake(start);
        assert_eq!(step(&mut blink, &settings, 0), (1., Some(500)));
        assert_eq!(step(&mut blink, &settings, 500), (1., Some(16)));
        assert_eq!(step(&mut blink, &settings, 650), (0.5, Some(16)));
        assert_eq!(step(&mut blink, &settings, 800), (0., Some(300)));
        assert_eq!(step(&mut blink, &settings, 1100), (0., Some(16)));
        assert_eq!(step(&mut blink, &settings, 1250), (0.96875, Some(16)));
        settings.blink_caret = false;
        assert_eq!(step(&mut blink, &settings, 1300), (1., None));
    }

    /// The places and opacities that IntelliJ's own `CaretAnimationState` gives for these moves, in steps of 4 ms.
    #[test]
    fn as_in_intellij() {
        /// When, whether at once, and where to: a line, a column, and their pixel.
        type Move<'a> = (u64, bool, &'a [(usize, usize, f32, f32)]);
        type Case<'a> = (CaretEasing, bool, &'a [Move<'a>], &'a [(u64, &'a [(f32, f32)])], &'a [(u64, f32)]);
        let cases: &[Case] = &[
            (
                CaretEasing::Snappy,
                true,
                &[(0, true, &[(0, 0, 0., 0.)]), (16, false, &[(0, 10, 100., 0.)])],
                &[
                    (8, &[(0., 0.)]),
                    (20, &[(68.81, 0.)]),
                    (32, &[(88.298, 0.)]),
                    (44, &[(94.322, 0.)]),
                    (56, &[(97.117, 0.)]),
                    (68, &[(98.56, 0.)]),
                    (80, &[(99.324, 0.)]),
                    (92, &[(99.718, 0.)]),
                    (104, &[(100., 0.)]),
                    (116, &[(100., 0.)]),
                    (128, &[(100., 0.)]),
                    (140, &[(100., 0.)]),
                ],
                &[],
            ),
            (
                CaretEasing::Gliding,
                true,
                &[(0, true, &[(0, 0, 0., 0.)]), (16, false, &[(3, 10, 100., 60.)])],
                &[
                    (8, &[(0., 0.)]),
                    (20, &[(2.259, 1.356)]),
                    (32, &[(16.984, 10.19)]),
                    (44, &[(37.007, 22.204)]),
                    (56, &[(56.543, 33.926)]),
                    (68, &[(72.518, 43.511)]),
                    (80, &[(83.921, 50.353)]),
                    (92, &[(91.159, 54.696)]),
                    (104, &[(95.406, 57.244)]),
                    (116, &[(97.955, 58.773)]),
                    (128, &[(99.573, 59.744)]),
                    (140, &[(100., 60.)]),
                ],
                &[],
            ),
            (
                CaretEasing::Snappy,
                true,
                &[
                    (0, true, &[(0, 0, 0., 0.)]),
                    (16, false, &[(0, 10, 100., 0.)]),
                    (36, false, &[(0, 20, 200., 0.)]),
                    (60, false, &[(1, 20, 200., 20.)]),
                    (100, false, &[(0, 0, 0., 0.)]),
                ],
                &[
                    (8, &[(0., 0.)]),
                    (36, &[(90.907, 0.)]),
                    (64, &[(200., 11.864)]),
                    (92, &[(200., 20.)]),
                    (120, &[(18.186, 1.819)]),
                    (148, &[(3.646, 0.365)]),
                    (176, &[(0.563, 0.056)]),
                    (204, &[(0., 0.)]),
                    (232, &[(0., 0.)]),
                    (260, &[(0., 0.)]),
                    (288, &[(0., 0.)]),
                    (316, &[(0., 0.)]),
                    (344, &[(0., 0.)]),
                    (372, &[(0., 0.)]),
                    (400, &[(0., 0.)]),
                ],
                &[],
            ),
            (
                CaretEasing::Gliding,
                true,
                &[
                    (0, true, &[(0, 0, 0., 0.)]),
                    (16, false, &[(0, 10, 100., 0.)]),
                    (36, false, &[(0, 20, 200., 0.)]),
                    (60, false, &[(1, 20, 200., 20.)]),
                ],
                &[
                    (8, &[(0., 0.)]),
                    (36, &[(23.418, 0.)]),
                    (64, &[(163.148, 4.215)]),
                    (92, &[(193.911, 16.989)]),
                    (120, &[(198.964, 19.426)]),
                    (148, &[(199.819, 19.89)]),
                    (176, &[(200., 20.)]),
                    (204, &[(200., 20.)]),
                    (232, &[(200., 20.)]),
                    (260, &[(200., 20.)]),
                    (288, &[(200., 20.)]),
                    (316, &[(200., 20.)]),
                    (344, &[(200., 20.)]),
                    (372, &[(200., 20.)]),
                    (400, &[(200., 20.)]),
                ],
                &[],
            ),
            (
                CaretEasing::Snappy,
                true,
                &[
                    (0, true, &[(0, 4, 40., 0.)]),
                    (16, false, &[(0, 4, 60., 0.)]),
                    (24, false, &[(0, 8, 100., 0.)]),
                    (40, false, &[(0, 8, 130., 0.)]),
                ],
                &[
                    (8, &[(40., 0.)]),
                    (20, &[(60., 0.)]),
                    (32, &[(91.595, 0.)]),
                    (44, &[(130., 0.)]),
                    (56, &[(130., 0.)]),
                    (68, &[(130., 0.)]),
                    (80, &[(130., 0.)]),
                    (92, &[(130., 0.)]),
                    (104, &[(130., 0.)]),
                    (116, &[(130., 0.)]),
                    (128, &[(130., 0.)]),
                    (140, &[(130., 0.)]),
                    (152, &[(130., 0.)]),
                    (164, &[(130., 0.)]),
                    (176, &[(130., 0.)]),
                    (188, &[(130., 0.)]),
                    (200, &[(130., 0.)]),
                ],
                &[],
            ),
            (
                CaretEasing::Snappy,
                true,
                &[
                    (0, true, &[(0, 0, 0., 0.)]),
                    (16, false, &[(0, 0, 0., 0.), (1, 0, 0., 20.)]),
                    (32, false, &[(0, 5, 50., 0.), (1, 5, 50., 20.)]),
                    (200, false, &[(0, 5, 50., 0.)]),
                ],
                &[
                    (8, &[(0., 0.)]),
                    (20, &[(0., 0.), (0., 20.)]),
                    (32, &[(0., 0.), (0., 20.)]),
                    (44, &[(42.307, 0.), (42.307, 20.)]),
                    (56, &[(46.421, 0.), (46.421, 20.)]),
                    (68, &[(48.194, 0.), (48.194, 20.)]),
                    (80, &[(49.088, 0.), (49.088, 20.)]),
                    (92, &[(49.561, 0.), (49.561, 20.)]),
                    (104, &[(49.808, 0.), (49.808, 20.)]),
                    (116, &[(50., 0.), (50., 20.)]),
                    (128, &[(50., 0.), (50., 20.)]),
                    (140, &[(50., 0.), (50., 20.)]),
                    (152, &[(50., 0.), (50., 20.)]),
                    (164, &[(50., 0.), (50., 20.)]),
                    (176, &[(50., 0.), (50., 20.)]),
                    (188, &[(50., 0.), (50., 20.)]),
                    (200, &[(50., 0.)]),
                ],
                &[],
            ),
            (
                CaretEasing::Snappy,
                true,
                &[(0, true, &[(0, 0, 0., 0.)]), (16, false, &[(0, 10, 100., 0.)])],
                &[],
                &[
                    (0, 1.),
                    (76, 1.),
                    (152, 1.),
                    (228, 1.),
                    (304, 1.),
                    (380, 1.),
                    (456, 1.),
                    (532, 1.),
                    (608, 1.),
                    (684, 0.924),
                    (760, 0.442),
                    (836, 0.047),
                    (904, 0.),
                    (912, 0.),
                    (988, 0.),
                    (1064, 0.),
                    (1140, 0.),
                    (1216, 0.185),
                    (1292, 0.824),
                    (1368, 0.981),
                    (1444, 1.),
                    (1496, 1.),
                    (1520, 1.),
                    (1596, 1.),
                    (1672, 1.),
                    (1748, 1.),
                    (1824, 0.999),
                    (1900, 0.869),
                    (1976, 0.311),
                    (2052, 0.021),
                    (2104, 0.),
                    (2128, 0.),
                    (2204, 0.),
                    (2280, 0.),
                    (2356, 0.),
                ],
            ),
            (
                CaretEasing::Snappy,
                false,
                &[(0, true, &[(0, 0, 0., 0.)]), (16, false, &[(0, 10, 100., 0.)])],
                &[],
                &[
                    (0, 1.),
                    (76, 1.),
                    (152, 1.),
                    (228, 1.),
                    (304, 1.),
                    (380, 1.),
                    (456, 1.),
                    (532, 1.),
                    (604, 0.),
                    (608, 0.),
                    (684, 0.),
                    (760, 0.),
                    (836, 0.),
                    (912, 0.),
                    (988, 0.),
                    (1064, 0.),
                    (1104, 1.),
                    (1140, 1.),
                    (1216, 1.),
                    (1292, 1.),
                    (1368, 1.),
                    (1444, 1.),
                    (1520, 1.),
                    (1596, 1.),
                    (1604, 0.),
                    (1672, 0.),
                    (1748, 0.),
                    (1824, 0.),
                    (1900, 0.),
                    (1976, 0.),
                    (2052, 0.),
                    (2104, 1.),
                    (2128, 1.),
                    (2204, 1.),
                    (2280, 1.),
                    (2356, 1.),
                ],
            ),
        ];
        for (number, (easing, smooth_blink, moves, places, opacities)) in cases.iter().enumerate() {
            let start = Instant::now();
            let settings = EditorSettings { smooth_blink: *smooth_blink, ..EditorSettings::default() };
            let (mut motion, mut blink) = (Motion::new(start), Blink::new(start));
            let until = places.iter().map(|place| place.0).chain(opacities.iter().map(|opacity| opacity.0)).max().unwrap();
            for at in (0..=until).step_by(4) {
                let now = start + Duration::from_millis(at);
                blink.advance(&settings, now);
                if !motion.is_settled() {
                    blink.stay_awake(now);
                }
                motion.advance(*easing, now);
                for (_, at_once, carets) in moves.iter().filter(|step| step.0 == at) {
                    let placement = |&(line, column, x, y): &(usize, usize, f32, f32)| Placement {
                        place: Position { line, column },
                        aside: 0,
                        column,
                        x: Some(x),
                        y,
                    };
                    blink.wake(now);
                    motion.aim(&carets.iter().map(placement).collect::<Vec<_>>(), !at_once, 10., now);
                }
                if let Some((_, expected)) = places.iter().find(|place| place.0 == at) {
                    let found: Vec<_> = motion.positions().collect();
                    let near = |(a, b): (&(f32, f32), &(f32, f32))| (a.0 - b.0).abs() < 0.002 && (a.1 - b.1).abs() < 0.002;
                    let same = found.len() == expected.len() && found.iter().zip(*expected).all(near);
                    assert!(same, "case {number} at {at}: {found:?}, not {expected:?}");
                }
                if let Some((_, expected)) = opacities.iter().find(|opacity| opacity.0 == at) {
                    assert!((blink.opacity - expected).abs() < 0.002, "case {number} at {at}: {}, not {expected}", blink.opacity);
                }
            }
        }
    }

    #[gpui::test]
    fn the_carets_of_an_editor(cx: &mut gpui::TestAppContext) {
        use gpui::Focusable as _;
        let millis = Duration::from_millis;
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = std::sync::Arc::new(crate::document::Document::from_text("one two three\nfour five\n"));
        let (editor, mut cx) = cx.add_window_view(|window, cx| crate::Editor::new(document, window, cx));
        let cx = &mut cx;
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&editor.focus_handle(cx), cx);
        });
        cx.run_until_parked_with_frame();
        // The columns and lines the carets are drawn at, and the opacity.
        let drawn = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            editor.update(cx, |editor, cx| {
                let metrics = editor.metrics(cx);
                let animation = editor.caret_animation.borrow();
                let rounded = |value: f32| (value * 100.).round() / 100.;
                let place = |(x, y): (f32, f32)| (rounded(x / metrics.space_width), rounded(y / metrics.line_height as f32));
                (animation.motion.positions().map(place).collect::<Vec<_>>(), animation.blink.opacity)
            })
        };
        let perform = |ids: &[&str], cx: &mut gpui::VisualTestContext| {
            let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
            editor.update_in(cx, |editor, window, cx| editor.perform_all(&ids, window, cx));
            // The carets set off with the frame that shows the change.
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        assert_eq!(drawn(cx), (vec![(0., 0.)], 1.));
        cx.advance_clock(millis(100));
        drawn(cx);

        perform(&["EditorLineEnd"], cx);
        assert_eq!(drawn(cx), (vec![(0., 0.)], 1.));
        cx.advance_clock(millis(40));
        let (on_its_way, opacity) = drawn(cx);
        assert!(on_its_way[0].0 > 11. && on_its_way[0].0 < 13. && opacity == 1., "{on_its_way:?}");
        cx.advance_clock(millis(100));
        assert_eq!(drawn(cx).0, [(13., 0.)]);

        // It shows for a while after its move, then fades out.
        cx.advance_clock(millis(440));
        assert_eq!(drawn(cx).1, 1.);
        cx.advance_clock(millis(250));
        let opacity = drawn(cx).1;
        assert!(opacity > 0. && opacity < 1., "{opacity}");
        cx.advance_clock(millis(200));
        assert_eq!(drawn(cx).1, 0.);

        // Typing shows it at once, and it glides on.
        editor.update_in(cx, |editor, window, cx| editor.type_text("!", window, cx));
        assert_eq!(drawn(cx), (vec![(13., 0.)], 1.));
        cx.advance_clock(millis(200));
        assert_eq!(drawn(cx).0, [(14., 0.)]);

        // One below appears at its place, the other stays; both move together.
        perform(&["EditorLineStart"], cx);
        cx.advance_clock(millis(200));
        drawn(cx);
        perform(&["EditorCloneCaretBelow"], cx);
        let mut places = drawn(cx).0;
        places.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(places, [(0., 0.), (0., 1.)]);
        cx.advance_clock(millis(200));
        drawn(cx);
        perform(&["EditorNextWord"], cx);
        cx.advance_clock(millis(20));
        assert!(drawn(cx).0.iter().all(|(column, _)| *column > 0.5));
        cx.advance_clock(millis(200));
        drawn(cx);

        // At once without the option.
        cx.update(|_, cx| cx.set_global(EditorSettings { smooth_caret: false, smooth_blink: false, ..Default::default() }));
        perform(&["EditorEscape", "EditorTextStart"], cx);
        assert_eq!(drawn(cx), (vec![(0., 0.)], 1.));
        cx.advance_clock(millis(510));
        assert_eq!(drawn(cx).1, 0.);
    }
}
