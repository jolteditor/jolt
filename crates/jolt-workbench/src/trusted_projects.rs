// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/trustedProjects/impl/TrustedProjectsStartupDialog.kt.

//! The question whether a project is trusted, a popup of "Safe Mode" in the toolbar. IntelliJ asks in a dialog before the project
//! opens; in Jolt a project opens in safe mode at once, and the answer can wait. The check box for the projects beside it is IntelliJ's.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Window, div, px, size,
};
use jolt_git::LinkedWorktree;
use jolt_settings::trusted_projects;
use jolt_ui::button::{self, Button};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::component_popup::ComponentPopup;
use jolt_ui::current_theme::{popup, window as window_theme};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::strings::shorten_text_with_symbol;
use jolt_ui::text_metrics::{TextSource, java_advances_width, java_text_width};
use jolt_ui::wrapped_text::{self, Run, WrappedText};
use jolt_ui::{ActiveTheme as _, popup_window};

use crate::project_widget::path_to_display;

/// What the popup says of a project, and of a worktree, which can have the branch of someone else.
struct Texts {
    title: &'static str,
    text: &'static str,
    /// `untrusted.project.dialog.trust.button`.
    trust: &'static str,
}

const PROJECT: Texts = Texts {
    title: "Trust this project?",
    text: "Settings in this folder can run code, such as build scripts. Git and language servers are disabled until you trust this \
           project.",
    trust: "Trust Project",
};
const WORKTREE: Texts = Texts {
    title: "Trust this worktree?",
    text: "Files on this branch can run code, such as build scripts. Git and language servers are disabled until you trust this \
           worktree.",
    trust: "Trust Worktree",
};
const STAY: &str = "Stay in Safe Mode";

/// What else can be trusted along with the project.
#[derive(Clone, Debug, PartialEq)]
enum Others {
    /// All projects in the folder it is in.
    Projects(PathBuf),
    /// All worktrees of the repository that it is one of, whose `folder` is here for its name, by the folder that those `share`.
    Worktrees { folder: PathBuf, shared: PathBuf },
}

/// The popup's width in Jolt's design, without a border.
const WIDTH: f32 = 440.;
/// `IntelliJSpacingConfiguration`: `horizontalDefaultGap` around the content and between two columns, and `verticalComponentGap`
/// below a component and above the next one.
const PADDING: f32 = 16.;
const VERTICAL_GAP: f32 = 6.;
const GAP: f32 = 2. * VERTICAL_GAP;
/// What shows of two buttons is that far apart, as on the page without a project.
const BUTTON_GAP: f32 = 8.;
/// How long the folder's name may be in the check box, and in the button.
const LONG_NAME: usize = 40;
const BUTTON_NAME: usize = 18;

/// The popup closed, with an answer or without one.
pub(crate) struct Closed;

pub(crate) struct TrustPopup {
    root: PathBuf,
    /// What there is to know about the project: what it is and the value.
    facts: Vec<(&'static str, SharedString)>,
    texts: &'static Texts,
    others: Option<Others>,
    trust_all: bool,
    check_box: FocusHandle,
    trust: FocusHandle,
    stay: FocusHandle,
    /// Whether nobody has asked for the popup.
    by_itself: bool,
}

/// Where everything goes, top to bottom.
struct Layout {
    title: f32,
    facts: Vec<f32>,
    /// Where the values start.
    values: f32,
    text: f32,
    check_box: f32,
    buttons: f32,
    height: f32,
}

/// `NioFiles.getFileName`: the folder's name, or the path of one without a name.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

fn short_name(path: &Path, length: usize) -> String {
    shorten_text_with_symbol(&file_name(path), length, 0, "\u{2026}")
}

impl Others {
    fn new(root: &Path) -> Option<Self> {
        match LinkedWorktree::at(root) {
            Some(worktree) => {
                let folder = worktree.main_folder();
                let shared = worktree.shared?;
                // Those of a bare repository are often in the same folder as a hidden one with it.
                let is_hidden = shared.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'));
                let bare = if is_hidden { shared.parent().unwrap_or(&shared) } else { &shared };
                Some(Self::Worktrees { folder: folder.unwrap_or_else(|| bare.to_owned()), shared })
            }
            None => trusted_projects::offered_location(root).map(|location| Self::Projects(location.to_owned())),
        }
    }

    fn folder(&self) -> &Path {
        let (Self::Projects(folder) | Self::Worktrees { folder, .. }) = self;
        folder
    }

    /// The check box's text (`untrusted.project.warning.trust.location.checkbox`), and the part of it in bold.
    fn check_box_text(&self) -> (String, Range<usize>) {
        let name = format!("'{}'", short_name(self.folder(), LONG_NAME));
        let (before, after) = match self {
            Self::Projects(_) => ("Trust all projects in ", " folder"),
            Self::Worktrees { .. } => ("Trust all worktrees of ", ", including new ones"),
        };
        (format!("{before}{name}{after}"), before.len()..before.len() + name.len())
    }

