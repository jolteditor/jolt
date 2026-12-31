// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/hyperlinks/FrontendTerminalHyperlinksProcessing.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/hyperlinks/FrontendInvisibleHyperlinksProcessing.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/view/hyperlinks/FrontendOsc8HyperlinksProcessing.kt
// - platform/platform-impl/src/com/intellij/execution/impl/EditorTextDecorationApplier.kt
// - platform/platform-impl/src/com/intellij/execution/impl/EditorHyperlinkInteraction.kt
// - platform/platform-impl/src/com/intellij/execution/impl/InvisibleHyperlinkHintManager.kt

//! Links in a terminal: URLs in the text, which are colored, and the hyperlinks of programs (OSC 8) and paths of files, which are
//! underlined under the mouse. The terminal's process looks for files in the line under the mouse.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Hsla, IntoElement as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement as _,
    Pixels, SharedString, Styled as _, Task, div, point, px, size,
};
use jolt_editor::FileAddress;
use jolt_protocol::{TerminalFileLink, TerminalInput};
use jolt_terminal::Line;
use jolt_ui::ActiveTheme as _;
use jolt_ui::balloon::Position;
use jolt_ui::editor_hint::{EditorHint, HintLink, HintLinkColors};
use jolt_ui::text_effect::Effect;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::view::{TerminalEvent, TerminalView};

/// `HOVER_CACHED_LINES`
const CACHED_LINES: usize = 50;
/// `editor.invisible.hyperlink.popup.delay.ms`, after which a click isn't the first of a double click.
const HINT_DELAY: Duration = Duration::from_millis(180);
/// `editor.drag.sensitivity`
const DRAG_SENSITIVITY: f32 = 5.;
const MOUSE_SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘Click" } else { "Ctrl+Click" };

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    Url(String),
    /// With a line and a column, counted from 1.
    File {
        path: MachinePathBuf,
        is_folder: bool,
        position: Option<(u32, u32)>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// In the text. It always looks like a link.
    Url,
    /// Of a program.
    Program,
    File,
}

#[derive(Clone, Debug, PartialEq)]
struct Link {
    line: u64,
    range: Range<usize>,
    kind: Kind,
    target: Target,
}

type Urls = Rc<[(Range<usize>, Target)]>;

struct Files {
    number: u64,
    line: Arc<Line>,
    links: Vec<TerminalFileLink>,
    /// The terminal hasn't changed since. Files can come and go with any output.
    is_current: bool,
}

struct Press {
    at: gpui::Point<Pixels>,
    time: Instant,
    had_selection: bool,
}

#[derive(Default)]
pub(super) struct Links {
    /// Those of the painted lines.
    urls: HashMap<u64, (Arc<Line>, Urls)>,
    files: Vec<Files>,
    /// The line that the terminal looks for files in. There is one at a time.
    asked: Option<(u64, Arc<Line>)>,
    /// Where the mouse is, if it is over the terminal.
    mouse: Option<gpui::Point<Pixels>>,
    /// Cmd on macOS, otherwise Ctrl.
    holds_modifier: bool,
    hovered: Option<Link>,
    /// The URL that was opened last.
    followed: Option<(u64, Range<usize>)>,
    press: Option<Press>,
    /// How to open the clicked link, at the clicked character.
    hint: Option<(EditorHint, (f32, f32))>,
    /// Shows the hint.
    waits: Option<Task<()>>,
}

/// The look of a link: the color of its text, and its underline.
#[derive(Clone, Copy, Default)]
pub(super) struct Look {
    pub color: Option<Hsla>,
    pub effect: Option<(Effect, Hsla)>,
}

pub(super) struct Looks {
    url: Look,
    followed: Look,
    hovered: Look,
}

