//! Tells which keys each component takes, to compare with what the component it is ported from has in its input maps. Each specimen
//! that can have the focus gets it, then every key.

use anyhow::Result;
use gpui::{AnyWindowHandle, App, AsyncApp, KeyUpEvent, Keystroke, PlatformInput};

use crate::capture::{bring_into_view, close_others, draw, enter, leave, others, picture, placed};
use crate::gallery;
use crate::pages::{self, PAGES, Page};
use crate::specimen::{Kind, Placed, Specimens, State};

/// The keys that have bindings with any modifiers.
const NAMED: &[&str] =
    &["up", "down", "left", "right", "home", "end", "pageup", "pagedown", "space", "enter", "backspace", "delete", "insert"];
const MODIFIERS: &[&str] = &["", "shift-", "alt-", "ctrl-", "cmd-", "shift-alt-", "shift-ctrl-", "shift-cmd-"];
/// These with others, and last what may take the focus away.
const OTHERS: &[&str] = &[
    "f2",
    "a",
    "ctrl-a",
    "ctrl-b",
    "ctrl-c",
    "ctrl-d",
    "ctrl-e",
    "ctrl-f",
    "ctrl-h",
    "ctrl-k",
    "ctrl-n",
    "ctrl-p",
    "ctrl-v",
    "ctrl-w",
    "ctrl-x",
    "ctrl-y",
    "ctrl-\\",
    "cmd-a",
    "cmd-c",
    "cmd-f",
    "cmd-n",
    "cmd-v",
    "cmd-x",
    "cmd-z",
    "cmd-\\",
    "shift-cmd-z",
    "tab",
    "shift-tab",
    "ctrl-tab",
    "escape",
];

/// Prints them for these pages, or for all, a line for each specimen: the keys that it takes, and those that only change its picture.
pub fn run(pages: Vec<String>, cx: &mut App) {
    cx.set_global(Specimens::recorded());
    let pages: Vec<&'static Page> =
        if pages.is_empty() { PAGES.iter().collect() } else { pages.iter().filter_map(|id| pages::find(id)).collect() };
    cx.spawn(async move |cx| {
        let result = tell_all(&pages, cx).await;
        if let Err(error) = &result {
            eprintln!("{error:#}");
        }
        std::process::exit(i32::from(result.is_err()));
    })
    .detach();
}

async fn tell_all(pages: &[&'static Page], cx: &mut AsyncApp) -> Result<()> {
    let window = cx.update(|cx| gallery::open(None, true, cx)).await?;
    // Without a hold on its view, which a key may use.
    let own = AnyWindowHandle::from(window);
    let named = MODIFIERS.iter().flat_map(|modifiers| NAMED.iter().map(move |key| format!("{modifiers}{key}")));
    // For the whole run, which is all that the program does.
    let keys: Vec<&'static str> = named.map(|key| &*key.leak()).chain(OTHERS.iter().copied()).collect();
    for page in pages {
        window.update(cx, |gallery, _, cx| gallery.show(page, cx))?;
        draw(window.into(), cx)?;
        for index in 0..placed(window, cx)?.len() {
            let specimen = bring_into_view(window, index, cx)?;
            let focusable = matches!(specimen.kind, Kind::Shown(states) if states.contains(&State::Focused));
            if !focusable {
                continue;
            }
            enter(own, &specimen, State::Focused, cx)?;
            if own.update(cx, |_, window, cx| window.focused(cx).is_none())? {
                println!("{}\t{}\t{}\tnot reached by Tab", page.id, specimen.section, specimen.name);
                continue;
            }
            let mut taken = Vec::new();
            for &key in &keys {
                if press(own, &specimen, key, cx).await? {
                    taken.push(key);
                }
            }
            // A key that changes something without being taken goes on to what is around the component.
            let others: Vec<_> = keys.iter().copied().filter(|key| !taken.contains(key)).collect();
            let changing = changing(own, &specimen, &others, cx).await?;
            leave(window.into(), State::Focused, cx)?;
            println!("{}\t{}\t{}\t{}\t{}", page.id, specimen.section, specimen.name, taken.join(" "), changing.join(" "));
        }
    }
    Ok(())
}

/// Whether the specimen takes the key, which goes down and up.
async fn press(window: AnyWindowHandle, specimen: &Placed, key: &'static str, cx: &mut AsyncApp) -> Result<bool> {
    let keystroke = Keystroke::parse(key)?;
    let (taken, kept) = window.update(cx, |_, window, cx| {
        let focus = window.focused(cx);
        let down = window.dispatch_keystroke(keystroke.clone(), cx);
        let up = !window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx).propagate;
        window.draw(cx).clear(cx);
        // A click by a key goes on to what is around, as gpui does it.
        let said = gallery::take_said(cx).is_some();
        (down || up || said, focus.is_some() && window.focused(cx) == focus)
    })?;
    let opened = !others(window, cx).is_empty();
    close_others(window, cx).await?;
    if !kept {
        leave(window, State::Focused, cx)?;
        enter(window, specimen, State::Focused, cx)?;
    }
    Ok(taken || opened)
}

/// Those of the keys that change the picture: halves them as long as they do.
async fn changing(window: AnyWindowHandle, specimen: &Placed, keys: &[&'static str], cx: &mut AsyncApp) -> Result<Vec<&'static str>> {
    let (mut groups, mut found) = (vec![keys], Vec::new());
    while let Some(group) = groups.pop() {
        let before = picture(window, Some(specimen.bounds), cx)?.0;
        for key in group {
            press(window, specimen, key, cx).await?;
        }
        if picture(window, Some(specimen.bounds), cx)?.0 == before {
            continue;
        }
        match group {
            [key] => found.push(*key),
            _ => {
                let (first, second) = group.split_at(group.len() / 2);
                groups.extend([second, first]);
            }
        }
    }
    Ok(found)
}