    /// The button's text once they are to be trusted too.
    fn trust_text(&self) -> SharedString {
        match self {
            Self::Projects(location) => format!("Trust '{}' Folder", short_name(location, BUTTON_NAME)).into(),
            Self::Worktrees { .. } => "Trust All Worktrees".into(),
        }
    }
}

/// Where the pointer shows the folder's path over a check box `width` wide, across it
/// (`TooltipMouseAdapter`): over the quoted name, going by the character at the pointer as if all
/// were as wide, in a text measured in the label font.
fn tooltip_range(text: &str, name: Range<usize>, width: f32, text_width: f32) -> Range<f32> {
    let left = width - text_width - (checkbox::INSETS.1 + checkbox::INSETS.3);
    let character = text_width / text.encode_utf16().count() as f32;
    let index = |byte: usize| text[..byte].encode_utf16().count() as f32;
    // `ceil(x / character)` from the first quote's index to the last one's.
    let (first, last) = (index(name.start), index(name.end) - 1.);
    left + (first - 1.) * character..left + last * character
}

/// The address of a remote as people know it, without how it is reached and who by. None for one that could show as something else.
fn shown_remote(url: &str) -> Option<String> {
    // What turns the direction of writing.
    let is_hidden = |c: char| c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}');
    if url.is_empty() || url.contains(is_hidden) {
        return None;
    }
    let without_user = |address: &str| {
        let host = address.find('/').unwrap_or(address.len());
        address[address[..host].rfind('@').map_or(0, |at| at + 1)..].to_owned()
    };
    let shown = match url.split_once("://") {
        Some(("file", path)) => return Some(path.to_owned()),
        Some((_, address)) => without_user(address),
        // `user@host:path`, unless it is a folder.
        None => match url.split_once(':') {
            Some((host, path)) if !host.contains(['/', '\\']) && host.len() > 1 => {
                format!("{}/{}", without_user(host), path.trim_start_matches('/'))
            }
            _ => return Some(url.to_owned()),
        },
    };
    let shown = shown.trim_end_matches('/');
    Some(shown.strip_suffix(".git").unwrap_or(shown).to_owned())
}

impl EventEmitter<Closed> for TrustPopup {}

impl Focusable for TrustPopup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        // What the user is typing as it opens can't trust the project then.
        if self.by_itself { self.stay.clone() } else { self.trust.clone() }
    }
}

impl TrustPopup {
    pub fn new(root: PathBuf, by_itself: bool, cx: &mut Context<Self>) -> Self {
        let is_worktree = LinkedWorktree::at(&root).is_some();
        let repository = jolt_git::Repository::locate(&root);
        let branch = repository.as_ref().filter(|_| is_worktree).and_then(|repository| repository.current_branch());
        // The folder's own settings say so: nobody has looked whether it is true.
        let remote = repository.as_ref().and_then(|repository| shown_remote(&repository.written_remote()?));
        let mut facts: Vec<(_, SharedString)> = branch.map(|branch| ("Branch", branch.into())).into_iter().collect();
        facts.push(("Folder", path_to_display(&root).into()));
        facts.extend(remote.map(|remote| ("Git remote", remote.into())));
        Self {
            texts: if is_worktree { &WORKTREE } else { &PROJECT },
            others: Others::new(&root),
            root,
            facts,
            trust_all: false,
            check_box: cx.focus_handle(),
            trust: cx.focus_handle(),
            stay: cx.focus_handle(),
            by_itself,
        }
    }

    /// Opens it at `place` in `parent`, or in the middle of it.
    pub fn open(this: &gpui::Entity<Self>, place: Option<Point<Pixels>>, parent: &mut Window, cx: &mut App) {
        let border = popup_window::default_content_border(cx);
        let inset = 2. * popup_window::border_inset(border);
        let size = size(WIDTH + inset, this.read(cx).layout(cx, cx).height + inset);
        let origin = match place {
            Some(place) => popup_window::shown_at(parent.bounds().origin + place, border),
            None => popup_window::centered(parent.bounds(), size, cx),
        };
        let popup = ComponentPopup {
            bounds: Bounds::new(popup_window::fitted(origin, size, parent, cx), size.map(px)),
            // It can stay while the user looks elsewhere who made the project.
            stays_when_inactive: true,
            dismissed: || Closed,
            closes: |_| true,
        };
        jolt_ui::component_popup::show(this.clone(), popup, parent, cx);
    }

    fn run(text: SharedString, weight: FontWeight, color: Hsla, cx: &App) -> Vec<Run> {
        vec![Run::new(text, gpui::Font { weight, ..jolt_ui::fonts::ui_font(&cx.theme().ui_font_family) }, color)]
    }