impl Looks {
    /// `foreground` is that of the terminal.
    pub fn new(foreground: Hsla, cx: &App) -> Self {
        let of = |key: &str| {
            let Some(attributes) = cx.theme().scheme_attributes(key) else { return Look::default() };
            let effect = Effect::of(attributes.effect_type).zip(attributes.effect_color.map(jolt_ui::hsla));
            Look { color: attributes.foreground.map(jolt_ui::hsla), effect }
        };
        // `EditorHyperlinkInteraction.getDefaultHoveredLinkAttrs`
        let opacity = if cx.theme().is_dark() { 0.5 } else { 0.4 };
        let line = foreground.opacity(opacity);
        let hovered = Look { color: None, effect: Some((Effect::LineUnderscore, line)) };
        Self { url: of("HYPERLINK_ATTRIBUTES"), followed: of("FOLLOWED_HYPERLINK_ATTRIBUTES"), hovered }
    }
}

fn overlap(one: &Range<usize>, other: &Range<usize>) -> bool {
    one.start < other.end && other.start < one.end
}

/// The target of a hyperlink's address, if Jolt can open it (`UrlFilterOsc8UriResolver`).
fn target_of(address: &str, root: &MachinePath) -> Option<Target> {
    if let Some(FileAddress { path, position }) = FileAddress::of(address) {
        let path = root.on_same_machine(&path);
        // A page opens in the browser, which only shows those of this computer.
        let is_page = address.ends_with(".html") && path.as_local().is_some();
        return Some(if is_page { Target::Url(address.into()) } else { Target::File { path, is_folder: false, position } });
    }
    let is_url = ["http://", "https://", "mailto:", "ftp://", "ftps://", "news://"].iter().any(|start| address.starts_with(start));
    is_url.then(|| Target::Url(address.into()))
}

impl Links {
    /// The URLs in the text. Hyperlinks of programs take precedence.
    fn urls_of(&mut self, number: u64, line: &Arc<Line>, root: &MachinePath) -> Urls {
        if let Some((_, urls)) = self.urls.get(&number).filter(|(known, _)| Arc::ptr_eq(known, line)) {
            return urls.clone();
        }
        let text = &line.text;
        let can_have = ["://", "www.", "mailto:"].iter().any(|part| text.contains(part));
        let urls = if can_have { jolt_editor::links_in(text) } else { Vec::new() };
        let urls = urls.into_iter().map(|(range, url)| (range, Target::Url(url)));
        let files = jolt_editor::file_addresses_in(text).into_iter();
        let files = files.filter_map(|(range, _)| Some((range.clone(), target_of(&text[range], root)?)));
        let is_free = |(range, _): &(Range<usize>, Target)| !line.links.iter().any(|(other, _)| overlap(other, range));
        let urls: Urls = urls.chain(files).filter(is_free).collect();
        self.urls.insert(number, (line.clone(), urls.clone()));
        urls
    }

    /// The parts of a line that look like links.
    pub fn looks(&mut self, number: u64, line: &Arc<Line>, root: &MachinePath, looks: &Looks) -> Vec<(Range<usize>, Look)> {
        let urls = self.urls_of(number, line, root);
        let is_followed = |range: &Range<usize>| self.followed.as_ref().is_some_and(|(line, last)| (*line, last) == (number, range));
        let urls = urls.iter().map(|(range, _)| (range.clone(), if is_followed(range) { looks.followed } else { looks.url }));
        let hovered =
            self.hovered.as_ref().filter(|link| link.line == number && link.kind != Kind::Url && link.range.end <= line.text.len());
        let hovered = hovered.map(|link| (link.range.clone(), if self.holds_modifier { looks.url } else { looks.hovered }));
        urls.chain(hovered).collect()
    }

    /// After painting the lines.
    pub fn keep(&mut self, lines: Range<u64>) {
        self.urls.retain(|number, _| lines.contains(number));
    }

    pub fn shows_hand(&self) -> bool {
        self.hovered.as_ref().is_some_and(|link| link.kind == Kind::Url || self.holds_modifier)
    }

