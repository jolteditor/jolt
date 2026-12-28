//! What a page consists of: sections of specimens, each a component in one variant with its name under it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, FocusHandle, Global, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, SharedString,
    Styled as _, Window, canvas, div, point, px,
};
use jolt_ui::button::Button;
use jolt_ui::{ActiveTheme as _, current_theme};

/// What a user's input does to a specimen, which a capture run shows by doing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Hovered,
    Pressed,
    Focused,
    /// Right after the button was let go.
    Clicked,
    /// The button still down, somewhere else ([`Specimen::then_mouse_at`]).
    Dragged,
    /// With the focus, after something was typed ([`Specimen::typed`]).
    Typed,
    /// While Alt is held, which shows the letters that press controls.
    Letters,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hovered => "hovered",
            Self::Pressed => "pressed",
            Self::Focused => "focused",
            Self::Clicked => "clicked",
            Self::Dragged => "dragged",
            Self::Typed => "typed",
            Self::Letters => "letters",
        }
    }
}

/// How a capture run shows a specimen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// As it is, and in these states.
    Shown(&'static [State]),
    /// By what opens once it is pressed.
    Opened,
    /// The same of a component whose arrow opens it, at its end.
    OpenedAtEnd,
    /// By what shows once the mouse rests on it.
    Rested,
}

/// What a capture run types into a specimen.
#[derive(Clone, Copy, Debug)]
pub enum Typed {
    Text(&'static str),
    /// Keys as a key binding names them.
    Keys(&'static [&'static str]),
}

pub struct Specimen {
    name: SharedString,
    element: AnyElement,
    kind: Kind,
    /// Where the mouse goes in a capture run, from its corner: its middle if none is given.
    mouse: Option<Point<Pixels>>,
    /// What a capture run focuses: what Tab goes to if none is given.
    focus: Option<FocusHandle>,
    /// Where the mouse goes in what the specimen opened, or while the button is down, from the specimen's corner.
    then_mouse: Option<Point<Pixels>>,
    typed: Option<Typed>,
}

impl Specimen {
    fn new(name: impl Into<SharedString>, element: impl IntoElement, kind: Kind) -> Self {
        Self { name: name.into(), element: element.into_any_element(), kind, mouse: None, focus: None, then_mouse: None, typed: None }
    }
}

/// Where the button that opened something is, for what stays beside it.
#[derive(Clone, Default)]
pub struct Anchor(Rc<Cell<(Bounds<Pixels>, Bounds<Pixels>)>>);

impl Anchor {
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.get().0
    }

    /// Whether a point of the window is in the part of the page that shows.
    pub fn shows(&self, point: Point<Pixels>) -> bool {
        self.0.get().1.contains(&point)
    }

    fn record(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let now = (bounds, window.content_mask().bounds);
        // What is beside it was already laid out for this frame.
        if self.0.replace(now) != now {
            window.request_animation_frame();
        }
    }
}

/// Something that looks the same whatever the user does to it, or whose variants are specimens of their own.
pub fn still(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Shown(&[]))
}

/// Something to hover, press and focus.
pub fn control(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    use State::{Focused, Hovered, Pressed};
    Specimen::new(name, element, Kind::Shown(&[Hovered, Focused, Pressed]))
}

/// Something that a letter presses, with Alt.
pub fn lettered(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Shown(&[State::Letters]))
}

/// Something that answers the mouse over it alone.
pub fn hovered(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Shown(&[State::Hovered]))
}

/// Something to hover and press that shows for a moment that it was clicked.
pub fn clicked(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Shown(&[State::Hovered, State::Pressed, State::Clicked]))
}

/// Something that takes the focus, and does something else than look pressed when pressed.
pub fn focusable(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Shown(&[State::Hovered, State::Focused]))
}

/// Something with the focus whose parts can be dragged.
pub fn draggable(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Shown(&[State::Hovered, State::Focused, State::Dragged]))
}

/// Something that opens a list or the like when pressed.
pub fn opens(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Opened)
}

/// Something whose arrow, at its end, opens a list.
pub fn opens_at_end(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::OpenedAtEnd)
}

/// Something with a tooltip.
pub fn rested(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen::new(name, element, Kind::Rested)
}

