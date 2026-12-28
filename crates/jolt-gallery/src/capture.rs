//! Saves a picture of every specimen, in every state it has, in each theme. The run does with each what a user would: it moves
//! the mouse over it, presses it, gives it the focus, or has it open its popup.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{
    AnyWindowHandle, App, AsyncApp, Bounds, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, Window, WindowHandle, point, px,
};
use image::RgbaImage;

use crate::gallery::{self, Gallery};
use crate::pages::{self, PAGES, Page};
use crate::specimen::{Kind, MARGIN, Placed, Specimens, State, Typed};

/// Nothing in the window is there.
const AWAY: Point<Pixels> = point(px(-100.), px(-100.));
/// Long enough for what a page starts, such as loading, after which a scroll bar shows for a while.
const LOADING: Duration = Duration::from_millis(1500);
/// Long enough for a popup to open and for its fade to end.
const OPENING: Duration = Duration::from_millis(700);
/// Long enough for a tooltip to show.
const RESTING: Duration = Duration::from_millis(1200);
/// Long enough for what a closed popup leaves to go.
const CLOSING: Duration = Duration::from_millis(30);
/// ...and for what typed keys start to move, as a row that opens, to come to rest.
const TYPED: Duration = Duration::from_millis(400);
/// ...and for a window to get another size.
const RESIZING: Duration = Duration::from_millis(200);

/// A picture, for the index.
struct Picture {
    theme: String,
    page: &'static str,
    section: String,
    specimen: String,
    state: &'static str,
    file: String,
    /// Its size, in the window's units.
    size: (f32, f32),
}

/// Saves the pictures of these pages, or of all, and ends the application.
pub fn run(folder: PathBuf, pages: Vec<String>, themes: Vec<String>, cx: &mut App) {
    cx.set_global(Specimens::recorded());
    let pages: Vec<&'static Page> =
        if pages.is_empty() { PAGES.iter().collect() } else { pages.iter().filter_map(|id| pages::find(id)).collect() };
    let themes = if themes.iter().any(|theme| theme == "all") {
        jolt_theme::shown_themes(jolt_theme::Os::current()).into_iter().flatten().map(|theme| theme.id.to_owned()).collect()
    } else if themes.is_empty() {
        vec![jolt_theme::ISLANDS_DARK_ID.to_owned(), jolt_theme::ISLANDS_LIGHT_ID.to_owned()]
    } else {
        themes
    };
    cx.spawn(async move |cx| {
        let code = match capture_all(&folder, &pages, &themes, cx).await {
            Ok(count) => {
                println!("{count} pictures in {}", folder.display());
                0
            }
            Err(error) => {
                eprintln!("{error:#}");
                1
            }
        };
        std::process::exit(code);
    })
    .detach();
}

