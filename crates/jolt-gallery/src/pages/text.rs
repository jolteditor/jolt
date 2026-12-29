//! Text and icons.

use std::rc::Rc;

use gpui::{App, AppContext as _, FocusHandle, FontWeight, ParentElement as _, SharedString, Styled as _, Window, canvas, div, px};
use jolt_ui::avatar_icon::AvatarIcon;
use jolt_ui::badge::{Badge, BadgeColor};
use jolt_ui::bookmark_icon::{BookmarkIcon, BookmarkIconSize};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::copyable_label::CopyableLabel;
use jolt_ui::html::{self, HtmlStyle};
use jolt_ui::multi_line_label::MultiLineLabel;
use jolt_ui::rich_label::RichLabel;
use jolt_ui::selectable_text::{Selectable, SelectableKind};
use jolt_ui::shortcut_text::ShortcutsCell;
use jolt_ui::software_list::{Software, SoftwareList};
use jolt_ui::text_effect::{self, Effect, Metrics};
use jolt_ui::text_icon::TextIcon;
use jolt_ui::wrapped_text::{Run, WrappedText};
use jolt_ui::{ActiveTheme as _, FontMetrics, current_theme, fonts, icon, icon_row};

use crate::gallery::{Content, say};
use crate::specimen::{Specimen, draggable, section, still};

const LONG: &str = "Text goes on the next line where it doesn't fit. A word longer than a line, such as \
                    aVeryLongNameOfSomethingInAProgramThatNobodyWouldWrite, breaks only if asked to.";

pub fn software_list(_: &mut Window, cx: &mut App) -> Content {
    let software = |name: &str, version: &str, license: &str| Software {
        name: name.into(),
        version: version.into(),
        license: license.into(),
        url: "https://jolteditor.com".into(),
    };
    let software = [
        software("gpui", "0.3.0", "Apache-2.0"),
        software("Inter", "3.019", "OFL-1.1"),
        software("wasmtime", "52.0.0", "Apache-2.0 WITH LLVM-exception"),
        software("zeroize", "1.8.2", "Apache-2.0 OR MIT"),
        software("zstd", "", "BSD-3-Clause"),
    ];
    // More than fit.
    let long: Vec<_> = software.iter().cycle().take(100).cloned().collect();
    let [few, many] = [&software[..], &long].map(|software| cx.new(|cx| SoftwareList::new(software, cx)));
    Content::new(move |_, _| {
        let sized = |list: &gpui::Entity<SoftwareList>, height: f32| div().w(px(726.)).h(px(height)).child(list.clone());
        vec![section("In the About dialog", vec![still("A few", sized(&few, 180.)), still("Many", sized(&many, 240.))])]
    })
}

