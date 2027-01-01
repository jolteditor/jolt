//! A control port for development and testing, built with the `debug-port` feature and enabled by
//! setting `JOLT_DEBUG_SOCKET` to a socket path, on Windows to a port of the computer itself. Each connection sends lines and
//! gets one reply line per command (`ok`, a value, or `error: ...`). Coordinates are window points.
//!
//! - `move X Y`, `down X Y [N]`, `up X Y [N]`, `click X Y [N]`: mouse input, N the click count;
//!   `move` while the button is down drags. `rclick X Y` opens a context menu.
//! - `filedrag X Y PATH ...`, `filedrag X Y`, `filedrop X Y`, `filedragend`: files from another program come over the window,
//!   move, are dropped, or leave it.
//! - `layer`: macOS backing layer geometry and placement during a resize.
//! - `cursor`: the cursor requested at the mouse position (the system cursor is absent from PNGs).
//! - `menubar NAME`, `group ID`, `perform ID`: inspect the native menu, inspect an action group,
//!   or dispatch a named action to the focused element.
//! - `tabs NAME JSON`: sets an option of the Editor Tabs page, by its key in the settings, without saving it (`tabs placement "bottom"`), or
//!   whether single clicks open preview tabs (`tabs preview true`). `tabs places` tells where the labels are, and where a dragged tab would go.
//! - `git NAME JSON`: sets an option of the Git page, by its key in the settings, without saving it.
//! - `appearance NAME true|false`: turns an option of the Appearance page on or off, by its key in the settings, without saving it.
//! - `openproject PATH`: opens another project, as Open does.
//! - `update`: updates Jolt from the feed at `JOLT_UPDATE_FEED`, signed with `JOLT_UPDATE_KEY`, and restarts it.
//! - `clientplugins`: project client plugin instances and logical memory usage.
//! - `unsaved`: the files with unsaved changes in the window's editors.
//! - `projectview`: the rows of the Project view of the project in front, a star before the selected ones.
//! - `open PATH`: opens a file in the window's editor area.
//! - `mainmenu PATH`: writes the menu bar's menus in the same form as `menu`; where the system has no menu bar, those of the
//!   window's own.
//! - `menu PATH`: writes the entries of the popup menus and list popups alive, newest first, as
//!   the reference build's `menutree` writes a group's.
//! - `pinch X Y DELTA`: magnify around a point by a fraction of the current scale.
//! - `clipimage PATH`: write the image on the clipboard to a file.
//! - `scroll X Y DX DY`: a precise (pixel) scroll at a point.
//! - `key KEYSTROKE`: a key press such as `cmd-o` or `down`; `type TEXT`: types the text.
//! - `capture PATH [X Y WIDTH HEIGHT]`: renders the current frame offscreen and saves it as a PNG, which works when
//!   the screen is locked or the window is hidden. Optional bounds crop in image pixels before
//!   encoding, for animation sampling. Every command draws a frame first, since none
//!   are drawn while the screen is locked.
//! - `drawtime [N]`: draws the window N times (50 without it) and gives the milliseconds each took, without showing them.
//! - `capture-once PATH [X Y WIDTH HEIGHT]`: draw once to expose layouts lagging a resize.
//! - `trace-start [offscreen]`, `trace-stop`: collect draw, platform submission and skipped frame timings
//!   for the selected window. Times in the JSON reply are microseconds from trace start.
//! - `choosepath [PATH]`: answers the next file chooser with PATH, or as if it was cancelled.
//! - `resize W H`: resizes the window's content; `size`: the window's content size.
//! - `windows`: how many windows are open; `use N`: the window the commands act on, by the order
//!   they opened (0, the first, by default).
//! - `batch COMMAND ;; COMMAND ...`: runs commands with nothing in between, neither timers nor drawing. For what the
//!   system does at once, such as making the window behind a closed one active.
//! - `close`: closes the window as its close button does, through its should-close handler.
//! - `nswindow`: the native window's class, level and whether it hides while the application is
//!   inactive.
//! - `diagnose [START|END|SEVERITY|TAG|TOOLTIP|MESSAGE ;; ...]`: shows made-up problems in the selected editor.
//! - `docs [FILE[|MS]]`: makes the Markdown in FILE the documentation of everything in the selected editor, after MS.
//! - `progress [ID[|CANCELLABLE|TITLE|TEXT|DETAILS|FRACTION]]`: starts or changes a made-up background
//!   task, ends it, or lists the project's tasks.
//! - `panic [thread|TEXT]`: fails with TEXT, or in a thread, which Jolt survives.
//! - `buttons`: the frames of the macOS window buttons (close, minimize, zoom) in window points
//!   from the top left, which captures don't show.

mod trace;

use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta,
    ScrollEvent, ScrollSource, TouchPhase, Window, point, px,
};

type Request = (String, mpsc::Sender<String>);

#[cfg(unix)]
fn listen(path: &str) -> std::io::Result<std::os::unix::net::UnixListener> {
    let _ = std::fs::remove_file(path);
    std::os::unix::net::UnixListener::bind(path)
}

#[cfg(windows)]
fn listen(port: &str) -> std::io::Result<std::net::TcpListener> {
    let port: u16 = port.parse().map_err(std::io::Error::other)?;
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
}

/// Has macOS show and close windows at once, for test instances. Each animation takes a thread until it ends, and none ends while
/// the display is asleep: after 64 windows no background work would run any more.
#[cfg(target_os = "macos")]
fn stop_window_animations() {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    let key = objc2_foundation::NSString::from_str("NSAutomaticWindowAnimationsEnabled");
    // SAFETY: the types are those of the called methods, `+standardUserDefaults`, `+numberWithBool:`,
    // `+dictionaryWithObject:forKey:` and `-registerDefaults:`, whose dictionary keeps what is in it.
    unsafe {
        let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let no: Retained<AnyObject> = msg_send![class!(NSNumber), numberWithBool: false];
        let values: Retained<AnyObject> = msg_send![class!(NSDictionary), dictionaryWithObject: &*no, forKey: &*key];
        let _: () = msg_send![&*defaults, registerDefaults: &*values];
    }
}

pub fn start(cx: &mut App) {
    if let Ok(path) = std::env::var("JOLT_DEBUG_SOCKET") {
        start_at(path, cx);
    }
}

/// For the window of an update, which is there with the new Jolt for a moment: at the next port on Windows, and elsewhere at a
/// socket with `.update` at the end of its name.
pub fn start_beside(cx: &mut App) {
    if let Ok(path) = std::env::var("JOLT_DEBUG_SOCKET") {
        let next = path.parse::<u16>().ok().filter(|_| cfg!(windows)).map(|port| (port + 1).to_string());
        start_at(next.unwrap_or_else(|| path + ".update"), cx);
    }
}

