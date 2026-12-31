//! Against the real rust-analyzer, which must be on the `PATH`:
//! `cargo test -p jolt-lsp --test rust_analyzer -- --ignored --nocapture`

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use jolt_lsp::{Client, ClientConfig, DocumentationLayout, Event, FileChange, Output, RunningServer, ServerCommand, ServerConfig, State};
use jolt_util::machine_path::MachinePath;
use ropey::Rope;

const WAIT: Duration = Duration::from_secs(20);

#[test]
#[ignore = "needs rust-analyzer"]
fn errors_come_and_go() {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("analyzed project");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"analyzed\"\nedition = \"2024\"\n[workspace]\n").unwrap();
    let path = root.join("src/main.rs");
    let source = "fn main() {\n    let name = \"é𝄞\"; let count: u32 = name;\n}\n";
    fs::write(&path, source).unwrap();

    let start = Instant::now();
    let (sender, events) = mpsc::channel();
    let command = ServerCommand { program: "rust-analyzer".into(), args: Vec::new(), env: Vec::new(), folder: root.clone() };
    let server = ServerConfig {
        name: "rust-analyzer".into(),
        command,
        roots: vec![root.clone()],
        initialization_options: None,
        configuration: None,
    };
    let config = ClientConfig {
        name: "rust-analyzer".into(),
        roots: vec![root.into()],
        documentation_layout: DocumentationLayout::PathAndSignature,
        saved_text_sources: vec!["rustc".into()],
        check_progress: Some("rust-analyzer/flycheck/".into()),
        formats_on_typing: true,
        switches_source_and_header: false,
        action_kinds: vec![("extract_variable:".into(), "refactor.extract.variable".into())],
    };
    // The worker is between the two in Jolt.
    let running = Arc::new(OnceLock::<RunningServer>::new());
    let outgoing = running.clone();
    let send = move |message| outgoing.wait().send(message);
    let client = Client::new(config, Box::new(move |event| drop(sender.send(event))), Box::new(send));
    let told = client.clone();
    let listener = move |output| match output {
        Output::Running(answer) => told.started(&answer),
        Output::Message(message) => told.received(&message),
        Output::Errors(text) => told.wrote_errors(&text),
        Output::Ended(reason) => told.ended(&reason),
    };
    let server = RunningServer::start(server);
    assert!(running.set(server.clone()).is_ok());
    server.hear(Box::new(listener));
    let wait_for = |what: &str, done: &dyn Fn(&Event) -> bool| {
        while let Ok(event) = events.recv_timeout(WAIT) {
            println!("{:.2?} {event:?}", start.elapsed());
            if let Event::Diagnostics(path) = &event {
                client.diagnostics(path).iter().for_each(|diagnostic| println!("  {:?} {:?}", diagnostic.range, diagnostic.info.message));
            }
            if done(&event) {
                return;
            }
        }
        panic!("waited too long for {what}: {}", client.error_output());
    };

    wait_for("the start", &|event| *event == Event::StateChanged(State::Running));
    client.open(MachinePath::new(&path), "rust", &Rope::from_str(source));
    let mismatch =
        || client.diagnostics(MachinePath::new(&path)).into_iter().find(|diagnostic| diagnostic.info.message.contains("expected `u32`"));
    wait_for("the error", &|_| mismatch().is_some());
    let range = mismatch().unwrap().range;
    let text: Vec<char> = source.chars().collect();
    assert_eq!(text[range.clone()].iter().collect::<String>(), "name");

    let offset = source.chars().take_while(|ch| *ch != ':').count() - 1;
    let hover = futures::executor::block_on(client.hover(MachinePath::new(&path), offset).unwrap()).unwrap();
    println!("{hover:?}");
    assert_eq!(text[hover.range].iter().collect::<String>(), "count");
    assert_eq!(hover.documentation.definition.as_deref(), Some("let count: u32"));

    let name = text.windows(4).position(|word| *word == ['n', 'a', 'm', 'e']).unwrap();
    let mut found = futures::executor::block_on(client.occurrences(MachinePath::new(&path), name).unwrap());
    found.sort_by_key(|(range, _)| range.start);
    assert_eq!(found, [(name..name + 4, false), (range.clone(), false)]);

    let (range_to_rename, placeholder) =
        futures::executor::block_on(client.prepare_rename(MachinePath::new(&path), name).unwrap()).unwrap().unwrap();
    assert_eq!((range_to_rename, placeholder), (name..name + 4, None));
    let renamed = futures::executor::block_on(client.rename(MachinePath::new(&path), name, "title".into()).unwrap()).unwrap();
    println!("{renamed:?}");
    let [FileChange::Edit { path: of, edits, .. }] = &renamed[..] else { panic!("one file's edits") };
    assert_eq!((of.as_local().unwrap(), edits.len()), (path.as_path(), 2));
    let refused = futures::executor::block_on(client.rename(MachinePath::new(&path), name, "1 2".into()).unwrap());
    println!("{:?}", refused.map_err(jolt_lsp::message).unwrap_err());
    let formatted = futures::executor::block_on(client.format(MachinePath::new(&path), None, (4, false)).unwrap()).unwrap();
    println!("{formatted:?}");
    assert!(!formatted.is_empty());
    assert!(client.format(MachinePath::new(&path), Some(0..5), (4, false)).is_none());

    // `count: u32 = name` without its `;`, as if the `=` was typed last.
    let semicolon = range.end;
    client.change(MachinePath::new(&path), semicolon..semicolon + 1, "");
    assert!(client.formats_after('=') && !client.formats_after('a'));
    let equals = range.start - 1;
    let typed = futures::executor::block_on(client.format_after(MachinePath::new(&path), equals, '=', (4, false)).unwrap()).unwrap();
    println!("{typed:?}");
    assert_eq!(typed.iter().map(|edit| edit.new_text.as_str()).collect::<Vec<_>>(), [";"]);
    client.change(MachinePath::new(&path), semicolon..semicolon, ";");

    // It gives all it takes out one kind, and they are told apart.
    assert!(client.has_actions_of("refactor.extract.variable") && !client.has_actions_of("refactor.extract.constant"));
    let place = source.chars().take_while(|ch| *ch != '"').count();
    let asked = client.actions_of(MachinePath::new(&path), place..place, &["refactor.extract.variable"]).unwrap();
    let found = futures::executor::block_on(asked).unwrap();
    assert_eq!(found.actions.iter().map(|action| action.title.as_str()).collect::<Vec<_>>(), ["Extract into variable"], "{found:?}");

    // As if what is typed after `name` wasn't there, and then as it is.
    client.change(MachinePath::new(&path), range.end..range.end, "..na");
    let version = client.version(MachinePath::new(&path));
    let supposed =
        std::iter::repeat_with(|| client.suppose(MachinePath::new(&path), range.end..range.end + 4)).take(500).find_map(|supposed| {
            std::thread::sleep(Duration::from_millis(10));
            supposed
        });
    let supposed = supposed.expect("it answers what it was asked");
    let asked = supposed.client().actions_of(MachinePath::new(&path), range.clone(), &["refactor.inline"]).unwrap();
    let found = futures::executor::block_on(asked).unwrap();
    assert_eq!(found.actions.iter().map(|action| action.title.as_str()).collect::<Vec<_>>(), ["Inline variable"], "{found:?}");
    let inlined = supposed.client().changed_text(found.actions[0].clone(), MachinePath::new(&path), str::to_owned);
    assert_eq!(futures::executor::block_on(inlined).unwrap(), "fn main() {\n    let count: u32 = \"é𝄞\";\n}\n");
    assert!(supposed.holds());
    drop(supposed);
    assert_eq!(client.version(MachinePath::new(&path)), version);
    client.change(MachinePath::new(&path), range.end..range.end + 4, "");
    let hover = futures::executor::block_on(client.hover(MachinePath::new(&path), offset).unwrap()).unwrap();
    assert_eq!(hover.documentation.definition.as_deref(), Some("let count: u32"));

    // This error is from `cargo check`, which reads the file and runs again once it is saved.
    client.change(MachinePath::new(&path), range.clone(), "7");
    let bytes = |offset| source.char_indices().nth(offset).unwrap().0;
    fs::write(&path, [&source[..bytes(range.start)], "7", &source[bytes(range.end)..]].concat()).unwrap();
    client.save(MachinePath::new(&path));
    wait_for("the error to go", &|event| matches!(event, Event::Diagnostics(_)) && mismatch().is_none());

    client.stop();
    server.stop();
    wait_for("the stop", &|event| *event == Event::StateChanged(State::ShutdownNormally));
}
