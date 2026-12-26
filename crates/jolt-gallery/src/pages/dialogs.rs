//! Dialogs, and the forms in them.

use gpui::{App, AppContext as _, Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px, size};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogWrapper};
use jolt_ui::form::{self, BorderedField};
use jolt_ui::form_layout::{self, Cell, Row};
use jolt_ui::input_dialog::InputDialogOptions;
use jolt_ui::input_popup::{self, InputMessage, InputPopup};
use jolt_ui::progress_bar::{self, ProgressBar};
use jolt_ui::progress_dialog::ProgressDialog;
use jolt_ui::spinning_icon::SpinningIcon;
use jolt_ui::titled_separator::{CollapsibleSeparator, TitledSeparator};
use jolt_ui::{ActiveTheme as _, current_theme, fonts};

use super::{kept, set, text_field};
use crate::gallery::{Content, say};
use crate::specimen::{control, opened, section, still};

struct Message(&'static str);

impl Render for Message {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let text = div().font(fonts::ui_font(&theme.ui_font_family)).text_size(theme.ui_font_size);
        text.text_color(current_theme::window::foreground(theme)).child(self.0)
    }
}

pub fn dialogs(_: &mut Window, cx: &mut App) -> Content {
    let host = cx.new(|_| ProgressHost::default());
    let shown = host.clone();
    Content::new(move |_, _| {
        let host = shown.clone();
        let progress = opened("Dialog", move |_, window, cx| {
            let closing = host.clone();
            let dialog = ProgressDialog::open("Formatting", move |cx| closing.update(cx, |host, cx| host.close(cx)), window, cx);
            dialog.update(cx, |dialog, cx| dialog.update("src/main.rs", "12 of 40 files", Some(0.3), cx));
            host.update(cx, |host, cx| {
                host.dialog = Some(dialog);
                cx.notify();
            });
        });
        let dialog = |name: &'static str, error: bool| {
            opened(name, move |_, window, cx| {
                let content = cx.new(|_| Message("The dialog's content, which its owner draws."));
                let options = DialogOptions {
                    buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK").enabled_when(move |_| !error)],
                    help: true,
                    error: error.then(|| std::rc::Rc::new(|_: &App| Some("Name is empty".into())) as _),
                    modal: false,
                    ..DialogOptions::new("Edit Remote", content, size(340., 60.))
                };
                DialogWrapper::open(options, window, |result, cx| say(format!("Closed the dialog: {result:?}"), cx), cx);
            })
        };
        let alert = |name: &'static str, icon: AlertIcon, message: &'static str, options: &'static [&'static str], ask: bool| {
            opened(name, move |_, window, cx| {
                let options = AlertOptions {
                    title: name.into(),
                    message: message.into(),
                    options: options.iter().map(|text| (*text).into()).collect(),
                    default: 0,
                    icon,
                    do_not_ask: ask.then(|| "Don't ask again".into()),
                    help: false,
                };
                AlertDialog::show(options, window, |result, cx| say(format!("Closed the dialog: {result:?}"), cx), cx);
            })
        };
        let input = opened("With a field", |_, window, cx| {
            InputDialogOptions::new("Rename Branch", "New name:")
                .initial("gallery")
                .comment(Some("The remote branch keeps its name.".into()))
                .show(window, |result, cx| say(format!("Closed the dialog: {result:?}"), cx), cx);
        });
        vec![
            section("Dialogs", vec![dialog("Regular", false), dialog("With an error", true)]),
            section(
                "Messages",
                vec![
                    alert("Delete File", AlertIcon::Question, "Delete file \"main.rs\"?", &["Delete", "Cancel"], true),
                    alert("Update Finished", AlertIcon::Information, "All files are up-to-date.", &["OK"], false),
                    alert("Unsaved Changes", AlertIcon::Warning, "The changes will be lost.", &["Discard", "Keep", "Cancel"], false),
                    alert("Cannot Save", AlertIcon::Error, "There is no space left on the disk.", &["OK"], false),
                ],
            ),
            section("Input", vec![input]),
            section("Progress, over the window", vec![progress]).note("Until it ends, nothing else in the window can be used."),
        ]
    })
    .over(host)
}

