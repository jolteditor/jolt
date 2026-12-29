//! The gallery's window: the pages in a tree, and the page shown, in a theme to choose.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Bounds, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    WindowBounds, WindowHandle, WindowOptions, div, px, size,
};
use jolt_theme::Os;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::documentation_pane::MarkdownText;
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::splitter::Splitter;
use jolt_ui::titled_separator::TitledSeparator;
use jolt_ui::tree::{self, Tree, TreeEvent, TreeLayout, TreeNode};
use jolt_ui::{ActiveTheme as _, Theme, UiSettings, current_theme, fonts};

use crate::pages::{self, PAGES, Page};
use crate::source::{Function, Module};
use crate::specimen::{Section, Specimens};

/// The window's size, and the tree's share of its width.
const SIZE: (f32, f32) = (1180., 820.);
const TREE_SHARE: f32 = 0.23;
/// The room around a page.
const PADDING: f32 = 24.;

/// What a page has made to show: its sections, drawn anew each time, and what it shows over the window.
pub struct Content {
    pub sections: Box<dyn Fn(&mut Window, &mut App) -> Vec<Section>>,
    pub overlays: Vec<AnyView>,
}

impl Content {
    pub fn new(sections: impl Fn(&mut Window, &mut App) -> Vec<Section> + 'static) -> Self {
        Self { sections: Box::new(sections), overlays: Vec::new() }
    }

    /// With a view that draws over the window, such as a balloon.
    pub fn over(mut self, view: impl Into<AnyView>) -> Self {
        self.overlays.push(view.into());
        self
    }
}

/// A row of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Node {
    Group(&'static str),
    Page(&'static str),
}

impl Node {
    fn text(self) -> &'static str {
        match self {
            Self::Group(name) => name,
            Self::Page(id) => pages::find(id).map_or(id, |page| page.name),
        }
    }
}

fn nodes() -> Vec<TreeNode<Node>> {
    let mut groups: Vec<(&'static str, Vec<TreeNode<Node>>)> = Vec::new();
    for page in PAGES {
        let leaf = TreeNode::leaf(Node::Page(page.id));
        match groups.last_mut() {
            Some((group, pages)) if *group == page.group => pages.push(leaf),
            _ => groups.push((page.group, vec![leaf])),
        }
    }
    groups.into_iter().map(|(group, pages)| TreeNode::branch(Node::Group(group), pages)).collect()
}

pub struct Gallery {
    tree: Entity<Tree<Node>>,
    themes: Entity<ComboBox>,
    page: &'static Page,
    /// The pages shown so far, until the theme changes, as what they hold may have read it.
    contents: HashMap<&'static str, Rc<Content>>,
    /// The functions of the page's modules.
    reference: Vec<(Module, Vec<Function>)>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    proportion: f32,
    page_alone: bool,
    /// The theme that the contents were made in.
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

/// What was used last on the page, as most components have nothing to do here.
#[derive(Default)]
struct Said(SharedString);

impl gpui::Global for Said {}

/// Shows in the window what the user has just done, such as "Pressed OK".
pub fn say(what: impl Into<SharedString>, cx: &mut App) {
    cx.set_global(Said(what.into()));
    cx.refresh_windows();
}

/// Takes what was said, for a run that finds out what does something.
pub fn take_said(cx: &mut App) -> Option<SharedString> {
    let said = std::mem::take(&mut cx.default_global::<Said>().0);
    (!said.is_empty()).then_some(said)
}

/// Whether the focus is to stay where it is.
pub fn in_background() -> bool {
    std::env::var("JOLT_BACKGROUND").as_deref() == Ok("1")
}

/// Opens the gallery on the page with this id, or the first one. For a `capture` it shows the page alone, whose pictures nothing
/// around it gets into, and leaves the focus where it is.
pub fn open(page: Option<&str>, capture: bool, cx: &mut App) -> Task<anyhow::Result<WindowHandle<Gallery>>> {
    let page = page.and_then(pages::find).unwrap_or(&PAGES[0]);
    let focus = !capture && !in_background();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(SIZE.0), px(SIZE.1)), cx))),
        titlebar: Some(gpui::TitlebarOptions { title: Some("Jolt Gallery".into()), ..Default::default() }),
        window_min_size: Some(size(px(640.), px(400.))),
        focus,
        show: true,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        jolt_ui::owned_window::decorate_window_header(window, cx);
        cx.new(|cx| Gallery::new(page, capture, window, cx))
    })
}