async fn capture_all(folder: &Path, pages: &[&'static Page], themes: &[String], cx: &mut AsyncApp) -> Result<usize> {
    let gallery = cx.update(|cx| gallery::open(None, true, cx)).await?;
    let mut pictures = Vec::new();
    for theme in themes {
        cx.update(|cx| gallery::set_theme(theme, cx));
        for page in pages {
            gallery.update(cx, |gallery, _, cx| gallery.show(page, cx))?;
            draw(gallery.into(), cx)?;
            cx.background_executor().timer(LOADING).await;
            let images = Path::new(&slug(theme)).join(page.id);
            std::fs::create_dir_all(folder.join(&images)).with_context(|| format!("cannot make {}", folder.join(&images).display()))?;
            for index in 0..placed(gallery, cx)?.len() {
                capture_specimen(folder, &images, theme, page, index, gallery, &mut pictures, cx).await?;
            }
        }
        println!("{theme}: {} pictures so far", pictures.len());
    }
    std::fs::write(folder.join("index.html"), index(pages, themes, &pictures)).context("cannot write the index")?;
    Ok(pictures.len())
}

#[allow(clippy::too_many_arguments)]
async fn capture_specimen(
    folder: &Path,
    images: &Path,
    theme: &str,
    page: &'static Page,
    index: usize,
    gallery: WindowHandle<Gallery>,
    pictures: &mut Vec<Picture>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let placed = bring_into_view(gallery, index, cx)?;
    let name = format!("{}-{}", slug(&placed.section), slug(&placed.name));
    let mut save = |state: &'static str, (image, scale): (RgbaImage, f32)| -> Result<()> {
        let file = images.join(if state.is_empty() { format!("{name}.png") } else { format!("{name}.{state}.png") });
        image.save(folder.join(&file)).with_context(|| format!("cannot save {}", file.display()))?;
        pictures.push(Picture {
            theme: theme.to_owned(),
            page: page.id,
            section: placed.section.to_string(),
            specimen: placed.name.to_string(),
            state,
            file: file.to_string_lossy().replace('\\', "/"),
            size: (image.width() as f32 / scale, image.height() as f32 / scale),
        });
        Ok(())
    };
    match placed.kind {
        Kind::Shown(states) => {
            let usual = picture(gallery.into(), Some(placed.bounds), cx)?;
            for state in states.iter().chain(placed.typed.map(|_| &State::Typed)) {
                enter(gallery.into(), &placed, *state, cx)?;
                if *state == State::Hovered {
                    // An item that is cut off changes with its hint.
                    cx.background_executor().timer(jolt_ui::expandable_items::SHOW_DELAY * 3).await;
                }
                if *state == State::Typed {
                    cx.background_executor().timer(TYPED).await;
                }
                // Focusing something may scroll to it, and a state may show more than fits.
                let bounds = self::placed(gallery, cx)?.get(index).map_or(placed.bounds, |placed| placed.bounds);
                let shown = picture(gallery.into(), Some(bounds), cx)?;
                leave(gallery.into(), *state, cx)?;
                close_others(gallery.into(), cx).await?;
                // One that ignores the input, such as a disabled one, looks as usual.
                if shown.0 != usual.0 {
                    save(state.name(), shown)?;
                }
            }
            save("", usual)
        }
        Kind::Opened | Kind::OpenedAtEnd | Kind::Rested => {
            let at = placed.mouse();
            // What opens may be larger than the room there is for it.
            cx.update(|cx| cx.global::<Specimens>().show_only(Some(&placed)));
            let (before, scale) = picture(gallery.into(), None, cx)?;
            // Without a hold on its view, which a popup may look at while it opens.
            let own = AnyWindowHandle::from(gallery);
            own.update(cx, |_, window, cx| {
                if placed.kind == Kind::Rested {
                    return mouse(window, at, None, cx);
                }
                mouse(window, at, Some(true), cx);
                mouse(window, at, Some(false), cx);
                // Not over the component, whose tooltip would show too.
                mouse(window, AWAY, None, cx);
            })?;
            draw(gallery.into(), cx)?;
            cx.background_executor().timer(if placed.kind == Kind::Rested { RESTING } else { OPENING }).await;
            // While the computer is busy, a popup's window may take longer.
            if others(gallery.into(), cx).is_empty() {
                cx.background_executor().timer(OPENING).await;
            }
            // The popup, or the part of the window where something shows now.
            match others(gallery.into(), cx).last() {
                Some(&popup) => {
                    save("", picture(popup, None, cx)?)?;
                    if let Some(typed) = placed.typed {
                        type_into(popup, typed, cx)?;
                        // It may get another size.
                        draw(popup, cx)?;
                        cx.background_executor().timer(RESIZING).await;
                        save(State::Typed.name(), picture(popup, None, cx)?)?;
                    }
                    if let Some(at) = placed.then_mouse {
                        popup.update(cx, |_, window, cx| mouse(window, at, None, cx))?;
                        save(State::Hovered.name(), picture(popup, None, cx)?)?;
                    }
                }
                None => {
                    let part = |cx: &mut AsyncApp| -> Result<(RgbaImage, f32)> {
                        let after = picture(gallery.into(), None, cx)?.0;
                        let shown = changed(&before, &after, (MARGIN * scale) as u32);
                        let (left, top, width, height) =
                            shown.with_context(|| format!("nothing shows for {:?} of {}", placed.name, page.id))?;
                        Ok((image::imageops::crop_imm(&after, left, top, width, height).to_image(), scale))
                    };
                    save("", part(cx)?)?;
                    if let Some(at) = placed.then_mouse() {
                        own.update(cx, |_, window, cx| mouse(window, at, None, cx))?;
                        save(State::Hovered.name(), part(cx)?)?;
                        own.update(cx, |_, window, cx| mouse(window, AWAY, None, cx))?;
                    }
                }
            }
            close_others(gallery.into(), cx).await?;
            // Escape and a press elsewhere close what is in the window.
            own.update(cx, |_, window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("a key"), cx);
                mouse(window, point(px(2.), px(2.)), Some(true), cx);
                mouse(window, point(px(2.), px(2.)), Some(false), cx);
                mouse(window, AWAY, None, cx);
                window.blur(cx);
            })?;
            cx.update(|cx| cx.global::<Specimens>().show_only(None));
            // What stays all the same doesn't get into the next picture.
            gallery.update(cx, |gallery, _, cx| gallery.start_over(cx))?;
            draw(gallery.into(), cx)?;
            cx.background_executor().timer(CLOSING).await;
            Ok(())
        }
    }
}

