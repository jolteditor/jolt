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
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hovered => "hovered",
            Self::Pressed => "pressed",
            Self::Focused => "focused",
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

pub struct Specimen {
    name: SharedString,
    element: AnyElement,
    kind: Kind,
    /// Where the mouse goes in a capture run, from its corner: its middle if none is given.
    mouse: Option<Point<Pixels>>,
    /// What a capture run focuses: what Tab goes to if none is given.
    focus: Option<FocusHandle>,
}

/// Something that looks the same whatever the user does to it, or whose variants are specimens of their own.
pub fn still(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen { name: name.into(), element: element.into_any_element(), kind: Kind::Shown(&[]), mouse: None, focus: None }
}

/// Something to hover, press and focus.
pub fn control(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    use State::{Focused, Hovered, Pressed};
    Specimen {
        name: name.into(),
        element: element.into_any_element(),
        kind: Kind::Shown(&[Hovered, Focused, Pressed]),
        mouse: None,
        focus: None,
    }
}

/// Something that takes the focus, and does something else than look pressed when pressed.
pub fn focusable(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen {
        name: name.into(),
        element: element.into_any_element(),
        kind: Kind::Shown(&[State::Hovered, State::Focused]),
        mouse: None,
        focus: None,
    }
}

/// Something that opens a list or the like when pressed.
pub fn opens(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen { name: name.into(), element: element.into_any_element(), kind: Kind::Opened, mouse: None, focus: None }
}

/// Something whose arrow, at its end, opens a list.
pub fn opens_at_end(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen { name: name.into(), element: element.into_any_element(), kind: Kind::OpenedAtEnd, mouse: None, focus: None }
}

/// Something with a tooltip.
pub fn rested(name: impl Into<SharedString>, element: impl IntoElement) -> Specimen {
    Specimen { name: name.into(), element: element.into_any_element(), kind: Kind::Rested, mouse: None, focus: None }
}

/// Something that shows over the page, or in a window of its own: a button that opens it, told where the button is.
pub fn opened(name: impl Into<SharedString>, open: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Specimen {
    let name = name.into();
    let place = Rc::new(Cell::new(Bounds::default()));
    let record = place.clone();
    let button =
        Button::new(SharedString::from(format!("open {name}")), "Show").on_click(move |_, window, cx| open(place.get(), window, cx));
    let place = canvas(move |bounds, _, _| record.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
    let element = div().relative().child(button).child(place);
    Specimen { name, element: element.into_any_element(), kind: Kind::Opened, mouse: None, focus: None }
}

impl Specimen {
    /// Where a capture run puts the mouse, from the corner of the specimen, for one of which only a part answers it.
    pub fn mouse_at(self, x: f32, y: f32) -> Self {
        Self { mouse: Some(point(px(x), px(y))), ..self }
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
}

/// The specimens of the page drawn last, in order, kept while a capture run needs them.
#[derive(Clone, Default)]
pub struct Specimens(Option<Rc<RefCell<Record>>>);

#[derive(Default)]
struct Record {
    placed: Vec<Placed>,
    focus: HashMap<String, FocusHandle>,
}

impl Global for Specimens {}

impl Specimens {
    pub fn recorded() -> Self {
        Self(Some(Rc::default()))
    }

    pub fn placed(&self) -> Vec<Placed> {
        self.0.as_ref().map(|record| record.borrow().placed.clone()).unwrap_or_default()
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
        let separator = jolt_ui::titled_separator::TitledSeparator::new(self.title.clone()).render(width, window, cx);
        let note = self.note.map(|note| div().w(px(width)).text_color(info).child(note));
        let shown = self.specimens.into_iter().map(|specimen| {
            let Specimen { name, element, kind, mouse, focus: own_focus } = specimen;
            let holder = div().relative().flex_none();
            let holder = match &specimens.0 {
                Some(record) => {
                    let key = format!("{}/{name}", self.title);
                    let focus = record.borrow_mut().focus.entry(key).or_insert_with(|| cx.focus_handle()).clone();
                    let placed = Placed {
                        section: self.title.clone(),
                        name: name.clone(),
                        kind,
                        bounds: Bounds::default(),
                        mouse,
                        focus: focus.clone(),
                        own_focus,
                    };
                    let record = record.clone();
                    let place = move |bounds, _: &mut Window, _: &mut App| record.borrow_mut().placed.push(Placed { bounds, ..placed });
                    holder.track_focus(&focus).child(element).child(canvas(place, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                }
                None => holder.child(element),
            };
            // As wide as the specimen, not as its name: the mouse goes to the middle.
            div().flex().flex_col().items_start().gap(px(4.)).child(holder).child(div().text_color(info).child(name))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(separator)
            .children(note)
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