    /// After an update of the terminal.
    pub fn changed(&mut self) {
        self.files.iter_mut().for_each(|files| files.is_current = false);
    }

    /// After a new connection, over which no answer comes to an earlier request.
    pub fn reconnected(&mut self) {
        self.asked = None;
    }

    pub fn describe(&self) -> serde_json::Value {
        let link = self.hovered.as_ref().map(|link| format!("{:?} {}:{:?} {:?}", link.kind, link.line, link.range, link.target));
        serde_json::json!({ "hovered": link, "hint": self.hint.is_some(), "hand": self.shows_hand() })
    }
}

impl TerminalView {
    fn link_at(&mut self, at: gpui::Point<Pixels>) -> Option<Link> {
        let (number, offset) = self.offset_under(at)?;
        let line = self.shown.line(number)?.clone();
        let link = |range: &Range<usize>, kind, target| Link { line: number, range: range.clone(), kind, target };
        if let Some((range, address)) = line.links.iter().find(|(range, _)| range.contains(&offset)) {
            return Some(link(range, Kind::Program, target_of(address, &self.root)?));
        }
        let urls = self.links.urls_of(number, &line, &self.root);
        if let Some((range, target)) = urls.iter().find(|(range, _)| range.contains(&offset)) {
            return Some(link(range, Kind::Url, target.clone()));
        }
        let files = self.links.files.iter().find(|files| files.number == number && Arc::ptr_eq(&files.line, &line))?;
        let found = files.links.iter().find(|link| link.range.contains(&offset))?;
        if line.links.iter().any(|(other, _)| overlap(other, &found.range)) {
            return None;
        }
        let path = MachinePathBuf::on(&self.root.machine(), &found.path);
        Some(link(&found.range, Kind::File, Target::File { path, is_folder: found.is_folder, position: found.position }))
    }

    /// Follows the mouse. `at` is `None` if it isn't over the terminal.
    pub(super) fn move_over_links(&mut self, at: Option<gpui::Point<Pixels>>, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.links.mouse = at;
        self.hold_modifiers(modifiers, cx);
        self.update_hovered_link(cx);
    }

    pub(super) fn hold_modifiers(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        let holds = modifiers.secondary(cx);
        if std::mem::replace(&mut self.links.holds_modifier, holds) != holds && self.links.hovered.is_some() {
            cx.notify();
        }
    }

    pub(super) fn update_hovered_link(&mut self, cx: &mut Context<Self>) {
        let at = self.links.mouse;
        if let Some((number, _)) = at.and_then(|at| self.offset_under(at)) {
            self.look_for_files(number);
        }
        let link = at.and_then(|at| self.link_at(at));
        if self.links.hovered != link {
            self.links.hovered = link;
            cx.notify();
        }
    }

    fn look_for_files(&mut self, number: u64) {
        let Some(line) = self.shown.line(number).filter(|_| self.links.asked.is_none()).cloned() else { return };
        let is_known = |files: &Files| files.is_current && files.number == number && Arc::ptr_eq(&files.line, &line);
        if !self.links.files.iter().any(is_known) {
            let text = line.text.clone();
            self.links.asked = Some((number, line));
            self.say(TerminalInput::FindFiles { line: number, text });
        }
    }

    pub(super) fn take_files(&mut self, number: u64, mut links: Vec<TerminalFileLink>, cx: &mut Context<Self>) {
        let Some((number, line)) = self.links.asked.take_if(|(asked, _)| *asked == number) else { return };
        links.retain(|link| line.text.get(link.range.clone()).is_some());
        let files = &mut self.links.files;
        files.retain(|files| files.number != number);
        if files.len() >= CACHED_LINES {
            files.remove(0);
        }
        files.push(Files { number, line, links, is_current: true });
        // The mouse can be over another line.
        self.update_hovered_link(cx);
    }