fn start_at(path: String, cx: &mut App) {
    let listener = match listen(&path) {
        Ok(listener) => listener,
        Err(error) => {
            log::error!("debug port: cannot listen on {path}: {error}");
            return;
        }
    };
    log::info!("debug port listening on {path}");
    if crate::platform::is_test_instance() {
        jolt_ui::clipboard::keep_private(None, cx);
        let trash = if cfg!(windows) { std::env::temp_dir().join(format!("jolt-{path}")) } else { path.clone().into() };
        jolt_workbench::use_test_trash(trash.with_added_extension("trash"));
    }
    #[cfg(target_os = "macos")]
    if std::env::var("JOLT_WINDOW_ANIMATIONS").is_ok_and(|value| value == "0") {
        stop_window_animations();
    }
    let (requests, incoming) = mpsc::channel::<Request>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let requests = requests.clone();
            std::thread::spawn(move || {
                let Ok(mut writer) = stream.try_clone() else { return };
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let (reply, answer) = mpsc::channel();
                    if requests.send((line, reply)).is_err() {
                        return;
                    }
                    let answer = answer.recv().unwrap_or_else(|_| "error: no answer".into());
                    if writeln!(writer, "{answer}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut state = State::default();
        loop {
            while let Ok((line, reply)) = incoming.try_recv() {
                let mut answers = Vec::new();
                let commands = line.strip_prefix("batch ").map_or(vec![line.as_str()], |batch| batch.split(" ;; ").collect());
                for command in commands {
                    answers.push(cx.update(|cx| state.handle(command, cx)));
                    // The platform's activation callback updates the window itself, so it runs here,
                    // with the app not borrowed.
                    #[cfg(target_os = "macos")]
                    if let Some(native) = state.fake_key.take() {
                        fake_key::make_key(native);
                    }
                }
                let _ = reply.send(answers.join(" ;; "));
            }
            if let Some(trace) = &state.trace
                && trace.offscreen
            {
                cx.update(|cx| trace.draw_pending(cx));
            }
            cx.background_executor().timer(Duration::from_millis(5)).await;
        }
    })
    .detach();
}

#[derive(Default)]
struct State {
    trace: Option<trace::Trace>,
    pressed: Option<MouseButton>,
    /// The modifiers `modifiers` holds, which the mouse commands send too.
    held: Modifiers,
    /// The window commands act on, as an index into the app's windows (`use N`).
    target: usize,
    /// The native window `fakeactive` makes key once the command returns; none for `fakeinactive`.
    #[cfg(target_os = "macos")]
    fake_key: Option<Option<usize>>,
}

impl State {
    fn handle(&mut self, line: &str, cx: &mut App) -> String {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some((&command, args)) = parts.split_first() else { return "error: empty command".into() };
        let number = |index: usize| args.get(index).and_then(|value| value.parse::<f32>().ok());
        match command {
            "windows" => {
                // Each window's number for `use`, its size and its place on the screen, and whether it is hidden.
                let mut answer = format!("{} windows, using {}", cx.windows().len(), self.target);
                for (index, window) in cx.windows().into_iter().enumerate() {
                    let shown = |window: &gpui::Window| (window.bounds().map(f32::from), jolt_ui::owned_window::is_hidden(window));
                    if let Ok((bounds, is_hidden)) = window.update(cx, |_, window, _| shown(window)) {
                        let (at, size) = (bounds.origin, bounds.size);
                        answer += &format!(" | {index}: {}x{} at {},{}", size.width, size.height, at.x, at.y);
                        answer += if is_hidden { " hidden" } else { "" };
                    }
                }
                return answer;
            }
            "projects" => {
                // projects: the folders of the open ones, with a star before the one in front of its window; those waiting aren't loaded.
                let projects = cx.try_global::<jolt_workbench::OpenProjects>().map(|open| open.0.as_slice()).unwrap_or_default();
                let line = |project: &jolt_workbench::OpenProject| {
                    let waiting = if project.is_waiting { " (waiting)" } else { "" };
                    format!("{} {}{waiting}", if project.in_front { "*" } else { " " }, project.root.display())
                };
                return projects.iter().map(line).collect::<Vec<_>>().join("\n");
            }
            "sidebar" => {
                // sidebar [open|folded|hidden|none]: how the list of projects shows (none leaves it out, for comparing with
                // IntelliJ), then what is in it.
                match args.first().copied() {
                    Some("none") => jolt_workbench::set_sidebar_state(None, cx),
                    Some(name) => match jolt_workbench::SidebarState::named(name) {
                        Some(state) => jolt_workbench::set_sidebar_state(Some(state), cx),
                        None => return format!("error: no state {name}"),
                    },
                    None => {}
                }
                return jolt_workbench::describe_sidebar(cx).join("\n");
            }
            // What the window shows without a project: the kind of its list, then the rows.
            "empty" => return jolt_workbench::describe_empty(cx).join("\n"),
            // activated on|off: has Jolt take itself for the active application or no longer, without the focus. The windows stay as they are.
            "activated" => {
                use jolt_ui::application_activation::WindowActivation;
                thread_local! {
                    static STAND_IN: std::cell::RefCell<Option<WindowActivation>> = const { std::cell::RefCell::new(None) };
                }
                let stand_in = (args.first() == Some(&"on")).then(WindowActivation::default);
                if let Some(stand_in) = &stand_in {
                    stand_in.setter()(true);
                }
                STAND_IN.set(stand_in);
                return "ok".into();
            }
            "menubar" => {
                // menubar NAME: the menu bar menu's items, disabled ones in brackets, those that are on with a check mark, submenus' items
                // indented.
                jolt_workbench::main_menu::catch_up(cx);
                fn list(items: &[gpui::MenuItem], depth: usize, out: &mut Vec<String>) {
                    for item in items {
                        match item {
                            gpui::MenuItem::Action { name, disabled, checked, .. } => out.push(format!(
                                "{}{}{}",
                                "  ".repeat(depth),
                                if *checked { "\u{2713} " } else { "" },
                                if *disabled { format!("[{name}]") } else { name.to_string() }
                            )),
                            gpui::MenuItem::Submenu(menu) => {
                                out.push(format!("{}{} >", "  ".repeat(depth), menu.name));
                                list(&menu.items, depth + 1, out);
                            }
                            gpui::MenuItem::Separator | gpui::MenuItem::SystemMenu(_) => {}
                        }
                    }
                }
                let name = args.join(" ");
                let Some(menu) = cx.get_menus().and_then(|menus| menus.into_iter().find(|menu| menu.name.as_ref() == name)) else {
                    return format!("error: no menu {name}");
                };
                let mut out = Vec::new();
                list(&menu.items, 0, &mut out);
                return out.join(" | ");
            }
            "mainmenu" => {
                // mainmenu PATH: writes the whole menu bar as `menu` writes a popup's entries, a submenu's
                // id being its name and an unported item's "(unported)" a flag.
                jolt_workbench::main_menu::catch_up(cx);
                fn list(items: &[gpui::MenuItem], path: &[&str], out: &mut String) {
                    for item in items {
                        let indent = "  ".repeat(path.len());
                        match item {
                            gpui::MenuItem::Separator => out.push_str(&format!("{indent}---\n")),
                            gpui::MenuItem::SystemMenu(menu) => out.push_str(&format!("{indent}{} >\t#{}\n", menu.name, menu.name)),
                            gpui::MenuItem::Submenu(menu) => {
                                let path = [path, &[menu.name.as_ref()]].concat();
                                let checked = crate::platform::is_submenu_checked(&path);
                                let flags = if menu.disabled {
                                    "\t(disabled)"
                                } else if checked {
                                    "\t(checked)"
                                } else {
                                    ""
                                };
                                out.push_str(&format!("{indent}{} >{flags}\t#{}\n", menu.name, menu.name));
                                list(&menu.items, &path, out);
                            }
                            gpui::MenuItem::Action { name, action, checked, disabled, .. } => {
                                let id = action
                                    .as_any()
                                    .downcast_ref::<jolt_ui::PerformAction>()
                                    .map_or_else(|| action.name().to_owned(), |action| action.id.to_string());
                                let (text, unported) = name.strip_suffix(" (unported)").map_or((name.as_str(), false), |text| (text, true));
                                let mut flags = Vec::new();
                                if *disabled {
                                    flags.push("disabled");
                                }
                                if *checked {
                                    flags.push("checked");
                                }
                                if unported {
                                    flags.push("unported");
                                }
                                let flags = if flags.is_empty() { String::new() } else { format!("\t({})", flags.join(",")) };
                                out.push_str(&format!("{indent}{text}{flags}\t#{id}\n"));
                            }
                        }
                    }
                }
                let Some(path) = args.first() else { return "error: expected PATH".into() };
                let mut out = crate::menus::describe(cx).unwrap_or_default();
                for menu in cx.get_menus().unwrap_or_default() {
                    out.push_str(&format!("{} >\t#{}\n", menu.name, menu.name));
                    list(&menu.items, &[menu.name.as_ref()], &mut out);
                }
                return match std::fs::write(path, out) {
                    Ok(()) => "ok".into(),
                    Err(error) => format!("error: {error}"),
                };
            }
            "trace-stop" => {
                return self.trace.take().map(|t| t.finish(cx)).unwrap_or_else(|| "error: no active trace".into());
            }
            "trace-start" => {
                let Some(window) = cx.windows().get(self.target).copied() else {
                    return "error: no window".into();
                };
                let offscreen = match args {
                    [] => false,
                    ["offscreen"] => true,
                    _ => return "error: expected trace-start [offscreen]".into(),
                };
                self.trace = Some(trace::Trace::start(cx, window.window_id(), offscreen));
                return "ok".into();
            }
            "use" => {
                self.target = number(0).map_or(0, |index| index as usize);
                return "ok".into();
            }
            // displays: the screens' visible parts; none while they sleep.
            "displays" => {
                let shown = cx.displays().iter().map(|display| format!("{:?}", display.visible_bounds())).collect::<Vec<_>>();
                return format!("{} displays {}", shown.len(), shown.join(" "));
            }
            _ => {}
        }
        // Never another window in its place: keys meant for a dialog that has closed would go to the editor.
        let Some(window) = cx.windows().get(self.target).copied() else {
            return format!("error: no window {} of {}", self.target, cx.windows().len());
        };
        // title: a dialog's title.
        if command == "title" {
            let title = window.downcast::<jolt_ui::dialog::DialogWrapper>().and_then(|dialog| Some(dialog.read(cx).ok()?.title().clone()));
            return title.map_or_else(|| "error: not a dialog".into(), |title| title.to_string());
        }
        if command == "cursor" {
            // Mirror Window::reset_cursor_style. The active drag takes
            // precedence over the underlying hitbox in the rendered frame.
            if let Some(style) = cx.active_drag_cursor_style() {
                return format!("{style:?}");
            }
            // Read outside window.update, where the target would only be listed as "updating".
            let state = cx.debug_state();
            let id = window.window_id().as_u64();
            return state["windows"]
                .as_array()
                .and_then(|windows| windows.iter().find(|w| w["id"] == id))
                .and_then(|w| w["cursor_style"].as_str())
                .unwrap_or("default")
                .to_owned();
        }
        let result = window.update(cx, |_, window: &mut Window, cx: &mut App| -> Result<String, String> {
            // A popup may have opened or closed in a subscription after the previous command
            // drew. Refresh its hitboxes before the next event even with the display link stopped.
            if matches!(command, "move" | "down" | "up" | "click" | "rclick" | "scroll" | "pinch" | "key" | "type" | "perform") {
                window.refresh();
                window.draw(cx).clear(cx);
            }
            let at = || match (number(0), number(1)) {
                (Some(x), Some(y)) => Ok(point(px(x), px(y))),
                _ => Err("expected X Y".to_string()),
            };
            match command {
                "move" => {
                    let position = at()?;
                    let event = MouseMoveEvent { position, pressed_button: self.pressed, modifiers: self.held };
                    if let Some(trace) = &mut self.trace {
                        trace.mark_move(window.window_handle().window_id());
                    }
                    window.dispatch_event(PlatformInput::MouseMove(event), cx);
                }
                // filedrag X Y [PATH ...] | filedrop X Y | filedragend: files from another program.
                "filedrag" | "filedrop" | "filedragend" => {
                    let paths: Vec<_> = args.iter().skip(2).map(std::path::PathBuf::from).collect();
                    let event = match command {
                        "filedrag" if paths.is_empty() => gpui::FileDropEvent::Pending { position: at()? },
                        "filedrag" => gpui::FileDropEvent::Entered { position: at()?, paths: gpui::ExternalPaths(paths.into()) },
                        "filedrop" => gpui::FileDropEvent::Submit { position: at()? },
                        _ => gpui::FileDropEvent::Exited,
                    };
                    window.dispatch_event(PlatformInput::FileDrop(event), cx);
                }
                // textdrag X Y TEXT: text from another program; then as files, with filedrag X Y, filedrop and filedragend.
                "textdrag" => {
                    let text = gpui::ExternalText(args.get(2..).unwrap_or_default().join(" ").replace("\\n", "\n"));
                    window.dispatch_event(PlatformInput::FileDrop(gpui::FileDropEvent::TextEntered { position: at()?, text }), cx);
                }
                // down|up|click X Y [COUNT] [right|middle|back|forward]
                "down" | "up" | "click" => {
                    let position = at()?;
                    let button = match args.last() {
                        Some(&"middle") => MouseButton::Middle,
                        Some(&"right") => MouseButton::Right,
                        Some(&"back") => MouseButton::Navigate(gpui::NavigationDirection::Back),
                        Some(&"forward") => MouseButton::Navigate(gpui::NavigationDirection::Forward),
                        _ => MouseButton::Left,
                    };
                    if command != "up" {
                        self.pressed = Some(button);
                        let event = MouseDownEvent {
                            button,
                            position,
                            modifiers: self.held,
                            click_count: number(2).map_or(1, |count| count as usize),
                            first_mouse: false,
                        };
                        window.dispatch_event(PlatformInput::MouseDown(event), cx);
                    }
                    if command != "down" {
                        self.pressed = None;
                        let event = MouseUpEvent {
                            button,
                            position,
                            modifiers: self.held,
                            click_count: number(2).map_or(1, |count| count as usize),
                        };
                        window.dispatch_event(PlatformInput::MouseUp(event), cx);
                    }
                }
                // A right click (no drag state: Swing opens popups on press).
                "rclick" => {
                    let position = at()?;
                    let modifiers = Modifiers::default();
                    let down = MouseDownEvent { button: MouseButton::Right, position, modifiers, click_count: 1, first_mouse: false };
                    window.dispatch_event(PlatformInput::MouseDown(down), cx);
                    let up = MouseUpEvent { button: MouseButton::Right, position, modifiers, click_count: 1 };
                    window.dispatch_event(PlatformInput::MouseUp(up), cx);
                }
                "pinch" => {
                    let event = gpui::PinchEvent {
                        position: at()?,
                        delta: number(2).filter(|v| v.is_finite()).ok_or("expected DELTA")?,
                        modifiers: self.held,
                        phase: TouchPhase::Moved,
                    };
                    window.dispatch_event(PlatformInput::Pinch(event), cx);
                }
                "scroll" => {
                    let position = at()?;
                    let (dx, dy) = (number(2).unwrap_or(0.), number(3).unwrap_or(0.));
                    let event = ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
                        modifiers: self.held,
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    };
                    window.dispatch_event(PlatformInput::Scroll(event), cx);
                }
                "key" => {
                    let source: &'static str = Box::leak(args.join(" ").into_boxed_str());
                    let keystroke = Keystroke::parse(source).map_err(|error| error.to_string())?;
                    // As the platform delivers it: bindings first, then text input; then the key
                    // going up (a focused button's keyboard click is on the release), after what the
                    // key deferred: it draws the window.
                    window.dispatch_keystroke(keystroke.clone(), cx);
                    window.defer(cx, move |window, cx| {
                        window.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
                    });
                }
                // modifiers [shift] [ctrl] [alt] [cmd]: the modifiers held change to these, as the
                // platform reports a modifier key going down or up.
                "modifiers" => {
                    let held = |name: &str| args.iter().any(|arg| *arg == name);
                    let modifiers =
                        Modifiers { shift: held("shift"), control: held("ctrl"), alt: held("alt"), platform: held("cmd"), function: false };
                    self.held = modifiers;
                    cx.set_global(jolt_ui::popup_window::HeldByDebugPort(modifiers));
                    let event = gpui::ModifiersChangedEvent { modifiers, capslock: Default::default() };
                    window.dispatch_event(PlatformInput::ModifiersChanged(event), cx);
                }
                "type" => {
                    let text = line.split_once(' ').map_or("", |(_, text)| text).to_owned();
                    for ch in text.chars() {
                        let key = ch.to_string();
                        let keystroke = Keystroke { modifiers: Modifiers::default(), key: key.clone(), key_char: Some(key) };
                        window.dispatch_keystroke(keystroke, cx);
                        window.draw(cx).clear(cx);
                    }
                }
                "group" => {
                    // group ID: the action group's entries as popup menus get them, separated by " | ".
                    fn list(entries: &[jolt_ui::popup_menu::MenuEntry], depth: usize, out: &mut Vec<String>) {
                        for entry in entries {
                            match entry {
                                jolt_ui::popup_menu::MenuEntry::Separator => out.push(format!("{}----", "  ".repeat(depth))),
                                jolt_ui::popup_menu::MenuEntry::Header(text) => out.push(format!("{}---- {text}", "  ".repeat(depth))),
                                jolt_ui::popup_menu::MenuEntry::Item(item) => {
                                    let shortcut = item.shortcut.as_ref().map(|s| format!(" [{s}]")).unwrap_or_default();
                                    out.push(format!("{}{}: {}{}", "  ".repeat(depth), item.id, item.text, shortcut));
                                    if let Some(children) = &item.submenu {
                                        list(children, depth + 1, out);
                                    }
                                }
                            }
                        }
                    }
                    let id = args.first().ok_or("expected ID")?;
                    let mut out = Vec::new();
                    list(&jolt_ui::popup_menu::ActionGroups::entries(id, cx), 0, &mut out);
                    return Ok(out.join(" | "));
                }
                "fieldstate" => {
                    // fieldstate: the focused text field's selection, caret and text, as the
                    // reference's `textfield` reports them.
                    let state = jolt_ui::text_field::describe_focused(window, cx).ok_or("no focused text field")?;
                    // A reply is one line.
                    return Ok(state.replace('\n', "\\n"));
                }
                "logsel" => {
                    // logsel: the Git log table's selection, as the reference's `tablesel`.
                    return jolt_workbench::log_selection(window, cx).ok_or_else(|| "no workbench".into());
                }
                "logbusy" => {
                    // logbusy strip|dots|goto on|off: the log's table as while it is read, or while more commits are looked for,
                    // or its open "Go to Hash/Branch/Tag" popup while that is on its way.
                    let [part, on] = args[..] else { return Err("expected strip|dots|goto on|off".into()) };
                    jolt_workbench::debug_log_busy(window, part, on == "on", cx)?;
                }
                "quit" => {
                    // quit: quits the application as its menu does, saving its state.
                    cx.defer(|cx| cx.quit());
                    return Ok("ok".into());
                }
                "panic" => {
                    // panic [thread|TEXT]: fails with TEXT, or in a thread of its own, which Jolt survives.
                    let text = args.join(" ");
                    if text == "thread" {
                        let failing = std::thread::Builder::new().name("test".into());
                        return failing.spawn(|| panic!("in a thread")).map(|_| "ok".into()).map_err(|error| error.to_string());
                    }
                    panic!("{text}");
                }
                "update" => {
                    // update: downloads the newest version and restarts with it. The log tells how it goes.
                    return crate::updates::update_now(cx).map(|()| "ok".into());
                }
                "updatestate" => {
                    // updatestate [PRODUCT|VERSION]: the update button's state, the new version and the bytes downloaded. With
                    // names, the button and dialogs show these.
                    let names = args.join(" ");
                    return jolt_workbench::AppUpdate::debug_state(names.split_once('|'), cx)
                        .ok_or_else(|| "this install does not update itself".into());
                }
                "openproject" => {
                    // openproject PATH: opens another project, as Open does.
                    let root = args.join(" ");
                    cx.defer(move |cx| jolt_workbench::open_or_activate(root.into(), cx));
                }
                "open" => {
                    // open PATH: as from the project view.
                    let path = args.join(" ");
                    if path.is_empty() {
                        return Err("expected PATH".into());
                    }
                    if !jolt_workbench::open_in(window, path.into(), cx) {
                        return Err("no workbench".into());
                    }
                }
                "clientplugins" => return jolt_workbench::debug_client_plugins(window, cx),
                "unsaved" => {
                    // unsaved: the files with unsaved changes of all open projects, `|`-separated.
                    let files = jolt_workbench::all_unsaved_files(cx);
                    return Ok(format!(
                        "{} unsaved{}",
                        files.len(),
                        files.iter().map(|f| format!(" | {}", f.display())).collect::<String>()
                    ));
                }
                // projectview: the rows of the Project view, indented as in the tree.
                "projectview" => return Ok(jolt_workbench::describe_project_view(cx).join("\n")),
                // headermenu: the main menu's names in the window's header, and which menu is open; then those of the bar in full screen.
                "headermenu" => return jolt_workbench::debug_menu_bar(window, cx),
                // menuplaces: where the popup menus that show were asked for, in their windows, oldest first.
                "menuplaces" => {
                    let places = jolt_ui::popup_menu::open_places(cx);
                    return Ok(places.iter().map(|at| format!("{},{}", f32::from(at.x), f32::from(at.y))).collect::<Vec<_>>().join(" "));
                }
                "menu" => {
                    // menu PATH: writes the entries of the popup menus and list popups alive, newest
                    // first, separated by `===` lines (`jolt_ui::popup_menu::describe_open`).
                    let path = args.first().ok_or("expected PATH")?;
                    let menus = jolt_ui::popup_menu::describe_open(cx);
                    let count = menus.len();
                    let text = menus.into_iter().rev().collect::<Vec<_>>().join("===\n");
                    std::fs::write(path, text).map_err(|error| error.to_string())?;
                    return Ok(format!("ok {count} popups"));
                }
                // choose ID: chooses an item of the open popup menu, at any depth, as a click does.
                "choose" => {
                    let id = args.join(" ");
                    if !jolt_ui::popup_menu::choose_open(&id, cx) {
                        return Err(format!("no open menu item {id}"));
                    }
                }
                // progress [ID[|CANCELLABLE|TITLE|TEXT|DETAILS|FRACTION]]: starts or changes a made-up
                // background task, ends it, or lists the tasks, as the reference's `progress` does.
                "progress" => return jolt_workbench::debug_progress(window, &args.join(" "), cx),
                // modalprogress [TITLE|TEXT|DETAILS|FRACTION]: has the window wait for something, or changes how far that is;
                // ends it without arguments; TITLE alone is for what can't be cancelled. `modalprogress ?` only says whether
                // the window waits.
                "modalprogress" => return jolt_workbench::debug_modal_progress(window, &args.join(" "), cx),
                // notify [KIND|TITLE|CONTENT|ACTION|...|?HELP=TEXT]: shows a made-up notification (KIND: info, suggestion, warning or
                // error) whose actions do nothing, or gives the actions run since the last time.
                "notify" => return jolt_workbench::debug_notify(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx),
                // rejectedpush METHOD|PROBLEM|SOURCE|TARGET|COUNT|FORCE: git's question after a rejected push (MERGE or REBASE as
                // the saved method; true with merge commits; the remote's COUNT commits, none known for 0; FORCE true, or false for a
                // protected branch), which does nothing; pushaftercommit: the Push dialog of "Commit and Push...".
                "rejectedpush" | "pushaftercommit" => {
                    let spec = line.split_once(' ').map(|(_, rest)| rest);
                    return jolt_workbench::debug_push(window, spec, cx);
                }
                // updateinfo START END SUCCESS: what an update that brought these commits shows, partial if SUCCESS is false. Nothing
                // is updated.
                "updateinfo" => return jolt_workbench::debug_update_info(window, &args, cx),
                // vcsconsole system|TEXT, normal|TEXT, error|TEXT: a line in the Git window's Console, as the reference's `vcsconsole`
                // does; \e starts a color code. vcsconsole show: its tab.
                "vcsconsole" => return jolt_workbench::debug_vcs_console(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx),
                // worker drop|forget: drops the connection to the worker, or has the worker forget all that it was asked for.
                "worker" => return jolt_workbench::disturb_worker(&args.join(" "), cx),
                // problems: what the language servers have found, by file.
                "problems" => return jolt_workbench::debug_problems(window, cx),
                // problemfiles [PATH ...]: files of the project, by their path in it, that the Project view shows as ones with
                // errors until the servers find others.
                "problemfiles" => return jolt_workbench::debug_problem_files(window, &args, cx),
                // diagnose [START|END|SEVERITY|TAG|TOOLTIP|MESSAGE ;; ...]: shows made-up problems in the
                // selected editor, as the reference's `diagnose` does.
                "diagnose" => return jolt_workbench::debug_diagnose(window, &args.join(" "), cx),
                // fixes [E:TEXT ;; W:TEXT ;; O:TEXT | loading]: what can be done everywhere in the selected editor.
                "fixes" => return jolt_workbench::debug_fixes(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx),
                // docs [FILE]: the Markdown in FILE is the documentation of everything in the selected editor.
                "docs" => return jolt_workbench::debug_docs(window, args.first().copied(), cx),
                // completion [FILE [MS]]: the list of suggestions, or those of FILE (LABEL|TAIL|TYPE|KIND lines, with
                // |SNIPPET for one) for the selected editor, which come MS milliseconds after they are asked for.
                "completion" => {
                    let delay = number(1).unwrap_or(0.) as u64;
                    return jolt_workbench::debug_completion(window, args.first().copied(), delay, cx);
                }
                // targets [FILE] [implementations]: the list of places a name leads to, from FILE's TEXT|CONTAINER|LOCATION
                // lines; without FILE, the text that is a link.
                "targets" => return jolt_workbench::debug_targets(window, args.first().copied(), args.get(1).is_some(), cx),
                // usages FILE: Show Usages at the caret with FILE's PATH|LINE|COLUMN|LENGTH places (from 0) as what
                // a server found.
                "usages" => return jolt_workbench::debug_usages(window, args.first().ok_or("expected FILE")?, cx),
                "clipimage" => {
                    let item = jolt_ui::clipboard::item(cx).ok_or("clipboard is empty")?;
                    let image = item
                        .entries()
                        .iter()
                        .find_map(|entry| match entry {
                            gpui::ClipboardEntry::Image(image) => Some(image),
                            _ => None,
                        })
                        .ok_or("clipboard has no image")?;
                    std::fs::write(args.first().ok_or("expected PATH")?, image.bytes()).map_err(|e| e.to_string())?;
                }
                // clipboard [JSON STRING]: from now on copies go to a clipboard of this instance only, which holds the
                // text; cliplines: as copied with nothing selected.
                "clipboard" | "cliplines" => {
                    let text = line.split_once(' ').and_then(|(_, text)| serde_json::from_str::<String>(text).ok());
                    jolt_ui::clipboard::keep_private(text.clone(), cx);
                    if command == "cliplines" {
                        let copied = jolt_ui::clipboard::Copied { lines: true, ..Default::default() };
                        jolt_ui::clipboard::write_copied(text.unwrap_or_default(), copied, None, cx);
                    }
                }
                // choosepath [PATH]: answers the next file chooser with PATH, or as if it was cancelled.
                "choosepath" => {
                    let path = line.split_once(' ').map(|(_, path)| path.into());
                    crate::platform::CHOSEN_PATH.set(Some(path));
                }
                // cliphistory [FILE]: a clipboard of this instance only as well, after FILE's texts, which NUL characters
                // separate, were copied, the last first; without FILE, what was copied, as JSON.
                "cliphistory" => {
                    let Some(file) = args.first() else {
                        let entries = jolt_ui::clipboard::entries(cx);
                        let texts: Vec<_> = entries.iter().map(|entry| entry.text.as_ref()).collect();
                        return serde_json::to_string(&texts).map_err(|error| error.to_string());
                    };
                    let texts = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
                    jolt_ui::clipboard::keep_private_history(texts.split('\0').map(str::to_owned), cx);
                }
                // richcopy html|rtf: the rich text of the last copy to the private clipboard, as a JSON string.
                "richcopy" => {
                    let rich = jolt_ui::clipboard::private_rich(cx).ok_or("no rich text")?;
                    let text = if args.first() == Some(&"rtf") { rich.rtf } else { rich.html };
                    return serde_json::to_string(&text).map_err(|error| error.to_string());
                }
                // caretstops WORD LINE: where word moves stop, by the names in the settings file. Not saved.
                "caretstops" => {
                    let stops = |name: &str| {
                        jolt_ui::words::CaretStopBoundary::ALL.iter().find(|(_, stops)| *stops == name).map(|(stops, _)| *stops)
                    };
                    let mut settings = jolt_editor::GeneralSettings::get(cx);
                    let [word, line] = args[..] else { return Err("expected two names".into()) };
                    settings.word_stops = stops(word).ok_or("no such stops")?;
                    settings.line_stops = stops(line).ok_or("no such stops")?;
                    cx.set_global(settings);
                }
                // typing {"text": "a|b", "keys": "(\\n"}: types keys at the bar in a text and gives the text.
                "typing" => {
                    let request: serde_json::Value = line
                        .split_once(' ')
                        .and_then(|(_, request)| serde_json::from_str(request).ok())
                        .ok_or("expected {\"text\": …, \"keys\": …}")?;
                    let part = |name: &str| request[name].as_str().unwrap_or_default().to_owned();
                    // Without "text" it goes on in the text there is.
                    // "mark" stands for the caret where the text has bars of its own.
                    let mark = part("mark").chars().next().unwrap_or('|');
                    // "actions": performed after the keys; all carets are given then.
                    let actions = request["actions"].as_array().into_iter().flatten();
                    let actions: Vec<String> = actions.filter_map(|id| id.as_str().map(str::to_owned)).collect();
                    return jolt_workbench::debug_typing(window, (&part("text"), mark), &part("keys"), &actions, cx);
                }
                // eoffset: the selected editor's scroll offsets, caret and sticky lines.
                "eoffset" => return jolt_workbench::debug_view(window, cx),
                // crumbbar: the selected editor's breadcrumbs, or those of a comparison's sides.
                "crumbbar" => return jolt_workbench::debug_breadcrumbs(window, cx),
                // eoffsetat X Y: the scroll offsets and caret of the comparison's side at a point.
                "eoffsetat" => return jolt_workbench::debug_comparison_view(window, at()?, cx),
                // visual: the rows and columns of its carets, and how many rows there are.
                "visual" => return jolt_workbench::debug_shown_carets(window, cx),
                // folds [START END PLACEHOLDER;…]: what can be folded in the selected editor, with the placeholders of what is;
                // or has this foldable.
                "folds" => return jolt_workbench::debug_folding(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx),
                // hints [OFFSET LEFT RIGHT TEXT;…]: the hints between the selected editor's characters, and how many of those
                // at the caret are before it; or shows these, with the padding LEFT and RIGHT, or none (`hints clear`).
                "hints" => {
                    return jolt_workbench::debug_inlay_hints(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx);
                }
                // lenses [START END TEXT;…]: what is told above the selected editor's lines; or tells this about the characters, or
                // nothing (`lenses clear`).
                "lenses" => {
                    return jolt_workbench::debug_code_lenses(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx);
                }
                // carets: the selected editor's text and carets, as `typing` with actions gives them.
                "carets" => return jolt_workbench::debug_carets(window, cx),
                // mainscreenscale [N]: the UI's text metrics take the main screen for one with this scale from the next theme or zoom on.
                "mainscreenscale" => {
                    jolt_ui::fonts::pretend_default_screen_scale(line.split_once(' ').and_then(|(_, scale)| scale.trim().parse().ok()));
                    return Ok("ok".into());
                }
                // schemecolor KEY RRGGBB|none: a color of the editors' scheme, as Settings would change it.
                "schemecolor" => {
                    let [key, value] = args[..] else { return Err("expected KEY RRGGBB|none".into()) };
                    let color = match value {
                        "none" => jolt_theme::OwnColor::Empty,
                        _ => jolt_theme::OwnColor::Defined(jolt_theme::Color::from_hex(value).ok_or("no color")?),
                    };
                    let mut scheme = (**jolt_ui::ActiveTheme::theme(cx).editor_scheme()).clone();
                    scheme.set_color(key, color);
                    let name = scheme.name.clone();
                    let mut schemes = (*jolt_ui::ColorSchemes::get(cx)).clone();
                    schemes.put(scheme);
                    jolt_ui::ColorSchemes::set(schemes, &name, cx);
                }
                // commitmessage: the Commit window's message and its carets, as `carets` gives an editor's.
                "commitmessage" => return jolt_workbench::debug_commit_message(window, cx),
                // caret TEXT: puts the selected editor's caret after the first TEXT, where a bar in it says otherwise there.
                "caret" => {
                    return jolt_workbench::debug_put_caret(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx);
                }
                // bookmarks [[[LINE,TYPE,DESCRIPTION|null],...]]: the project's lists of bookmarks. With an argument, first makes
                // a single list "t" with these bookmarks of the selected file, or with an object the lists it has, as stored:
                // {"groups": [{"name", "isDefault", "bookmarks": [{"type", "description", "path", "line", "invalid"}, ...]}, ...]}.
                "bookmarks" => return jolt_workbench::debug_bookmarks(window, line.split_once(' ').map(|(_, rest)| rest), cx),
                // navbar: the navigation bar's items, the selected one in brackets, and what its popup lists.
                "navbar" => return jolt_workbench::debug_nav_bar(window, cx),
                // branchrow: what the branches popup in this window is filtered by, and which of its rows is selected.
                "branchrow" => return jolt_workbench::debug_branches_popup(window, cx),
                // toolwindow [ID [hide]]: shows a tool window, or hides it, then names those that show.
                "toolwindow" => {
                    let rest = line.split_once(' ').map_or("", |(_, rest)| rest);
                    let (id, hides) = rest.strip_suffix(" hide").map_or((rest, false), |id| (id, true));
                    return jolt_workbench::debug_tool_window(window, id, hides, cx);
                }
                // hierarchy: the Hierarchy tool window's tabs, and what the selected one lists.
                "hierarchy" => return jolt_workbench::debug_hierarchy(window, cx),
                // terminal: the Terminal tool window's tabs, and the text and the state of the selected one.
                "terminal" => return jolt_workbench::debug_terminal(window, cx),
                // paraminfo [LABEL|START|END;;...]: the parameter info that shows, or what the selected editor says from now on.
                // occurrences [START,END,WRITTEN;…]: the highlighted usages, or shows these.
                "occurrences" => {
                    return jolt_workbench::debug_occurrences(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx);
                }
                "paraminfo" => {
                    return jolt_workbench::debug_parameters(window, line.split_once(' ').map_or("", |(_, rest)| rest), cx);
                }
                // changes NAME|EDIT: makes the changes of a server's EDIT (a `WorkspaceEdit` in JSON) as the command NAME.
                "changes" => {
                    let (name, edit) = line.split_once(' ').and_then(|(_, rest)| rest.split_once('|')).ok_or("expected NAME|EDIT")?;
                    return jolt_workbench::debug_changes(window, name, edit, cx);
                }
                // settingsid ID: the Settings dialog at the page of a configurable's id.
                "settingsid" => {
                    let id = args.first().ok_or("expected ID")?.to_string();
                    let project = jolt_workbench::OpenProjects::find(Some(window.window_handle().window_id()), cx);
                    jolt_settings::open_at(project.map(|project| (project.name, project.root)), id.leak(), cx);
                }
                // git NAME JSON: one of the options of Settings | Version Control | Git, by its name in the saved settings.
                "git" => {
                    let [name, value] = args[..] else { return Err("expected NAME JSON".into()) };
                    let mut options = cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default().to_json();
                    let value = serde_json::from_str(value).map_err(|e| e.to_string())?;
                    if options.insert(name.to_owned(), value).is_none() {
                        return Err(format!("no option {name}"));
                    }
                    cx.set_global(jolt_settings::GitOptions::from_json(&options));
                    cx.refresh_windows();
                }
                // appearance NAME true|false: one of the options of Settings | Appearance, by its name in the saved settings.
                "appearance" => {
                    let [name, value] = args[..] else { return Err("expected NAME true|false".into()) };
                    let mut options = cx.try_global::<jolt_settings::AppearanceOptions>().cloned().unwrap_or_default().to_json();
                    if options.insert(name.to_owned(), serde_json::Value::Bool(value == "true")).is_none() {
                        return Err(format!("no option {name}"));
                    }
                    cx.set_global(jolt_settings::AppearanceOptions::from_json(&options));
                    cx.refresh_windows();
                }
                // idescale PERCENT: `UISettings.currentIdeScale`.
                "idescale" => {
                    let percent = args.first().and_then(|value| value.parse().ok()).ok_or("expected PERCENT")?;
                    jolt_ui::ide_scale::IdeScale::get(cx).with_current(percent).set(cx);
                }
                "tabs" if args[..] == ["places"] => return jolt_workbench::debug_tabs(window, cx),
                "tabs" => {
                    let [name, value] = args[..] else { return Err("expected NAME JSON".into()) };
                    if name == "preview" {
                        cx.set_global(jolt_settings::PreviewTabs(value == "true"));
                        return Ok("ok".into());
                    }
                    let mut options = jolt_settings::TabOptions::get(cx).json();
                    if options.get(name).is_none() {
                        return Err(format!("no option {name}: {options}"));
                    }
                    options[name] = serde_json::from_str(value).map_err(|e| e.to_string())?;
                    cx.set_global(jolt_settings::TabOptions::load(&options));
                    cx.refresh_windows();
                }
                "perform" => {
                    // perform ID: runs an IntelliJ action id as a shortcut or menu would, from the focused element.
                    if args.is_empty() {
                        return Err("expected ID".into());
                    }
                    window.dispatch_action(Box::new(jolt_ui::PerformAction { id: args.join(" ").into() }), cx);
                }
                "capture" | "capture-once" => {
                    let path = args.first().ok_or("expected PATH")?;
                    // The display link stops while the screen is locked: draw the frame here, twice,
                    // as a layout measured while drawing settles on the frame after.
                    let passes = if command == "capture-once" { 1 } else { 2 };
                    for _ in 0..passes {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    }
                    let image = jolt_platform::picture(window).map_err(|error| error.to_string())?;
                    let image = match &args[1..] {
                        [] => image,
                        [x, y, w, h] => {
                            let parse = |s: &str| s.parse::<u32>().map_err(|_| "expected pixel coordinates");
                            let (x, y, w, h) = (parse(x)?, parse(y)?, parse(w)?, parse(h)?);
                            if w == 0 || h == 0 || w > image.width().saturating_sub(x) || h > image.height().saturating_sub(y) {
                                return Err("capture outside frame".into());
                            }
                            image::imageops::crop_imm(&image, x, y, w, h).to_image()
                        }
                        _ => return Err("expected PATH [X Y WIDTH HEIGHT]".into()),
                    };
                    image.save(path).map_err(|error| error.to_string())?;
                    return Ok(format!("{}x{}", image.width(), image.height()));
                }
                "drawtime" => {
                    let frames = number(0).unwrap_or(50.).max(1.) as u32;
                    let start = std::time::Instant::now();
                    for _ in 0..frames {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    }
                    return Ok(format!("{:.2} ms", start.elapsed().as_secs_f64() * 1000. / f64::from(frames)));
                }
                "resize" => {
                    let (Some(width), Some(height)) = (number(0), number(1)) else {
                        return Err("expected WIDTH HEIGHT".into());
                    };
                    window.resize(gpui::size(px(width), px(height)));
                }
                "size" => {
                    let size = window.viewport_size();
                    return Ok(format!("{}x{}", f32::from(size.width), f32::from(size.height)));
                }
                // textwidth TEXT: TEXT's width in the UI font as Java's integer metrics give it,
                // with each character's rounded advance.
                // textwidthat SIZE TEXT: each character's width at a font size, as `textwidth`.
                "textwidthat" => {
                    let rest = line.split_once(' ').map_or("", |(_, rest)| rest);
                    let (size, text) = rest.split_once(' ').unwrap_or((rest, ""));
                    let size = gpui::px(size.parse::<f32>().unwrap_or(13.));
                    let theme = jolt_ui::ActiveTheme::theme(cx);
                    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
                    let width = jolt_ui::text_metrics::java_string_width(text, &font, size, window);
                    let chars: Vec<String> = text
                        .chars()
                        .map(|ch| {
                            format!("{ch}={}", f32::from(jolt_ui::text_metrics::java_string_width(&ch.to_string(), &font, size, window)))
                        })
                        .collect();
                    return Ok(format!("width={} {}", f32::from(width), chars.join(" ")));
                }
                // An action's text (at a place, after a space) and first shortcut, as buttons show them.
                "actiontext" => {
                    let rest = line.split_once(' ').map_or("", |(_, rest)| rest);
                    let (id, place) = rest.split_once(' ').map_or((rest, None), |(id, place)| (id, Some(place)));
                    return Ok(format!(
                        "text={:?} shortcut={:?}",
                        jolt_ui::popup_menu::ActionTexts::text(id, place, cx),
                        jolt_ui::popup_menu::ActionShortcuts::text(id, cx)
                    ));
                }
                // Takes the focus from whatever has it in the window, as a click elsewhere would.
                "blur" => window.blur(cx),
                // The help tooltips showing: title, shortcut, description and bounds.
                "tooltips" => {
                    let shown = jolt_ui::help_tooltip::describe_shown(cx);
                    return Ok(if shown.is_empty() { "none".into() } else { shown.join("\n") });
                }
                // htmlwidth TEXT: how wide IntelliJ's HTML panes would show the plain TEXT.
                "htmlwidth" => {
                    let text = line.split_once(' ').map_or("", |(_, text)| text);
                    let theme = jolt_ui::ActiveTheme::theme(cx);
                    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
                    let text = jolt_ui::wrapped_text::soft_breaks(text);
                    let runs = [jolt_ui::wrapped_text::Run::new(text, font, gpui::black())];
                    return Ok(jolt_ui::wrapped_text::natural_width(&runs, theme.ui_font_size, window, cx).to_string());
                }
                "textwidth" => {
                    // textwidth [@SIZE] TEXT: at the UI font's size unless one is given.
                    let mut text = line.split_once(' ').map_or("", |(_, text)| text).to_owned();
                    let theme = jolt_ui::ActiveTheme::theme(cx);
                    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
                    let mut size = theme.ui_font_size;
                    if let Some((at, rest)) = text.strip_prefix('@').and_then(|t| t.split_once(' '))
                        && let Ok(value) = at.parse::<f32>()
                    {
                        size = gpui::px(value);
                        text = rest.to_owned();
                    }
                    let width = jolt_ui::text_metrics::java_string_width(&text, &font, size, window);
                    let chars: Vec<String> = text
                        .chars()
                        .map(|ch| {
                            format!(
                                "U+{:04X}={}",
                                ch as u32,
                                f32::from(jolt_ui::text_metrics::java_string_width(&ch.to_string(), &font, size, window))
                            )
                        })
                        .collect();
                    return Ok(format!("width={} {}", f32::from(width), chars.join(" ")));
                }
                // Whether the window draws as active (the platform's key window).
                "active" => return Ok(format!("active={}", window.is_window_active())),
                #[cfg(target_os = "macos")]
                "layer" => {
                    let view = crate::platform::native_view(window).ok_or("no native view")?;
                    let layer = view.layer().ok_or("no backing layer")?;
                    let bounds = layer.bounds();
                    return Ok(serde_json::json!({
                        "width": bounds.size.width, "height": bounds.size.height,
                        "scale": layer.contentsScale(), "gravity": layer.contentsGravity().to_string(),
                        "live": view.inLiveResize(),
                    })
                    .to_string());
                }
                // bounds: the window's origin and size on the screen.
                "bounds" => {
                    let bounds = window.bounds();
                    return Ok(format!(
                        "{},{} {}x{}",
                        f32::from(bounds.origin.x),
                        f32::from(bounds.origin.y),
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height)
                    ));
                }
                // Makes the window draw as active when the system can't activate the application
                // (a locked screen): it reports itself key and its delegate hears it became key.
                #[cfg(target_os = "macos")]
                "fakeactive" => {
                    self.fake_key = Some(Some(fake_key::native_window(window).ok_or("no native window")?));
                    return Ok("ok".into());
                }
                // The window that `fakeactive` made active isn't any more, as if another application was used.
                #[cfg(target_os = "macos")]
                "fakeinactive" => {
                    self.fake_key = Some(None);
                    return Ok("ok".into());
                }
                // Clicks the window's close button (`performClose:`). It runs from the run loop, as
                // a real click does: inside an update the should-close handler can't run, and the
                // window would close without it.
                #[cfg(target_os = "macos")]
                "close" => {
                    let native = fake_key::native_window(window).ok_or("no native window")?;
                    cx.foreground_executor().spawn(async move { fake_key::perform_close(native) }).detach();
                    return Ok("ok".into());
                }
                #[cfg(target_os = "macos")]
                // place X Y: moves the window's top left to a screen point, as the system's
                // coordinates put it (from the primary screen's top left), to lay windows out for
                // screen captures.
                "place" => {
                    let (Some(x), Some(y)) = (number(0), number(1)) else { return Err("expected X Y".into()) };
                    let native = fake_key::native_window(window).ok_or("no native window")?;
                    fake_key::place_window(native, x as f64, y as f64);
                    return Ok(format!("placed at {x},{y}"));
                }
                #[cfg(target_os = "macos")]
                "nswindow" => {
                    let native = fake_key::native_window(window).ok_or("no native window")?;
                    return Ok(fake_key::describe_window(native));
                }
                // ime mark|commit TEXT: what an input method sends the focused view: composed text
                // (`setMarkedText:selectedRange:replacementRange:`, the caret at its end) or committed
                // text (`insertText:replacementRange:`), so input method handling can be checked.
                #[cfg(target_os = "macos")]
                "ime" => {
                    let mode = args.first().copied().ok_or("expected mark or commit")?;
                    let text = line.splitn(3, ' ').nth(2).unwrap_or_default().to_owned();
                    let view = crate::platform::native_view(window).ok_or("no native view")? as *const _ as usize;
                    let mark = mode == "mark";
                    // AppKit calls back into the window, so send it once this update is over.
                    cx.foreground_executor()
                        .spawn(async move {
                            // SAFETY: the window's view, alive while its window is open (the
                            // check runs a moment later on the main thread).
                            let view = unsafe { &*(view as *const objc2_app_kit::NSView) };
                            fake_key::input_method(view, mark, &text);
                        })
                        .detach();
                }
                // nativekey CODE [MODIFIERS] [TEXT [PLAIN]]: a key pressed and released as the system sends it (an
                // `NSEvent` of the virtual key CODE typing TEXT), through the window's first
                // responder and the input context, which `key` and `type` go around. Without a TEXT
                // it is a modifier going down, with `shift`, or up. MODIFIERS are names joined by `+`
                // (`cmd+shift`); with `cmd` the application gets the key, menu shortcuts first.
                // TEXT has `\r`, `\e` and `\t` for Enter, Escape and Tab, `\s` for a space and `\_` for
                // the no-break space that Option+Space types. PLAIN is what the key types without the
                // modifiers, where that differs (`nativekey 49 alt \_ \s`).
                #[cfg(target_os = "macos")]
                "nativekey" => {
                    let code = number(0).ok_or("expected a key code")? as u16;
                    let modifiers = args.get(1).and_then(|names| fake_key::modifier_flags(names));
                    let text = args.get(if modifiers.is_some() { 2 } else { 1 });
                    let plain = if modifiers.is_some() { args.get(3) } else { None };
                    let unescape = |text: &&str| {
                        let text = text.replace("\\r", "\r").replace("\\e", "\u{1b}").replace("\\t", "\t");
                        text.replace("\\s", " ").replace("\\_", "\u{a0}")
                    };
                    let (text, plain) = (text.map(unescape), plain.map(unescape));
                    let modifiers = modifiers.unwrap_or(0);
                    let native = fake_key::native_window(window).ok_or("no native window")?;
                    cx.foreground_executor()
                        .spawn(async move { fake_key::press(native, code, modifiers, text.as_deref(), plain.as_deref()) })
                        .detach();
                    return Ok("ok".into());
                }
                // nativescroll X Y DX DY [PHASE]: a trackpad's event as the system sends it (an `NSEvent` to the window's
                // view), which draws with the next frame, not at once as after `scroll`. PHASE is `began`, `changed` (the
                // default), `ended`, or `glide` and `glided` for the momentum after it.
                #[cfg(target_os = "macos")]
                "nativescroll" => {
                    let position = at()?;
                    let delta = (number(2).unwrap_or(0.), number(3).unwrap_or(0.));
                    let phase = match args.get(4).copied().unwrap_or("changed") {
                        "began" => (1, 0),
                        "changed" => (2, 0),
                        "ended" => (4, 0),
                        "glide" => (0, 2),
                        "glided" => (0, 3),
                        other => return Err(format!("unknown phase {other}")),
                    };
                    let native = fake_key::native_window(window).ok_or("no native window")?;
                    let position = position.map(f32::from);
                    cx.foreground_executor().spawn(async move { fake_key::scroll(native, position, delta, phase) }).detach();
                    return Ok("ok".into());
                }
                #[cfg(target_os = "macos")]
                "buttons" => {
                    let native = fake_key::native_window(window).ok_or("no native window")?;
                    return Ok(fake_key::window_buttons(native));
                }
                // Brings the application and this window to the front, so that it draws as active.
                "activate" => {
                    cx.activate(true);
                    window.activate_window();
                }
                _ => return Err(format!("unknown command {command}")),
            }
            // Draw as the platform would on its next frame, so hit testing for the next event and
            // captures see the result even when no frames are presented. It is after what the event
            // deferred, as there: a listener for the focus only works from then on.
            window.defer(cx, |window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            Ok("ok".into())
        });
        match result {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) => format!("error: {error}"),
            Err(error) => format!("error: {error}"),
        }
    }
}