    fn foreground(cx: &App) -> Hsla {
        cx.theme().color_or("Label.foreground", 0xD1D3D9)
    }

    fn layout(&self, window: &impl TextSource, cx: &App) -> Layout {
        let font_size = cx.theme().ui_font_size;
        let height = |text: SharedString, weight: FontWeight, width: f32| {
            let run = Self::run(text, weight, Self::foreground(cx), cx);
            wrapped_text::height(&wrapped_text::layout(&run, width, font_size, true, window, cx))
        };
        let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
        let names = self.facts.iter().map(|(name, _)| f32::from(java_advances_width(name, &font, font_size, window)));
        let values = PADDING + names.fold(0., f32::max).ceil() + PADDING;
        let title = PADDING;
        let mut next = title + height(self.texts.title.into(), FontWeight::BOLD, WIDTH - 2. * PADDING) + GAP;
        let facts = self.facts.iter().map(|(_, value)| {
            let top = next;
            next += height(value.clone(), FontWeight::NORMAL, WIDTH - PADDING - values) + VERTICAL_GAP;
            top
        });
        let facts = facts.collect();
        let text = next + GAP - VERTICAL_GAP;
        let mut bottom = text + height(self.texts.text.into(), FontWeight::NORMAL, WIDTH - 2. * PADDING);
        // The check box and the buttons are placed by what shows of them, without their insets (`visualPaddings`).
        let check_box = bottom + GAP - checkbox::INSETS.0;
        if self.others.is_some() {
            bottom = check_box + checkbox::HEIGHT - checkbox::INSETS.2;
        }
        let buttons = bottom + GAP - button::INSETS;
        Layout { title, facts, values, text, check_box, buttons, height: buttons + button::height(cx) - button::INSETS + PADDING }
    }