/// Draws the window as it would for its next frame, twice, as what is measured while drawing is used in the next.
pub fn draw(window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, window, cx| draw_now(window, cx))
}

fn draw_now(window: &mut Window, cx: &mut App) {
    for _ in 0..2 {
        window.refresh();
        window.draw(cx).clear(cx);
    }
}

pub fn placed(gallery: WindowHandle<Gallery>, cx: &mut AsyncApp) -> Result<Vec<Placed>> {
    draw(gallery.into(), cx)?;
    Ok(cx.update(|cx| cx.global::<Specimens>().placed()))
}

/// Scrolls the page to a specimen.
pub fn bring_into_view(gallery: WindowHandle<Gallery>, index: usize, cx: &mut AsyncApp) -> Result<Placed> {
    let specimen = |cx: &mut AsyncApp| placed(gallery, cx)?.into_iter().nth(index).context("the page has fewer specimens than before");
    let bounds = specimen(cx)?.bounds;
    gallery.update(cx, |gallery, window, _| {
        let (scroll, pane) = (gallery.scroll(), gallery.scroll().bounds());
        let room = (pane.size.height - bounds.size.height) / 2.;
        let offset = scroll.offset().y + pane.top() - bounds.top() + room.max(px(MARGIN));
        scroll.set_offset(point(px(0.), offset.clamp(-scroll.max_offset().y, px(0.)).round()));
        window.refresh();
    })?;
    specimen(cx)
}

/// The mouse moves somewhere, and its button goes down or up there.
fn mouse(window: &mut Window, position: Point<Pixels>, down: Option<bool>, cx: &mut App) {
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    let pressed_button = (down == Some(false)).then_some(button);
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button, modifiers }), cx);
    draw_now(window, cx);
    match down {
        Some(true) => {
            let event = MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false };
            window.dispatch_event(PlatformInput::MouseDown(event), cx);
        }
        Some(false) => {
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
        }
        None => {}
    }
}

pub fn enter(window: AnyWindowHandle, placed: &Placed, state: State, cx: &mut AsyncApp) -> Result<()> {
    let at = placed.mouse();
    window.update(cx, |_, window, cx| match state {
        State::Hovered => mouse(window, at, None, cx),
        State::Pressed => mouse(window, at, Some(true), cx),
        State::Clicked => {
            mouse(window, at, Some(true), cx);
            mouse(window, at, Some(false), cx);
        }
        State::Dragged => {
            mouse(window, at, Some(true), cx);
            // Dragging starts with one move and goes on with the next.
            let to = placed.then_mouse().unwrap_or(at);
            for position in [at + (to - at) / 2., to, to] {
                let event = MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Modifiers::default() };
                window.dispatch_event(PlatformInput::MouseMove(event), cx);
                draw_now(window, cx);
            }
        }
        State::Focused => focus(window, placed, cx),
        State::Letters => hold(Modifiers::alt(), window, cx),
        State::Typed => focus(window, placed, cx),
    })?;
    match placed.typed {
        Some(typed) if state == State::Typed => type_into(window, typed, cx),
        _ => Ok(()),
    }
}