/// Fake activation for macOS: gpui takes a window's active state from `isKeyWindow`, asked when
/// its delegate hears `windowDidBecomeKey:`. With the screen locked no window can become key, so
/// the window's class answers `isKeyWindow` from a set of windows marked here, and the original
/// answer for the rest.
#[cfg(target_os = "macos")]
mod fake_key {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::sync::Mutex;

    use gpui::Window;
    use objc2::ffi;
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::sel;

    type IsKeyWindow = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool;

    /// The windows answering YES, by address.
    static KEY: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
    /// `isKeyWindow` as each patched class implemented it, by the class's address.
    static ORIGINAL: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

    unsafe extern "C-unwind" fn is_key_window(this: *mut AnyObject, sel: Sel) -> Bool {
        if KEY.lock().ok().and_then(|key| key.as_ref().map(|key| key.contains(&(this as usize)))).unwrap_or(false) {
            return Bool::YES;
        }
        // The original of the nearest patched class (a subclass, such as one KVO makes, inherits it).
        let original = ORIGINAL.lock().ok().and_then(|originals| {
            let originals = originals.as_ref()?;
            let mut class = unsafe { ffi::object_getClass(this) };
            while !class.is_null() {
                if let Some(&imp) = originals.get(&(class as usize)) {
                    return Some(imp);
                }
                class = unsafe { ffi::class_getSuperclass(class) };
            }
            None
        });
        match original {
            Some(imp) => unsafe { std::mem::transmute::<usize, IsKeyWindow>(imp)(this, sel) },
            None => Bool::NO,
        }
    }