fn themes() -> Vec<(&'static str, SharedString)> {
    jolt_theme::shown_themes(Os::current()).into_iter().flatten().map(|theme| (theme.id, theme.name.into())).collect()
}

impl Gallery {
    pub(crate) fn new(page: &'static Page, page_alone: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| {
            let render = |row: &tree::TreeRow<Node>, state: tree::CellState, _: &mut Window, cx: &mut App| {
                let color = current_theme::tree::foreground(cx.theme());
                let cell = ColoredCell::new(state.row_height).append(Fragment::new(row.id.text(), color));
                tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), render, cx);
            tree.set_search_text(|node: &Node| node.text().to_owned());
            tree.set_roots(nodes(), cx);
            tree.expand_all(cx);
            tree.select(Some(Node::Page(page.id)), cx);
            tree
        });
        let shown = themes();
        let current = shown.iter().position(|(id, _)| *id == cx.theme().id()).unwrap_or(0);
        let themes = cx.new(|cx| ComboBox::new(shown.into_iter().map(|(_, name)| name).collect(), current, cx));
        let subscriptions = vec![
            cx.subscribe_in(&tree, window, |this, _, event: &TreeEvent<Node>, _, cx| {
                if let TreeEvent::SelectionChanged(Some(Node::Page(id))) = event
                    && let Some(page) = pages::find(id)
                {
                    this.show(page, cx);
                }
            }),
            cx.subscribe(&themes, |_, _, event: &ComboBoxEvent, cx| {
                let ComboBoxEvent::Changed(index) = event;
                if let Some((id, _)) = self::themes().get(*index) {
                    set_theme(id, cx);
                }
            }),
        ];
        let scroll = ScrollHandle::new();
        let scrollbar = scrollbar::for_handle(&scroll, cx);
        let generation = cx.theme().generation();
        let mut this = Self {
            tree,
            themes,
            page,
            page_alone,
            contents: HashMap::new(),
            reference: Vec::new(),
            scroll,
            scrollbar,
            proportion: TREE_SHARE,
            generation,
            _subscriptions: subscriptions,
        };
        this.show(page, cx);
        this
    }

    pub fn show(&mut self, page: &'static Page, cx: &mut Context<Self>) {
        if self.page.id == page.id && !self.reference.is_empty() {
            return;
        }
        self.page = page;
        cx.set_global(Said::default());
        self.tree.update(cx, |tree, cx| tree.select(Some(Node::Page(page.id)), cx));
        self.reference = page.modules.iter().map(|module| (*module, module.functions())).collect();
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    /// Makes the page anew: its components are as they were at first.
    pub fn start_over(&mut self, cx: &mut Context<Self>) {
        self.contents.remove(self.page.id);
        cx.notify();
    }

    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Rc<Content> {
        let generation = cx.theme().generation();
        if generation != self.generation {
            self.generation = generation;
            self.contents.clear();
        }
        let page = self.page;
        if let Some(content) = self.contents.get(page.id) {
            return content.clone();
        }
        let content = Rc::new((page.make)(window, cx));
        self.contents.insert(page.id, content.clone());
        content
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let said = cx.try_global::<Said>().map(|said| said.0.clone()).unwrap_or_default();
        let theme = cx.theme();
        let compact = CheckBox::new("compact", "Compact mode", theme.is_compact()).on_toggle(|on, _, cx| {
            Theme::set_variant(on, false, cx);
            cx.refresh_windows();
        });
        let settings = UiSettings::get(cx);
        let simplified = CheckBox::new("simplified", "Save power", settings.simplified).on_toggle(move |simplified, _, cx| {
            cx.set_global(UiSettings { simplified, ..settings });
            cx.refresh_windows();
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(6.))
            .border_b_1()
            .border_color(current_theme::window::separator(theme))
            .child("Theme:")
            .child(self.themes.clone())
            // With a point more they are at a whole one, in the middle of the box's 30.
            .child(div().pt(px(1.)).child(compact))
            .child(div().pt(px(1.)).child(simplified))
            .child(div().flex_1().text_right().truncate().text_color(current_theme::window::info_foreground(theme)).child(said))
            .into_any_element()
    }

    /// The modules' documentation and what can be set on their components.
    fn render_reference(&self, width: f32, window: &Window, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let background = background(theme);
        let info = current_theme::window::info_foreground(theme);
        let code = theme.editor_font();
        self.reference
            .iter()
            .flat_map(|(module, functions)| {
                let name = SharedString::from(format!("jolt_ui::{}", module.name.trim_end_matches("/mod")));
                let documentation = MarkdownText::new(module.documentation(), width, background);
                let title = div().pt(px(16.)).child(TitledSeparator::new(name).render(width, window, cx));
                let functions = functions.iter().map(|function| {
                    let of = function.of.as_ref().map(|of| format!("{of}::")).unwrap_or_default();
                    let signature = div().font(code.clone()).child(format!("{of}{}", function.signature));
                    let summary = (!function.summary.is_empty()).then(|| div().text_color(info).child(function.summary.replace('`', "")));
                    div().w(px(width)).child(signature).children(summary)
                });
                let functions = div().flex().flex_col().gap(px(6.)).children(functions);
                [title.into_any_element(), documentation.into_any_element(), functions.into_any_element()]
            })
            .collect()
    }
}

/// Uses the theme from now on.
pub fn set_theme(id: &str, cx: &mut App) {
    if let Err(error) = Theme::set(id, cx) {
        log::error!("cannot load theme {id:?}: {error}");
    }
    cx.refresh_windows();
}

/// What a dialog has behind its components (`Panel.background`).
fn background(theme: &Theme) -> gpui::Hsla {
    theme.color_or("Panel.background", 0x2B2D30)
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(specimens) = cx.try_global::<Specimens>() {
            specimens.clear();
        }
        let content = self.content(window, cx);
        let total = f32::from(window.viewport_size().width);
        let beside = if self.page_alone { 0. } else { total * self.proportion + 1. };
        let width = (total - beside - 2. * PADDING).max(240.);
        let sections = (content.sections)(window, cx);
        let sections = sections.into_iter().map(|section| section.render(width, window, cx)).collect::<Vec<_>>();
        let reference = self.render_reference(width, window, cx);
        let header = (!self.page_alone).then(|| self.render_header(cx));

        let theme = cx.theme();
        let one = cx.try_global::<Specimens>().is_some_and(Specimens::shows_one);
        let size = theme.ui_font_size * 1.6;
        // A whole number of points high, as what is below it is compared with other pictures.
        let title = div().text_size(size).line_height((size * 1.6).round()).font_weight(FontWeight::BOLD).child(self.page.name);
        let title = title.when(one, |title| title.invisible());
        let reference = div().flex().flex_col().gap(px(24.)).when(one, |reference| reference.invisible()).children(reference);
        let page = div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .child(div().p(px(PADDING)).flex().flex_col().gap(px(24.)).child(title).children(sections).child(reference));
        let body = if self.page_alone {
            page.into_any_element()
        } else {
            let page = scrollbar::vertical_pane(page, &self.scroll, &self.scrollbar, cx).size_full();
            let this = cx.weak_entity();
            Splitter::new("gallery", false, self.proportion, self.tree.clone(), page)
                .minimum_sizes(140., 320.)
                .on_dragged(move |proportion, cx| {
                    this.update(cx, |this, cx| {
                        this.proportion = proportion;
                        cx.notify();
                    })
                    .ok();
                })
                .into_any_element()
        };
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .on_modifiers_changed(|_, window, cx| jolt_ui::mnemonic::keys_changed(window, cx))
            .bg(background(theme))
            .font(fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(current_theme::window::foreground(theme))
            .children(header)
            .child(div().flex_1().min_h_0().child(body))
            .children(content.overlays.iter().cloned())
            .children(jolt_ui::dialog::input_blocker(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn gallery(cx: &mut TestAppContext) -> (Entity<Gallery>, VisualTestContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
        });
        cx.add_window_view(|window, cx| Gallery::new(&PAGES[0], false, window, cx))
    }

    #[gpui::test]
    fn every_page_draws(cx: &mut TestAppContext) {
        let (gallery, mut cx) = gallery(cx);
        let cx = &mut cx;
        for page in PAGES {
            gallery.update(cx, |gallery, cx| gallery.show(page, cx));
            cx.run_until_parked_with_frame();
            gallery.read_with(cx, |gallery, cx| {
                assert!(gallery.contents.contains_key(page.id), "{} was not drawn", page.id);
                assert_eq!(gallery.tree.read(cx).selected(), Some(&Node::Page(page.id)));
            });
        }
    }

    /// Swing has every component at a whole point, and halves its room in whole numbers. At a half point it is blurred on a 1x screen,
    /// and what follows is off, too.
    #[gpui::test]
    fn everything_is_at_whole_points(cx: &mut TestAppContext) {
        let (gallery, mut cx) = gallery(cx);
        let cx = &mut cx;
        let mut wrong = std::collections::BTreeSet::new();
        for width in [1400., 1187.] {
            cx.simulate_resize(gpui::size(px(width), px(3000.)));
            for page in PAGES {
                gallery.update(cx, |gallery, cx| gallery.show(page, cx));
                cx.run_until_parked_with_frame();
                let (scale, quads) = cx.update(|window, _| (window.scale_factor(), window.painted_quads()));
                for quad in quads {
                    let points = |length: gpui::ScaledPixels| f64::from(length) / f64::from(scale);
                    let (origin, size) = (quad.bounds.origin.map(points), quad.bounds.size.map(points));
                    let off = [origin.x, origin.y].map(|at| at.fract() != 0.);
                    // A field is drawn from half points to half points, and the smallest boxes are parts of drawings.
                    let is_field = off == [true, true];
                    if off != [false, false] && !is_field && size.width > 3. && size.height > 3. {
                        wrong.insert(format!("{}: {size:?} at {origin:?}, {width} wide", page.id));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[gpui::test]
    fn the_tree_and_the_theme_box_choose(cx: &mut TestAppContext) {
        let (gallery, mut cx) = gallery(cx);
        let cx = &mut cx;
        let page = PAGES.last().expect("a page");
        gallery.update(cx, |gallery, cx| gallery.tree.update(cx, |tree, cx| tree.select(Some(Node::Page(page.id)), cx)));
        cx.run_until_parked_with_frame();
        gallery.read_with(cx, |gallery, _| assert_eq!(gallery.page.id, page.id));

        let light = themes().iter().position(|(id, _)| *id == "Islands Light").expect("the light theme");
        gallery.update(cx, |gallery, cx| gallery.themes.update(cx, |_, cx| cx.emit(ComboBoxEvent::Changed(light))));
        cx.run_until_parked_with_frame();
        cx.update(|_, cx| assert_eq!(cx.theme().id(), "Islands Light"));
    }

    #[gpui::test]
    fn the_find_bars_buttons_work(cx: &mut TestAppContext) {
        use jolt_ui::search_text_area::BUTTON;
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
            cx.set_global(Specimens::recorded());
        });
        cx.update(|cx| open(Some("search-fields"), true, cx).detach());
        cx.run_until_parked_with_frame();
        let window = cx.windows()[0].downcast::<Gallery>().expect("the gallery");
        // The field without text, in the section after those of the search fields and the ones with a history.
        let field = |cx: &mut TestAppContext| {
            cx.update(|cx| cx.global::<Specimens>().placed().into_iter().filter(|placed| placed.name == "Empty").nth(2)).expect("the field")
        };
        let click = |x: f32, cx: &mut TestAppContext| {
            let bounds = field(cx).bounds;
            let x = if x < 0. { bounds.right() + px(x) } else { bounds.left() + px(x) };
            let at = gpui::point(x, bounds.top() + px(3. + BUTTON / 2.));
            VisualTestContext::from_window(window.into(), cx).simulate_click(at, gpui::Modifiers::default());
            cx.run_until_parked_with_frame();
        };
        let height = field(cx).bounds.size.height;
        click(6. + BUTTON / 2., cx);
        assert_eq!(cx.windows().len(), 2, "the earlier searches");
        let list = cx.windows()[1];
        VisualTestContext::from_window(list, cx).simulate_keystrokes("enter");
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows().len(), 1);
        // The options' buttons, 4 apart, 2 from the frame, and 8 after the new line's.
        let extras = 3. + 2. + 3. * BUTTON + 2. * 4.;
        click(-(extras + 8. + BUTTON / 2.), cx);
        assert!(field(cx).bounds.size.height > height, "a second line");
    }

    #[gpui::test]
    fn a_tree_keeps_the_wheel_from_the_page(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
            cx.set_global(Specimens::recorded());
        });
        cx.update(|cx| open(Some("tree"), true, cx).detach());
        cx.run_until_parked_with_frame();
        let window = cx.windows()[0].downcast::<Gallery>().expect("the gallery");
        let mut turn = |name: &str, x: f32, y: f32| {
            let placed = cx.update(|cx| cx.global::<Specimens>().placed().into_iter().find(|placed| placed.name == name));
            let position = placed.expect("the tree").bounds.center();
            let delta = gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y)));
            VisualTestContext::from_window(window.into(), cx).simulate_event(gpui::ScrollEvent { position, delta, ..Default::default() });
            cx.run_until_parked_with_frame();
            window.update(cx, |gallery, _, _| f32::from(gallery.scroll.offset().y)).expect("the window")
        };
        // Down and sideways: it has more rows than fit, and a name wider than it.
        assert_eq!(turn("One selected", 0., -30.), 0.);
        assert_eq!(turn("One selected", -30., 0.), 0.);
        // Nothing to scroll.
        assert_eq!(turn("Empty", 0., -30.), -30.);
    }

    /// On every page but those of dialogs, which stay until they are answered.
    #[gpui::test]
    fn a_press_elsewhere_closes_every_popup(cx: &mut TestAppContext) {
        use crate::specimen::Kind;
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
            cx.set_global(Specimens::recorded());
        });
        let (mut opened, mut stay) = (0, Vec::new());
        // Dialogs stay, and the Presentation Assistant's popups go once their time is up.
        for page in PAGES.iter().filter(|page| !["dialogs", "wizard", "action-info"].contains(&page.id)) {
            cx.update(|cx| open(Some(page.id), true, cx).detach());
            cx.run_until_parked_with_frame();
            let window = cx.windows()[0];
            let placed = cx.update(|cx| cx.global::<Specimens>().placed());
            let press = |at, cx: &mut TestAppContext| {
                // As the system does: a press goes to the front window, and a popup that wants the focus gets it.
                window.update(cx, |_, window, _| window.activate_window()).ok();
                cx.run_until_parked_with_frame();
                VisualTestContext::from_window(window, cx).simulate_click(at, gpui::Modifiers::default());
                cx.run_until_parked_with_frame();
                // `close_on_focus_lost` waits for the focus to settle.
                cx.advance_clock(std::time::Duration::from_millis(60));
                cx.run_until_parked_with_frame();
                let popups: Vec<_> = cx.windows().into_iter().filter(|other| *other != window).collect();
                for popup in &popups {
                    popup.update(cx, |_, window, cx| window.focused(cx).is_some().then(|| window.activate_window())).ok();
                }
                cx.run_until_parked_with_frame();
                popups.len()
            };
            for placed in placed.iter().filter(|placed| matches!(placed.kind, Kind::Opened | Kind::OpenedAtEnd)) {
                let end = gpui::point(placed.bounds.right() - px(8.), placed.bounds.center().y);
                let at = if placed.kind == Kind::OpenedAtEnd { end } else { placed.bounds.center() };
                if press(at, cx) == 0 {
                    continue;
                }
                opened += 1;
                if press(gpui::point(placed.bounds.left(), placed.bounds.top() - px(12.)), cx) > 0 {
                    stay.push(format!("{}: {}", page.id, placed.name));
                    for popup in cx.windows().into_iter().filter(|other| *other != window) {
                        popup.update(cx, |_, window, _| window.remove_window()).ok();
                    }
                    cx.run_until_parked_with_frame();
                }
            }
            window.update(cx, |_, window, _| window.remove_window()).ok();
            cx.run_until_parked_with_frame();
        }
        assert!(stay.is_empty() && opened > 20, "of {opened}, these stay: {stay:#?}");
    }

    /// Its own button closes a popup of the editor's too, and another's shows that one instead.
    #[gpui::test]
    fn buttons_change_what_an_editor_would_show(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
            cx.set_global(Specimens::recorded());
        });
        cx.update(|cx| open(Some("documentation"), true, cx).detach());
        cx.run_until_parked_with_frame();
        let window = cx.windows()[0];
        let placed = cx.update(|cx| cx.global::<Specimens>().placed());
        let [first, second] = [0, 1].map(|index: usize| placed[index].bounds.center());
        let after = [first, second, second].map(|at| {
            VisualTestContext::from_window(window, cx).simulate_click(at, gpui::Modifiers::default());
            cx.run_until_parked_with_frame();
            cx.windows().len() - 1
        });
        assert_eq!(after, [1, 1, 0]);
    }

    #[gpui::test]
    fn a_wrong_field_says_so_while_it_is_used(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
            cx.set_global(Specimens::recorded());
        });
        cx.update(jolt_ui::text_field::bind_keys);
        cx.update(|cx| open(Some("tooltips"), true, cx).detach());
        cx.run_until_parked_with_frame();
        let window = cx.windows()[0];
        let field = cx.update(|cx| cx.global::<Specimens>().placed().into_iter().find(|placed| placed.name == "An error"));
        let field = field.expect("the field").bounds;
        let elsewhere = gpui::point(field.left(), field.top() - px(12.));
        window.update(cx, |_, window, _| window.activate_window()).ok();
        let mut input = VisualTestContext::from_window(window, cx);
        let none = gpui::Modifiers::default();
        let shown = |input: &mut VisualTestContext| {
            input.run_until_parked_with_frame();
            input.windows().len() - 1
        };
        input.simulate_mouse_move(field.center(), None, none);
        assert_eq!(shown(&mut input), 1, "under the mouse");
        input.simulate_mouse_move(elsewhere, None, none);
        assert_eq!(shown(&mut input), 0, "the mouse left");
        input.simulate_click(field.center(), none);
        input.simulate_mouse_move(elsewhere, None, none);
        assert_eq!(shown(&mut input), 1, "with the focus");
        input.simulate_keystrokes("escape");
        assert_eq!(shown(&mut input), 0, "after Escape");
        input.simulate_keystrokes("end x");
        assert_eq!(shown(&mut input), 1, "still wrong after a change");
        input.simulate_keystrokes("home delete delete delete delete delete delete delete delete");
        assert_eq!(shown(&mut input), 0, "right");
    }

    /// Presses everything on the pages whose popups belong to a component, and looks where on the screen they open.
    #[gpui::test]
    fn popups_open_at_their_components(cx: &mut TestAppContext) {
        const PAGES: [&str; 9] =
            ["buttons", "action-buttons", "links", "combo-boxes", "search-fields", "menus", "list-popups", "completion", "documentation"];
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::actions::init(cx);
            cx.set_global(Specimens::recorded());
        });
        let mut opened = std::collections::BTreeSet::new();
        for page in PAGES {
            // One for each, as a window that was used may keep something open.
            cx.update(|cx| open(Some(page), true, cx).detach());
            cx.run_until_parked_with_frame();
            let window = cx.windows()[0].downcast::<Gallery>().expect("the gallery");
            let owner = window.update(cx, |_, window, _| window.bounds().origin).expect("the window");
            assert_ne!(owner, gpui::Point::default(), "the test needs a window away from the screen's corner");
            let count = cx.update(|cx| cx.global::<Specimens>().placed().len());
            for index in 0..count {
                let placed = cx.update(|cx| cx.global::<Specimens>().placed()[index].clone());
                let component = Bounds::new(owner + placed.bounds.origin, placed.bounds.size);
                let end = gpui::point(placed.bounds.right() - px(8.), placed.bounds.center().y);
                for at in [placed.bounds.center(), end] {
                    let mut input = VisualTestContext::from_window(window.into(), cx);
                    input.simulate_click(at, gpui::Modifiers::default());
                    cx.run_until_parked_with_frame();
                    for popup in cx.windows().into_iter().filter(|other| other.window_id() != window.window_id()) {
                        let shown = popup.update(cx, |_, window, _| window.bounds()).expect("the popup");
                        let beside = shown.left() < component.right() && shown.right() > component.left();
                        let gap = f32::from(shown.top() - component.bottom());
                        let what = format!("{page}: {} opens {shown:?} for {component:?}", placed.name);
                        println!("{what}");
                        // A menu goes up by the room over its first item, and one as tall as the screen has nowhere else to be.
                        let screen = window.update(cx, |_, window, cx| window.display(cx).map(|screen| screen.bounds().size.height));
                        let is_tall = screen.ok().flatten() == Some(shown.size.height);
                        assert!(beside && (is_tall || (-8. ..=10.).contains(&gap)), "{what}");
                        opened.insert(page);
                        popup.update(cx, |_, window, _| window.remove_window()).ok();
                    }
                    cx.run_until_parked_with_frame();
                }
            }
            window.update(cx, |_, window, _| window.remove_window()).ok();
            cx.run_until_parked_with_frame();
        }
        assert_eq!(opened.len(), PAGES.len(), "opened only {opened:?}");
    }
}