/// Something that shows over the page, or in a window of its own: a button that opens it, told where the button is.
pub fn opened(name: impl Into<SharedString>, open: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Specimen {
    // A new one with each frame, so nothing is laid out beside it.
    let anchor = Anchor::default();
    let place = anchor.clone();
    let record = canvas(move |bounds, window, _| anchor.0.set((bounds, window.content_mask().bounds)), |_, _, _, _| {});
    with_button(name, record, move |window, cx| open(place.bounds(), window, cx))
}

/// The same with an anchor that the page keeps.
pub fn opened_beside(name: impl Into<SharedString>, anchor: Anchor, open: impl Fn(&mut Window, &mut App) + 'static) -> Specimen {
    with_button(name, canvas(move |bounds, window, _| anchor.record(bounds, window), |_, _, _, _| {}), open)
}

fn with_button(name: impl Into<SharedString>, place: gpui::Canvas<()>, open: impl Fn(&mut Window, &mut App) + 'static) -> Specimen {
    let name = name.into();
    let button = Button::new(SharedString::from(format!("open {name}")), "Show").on_click(move |_, window, cx| open(window, cx));
    Specimen::new(name, div().relative().child(button).child(place.absolute().top_0().left_0().size_full()), Kind::Opened)
}

impl Specimen {
    /// Where a capture run puts the mouse, from the corner of the specimen, for one of which only a part answers it.
    pub fn mouse_at(self, x: f32, y: f32) -> Self {
        Self { mouse: Some(point(px(x), px(y))), ..self }
    }

    /// Has a capture run move the mouse to a place in what opened, for another picture; or drag to it. It is from the corner of the
    /// specimen, or of the window that opened.
    pub fn then_mouse_at(self, x: f32, y: f32) -> Self {
        Self { then_mouse: Some(point(px(x), px(y))), ..self }
    }

    /// Has a capture run type something into it, for one more picture.
    pub fn typed(self, text: &'static str) -> Self {
        Self { typed: Some(Typed::Text(text)), ..self }
    }

    /// Has a capture run press these keys in it, for one more picture.
    pub fn typed_keys(self, keys: &'static [&'static str]) -> Self {
        Self { typed: Some(Typed::Keys(keys)), ..self }
    }

    /// Has a capture run focus `focus`, for a component that Tab passes over.
    pub fn focused_by(self, focus: FocusHandle) -> Self {
        Self { focus: Some(focus), ..self }
    }

    /// Told of a press anywhere else in the window.
    pub fn on_press_elsewhere(self, pressed: impl Fn(&mut App) + 'static) -> Self {
        let element = div().child(self.element).on_mouse_down_out(move |_, _, cx| pressed(cx)).into_any_element();
        Self { element, ..self }
    }
}

pub struct Section {
    pub title: SharedString,
    pub note: Option<SharedString>,
    specimens: Vec<Specimen>,
}

pub fn section(title: impl Into<SharedString>, specimens: Vec<Specimen>) -> Section {
    Section { title: title.into(), note: None, specimens }
}

impl Section {
    /// Says something about the section, under its title.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }
}

fn key(section: &str, name: &str) -> String {
    format!("{section}/{name}")
}

/// Where a specimen is, for a capture run.
#[derive(Clone)]
pub struct Placed {
    pub section: SharedString,
    pub name: SharedString,
    pub kind: Kind,
    pub bounds: Bounds<Pixels>,
    mouse: Option<Point<Pixels>>,
    /// Focused right before the specimen's own first component (`Window::focus_next`). It has the focus itself only in a run.
    pub focus: FocusHandle,
    /// What to focus instead.
    pub own_focus: Option<FocusHandle>,
    pub then_mouse: Option<Point<Pixels>>,
    pub typed: Option<Typed>,
}

impl Placed {
    /// Where the mouse goes.
    pub fn mouse(&self) -> Point<Pixels> {
        match self.mouse {
            Some(mouse) => self.bounds.origin + mouse,
            None if self.kind == Kind::OpenedAtEnd => point(self.bounds.right() - self.bounds.size.height / 2., self.bounds.center().y),
            None => self.bounds.center(),
        }
    }