    /// The window's `NSWindow`, by address.
    /// Sends the view composed (`mark`) or committed text as an input method does.
    pub(super) fn input_method(view: &objc2_app_kit::NSView, mark: bool, text: &str) {
        use objc2_foundation::{NSRange, NSString};
        let string = NSString::from_str(text);
        let length = string.length();
        let none = NSRange::new(objc2_foundation::NSNotFound as usize, 0);
        // SAFETY: the window's live view on the AppKit main thread; gpui's view implements both
        // messages (`NSTextInputClient`).
        unsafe {
            if mark {
                let _: () = msg_send![view, setMarkedText: &*string, selectedRange: NSRange::new(length, 0), replacementRange: none];
            } else {
                let _: () = msg_send![view, insertText: &*string, replacementRange: none];
            }
        }
    }

    const COMMAND: usize = 1 << 20;

    /// `NSEventModifierFlags` of names joined by `+`; none if one isn't a modifier's.
    pub(super) fn modifier_flags(names: &str) -> Option<usize> {
        names.split('+').try_fold(0, |flags, name| {
            Some(
                flags
                    | match name {
                        "shift" => 1 << 17,
                        "ctrl" => 1 << 18,
                        "alt" => 1 << 19,
                        "cmd" => COMMAND,
                        _ => return None,
                    },
            )
        })
    }