    /// Says whether the project is trusted.
    fn answer(&mut self, trusted: bool, cx: &mut Context<Self>) {
        trusted_projects::set_trusted(&self.root, trusted, cx);
        match self.others.as_ref().filter(|_| trusted && self.trust_all) {
            Some(Others::Projects(folder)) => trusted_projects::add_location(folder, cx),
            Some(Others::Worktrees { shared, .. }) => trusted_projects::set_worktrees_trusted(shared, true, cx),
            None => {}
        }
        cx.emit(Closed);
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let on_button = self.trust.is_focused(window) || self.stay.is_focused(window);
        match event.keystroke.key.as_str() {
            // `AbstractPopup`'s cancel key.
            "escape" => cx.emit(Closed),
            "tab" if modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            "left" | "right" if on_button => {
                let other = if self.trust.is_focused(window) { &self.stay } else { &self.trust };
                window.focus(other, cx);
            }
            "enter" => self.answer(!self.stay.is_focused(window), cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The check box with the tooltip over the folder's name.
    fn render_check_box(&self, others: &Others, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, name) = others.check_box_text();
        let width = CheckBox::width_with_bold(&text, name.clone(), window, cx);
        let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
        let plain = java_text_width(&text, &font, cx.theme().ui_font_size, window);
        let over = tooltip_range(&text, name.clone(), width, plain);
        let this = cx.weak_entity();
        let check_box = CheckBox::new("trust-location", text, self.trust_all).bold(name).focus_handle(self.check_box.clone()).on_toggle(
            move |checked, _, cx| {
                this.update(cx, |this, cx| {
                    this.trust_all = checked;
                    cx.notify();
                })
                .ok();
            },
        );
        let area = div().id("trust-location-name").absolute().top_0().left(px(over.start)).w(px(over.end - over.start)).h_full();
        let path = SharedString::from(others.folder().display().to_string());
        div().relative().child(check_box).child(HelpTooltip::new(path).install_on(area, "trust-location-name", window, cx))
    }
}

impl Render for TrustPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.layout(window, cx);
        let check_box = self.others.clone().map(|others| {
            let check_box = self.render_check_box(&others, window, cx);
            div().absolute().left(px(PADDING - checkbox::INSETS.1)).top(px(layout.check_box)).child(check_box)
        });
        let with_others = self.others.as_ref().filter(|_| self.trust_all).map(Others::trust_text);
        let trust = Button::new("trust", with_others.unwrap_or(self.texts.trust.into()));
        let trust =
            trust.default_button(true).focus_handle(self.trust.clone()).on_click(cx.listener(|this, _, _, cx| this.answer(true, cx)));
        let stay = Button::new("stay", STAY).focus_handle(self.stay.clone()).on_click(cx.listener(|this, _, _, cx| this.answer(false, cx)));
        let buttons = div().absolute().left(px(PADDING - button::INSETS)).top(px(layout.buttons)).flex();
        let buttons = buttons.gap(px(BUTTON_GAP - 2. * button::INSETS)).child(trust).child(stay);
        let (foreground, muted) = (Self::foreground(cx), window_theme::info_foreground(cx.theme()));
        let font_size = cx.theme().ui_font_size;
        let text = |text: SharedString, weight: FontWeight, color: Hsla, left: f32, top: f32| {
            let shown = WrappedText::new(Self::run(text, weight, color, cx), WIDTH - PADDING - left, font_size).break_words();
            div().absolute().left(px(left)).top(px(top)).child(shown)
        };
        let facts = self.facts.iter().zip(&layout.facts).flat_map(|((name, value), &top)| {
            [
                text((*name).into(), FontWeight::NORMAL, muted, PADDING, top),
                text(value.clone(), FontWeight::NORMAL, foreground, layout.values, top),
            ]
        });
        let content = div()
            .relative()
            .size_full()
            .bg(popup::background(cx.theme()))
            .font(jolt_ui::fonts::ui_font(&cx.theme().ui_font_family))
            .capture_key_down(cx.listener(Self::key_pressed))
            .child(text(self.texts.title.into(), FontWeight::BOLD, foreground, PADDING, layout.title))
            .children(facts)
            .child(text(self.texts.text.into(), FontWeight::NORMAL, foreground, PADDING, layout.text))
            .children(check_box)
            .child(buttons);
        popup_window::bordered(popup_window::default_content_border(cx), content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_folder_names_are_shortened() {
        let long = Others::Projects("/home/a-folder-with-a-name-well-past-forty-characters-long".into());
        let (text, name) = long.check_box_text();
        assert_eq!(&text[name], "'a-folder-with-a-name-well-past-forty-ch\u{2026}'");
        assert_eq!(long.trust_text(), "Trust 'a-folder-with-a-n\u{2026}' Folder");
    }

    #[test]
    fn a_worktree_offers_the_others_of_its_repository() {
        let folder = tempfile::tempdir().expect("a folder");
        let folder = dunce::canonicalize(folder.path()).expect("its path");
        for (bare, side, name) in [(false, "app", "app"), (true, "store/.bare", "store"), (true, "lib.git", "lib.git")] {
            let repository = folder.join(side);
            let shared = if bare { repository } else { repository.join(".git") };
            let own = shared.join("worktrees/side");
            std::fs::create_dir_all(&own).expect("a folder");
            let worktree = folder.join(format!("{name}-side"));
            std::fs::create_dir(&worktree).expect("a folder");
            let write = |path: PathBuf, text: String| std::fs::write(path, text).expect("it is written");
            write(shared.join("config"), format!("[core]\n\tbare = {bare}\n"));
            write(own.join("commondir"), "../..\n".into());
            write(own.join("gitdir"), format!("{}\n", worktree.join(".git").display()));
            write(worktree.join(".git"), format!("gitdir: {}\n", own.display()));
            let others = Others::new(&worktree).expect("its repository");
            assert_eq!(others.check_box_text().0, format!("Trust all worktrees of '{name}', including new ones"));
            assert!(matches!(others, Others::Worktrees { shared: known, .. } if known == shared));
        }
        assert_eq!(Others::new(&folder.join("app")), Some(Others::Projects(folder)));
    }

    #[test]
    fn the_root_folder_is_named_by_its_path() {
        assert_eq!(Others::Projects("/".into()).check_box_text().0, "Trust all projects in '/' folder");
    }

    #[test]
    fn the_tooltip_shows_over_the_quoted_name() {
        // Ten pixels a character, 28 before the text and none lost to bold.
        let (text, name) = Others::Projects("/x/ab".into()).check_box_text();
        let text_width = text.len() as f32 * 10.;
        let range = tooltip_range(&text, name.clone(), 28. + text_width, text_width);
        assert_eq!(range, 24. + (name.start as f32 - 1.) * 10. ..24. + (name.end as f32 - 1.) * 10.);
    }

    #[test]
    fn remotes_show_without_how_they_are_reached() {
        for url in ["https://me:secret@example.com/lab/app.git", "git@example.com:lab/app.git", "ssh://git@example.com/lab/app/"] {
            assert_eq!(shown_remote(url).as_deref(), Some("example.com/lab/app"), "{url}");
        }
        assert_eq!(shown_remote("https://example.com/a@b/app").as_deref(), Some("example.com/a@b/app"));
        assert_eq!(shown_remote("../shared/app").as_deref(), Some("../shared/app"));
        assert_eq!(shown_remote("C:\\shared\\app").as_deref(), Some("C:\\shared\\app"));
        assert_eq!(shown_remote("https://example.com/\u{202E}ppa"), None);
        assert_eq!(shown_remote(""), None);
    }
}
