use gpui::{AppContext as _, TestAppContext};
use jolt_protocol::ReadPathKinds;

use super::*;
use crate::log_data::LogData;
use crate::project_files::ProjectFiles;
use crate::test_support::{commit, know, repository};

#[gpui::test]
fn dropped_connections_go_unnoticed(cx: &mut TestAppContext) {
    drop_in_test(6);
    let of_test = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(of_test.path()).unwrap();
    let new = Arc::new(std::sync::Mutex::new(0));
    let told = new.clone();
    cx.update(|cx| cx.observe_global::<NewSession>(move |_| *told.lock().unwrap() += 1).detach());
    let kinds: Vec<_> = cx.update(|cx| {
        let ask = |number: usize| {
            let paths = vec![folder(MachinePath::new(&root.join(number.to_string()))); number];
            ask(MachinePath::new(&root), |_| ReadPathKinds { paths }, cx)
        };
        (1..=100).map(ask).collect()
    });
    cx.run_until_parked();
    let kinds: Vec<_> = kinds.into_iter().map(|kinds| kinds.now_or_never().flatten().unwrap().len()).collect();
    assert_eq!(kinds, (1..=100).collect::<Vec<_>>());
    assert_eq!(*new.lock().unwrap(), 0);
    drop_in_test(0);
}

#[gpui::test]
fn what_the_worker_has_forgotten_is_asked_for_again(cx: &mut TestAppContext) {
    let (_of_test, repository) = repository(&[("a.txt", "a\n")]);
    let root = repository.root().to_owned();
    let files = know(MachinePath::new(&root), &[""], cx);
    let log = cx.new(|cx| LogData::new(root.clone().into(), cx));
    log.update(cx, |log, cx| log.refresh(cx));
    cx.run_until_parked();
    let names = |files: &gpui::Entity<ProjectFiles>, cx: &mut TestAppContext| {
        files.read_with(cx, |files, _| {
            files.folders().get(MachinePath::new(&root)).unwrap().entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>()
        })
    };
    let (before, subject) = (names(&files, cx), |log: &LogData, _: &App| log.refs().clone());
    let head = log.read_with(cx, subject);

    std::fs::write(root.join("b.txt"), "b\n").unwrap();
    commit(MachinePath::new(&root), &[("c.txt", "c\n")], "second");
    cx.run_until_parked();
    assert_eq!(names(&files, cx), before, "nobody has told");
    cx.update(|cx| disturb("drop", cx));
    cx.run_until_parked();
    assert_eq!(names(&files, cx), before, "the same session goes on");

    let waits = cx.update(|cx| ask(MachinePath::new(&root), |_| ReadPathKinds { paths: vec![folder(MachinePath::new(&root))] }, cx));
    // A refresh is on its way too.
    log.update(cx, |log, cx| log.refresh(cx));
    cx.update(|cx| disturb("forget", cx));
    cx.run_until_parked();
    assert_eq!(names(&files, cx), ["a.txt", "b.txt", "c.txt"].map(|name| root.join(name)));
    assert_ne!(*log.read_with(cx, subject), *head);
    assert!(log.read_with(cx, |log, _| !log.loading() && log.reading() > 0));
    // And once more.
    cx.update(|cx| disturb("forget", cx));
    log.update(cx, |log, cx| log.refresh(cx));
    cx.run_until_parked();
    assert!(log.read_with(cx, |log, _| !log.loading()));
    assert_eq!(waits.now_or_never().flatten().unwrap().len(), 1);
}