    /// Whether the press is only for a link: with the modifier, a click opens any link, and the program doesn't get it.
    pub(super) fn press_link(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        self.hide_link_hint(cx);
        if event.button != MouseButton::Left {
            return false;
        }
        let had_selection = self.selection.is_some();
        self.links.press = Some(Press { at: event.position, time: cx.background_executor().now(), had_selection });
        self.move_over_links(Some(event.position), event.modifiers, cx);
        event.modifiers.secondary(cx) && self.links.hovered.is_some()
    }

    /// Opens the link at a click. One that doesn't look like a link needs the modifier, and otherwise a hint shows how to open it.
    pub(super) fn release_link(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(press) = self.links.press.take() else { return };
        let moved = event.position - press.at;
        if f32::from(moved.x.abs().max(moved.y.abs())) >= DRAG_SENSITIVITY {
            return;
        }
        let Some(link) = self.link_at(event.position) else { return };
        if link.kind == Kind::Url || event.modifiers.secondary(cx) {
            return self.open_link(&link, cx);
        }
        if event.click_count == 1 && !press.had_selection {
            let delay = HINT_DELAY.saturating_sub(cx.background_executor().now() - press.time);
            let at = event.position;
            self.links.waits = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |this, cx| this.show_link_hint(link, at, cx)).ok();
            }));
        }
    }

    fn open_link(&mut self, link: &Link, cx: &mut Context<Self>) {
        if link.kind == Kind::Url {
            self.links.followed = Some((link.line, link.range.clone()));
        }
        match &link.target {
            Target::Url(url) => cx.open_url(url),
            target => cx.emit(TerminalEvent::Open(target.clone())),
        }
        cx.notify();
    }

    fn show_link_hint(&mut self, link: Link, at: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        // The output can have changed.
        let Some(cell) = self.cell_bounds(at).filter(|_| self.link_at(at).as_ref() == Some(&link)) else { return };
        let this = cx.weak_entity();
        let open = move |_: &mut gpui::Window, cx: &mut App| {
            this.update(cx, |this, cx| this.open_link(&link, cx)).ok();
        };
        // `editor.invisible.link.popup.open`
        let suffix = format!("\u{a0}{MOUSE_SHORTCUT}").into();
        let link = HintLink { text: "Open".into(), suffix, run: Rc::new(open), colors: HintLinkColors::Shortcut };
        let hint = EditorHint::new("", Position::Above).link(link).stays_over(self.hovered_bounds().unwrap_or(cell));
        // `EditorImpl.logicalPositionToXY` gives whole pixels.
        self.links.hint = Some((hint, (f32::from(cell.left()).floor(), f32::from(cell.top()).floor())));
        cx.notify();
    }

    /// After a key, a press or a scroll.
    pub(super) fn hide_link_hint(&mut self, cx: &mut Context<Self>) {
        self.links.waits = None;
        if self.links.hint.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn link_hint(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (hint, at) = self.links.hint.clone()?;
        let (this, line_height) = (cx.weak_entity(), self.line_height());
        let hide = move |_: &mut gpui::Window, cx: &mut App| {
            this.update(cx, |this, cx| this.hide_link_hint(cx)).ok();
        };
        let render = move |_, window: &mut gpui::Window, cx: &mut App| hint.render(at, line_height, hide.clone(), window, cx);
        Some(jolt_ui::size_aware::with_allocation(render).into_any_element())
    }

    /// The part of the hovered link in the row under the mouse.
    fn hovered_bounds(&self) -> Option<Bounds<Pixels>> {
        let (link, at) = (self.links.hovered.as_ref()?, self.links.mouse?);
        self.bounds_in_row(at, &link.range)
    }

    /// The address of a program's link as its tooltip, as its text can be anything. Relative to `origin`, that of the view.
    pub(super) fn link_tooltip(&self, origin: gpui::Point<Pixels>) -> Option<AnyElement> {
        let link = self.links.hovered.as_ref().filter(|link| link.kind == Kind::Program)?;
        let (_, address) = self.shown.line(link.line)?.links.iter().find(|(range, _)| *range == link.range)?;
        let bounds = self.hovered_bounds()?;
        let at = bounds.origin - origin;
        let area = div().w(bounds.size.width).h(bounds.size.height);
        let id = SharedString::from(format!("link {}:{:?}", link.line, link.range));
        let tipped = jolt_ui::help_tooltip::tipped(id, address.clone(), area);
        Some(div().absolute().left(at.x).top(at.y).child(tipped).into_any_element())
    }

    /// The URL under a position, for the context menu.
    pub(crate) fn url_at(&mut self, at: gpui::Point<Pixels>) -> Option<String> {
        match self.link_at(at)?.target {
            Target::Url(url) => Some(url),
            Target::File { .. } => None,
        }
    }

    /// The cell under a position.
    fn cell_bounds(&self, at: gpui::Point<Pixels>) -> Option<Bounds<Pixels>> {
        let (_, offset) = self.offset_under(at)?;
        self.bounds_in_row(at, &(offset..offset + 1))
    }

    /// The part of a range that is in the row under a position.
    fn bounds_in_row(&self, at: gpui::Point<Pixels>, range: &Range<usize>) -> Option<Bounds<Pixels>> {
        let (columns, top) = self.columns_in_row(at, range)?;
        let (left, right) = (columns.start as f32 * self.cell_width(), columns.end as f32 * self.cell_width());
        let origin = point(self.text_left() + px(left), top);
        Some(Bounds::new(origin, size(px(right - left), px(self.line_height()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(address: &str) -> Option<Target> {
        Some(Target::Url(address.into()))
    }

    #[test]
    fn addresses_have_targets() {
        let root = MachinePath::new("/project");
        let file = |path: &str, position| Some(Target::File { path: MachinePathBuf::from(path), is_folder: false, position });
        assert_eq!(target_of("https://a.b/c", root), url("https://a.b/c"));
        assert_eq!(target_of("mailto:a@b.c", root), url("mailto:a@b.c"));
        assert_eq!(target_of("file://host/a%20b.rs:3", root), file("/a b.rs", Some((3, 1))));
        assert_eq!(target_of("file:///a/index.html", root), url("file:///a/index.html"));
        assert_eq!(target_of("ssh://host/a", root), None);
        assert_eq!(target_of("javascript:alert(1)", root), None);
    }

    #[test]
    fn hyperlinks_of_programs_take_precedence() {
        let text = "https://a.b and https://c.d";
        let line = Arc::new(Line { text: text.into(), links: vec![(0..5, "https://e.f".into())], ..Line::default() });
        let root = MachinePath::new("/project");
        let mut links = Links::default();
        let urls = links.urls_of(3, &line, root);
        assert_eq!(urls.iter().map(|(range, _)| &text[range.clone()]).collect::<Vec<_>>(), ["https://c.d"]);

        let look = |red: f32| Look { color: Some(gpui::hsla(red, 1., 0.5, 1.)), effect: None };
        let looks = Looks { url: look(0.1), followed: look(0.2), hovered: look(0.3) };
        let colors = |links: &mut Links| {
            let found = links.looks(3, &line, root, &looks).into_iter();
            found.map(|(range, look)| (range.start, look.color.map(|color| color.h))).collect::<Vec<_>>()
        };
        assert_eq!(colors(&mut links), [(16, Some(0.1))]);
        links.hovered = Some(Link { line: 3, range: 0..5, kind: Kind::Program, target: Target::Url("https://e.f".into()) });
        links.followed = Some((3, 16..27));
        assert_eq!(colors(&mut links), [(16, Some(0.2)), (0, Some(0.3))]);
        assert!(!links.shows_hand());
        links.holds_modifier = true;
        assert_eq!(colors(&mut links), [(16, Some(0.2)), (0, Some(0.1))]);
        assert!(links.shows_hand());
    }
}