    /// Where it goes in what opened in the same window.
    pub fn then_mouse(&self) -> Option<Point<Pixels>> {
        self.then_mouse.map(|mouse| self.bounds.origin + mouse)
    }
}

/// The specimens of the page drawn last, in order, kept while a capture run needs them.
#[derive(Clone, Default)]
pub struct Specimens(Option<Rc<RefCell<Record>>>);

#[derive(Default)]
struct Record {
    placed: Vec<Placed>,
    focus: HashMap<String, FocusHandle>,
    /// The only specimen to draw, by the names of its section and its own.
    only: Option<String>,
}

impl Global for Specimens {}

impl Specimens {
    pub fn recorded() -> Self {
        Self(Some(Rc::default()))
    }

    pub fn placed(&self) -> Vec<Placed> {
        self.0.as_ref().map(|record| record.borrow().placed.clone()).unwrap_or_default()
    }

    /// Leaves out all of the page but one specimen, whose place stays the same, or draws it all again.
    pub fn show_only(&self, placed: Option<&Placed>) {
        if let Some(record) = &self.0 {
            record.borrow_mut().only = placed.map(|placed| key(&placed.section, &placed.name));
        }
    }

    /// Whether only one specimen is drawn.
    pub fn shows_one(&self) -> bool {
        self.0.as_ref().is_some_and(|record| record.borrow().only.is_some())
    }

    fn hides(&self, key: &str) -> bool {
        self.0.as_ref().is_some_and(|record| record.borrow().only.as_ref().is_some_and(|only| only != key))
    }

    /// Forgets where the specimens were, before the page is drawn again.
    pub fn clear(&self) {
        if let Some(record) = &self.0 {
            record.borrow_mut().placed.clear();
        }
    }
}

/// The room around a specimen in its picture, for a focus ring or a shadow.
pub const MARGIN: f32 = 8.;

impl Section {
    pub fn render(self, width: f32, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme();
        let info = current_theme::window::info_foreground(theme);
        let specimens = cx.try_global::<Specimens>().cloned().unwrap_or_default();
        // The texts are whole points wide and high, as Swing has everything at whole points: what comes after them is, too.
        let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let line_height = (size * 1.6).round();
        let separator = jolt_ui::titled_separator::TitledSeparator::new(self.title.clone()).render(width, window, cx);
        let note = self.note.map(|note| div().w(px(width)).line_height(line_height).text_color(info).child(note));
        let one = specimens.shows_one();
        let shown = self.specimens.into_iter().map(|specimen| {
            let Specimen { name, element, kind, mouse, focus: own_focus, then_mouse, typed } = specimen;
            let key = key(&self.title, &name);
            let holder = div().relative().flex_none().when(specimens.hides(&key), |holder| holder.invisible());
            let holder = match &specimens.0 {
                Some(record) => {
                    let focus = record.borrow_mut().focus.entry(key).or_insert_with(|| cx.focus_handle()).clone();
                    let placed = Placed {
                        section: self.title.clone(),
                        name: name.clone(),
                        kind,
                        bounds: Bounds::default(),
                        mouse,
                        focus: focus.clone(),
                        own_focus,
                        then_mouse,
                        typed,
                    };
                    let record = record.clone();
                    let place = move |bounds, _: &mut Window, _: &mut App| record.borrow_mut().placed.push(Placed { bounds, ..placed });
                    holder.track_focus(&focus).child(element).child(canvas(place, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                }
                None => holder.child(element),
            };
            // As wide as the specimen, not as its name: the mouse goes to the middle.
            let name_width =
                jolt_ui::text_metrics::java_string_width(&name, &font, size, window).min(px(if width > 0. { width } else { f32::MAX }));
            let name = div().w(name_width).line_height(line_height).text_color(info).when(one, |name| name.invisible()).child(name);
            div().flex().flex_col().items_start().gap(px(4.)).child(holder).child(name)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().when(one, |separator| separator.invisible()).child(separator))
            .children(note.map(|note| note.when(one, |note| note.invisible())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x(px(28.))
                    .gap_y(px(20.))
                    .when(width > 0., |row| row.w(px(width)))
                    .children(shown),
            )
            .into_any_element()
    }
}