/// Presses keys one after another, as what one changes is told to others only when it has been handled.
fn type_into(window: AnyWindowHandle, typed: Typed, cx: &mut AsyncApp) -> Result<()> {
    let letter = |c: char| gpui::Keystroke { key: c.to_string(), key_char: Some(c.to_string()), ..Default::default() };
    let os = cx.update(|cx| cx.platform_info().os);
    let keys: Vec<_> = match typed {
        Typed::Text(text) => text.chars().map(letter).collect(),
        Typed::Keys(keys) => keys.iter().map(|key| gpui::Keystroke::parse_with_os(key, os).expect("a key")).collect(),
    };
    for key in keys {
        window.update(cx, |_, window, cx| window.dispatch_keystroke(key, cx))?;
        draw(window, cx)?;
    }
    Ok(())
}

fn hold(modifiers: Modifiers, window: &mut Window, cx: &mut App) {
    window.dispatch_event(PlatformInput::ModifiersChanged(ModifiersChangedEvent { modifiers, capslock: Default::default() }), cx);
    draw_now(window, cx);
}

fn focus(window: &mut Window, placed: &Placed, cx: &mut App) {
    window.focus(placed.own_focus.as_ref().unwrap_or(&placed.focus), cx);
    draw_now(window, cx);
    if placed.own_focus.is_some() {
        return;
    }
    window.focus_next(cx);
    draw_now(window, cx);
    if placed.focus.is_focused(window) || !placed.focus.contains_focused(window, cx) {
        window.blur(cx);
    }
}

pub fn leave(window: AnyWindowHandle, state: State, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, window, cx| {
        if state == State::Typed {
            window.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("a key"), cx);
        }
        if state == State::Letters {
            hold(Modifiers::default(), window, cx);
        }
        // Let go elsewhere, the press does nothing.
        mouse(window, AWAY, matches!(state, State::Pressed | State::Dragged).then_some(false), cx);
        window.blur(cx);
        draw_now(window, cx);
    })
}

/// The other windows, the one opened last at the end.
pub fn others(gallery: AnyWindowHandle, cx: &mut AsyncApp) -> Vec<AnyWindowHandle> {
    cx.update(|cx| cx.windows().into_iter().filter(|window| *window != gallery).collect())
}

pub async fn close_others(gallery: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
    let others = others(gallery, cx);
    if others.is_empty() {
        return Ok(());
    }
    for window in others.into_iter().rev() {
        // One may close with another.
        window.update(cx, |_, window, _| window.remove_window()).ok();
    }
    cx.background_executor().timer(CLOSING).await;
    draw(gallery, cx)
}

/// What a window shows, or a part of it with some room around, and how many of its pixels are one of the window's units.
pub fn picture(window: AnyWindowHandle, part: Option<Bounds<Pixels>>, cx: &mut AsyncApp) -> Result<(RgbaImage, f32)> {
    window.update(cx, |_, window, cx| {
        draw_now(window, cx);
        let (image, scale) = (jolt_platform::picture(window)?, window.scale_factor());
        let Some(part) = part else { return Ok((image, scale)) };
        let part = part.dilate(px(MARGIN));
        let pixels = |value: Pixels, most: u32| ((f32::from(value) * scale).round().max(0.) as u32).min(most);
        let (left, right) = (pixels(part.left(), image.width()), pixels(part.right(), image.width()));
        let (top, bottom) = (pixels(part.top(), image.height()), pixels(part.bottom(), image.height()));
        anyhow::ensure!(left < right && top < bottom, "a specimen is outside of the window");
        Ok((image::imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image(), scale))
    })?
}