    #[repr(C)]
    struct CgEvent([u8; 0]);
    // SAFETY: how the runtime encodes a `CGEventRef`.
    unsafe impl objc2::RefEncode for CgEvent {
        const ENCODING_REF: objc2::Encoding = objc2::Encoding::Pointer(&objc2::Encoding::Struct("__CGEvent", &[]));
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, y: i32, x: i32, z: i32) -> *mut CgEvent;
        fn CGEventSetIntegerValueField(event: *mut CgEvent, field: u32, value: i64);
        fn CGEventSetDoubleValueField(event: *mut CgEvent, field: u32, value: f64);
        fn CGEventSetLocation(event: *mut CgEvent, at: objc2_foundation::NSPoint);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
    }

    /// Sends the window's view a trackpad's event (`NSResponder.scrollWheel:`), with the phases of the fingers and the momentum.
    pub(super) fn scroll(window: usize, at: gpui::Point<f32>, delta: (f32, f32), phase: (i64, i64)) {
        use objc2_foundation::{NSPoint, NSRect};
        // `CGEventField`: the deltas in fixed point and in points, whether they are continuous, and the phases.
        const FIXED: [u32; 2] = [93, 94];
        const POINTS: [u32; 2] = [96, 97];
        const CONTINUOUS: u32 = 88;
        const PHASE: u32 = 99;
        const MOMENTUM: u32 = 123;
        let window = window as *mut AnyObject;
        let (Some(class), Some(screens)) = (AnyClass::get(c"NSEvent"), AnyClass::get(c"NSScreen")) else { return };
        // SAFETY: the window is alive a moment after it was looked up, on the AppKit main thread; the events are released.
        unsafe {
            let view: *mut AnyObject = msg_send![window, contentView];
            let frame: NSRect = msg_send![view, frame];
            let all: *mut AnyObject = msg_send![screens, screens];
            let screen: *mut AnyObject = msg_send![all, firstObject];
            if screen.is_null() {
                return;
            }
            let screen: NSRect = msg_send![screen, frame];
            let event = CGEventCreateScrollWheelEvent2(std::ptr::null(), 0, 2, delta.1 as i32, delta.0 as i32, 0);
            if event.is_null() {
                return;
            }
            CGEventSetIntegerValueField(event, CONTINUOUS, 1);
            for (axis, delta) in [delta.1, delta.0].into_iter().enumerate() {
                CGEventSetDoubleValueField(event, FIXED[axis], delta.into());
                CGEventSetDoubleValueField(event, POINTS[axis], delta.into());
            }
            CGEventSetIntegerValueField(event, PHASE, phase.0);
            CGEventSetIntegerValueField(event, MOMENTUM, phase.1);
            // An event of no window has its place on the screen for its place in the window.
            let up = frame.size.height - f64::from(at.y);
            CGEventSetLocation(event, NSPoint::new(at.x.into(), screen.size.height - up));
            let native: *mut AnyObject = msg_send![class, eventWithCGEvent: event];
            let target: *mut AnyObject = msg_send![view, hitTest: NSPoint::new(at.x.into(), up)];
            if !native.is_null() && !target.is_null() {
                let _: () = msg_send![target, scrollWheel: native];
            }
            CFRelease(event.cast());
        }
    }

    /// Sends the window a key's events (`NSWindow.sendEvent:`), or the application one with Command.
    pub(super) fn press(window: usize, code: u16, modifiers: usize, text: Option<&str>, plain: Option<&str>) {
        use objc2_foundation::{NSPoint, NSString};
        const KEY_DOWN: usize = 10;
        const KEY_UP: usize = 11;
        const FLAGS_CHANGED: usize = 12;
        let window = window as *mut AnyObject;
        let kinds: &[usize] = if text.is_some() { &[KEY_DOWN, KEY_UP] } else { &[FLAGS_CHANGED] };
        let characters = NSString::from_str(text.unwrap_or_default());
        let unmodified = NSString::from_str(plain.or(text).unwrap_or_default());
        let Some(class) = AnyClass::get(c"NSEvent") else { return };
        for &kind in kinds {
            // SAFETY: the window is alive a moment after it was looked up, on the AppKit main
            // thread; the event is autoreleased.
            unsafe {
                let number: isize = msg_send![window, windowNumber];
                let event: *mut AnyObject = msg_send![
                    class,
                    keyEventWithType: kind,
                    location: NSPoint::new(0., 0.),
                    modifierFlags: modifiers,
                    timestamp: 0f64,
                    windowNumber: number,
                    context: std::ptr::null_mut::<AnyObject>(),
                    characters: &*characters,
                    charactersIgnoringModifiers: &*unmodified,
                    isARepeat: false,
                    keyCode: code
                ];
                let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
                let target = if modifiers & COMMAND != 0 { app } else { window };
                let _: () = msg_send![target, sendEvent: event];
            }
        }
    }

    pub(super) fn native_window(window: &Window) -> Option<usize> {
        let view = crate::platform::native_view(window)?;
        // SAFETY: the view belongs to this live window on the AppKit main thread.
        let native: *mut AnyObject = unsafe { msg_send![view, window] };
        (!native.is_null()).then_some(native as usize)
    }

    /// Moves the window so that its frame's top left is at `(x, y)` in screen points from the
    /// primary screen's top left (`setFrameTopLeftPoint:`, whose coordinates start at the
    /// primary screen's bottom left).
    pub(super) fn place_window(native: usize, x: f64, y: f64) {
        use objc2_foundation::{NSPoint, NSRect};
        let window = native as *mut AnyObject;
        // SAFETY: a window `native_window` found a moment ago, on the AppKit main thread.
        unsafe {
            let screen: *mut AnyObject = msg_send![window, screen];
            let screens: *mut AnyObject = msg_send![objc2::class!(NSScreen), screens];
            let primary: *mut AnyObject = msg_send![screens, firstObject];
            let primary = if primary.is_null() { screen } else { primary };
            if primary.is_null() {
                return;
            }
            let frame: NSRect = msg_send![primary, frame];
            let point = NSPoint::new(x, frame.size.height - y);
            let _: () = msg_send![window, setFrameTopLeftPoint: point];
        }
    }

    /// `class=… level=… hidesOnDeactivate=… minSize=… title=…` of the window.
    pub(super) fn describe_window(native: usize) -> String {
        let window = native as *mut AnyObject;
        // SAFETY: a window `native_window` found a moment ago, on the AppKit main thread.
        unsafe {
            let class = (*window).class().name().to_string_lossy().into_owned();
            let level: isize = msg_send![window, level];
            let hides: Bool = msg_send![window, hidesOnDeactivate];
            let key: Bool = msg_send![window, isKeyWindow];
            let main: Bool = msg_send![window, isMainWindow];
            let style: usize = msg_send![window, styleMask];
            let shadow: Bool = msg_send![window, hasShadow];
            let opaque: Bool = msg_send![window, isOpaque];
            let responder: *mut AnyObject = msg_send![window, firstResponder];
            let responder = responder.as_ref().map(|responder| responder.class().name().to_string_lossy().into_owned()).unwrap_or_default();
            let least: objc2_foundation::NSSize = msg_send![window, contentMinSize];
            let title: *mut objc2_foundation::NSString = msg_send![window, title];
            let title = title.as_ref().map(|title| title.to_string()).unwrap_or_default();
            format!(
                "class={class} level={level} hidesOnDeactivate={} key={} main={} styleMask={style:#x} hasShadow={} opaque={} minSize={}x{} responder={responder} title='{title}'",
                hides.as_bool(),
                key.as_bool(),
                main.as_bool(),
                shadow.as_bool(),
                opaque.as_bool(),
                least.width,
                least.height
            )
        }
    }

    /// The close, minimize and zoom buttons' frames as `x,y,w,h`, in points from the window
    /// content's top left.
    pub(super) fn window_buttons(native: usize) -> String {
        use objc2_foundation::NSRect;
        let window = native as *mut AnyObject;
        let mut frames = Vec::new();
        // SAFETY: a window `native_window` found a moment ago, on the AppKit main thread;
        // `standardWindowButton:` takes `NSWindowButton` values 0 to 2.
        unsafe {
            let content: *mut AnyObject = msg_send![window, contentView];
            let content_frame: NSRect = msg_send![content, frame];
            for kind in 0usize..3 {
                let button: *mut AnyObject = msg_send![window, standardWindowButton: kind];
                if button.is_null() {
                    frames.push("none".to_string());
                    continue;
                }
                let frame: NSRect = msg_send![button, frame];
                let superview: *mut AnyObject = msg_send![button, superview];
                let in_window: NSRect = msg_send![superview, convertRect: frame, toView: std::ptr::null::<AnyObject>()];
                let top = content_frame.size.height - (in_window.origin.y + in_window.size.height);
                frames.push(format!("{},{},{},{}", in_window.origin.x, top, in_window.size.width, in_window.size.height));
            }
        }
        frames.join(" ")
    }

    /// `performClose:` on the window: what a click on its close button does.
    pub(super) fn perform_close(native: usize) {
        // SAFETY: a window `native_window` found a moment ago, on the AppKit main thread.
        unsafe {
            let _: () = msg_send![native as *mut AnyObject, performClose: std::ptr::null::<AnyObject>()];
        }
    }

    /// Has the window's class answer `isKeyWindow` from the windows marked here.
    fn patch_class(native: usize) {
        let window = native as *mut AnyObject;
        // SAFETY: a live window from `native_window`, on the main thread; the replacement keeps
        // the method's signature (its type encoding is the original's).
        unsafe {
            let class = ffi::object_getClass(window) as *mut AnyClass;
            let sel = sel!(isKeyWindow);
            {
                let mut originals = ORIGINAL.lock().expect("originals");
                let originals = originals.get_or_insert_with(HashMap::new);
                if !originals.contains_key(&(class as usize)) {
                    let method = ffi::class_getInstanceMethod(class, sel);
                    let Some(original) = ffi::method_getImplementation(method) else { return };
                    let replacement: Imp = std::mem::transmute::<IsKeyWindow, Imp>(is_key_window);
                    // KVO may have created a subclass since the first fake activation.
                    // An inherited replacement already delegates through the superclass.
                    // Recording it as the original recurses on window teardown.
                    if original as usize != replacement as usize {
                        originals.insert(class as usize, original as usize);
                        ffi::class_replaceMethod(class, sel, replacement, ffi::method_getTypeEncoding(method));
                    }
                }
            }
        }
    }

    /// Marks the window key (and no other), or none, and tells the delegates as AppKit would.
    pub(super) fn make_key(native: Option<usize>) {
        if let Some(native) = native {
            patch_class(native);
        }
        // SAFETY: only windows that are open are asked, on the main thread.
        unsafe {
            let resigned: Vec<usize> = {
                let mut key = KEY.lock().expect("key windows");
                let key = key.get_or_insert_with(HashSet::new);
                let others = key.iter().copied().filter(|&other| Some(other) != native).collect();
                key.clear();
                key.extend(native);
                others
            };
            let nil: *mut AnyObject = std::ptr::null_mut();
            // Only windows still open: one faked before may have closed and been freed.
            let open: HashSet<usize> = {
                let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
                let windows: *mut AnyObject = msg_send![app, windows];
                let count: usize = msg_send![windows, count];
                (0..count)
                    .map(|index| {
                        let window: *mut AnyObject = msg_send![windows, objectAtIndex: index];
                        window as usize
                    })
                    .collect()
            };
            for other in resigned.into_iter().filter(|other| open.contains(other)) {
                let delegate: *mut AnyObject = msg_send![other as *mut AnyObject, delegate];
                if !delegate.is_null() {
                    let _: () = msg_send![delegate, windowDidResignKey: nil];
                }
            }
            let Some(native) = native else { return };
            let delegate: *mut AnyObject = msg_send![native as *mut AnyObject, delegate];
            if !delegate.is_null() {
                let _: () = msg_send![delegate, windowDidBecomeKey: nil];
            }
        }
    }
}