pub fn text(_: &mut Window, cx: &mut App) -> Content {
    let focus = [(); 2].map(|_| cx.focus_handle().tab_stop(false));
    Content::new(move |window, cx| {
        let theme = cx.theme();
        let (color, gray) = (current_theme::window::foreground(theme), current_theme::window::info_foreground(theme));
        let link = theme.color_or("Link.activeForeground", 0x548AF7);
        let red = theme.color_or("Label.errorForeground", 0xDB5C5C);
        let height = 22.;
        let cell = |fragments: Vec<Fragment>| ColoredCell::new(height).append_all(fragments);
        // As large as it wants to be.
        let sized = |cell: ColoredCell| div().w(px(cell.preferred_width(window, cx))).h(px(height)).child(cell);
        let (family, size) = (theme.ui_font_family.clone(), theme.ui_font_size);
        let metrics = FontMetrics::new(&family, size, FontWeight::NORMAL, cx);
        let effect = |effect: Effect| {
            let family = family.clone();
            let paint = move |bounds: gpui::Bounds<gpui::Pixels>, _: (), window: &mut Window, cx: &mut App| {
                let (left, right) = (f32::from(bounds.left()), f32::from(bounds.right()));
                let baseline = f32::from(bounds.top()) + metrics.ascent as f32;
                let metrics = Metrics { family: &family, font_size: size, font: metrics, descent: 4. };
                text_effect::paint(effect, left, 0., right - left, baseline, red, metrics, window, cx);
            };
            div().relative().child("effect").child(canvas(|_, _, _| {}, paint).absolute().top_0().left_0().size_full())
        };
        let regular = fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: FontWeight::BOLD, ..regular.clone() };
        let wrapped = vec![Run::new("Wrapped. ", bold, color), Run::new(LONG, regular, color)];
        let keys = |keys: &[&'static str]| keys.iter().map(|key| SharedString::from(*key)).collect::<Vec<_>>();
        let action = || cell(vec![Fragment::new("Commit", color)]);
        vec![
            section(
                "Fragments",
                vec![
                    still("Bold and gray", sized(cell(vec![Fragment::bold("main", color), Fragment::new("  origin/main", gray)]))),
                    still("Icon", sized(cell(vec![Fragment::new("main.rs", color)]).icon("expui/fileTypes/text.svg"))),
                    still("Found by a search", sized(cell(vec![Fragment::new("completion", color)]).highlight_matches(1, &[0..4]))),
                    still("Struck out", sized(cell(vec![Fragment::new("old name", color).strikeout(true)]))),
                    still("Underlined", sized(cell(vec![Fragment::new("a link", link).underline(true)]))),
                    still("Problem", sized(cell(vec![Fragment::new("broken.rs", color).wave(red)]))),
                    still(
                        "Problem after a text",
                        sized(
                            cell(vec![Fragment::new("a name, ", color), Fragment::new("broken.rs", color).wave(red)])
                                .icon("expui/fileTypes/text.svg"),
                        ),
                    ),
                    still("Italic", sized(cell(vec![Fragment::new("a preview", color).italic(true)]))),
                    still("Smaller", sized(cell(vec![Fragment::new("details", gray).smaller()]))),
                ],
            ),
            section(
                "Wrapped",
                vec![
                    still("At words", div().overflow_hidden().child(WrappedText::new(wrapped.clone(), 320., size))),
                    still("In words too", WrappedText::new(wrapped, 320., size).break_words()),
                ],
            ),
            section(
                "To select and copy",
                vec![
                    selectable("Label", SelectableKind::Label, 260., cx),
                    selectable("Editor pane", SelectableKind::EditorPane, 200., cx),
                    selectable("Text pane", SelectableKind::TextPane, 200., cx),
                ],
            )
            .note("With the mouse or the keys. They differ in what happens to the selection once something else has the focus."),
            section(
                "Links with the keys",
                vec![
                    linked("Framed", &focus[0], cx).typed_keys(&["secondary-t"]),
                    linked("In two lines", &focus[1], cx).typed_keys(&["secondary-t", "secondary-t", "secondary-t", "right"]),
                ],
            )
            .note("With the focus, ⌘T (elsewhere Ctrl+T) goes to the next link, with Shift to the one before; with Space the link is followed."),
            section(
                "Without room",
                vec![
                    still("Label", div().w(px(110.)).h(px(17.)).child(CopyableLabel::new("short-label", "The current version"))),
                    still("Path", div().w(px(160.)).h(px(17.)).child(CopyableLabel::path("short-path", "crates/jolt-ui/src/lib.rs"))),
                ],
            )
            .note("One line, to select and copy as well."),
            section(
                "Several lines",
                vec![
                    still("Label", MultiLineLabel::new("The first line\nand a second one")),
                    still("HTML", RichLabel::new("A <b>bold</b> word<br/>and <code>code</code>")),
                    still("In less room", RichLabel::new("A <b>bold</b> word and <code>code</code>").within(90.)),
                ],
            ),
            section(
                "Effects",
                vec![
                    still("Underscore", effect(Effect::LineUnderscore)),
                    still("Bold underscore", effect(Effect::BoldLineUnderscore)),
                    still("Wave", effect(Effect::WaveUnderscore)),
                    still("Dotted", effect(Effect::BoldDottedUnderscore)),
                    still("Strike-through", effect(Effect::StrikeThrough)),
                ],
            ),
            section(
                "Shortcuts",
                vec![
                    still("One", div().w(px(240.)).h(px(height)).child(ShortcutsCell::new(action(), vec![keys(&["⌘", "K"])], height))),
                    still(
                        "Several",
                        div().w(px(320.)).h(px(height)).child(ShortcutsCell::new(
                            action(),
                            vec![keys(&["⌘", "K"]), keys(&["⇧", "F6"])],
                            height,
                        )),
                    ),
                ],
            ),
        ]
    })
}

/// A text whose links are gone through with the keys.
fn linked(name: &'static str, focus: &FocusHandle, cx: &App) -> Specimen {
    let html = "One <a href='first'>a link</a> three four <a href='second'>another one</a> five six <a href='third'>the last</a> seven.";
    let selectable = Selectable { focus_handle: Some(focus.clone()), ..Selectable::new(name, SelectableKind::EditorPane) };
    let text = html_text(html, 150., cx).selectable(selectable);
    still(name, div().size_full().child(text)).focused_by(focus.clone())
}

fn selectable(name: &'static str, kind: SelectableKind, width: f32, cx: &App) -> Specimen {
    let html = "One two <b>three</b> four five six<br>seven <a href='link'>a link</a> eight nine ten eleven twelve<br>A new line here.";
    let text = html_text(html, width, cx).selectable(Selectable::new(name, kind));
    draggable(name, text).mouse_at(30., 8.).then_mouse_at(70., 42.)
}

fn html_text(html: &str, width: f32, cx: &App) -> WrappedText {
    let theme = cx.theme();
    let font = fonts::ui_font(&theme.ui_font_family);
    let style = HtmlStyle {
        bold: font.clone().bold(),
        font,
        color: theme.color_or("EditorPane.foreground", 0xBFBFBF),
        link: theme.color_or("Link.activeForeground", 0x548AF7),
    };
    let (runs, links): (Vec<_>, Vec<_>) = html::runs(html, &style).into_iter().map(|run| (run.run, run.link)).unzip();
    WrappedText::new(runs, width, theme.ui_font_size).links(links, Rc::new(|link, _, cx| say(format!("Followed the link {link}"), cx)))
}