/// Where two pictures of the same size differ, with some room around: left, top, width and height.
fn changed(before: &RgbaImage, after: &RgbaImage, room: u32) -> Option<(u32, u32, u32, u32)> {
    let differ = after.enumerate_pixels().filter(|(x, y, pixel)| before.get_pixel_checked(*x, *y) != Some(*pixel));
    let (left, top, right, bottom) =
        differ.map(|(x, y, _)| (x, y, x + 1, y + 1)).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
    let (left, top) = (left.saturating_sub(room), top.saturating_sub(room));
    Some((left, top, (right + room).min(after.width()) - left, (bottom + room).min(after.height()) - top))
}

/// A name for a file.
fn slug(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    words.map(str::to_lowercase).collect::<Vec<_>>().join("-")
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A page with all pictures: a row for each specimen, with a column for each theme.
fn index(pages: &[&'static Page], themes: &[String], pictures: &[Picture]) -> String {
    let mut html = String::from(concat!(
        "<!doctype html><meta charset=\"utf-8\"><title>Jolt components</title>\n<style>",
        "body{font:13px/1.45 system-ui;margin:24px;background:#fff;color:#1e1f22}",
        "table{border-collapse:collapse}td,th{border:1px solid #dfe1e5;padding:8px;text-align:left;vertical-align:top}",
        "figure{display:inline-block;margin:0 12px 8px 0}figcaption{color:#6c707e;font-size:11px}img{display:block}",
        "pre{white-space:pre-wrap;max-width:90ch}</style>\n<h1>Jolt components</h1>\n",
    ));
    for page in pages {
        writeln!(html, "<h2 id=\"{}\">{}</h2>", page.id, escaped(page.name)).unwrap();
        for module in page.modules {
            writeln!(html, "<details><summary>jolt_ui::{}</summary><pre>{}</pre></details>", module.name, escaped(&module.documentation()))
                .unwrap();
        }
        html.push_str("<table><tr><th>Specimen</th>");
        for theme in themes {
            write!(html, "<th>{}</th>", escaped(theme)).unwrap();
        }
        html.push_str("</tr>\n");
        let mut specimens: Vec<(&str, &str)> = Vec::new();
        for picture in pictures.iter().filter(|picture| picture.page == page.id) {
            let specimen = (picture.section.as_str(), picture.specimen.as_str());
            if !specimens.contains(&specimen) {
                specimens.push(specimen);
            }
        }
        for (section, specimen) in specimens {
            write!(html, "<tr><th>{}<br>{}</th>", escaped(section), escaped(specimen)).unwrap();
            for theme in themes {
                html.push_str("<td>");
                let mut shown: Vec<&Picture> = pictures
                    .iter()
                    .filter(|picture| (&picture.theme, picture.page) == (theme, page.id))
                    .filter(|picture| (picture.section.as_str(), picture.specimen.as_str()) == (section, specimen))
                    .collect();
                shown.sort_by_key(|picture| !picture.state.is_empty());
                for picture in shown {
                    let (file, state, (width, height)) = (&picture.file, picture.state, picture.size);
                    write!(html, "<figure><img src=\"{file}\" width=\"{width}\" height=\"{height}\" loading=\"lazy\">").unwrap();
                    write!(html, "<figcaption>{state}</figcaption></figure>").unwrap();
                }
                html.push_str("</td>");
            }
            html.push_str("</tr>\n");
        }
        html.push_str("</table>\n");
    }
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_make_file_names() {
        assert_eq!(slug("Islands Dark"), "islands-dark");
        assert_eq!(slug("With an icon (disabled)"), "with-an-icon-disabled");
    }

    #[test]
    fn finds_what_changed() {
        let before = RgbaImage::new(20, 10);
        let mut after = before.clone();
        assert_eq!(changed(&before, &after, 2), None);
        after.put_pixel(5, 4, image::Rgba([1, 2, 3, 4]));
        after.put_pixel(8, 6, image::Rgba([1, 2, 3, 4]));
        assert_eq!(changed(&before, &after, 0), Some((5, 4, 4, 3)));
        // The room ends with the picture.
        assert_eq!(changed(&before, &after, 5), Some((0, 0, 14, 10)));
    }
}
