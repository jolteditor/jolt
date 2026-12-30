//! Dialogs, and the forms in them.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, FontWeight, Hsla, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px, rgb, size,
};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogWrapper};
use jolt_ui::editor_skeleton::EditorSkeleton;
use jolt_ui::form::{self, BorderedField};
use jolt_ui::form_layout::{self, Cell, Row};
use jolt_ui::input_dialog::InputDialogOptions;
use jolt_ui::input_popup::{self, InputMessage, InputPopup, InputPopupEvent, ItemKind, Suggestion};
use jolt_ui::loading_decorator::{LoadingDecorator, LoadingLayer, LoadingPlace};
use jolt_ui::mnemonic::MNEMONIC;
use jolt_ui::progress_bar::{self, ProgressBar, ProgressStatus};
use jolt_ui::progress_dialog::ProgressDialog;
use jolt_ui::shimmer_label::ShimmerLabel;
use jolt_ui::spinning_icon::SpinningIcon;
use jolt_ui::titled_separator::{CollapsibleSeparator, TitledSeparator};
use jolt_ui::wizard::{Wizard, WizardOptions, WizardStep};
use jolt_ui::{ActiveTheme as _, FontMetrics, current_theme, fonts, icon};

use super::{kept, set, text_field};
use crate::gallery::{Content, say};
use crate::specimen::{control, opened, section, still};

struct Message(&'static str);

impl Render for Message {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let text = div().font(fonts::ui_font(&theme.ui_font_family)).text_size(theme.ui_font_size);
        let text = text.text_color(current_theme::window::foreground(theme)).line_height(metrics.line_height());
        text.flex().child(div().mt(metrics.top_for_baseline(metrics.ascent)).child(self.0))
    }
}

const LINKED: &str = "<html>The files have changed. See <a href=\"https://example.org\">the page</a> for how to <b>merge</b> them.</html>";
const LONG: &str = "Line 1\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6\nLine 7\nLine 8\nLine 9\nLine 10\nLine 11\nLine 12\nLine 13\nLine 14\nLine 15\n\
    Line 16\nLine 17\nLine 18\nLine 19\nLine 20";