/// Files for icons, as a user may have them, by what is special about them.
fn icon_files() -> std::io::Result<Vec<(&'static str, String)>> {
    let folder = std::env::temp_dir().join("jolt-gallery-icons");
    std::fs::create_dir_all(&folder)?;
    let write = |name: &str, width: u32, height: u32, color: &str| {
        let radius = height / 2;
        let shape = format!(r#"<rect width="{width}" height="{height}" rx="{radius}" fill="{color}"/>"#);
        let path = folder.join(name);
        std::fs::write(&path, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{shape}</svg>"#))?;
        Ok::<_, std::io::Error>(path.to_string_lossy().into_owned())
    };
    write("themed_dark.svg", 16, 16, "#6AAB73")?;
    Ok(vec![
        ("Green in dark themes, else blue", write("themed.svg", 16, 16, "#3574F0")?),
        ("Large, made to fit", write("large.svg", 64, 32, "#C77D55")?),
        ("Small, in the middle", write("small.svg", 8, 8, "#C77D55")?),
    ])
}

pub fn icons(_: &mut Window, _: &mut App) -> Content {
    let files = icon_files().unwrap_or_default();
    Content::new(move |_, cx| {
        let theme = cx.theme();
        let accent = theme.color_or("Component.focusColor", 0x3574F0);
        let settings = || icon("expui/general/settings.svg");
        let names = [
            "general/add",
            "general/remove",
            "general/edit",
            "general/search",
            "general/refresh",
            "general/copy",
            "general/show",
            "general/filter",
            "general/close",
            "general/moreVertical",
            "nodes/folder",
            "nodes/class",
            "nodes/method",
            "nodes/field",
            "fileTypes/json",
            "fileTypes/markdown",
            "fileTypes/toml",
            "vcs/commit",
            "vcs/push",
            "vcs/update",
            "status/info",
            "status/warning",
            "status/error",
            "status/success",
            "run/run",
            "run/stop",
            "run/debug",
        ];
        let shown = names.iter().map(|name| still(*name, icon(format!("expui/{name}.svg")))).collect();
        let text = |text: &'static str| TextIcon::new(text, px(11.), gpui::white(), accent).insets(2.).round(6.);
        let avatar = |name: &'static str, color: usize, size: i32| {
            let end = |end: &str| theme.color_or(&format!("RecentProject.Color{color}.Avatar.{end}"), 0xCE443C);
            AvatarIcon::new(name, (end("Start"), end("End")), size).arc_ratio(0.4)
        };
        vec![
            section(
                "Looks",
                vec![
                    still("Regular", settings()),
                    still("Disabled", settings().disabled(true)),
                    still("Badge", settings().badge(jolt_ui::warning_badge(theme))),
                    still("Tint", settings().tint(accent)),
                    still("Stroke", settings().stroke(accent)),
                    still("Larger", settings().size(px(32.))),
                    still("Row", icon_row(vec![icon("expui/status/warning.svg"), settings()], px(4.))),
                ],
            ),
            section(
                "Made of text",
                vec![
                    still("Text icon", text("42")),
                    still("Project", avatar("my-project", 1, 20)),
                    still("Project, inactive window", div().opacity(0.5).child(avatar("my-project", 1, 20))),
                    still("Larger", avatar("MyProject", 5, 32)),
                    still("Bookmark", BookmarkIcon::new(None, BookmarkIconSize::Regular)),
                    still("Bookmark with a digit", BookmarkIcon::new(Some('1'), BookmarkIconSize::Regular)),
                    still("Bookmark with a letter", BookmarkIcon::new(Some('A'), BookmarkIconSize::Regular)),
                    still("Bookmark in the gutter", BookmarkIcon::new(Some('1'), BookmarkIconSize::Gutter)),
                ],
            ),
            section(
                "Badges",
                vec![
                    still("New", Badge::new_badge(cx)),
                    still("New, disabled", Badge::new_badge(cx).enabled(false)),
                    still("Alpha", Badge::alpha(cx)),
                    still("Alpha, disabled", Badge::alpha(cx).enabled(false)),
                    still("Beta", Badge::beta(cx)),
                    still("Beta, disabled", Badge::beta(cx).enabled(false)),
                    still("Trial", Badge::trial(cx)),
                    still("Trial, disabled", Badge::trial(cx).enabled(false)),
                    still("Free", Badge::free(cx)),
                    still("Free, disabled", Badge::free(cx).enabled(false)),
                    still("Blue, secondary", Badge::new("Blue")),
                    still("Gray, secondary", Badge::new("Gray").color(BadgeColor::GraySecondary)),
                ],
            )
            .note("The common words have their own colors. For another word, take the secondary blue unless its meaning asks for a different color."),
            section("From files", files.iter().map(|(name, path)| still(*name, icon(path.clone()))).collect())
                .note("The user's own SVG or PNG file, by its whole path. A file beside it whose name ends with _dark is for dark themes."),
            section("Common icons", shown).note("jolt-icons has them all, in crates/jolt-icons/icons."),
        ]
    })
}