pub fn input_popup(_: &mut Window, _: &mut App) -> Content {
    Content::new(|_, _| {
        let popup = |name: &'static str, text: &'static str| {
            opened(name, move |_, window, cx| {
                let validate = |name: &str| match name {
                    "main.rs" => Some(InputMessage::Error("A file with this name exists".into())),
                    name if name.starts_with('.') => Some(InputMessage::Warning("The file will be hidden".into())),
                    _ => None,
                };
                let popup = cx.new(|cx| InputPopup::new("New File", true, validate, cx));
                if !text.is_empty() {
                    popup.update(cx, |popup, cx| popup.initial_value(text, cx));
                }
                input_popup::show(popup, window, cx);
            })
        };
        vec![section("Name of a new item", vec![popup("Empty", ""), popup("With a name", "lib.rs")]).note("The name main.rs is taken.")]
    })
}

pub fn forms(_: &mut Window, cx: &mut App) -> Content {
    let (name, url) = (text_field("origin", cx), text_field("git@github.com:jolteditor/jolt.git", cx));
    let method = cx.new(|cx| ComboBox::new(vec!["Merge".into(), "Rebase".into()], 0, cx));
    let (fetch, sign, expanded) = (kept(true), kept(false), kept(true));
    Content::new(move |window, cx| {
        let checkbox = |id: &'static str, text: &'static str, value: &std::rc::Rc<std::cell::Cell<bool>>, window: &Window, cx: &App| {
            let value = value.clone();
            let checkbox = CheckBox::new(id, text, value.get()).on_toggle(move |on, window, _| set(&value, on, window));
            Cell::checkbox(checkbox, CheckBox::width(text, window, cx))
        };
        let (short, long) = (form::field_width(15, window, cx), form::field_width(30, window, cx));
        let combo = method.read(cx).preferred_width(window, cx);
        let test = Button::new("test", "Test");
        let rows = vec![
            Row::group("Remote"),
            Row::labeled("Name:", vec![Cell::field(BorderedField::new(name.clone(), short), short)]),
            Row::labeled(
                "URL:",
                vec![
                    Cell::field(BorderedField::new(url.clone(), long), long),
                    Cell::button(test, "Test", Button::width("Test", window, cx)),
                ],
            ),
            Row::comment("Where the branches are pushed to.", false),
            Row::group("Update"),
            Row::labeled("Method:", vec![Cell::combo(method.clone(), combo)]),
            Row::new(vec![checkbox("fetch", "Fetch in the background", &fetch, window, cx)]),
            Row::new(vec![checkbox("sign", "Sign commits", &sign, window, cx)]).indent(1),
            Row::new(vec![Cell::link("more", "More settings…", |_, _, cx| say("Pressed More settings…", cx), window, cx)]),
        ];
        let (form, width, height) = form_layout::layout(rows, Some(520.), window, cx);
        let separator = {
            let expanded = expanded.clone();
            CollapsibleSeparator::new("collapsible", "Advanced", expanded.get(), 300., move |on, window, _| set(&expanded, on, window))
        };
        vec![
            section("Form", vec![still("Rows", div().relative().w(px(width)).h(px(height)).child(form))]),
            section(
                "Group titles",
                vec![
                    still("Separator", TitledSeparator::new("General").render(300., window, cx)),
                    control("Collapsible", div().w(px(300.)).child(separator)),
                ],
            ),
        ]
    })
}

pub fn progress(_: &mut Window, cx: &mut App) -> Content {
    let mut bar = |value: Option<i32>| {
        cx.new(|cx| {
            let mut bar = ProgressBar::default();
            bar.set_value(value, cx);
            bar
        })
    };
    let bars = [("At the start", Some(0)), ("Under way", Some(40)), ("Done", Some(100)), ("Unknown", None)]
        .map(|(name, value)| (name, bar(value)));
    let spinning = cx.new(|_| SpinningIcon::default());
    Content::new(move |_, _| {
        let bars = bars.iter().map(|(name, bar)| still(*name, div().w(px(progress_bar::PREFERRED_WIDTH)).child(bar.clone()))).collect();
        vec![
            section("Progress bars", bars),
            section("Spinning icon", vec![still("Work going on", div().w(px(16.)).h(px(16.)).child(spinning.clone()))]),
        ]
    })
}

#[derive(Default)]
struct ProgressHost {
    dialog: Option<gpui::Entity<ProgressDialog>>,
}

impl ProgressHost {
    fn close(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }
}

impl Render for ProgressHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().absolute().inset_0().children(self.dialog.clone())
    }
}