pub fn dialogs(_: &mut Window, cx: &mut App) -> Content {
    let host = cx.new(|_| ProgressHost::default());
    let shown = host.clone();
    Content::new(move |_, _| {
        let host = shown.clone();
        let shown = host.clone();
        let to_the_end = opened("Without Cancel", move |_, window, cx| {
            let dialog = ProgressDialog::open_to_the_end("Collapsing Linear Branches\u{2026}", window, cx);
            shown.update(cx, |host, cx| {
                host.dialog = Some(dialog);
                cx.notify();
            });
            // Nothing else can close it.
            let host = shown.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
                cx.update(|cx| host.update(cx, |host, cx| host.close(cx)));
            })
            .detach();
        });
        let progress = opened("Dialog", move |_, window, cx| {
            let closing = host.clone();
            let dialog = ProgressDialog::open("Formatting", move |cx| closing.update(cx, |host, cx| host.close(cx)), window, cx);
            dialog.update(cx, |dialog, cx| dialog.update("src/main.rs", "12 of 40 files", Some(0.3), cx));
            host.update(cx, |host, cx| {
                host.dialog = Some(dialog);
                cx.notify();
            });
        });
        let dialog = |name: &'static str, error: bool, options: &'static [&'static str]| {
            opened(name, move |_, window, cx| {
                let ok = DialogButton::default("OK").enabled_when(move |_| !error);
                let ok = options.iter().fold(ok, |ok, option| ok.option(*option, |_| true));
                let content = cx.new(|_| Message("The dialog's content, which its owner draws."));
                let options = DialogOptions {
                    buttons: vec![DialogButton::new("Cancel"), ok],
                    help: Some("remotes"),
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
                    help: matches!(icon, AlertIcon::Warning).then_some("unsaved changes"),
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
        let asks = opened("With an icon", |_, window, cx| {
            InputDialogOptions::new("Create New Item", "New name:").question().initial("gallery").show(
                window,
                |result, cx| say(format!("Closed the dialog: {result:?}"), cx),
                cx,
            );
        });
        vec![
            section(
                "Dialogs",
                vec![
                    dialog("Regular", false, &[]),
                    dialog("With an error", true, &[]),
                    dialog("With more behind OK", false, &["OK and Fetch", "OK and Push"]),
                ],
            ),
            section(
                "Messages",
                vec![
                    alert("Delete File", AlertIcon::Question, "Delete file \"main.rs\"?", &["Delete", "Cancel"], true),
                    alert("Update Finished", AlertIcon::Information, "All files are up-to-date.", &["OK"], false),
                    alert("Unsaved Changes", AlertIcon::Warning, "The changes will be lost.", &["Discard", "Keep", "Cancel"], false),
                    alert("Cannot Save", AlertIcon::Error, "There is no space left on the disk.", &["OK"], false),
                    alert("Files Changed", AlertIcon::Information, LINKED, &["OK"], false),
                    alert("Long Message", AlertIcon::Information, LONG, &["OK", "Cancel"], false),
                ],
            ),
            section("Input", vec![input, asks]),
            section("Progress, over the window", vec![progress, to_the_end]).note("Until it ends, nothing else in the window can be used."),
        ]
    })
    .over(host)
}

pub fn input_popup(_: &mut Window, _: &mut App) -> Content {
    Content::new(|_, _| {
        let popup = |name: &'static str, text: &'static str| {
            opened(name, move |_, window, cx| {
                let validate = |name: &str, _: &App| match name {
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
        let taken = |name: &str, _: &App| (name == "index.html").then(|| InputMessage::Error("A file with this name exists".into()));
        let kinds = |name: &'static str, kinds: fn() -> Vec<ItemKind>, chosen: &'static str| {
            opened(name, move |_, window, cx| {
                let popup = cx.new(|cx| InputPopup::new("New File", false, taken, cx).with_kinds(kinds(), Some(chosen), cx));
                show_new_item(popup, window, cx);
            })
        };
        let of_files = || {
            vec![
                ItemKind::new("text", "Text file").icon("expui/fileTypes/text.svg"),
                ItemKind::new("html", "HTML file").icon("expui/fileTypes/html.svg").usual_name("index.html"),
                ItemKind::new("json", "JSON file").icon("expui/fileTypes/json.svg"),
                ItemKind::new("none", "Without an icon"),
            ]
        };
        let many =
            || (1..=12).map(|kind| ItemKind::new(format!("k{kind}"), format!("Kind {kind}")).icon("expui/fileTypes/text.svg")).collect();
        let suggestions = |name: &'static str| {
            opened(name, |_, window, cx| {
                let all = [("src", "Source"), ("examples", "Source"), ("tests", "Test"), ("benches", "Test")].map(|(name, source)| {
                    let icon = if source == "Source" { "expui/nodes/sourceRoot.svg" } else { "expui/nodes/testRoot.svg" };
                    Suggestion { name: name.into(), icon: Some(icon.into()), source: format!("{source} folders").into() }
                });
                let popup = cx.new(|cx| InputPopup::new("New Directory", true, |_, _| None, cx).with_suggestions(all.into(), cx));
                show_new_item(popup, window, cx);
            })
        };
        vec![
            section("Name of a new item", vec![popup("Empty", ""), popup("With a name", "lib.rs")]).note("The name main.rs is taken."),
            section(
                "Name and kind of a new item",
                vec![
                    kinds("Kinds", of_files, "text").typed_keys(&["down"]),
                    kinds("Taken", of_files, "text").typed_keys(&["down", "enter"]),
                    kinds("Without an icon", of_files, "none"),
                    kinds("Many kinds", many, "k11").typed_keys(&["down"]),
                    kinds("One kind", || vec![ItemKind::new("text", "Text file").icon("expui/fileTypes/text.svg")], "text"),
                ],
            )
            .note("Up and Down choose the kind while the field has the focus. An HTML file is usually called index.html, which is taken."),
            section(
                "Path of a new folder",
                vec![
                    suggestions("Suggestions").typed_keys(&["down"]),
                    suggestions("Several chosen").typed_keys(&["down", "shift-down", "shift-down"]),
                    suggestions("Found").typed("es"),
                    suggestions("Nothing found").typed("zz"),
                ],
            )
            .note("With Shift the keys choose several folders at once."),
        ]
    })
}

/// Shows the popup, and says what it is answered with.
fn show_new_item(popup: Entity<InputPopup>, window: &mut Window, cx: &mut App) {
    cx.subscribe(&popup, |popup, event, cx| {
        if let InputPopupEvent::Applied(name) = event {
            let (kind, folders) = (popup.read(cx).kind(cx), popup.read(cx).suggestions(cx));
            say(
                match kind {
                    Some(kind) => format!("Created {name} from {kind}"),
                    None if folders.is_empty() => format!("Created {name}"),
                    None => format!("Created {}", folders.join(", ")),
                },
                cx,
            );
        }
    })
    .detach();
    input_popup::show(popup, window, cx);
}

pub fn forms(_: &mut Window, cx: &mut App) -> Content {
    let (name, url) = (text_field("origin", cx), text_field("git@github.com:jolteditor/jolt.git", cx));
    let method = cx.new(|cx| ComboBox::new(vec!["Merge".into(), "Rebase".into()], 0, cx));
    let file = text_field("changes.patch", cx);
    let (fetch, sign, expanded, to_clipboard) = (kept(true), kept(false), kept(true), kept(false));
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
        let radio = |id: &'static str, text: &'static str, value: bool| {
            let kept = to_clipboard.clone();
            let radio = CheckBox::radio(id, text, to_clipboard.get() == value).on_toggle(move |_, window, _| set(&kept, value, window));
            Cell::checkbox(radio, CheckBox::width(text, window, cx))
        };
        let headed = vec![
            Row::headed(radio("to-file", "To file:", false), vec![Cell::field(BorderedField::new(file.clone(), short), short)]),
            Row::new(vec![radio("to-clipboard", "To clipboard", true)]),
            Row::labeled("Name:", vec![Cell::field(BorderedField::new(name.clone(), short), short)]),
        ];
        let (headed, headed_width, headed_height) = form_layout::layout(headed, None, window, cx);
        let headed = div().relative().w(px(headed_width)).h(px(headed_height)).child(headed);
        let (form, width, height) = form_layout::layout(rows, Some(520.), window, cx);
        let separator = {
            let expanded = expanded.clone();
            CollapsibleSeparator::new("collapsible", "Advanced", expanded.get(), 300., move |on, window, _| set(&expanded, on, window))
        };
        vec![
            section(
                "Form",
                vec![still("Rows", div().relative().w(px(width)).h(px(height)).child(form)), still("A radio button for a label", headed)],
            ),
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

/// Something being loaded, `height` high, with this over it.
fn loaded(height: f32, over: impl IntoElement, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let label = div().mt(metrics.top_for_baseline(metrics.ascent)).line_height(metrics.line_height()).child("What is being loaded");
    let label = label.font(fonts::ui_font(&theme.ui_font_family)).text_size(theme.ui_font_size);
    let label = label.text_color(current_theme::window::foreground(theme));
    div().relative().flex().w(px(300.)).h(px(height)).child(label).child(over)
}

pub fn loading(_: &mut Window, cx: &mut App) -> Content {
    use LoadingPlace::{BarAtBottom, BarAtTop, Corner, Middle, Top};
    let with_value = cx.new(|cx| {
        let mut decorator = LoadingDecorator::new(BarAtTop, cx);
        decorator.set_progress(Some(40), cx);
        decorator.start(cx);
        decorator
    });
    let mut start = |place, change: fn(LoadingDecorator) -> LoadingDecorator| {
        cx.new(|cx| {
            let mut decorator = change(LoadingDecorator::new(place, cx));
            decorator.start(cx);
            decorator
        })
    };
    let overlays = [
        ("Usual", 120., start(Middle, |decorator| decorator)),
        ("Text of its own", 120., start(Middle, |decorator| decorator.text(Some("Reading the log\u{2026}".into())))),
        ("Without a text", 120., start(Middle, |decorator| decorator.text(None))),
        ("Over a background", 120., start(Middle, |decorator| decorator.covers(true))),
        ("Over a grayed picture", 120., start(Middle, |decorator| decorator.grays(true))),
        ("Too small", 40., start(Middle, |decorator| decorator)),
        ("At the end of a preview", 120., start(Corner, |decorator| decorator)),
        ("Along the top", 120., start(Top, |decorator| decorator)),
        ("A bar along the top", 120., start(BarAtTop, |decorator| decorator)),
        ("A bar along the bottom", 120., start(BarAtBottom, |decorator| decorator)),
        ("A bar with a value", 120., with_value),
    ];
    let fading_bar = cx.new(|_| ProgressBar::default().thickness(2.).flat_ends());
    let tried = cx.new(|cx| LoadingDecorator::new(Middle, cx).delay(Duration::from_millis(300)));
    Content::new(move |_, cx| {
        let mut shown: Vec<_> = overlays.iter().map(|(name, height, overlay)| still(*name, loaded(*height, overlay.clone(), cx))).collect();
        let fading = |place| loaded(120., LoadingLayer::new(place, None).opacity(0.5), cx);
        shown.push(still("Fading out", fading(Middle)));
        shown.push(still("Fading out at the end", fading(Corner)));
        shown.push(still("Fading out along the top", fading(Top)));
        let bar = LoadingLayer::new(BarAtTop, None).bar(Some(fading_bar.clone())).opacity(0.5);
        shown.push(still("A bar fading out", loaded(120., bar, cx)));
        let hidden = LoadingLayer::new(Middle, None).opacity(0.5).covers(true);
        shown.push(still("Fading out over a grayed picture", loaded(120., hidden, cx)));
        let button = |id: &'static str, name: &'static str, act: fn(&mut LoadingDecorator, &mut Context<LoadingDecorator>)| {
            let tried = tried.clone();
            Button::new(id, name).on_click(move |_, _, cx| tried.update(cx, act))
        };
        let buttons =
            div().flex().child(button("start", "Load", LoadingDecorator::start)).child(button("stop", "Stop", LoadingDecorator::stop));
        let tried = div().flex().flex_col().gap(px(8.)).child(loaded(120., tried.clone(), cx)).child(buttons);
        vec![
            section("Loading overlay", shown),
            section("Try it", vec![still("After a moment, and fading out", tried)])
                .note("It waits 0.3 seconds here, so that what loads sooner doesn't flicker."),
        ]
    })
}

pub fn progress(_: &mut Window, cx: &mut App) -> Content {
    let mut bars = Vec::new();
    let mut bar = |name: &'static str, value: Option<i32>, bar: ProgressBar, set: &dyn Fn(&mut ProgressBar, &mut Context<ProgressBar>)| {
        let bar = cx.new(|cx| {
            let mut bar = bar;
            bar.set_value(value, cx);
            set(&mut bar, cx);
            bar
        });
        bars.push((name, bar));
    };
    let still_bar = || ProgressBar::default().still_at(5);
    for (name, value) in [("At the start", Some(0)), ("Under way", Some(40)), ("Done", Some(100)), ("Unknown", None)] {
        bar(name, value, ProgressBar::default(), &|_, _| ());
    }
    for (name, value) in [("At 1%", Some(1)), ("At 2%", Some(2)), ("At 3%", Some(3)), ("Unknown, standing still", None)] {
        bar(name, value, still_bar(), &|_, _| ());
    }
    for (name, unknown, status) in [
        ("Passed", "Passed, unknown", ProgressStatus::Passed),
        ("Warning", "Warning, unknown", ProgressStatus::Warning),
        ("Failed", "Failed, unknown", ProgressStatus::Failed),
    ] {
        bar(name, Some(70), still_bar(), &|bar, cx| bar.set_status(Some(status), cx));
        bar(unknown, None, still_bar(), &|bar, cx| bar.set_status(Some(status), cx));
    }
    let [green, yellow, red] = [0x55A76A, 0xF0A732, 0xE55765].map(|color| Hsla::from(rgb(color)));
    let parts = |bar: &mut ProgressBar, cx: &mut Context<ProgressBar>| bar.set_parts(vec![(3, green), (1, yellow), (1, red)], cx);
    bar("In parts", Some(60), still_bar(), &parts);
    bar("In parts, done", Some(100), still_bar(), &parts);
    bar("Thin, with flat ends", Some(40), still_bar().thickness(2.).flat_ends(), &|_, _| ());
    bar("Thin, with flat ends, unknown", None, still_bar().thickness(2.).flat_ends(), &|_, _| ());
    bar("Thick", Some(40), still_bar().thickness(10.), &|_, _| ());
    bar("Own colors", None, still_bar().colors([green, yellow]), &|_, _| ());
    let level = std::mem::take(&mut bars);
    let mut bar = |name: &'static str, value: Option<i32>, status: Option<ProgressStatus>| {
        let upright = cx.new(|cx| {
            let mut bar = ProgressBar::default().still_at(5).upright();
            bar.set_value(value, cx);
            bar.set_status(status, cx);
            bar
        });
        bars.push((name, upright));
    };
    bar("Upright", Some(40), None);
    bar("Upright, failed", Some(2), Some(ProgressStatus::Failed));
    bar("Upright, unknown", None, None);
    let spinning = cx.new(|_| SpinningIcon::default());
    let working = |id: &'static str| ShimmerLabel::new(id, "Analyzing the project\u{2026}");
    // As on Windows and Linux.
    let with_letter = |id: &'static str| ShimmerLabel::new(id, format!("A{MNEMONIC}nalyzing the project…")).with_letter_shown();
    let command = |id: &'static str| ShimmerLabel::new(id, "cargo build --release --locked").icon(icon("expui/fileTypes/shell.svg"));
    Content::new(move |_, _| {
        let level = level.iter().map(|(name, bar)| still(*name, div().w(px(progress_bar::PREFERRED_WIDTH)).child(bar.clone())));
        let bars = level.chain(bars.iter().map(|(name, bar)| still(*name, div().h(px(100.)).child(bar.clone())))).collect();
        vec![
            section("Progress bars", bars),
            section(
                "Labels of what goes on",
                vec![
                    still("The light comes in", working("in").at(0.1)),
                    still("A quarter later", working("later").at(0.35)),
                    still("In the middle", working("middle").at(0.5)),
                    still("The light goes out", working("out").at(0.9)),
                    still("With an icon", command("icon").at(0.5)),
                    still("Cut off", div().w(px(160.)).child(command("cut").room(160.).at(0.6))),
                    still("With a letter", with_letter("letter").at(0.5)),
                    still("With a letter, done", with_letter("letter, done").shimmering(false)),
                    still("Done", working("done").shimmering(false)),
                    still("Under way", working("under way")),
                ],
            )
            .note("The light passes once a second. All but the last stand still."),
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

/// What shows in place of an editor that takes long to load.
pub fn skeleton(_: &mut Window, cx: &mut App) -> Content {
    let at = |ms| EditorSkeleton::default().still_at(Duration::from_millis(ms));
    let kinds =
        [("Faded in", 640., 360., at(1000)), ("Fading in", 200., 120., at(500)), ("Half way through a pulse", 200., 120., at(1750))];
    let narrow = ("Without room for the text", 60., 80., at(1000));
    let shown = kinds.into_iter().chain([narrow]).map(|(name, width, height, skeleton)| (name, width, height, cx.new(|_| skeleton)));
    let shown: Vec<_> = shown.collect();
    let live = cx.new(|_| EditorSkeleton::default());
    Content::new(move |_, _| {
        let pane = |width: f32, height: f32| div().flex_none().w(px(width)).h(px(height));
        let stills = shown.iter().map(|(name, width, height, skeleton)| still(*name, pane(*width, *height).child(skeleton.clone())));
        vec![
            section("Pictures", stills.collect()),
            section("As it moves", vec![still("Fades in and pulses", pane(500., 200.).child(live.clone()))])
                .note("Starting the page over shows it from the start. It doesn't pulse with Save power on."),
        ]
    })
}

/// Something asked for in steps.
pub fn wizard(window: &mut Window, cx: &mut App) -> Content {
    let options = |steps| WizardOptions {
        title: "New Module".into(),
        steps,
        step_size: size(400., 200.),
        help: Some("new module"),
        next: None,
        previous: None,
    };
    let texts = ["Step 1", "Step 2", "Step 3"];
    let mut wizard = |count: usize, at: usize| {
        let steps = texts[..count].iter().map(|text| WizardStep::new(cx.new(|_| Message(text)))).collect();
        cx.new(|cx| {
            let mut wizard = Wizard::new(options(steps), window, cx);
            wizard.show(at, window, cx);
            wizard
        })
    };
    let shown =
        [("The first step", wizard(3, 0)), ("One between", wizard(3, 1)), ("The last one", wizard(3, 2)), ("Only one", wizard(1, 0))];
    Content::new(move |_, cx| {
        let whole = Wizard::size(size(400., 200.), cx);
        let stills = shown.iter().map(|(name, wizard)| {
            let pane = div().flex_none().w(px(whole.width)).h(px(whole.height)).bg(cx.theme().color_or("Panel.background", 0x191A1C));
            still(*name, pane.child(wizard.clone()))
        });
        let tried = opened("A dialog", move |_, window, cx| {
            let name = text_field("module", cx);
            let (filled, committed, focus) = (name.clone(), name.clone(), name.focus_handle(cx));
            let first = WizardStep::new(name).focus(focus).can_go_on(move |cx| !filled.read(cx).text().is_empty());
            let first = first.on_commit(move |_, _, cx| match committed.read(cx).text().contains(' ') {
                true => Err("The name has a space in it.".into()),
                false => Ok(()),
            });
            let mut last = |text| WizardStep::new(cx.new(|_| Message(text)));
            let steps = vec![first, last("The second step"), last("The last step")];
            Wizard::open(options(steps), window, |ended, cx| say(if ended { "Went through the steps" } else { "Cancelled" }, cx), cx);
        });
        vec![
            section("Steps", stills.collect()),
            section("In a window", vec![tried]).note("The first step needs a name, without a space in it."),
        ]
    })
}
