// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/test/data/actions (toggleBold, toggleCodeSpan, toggleItalic, toggleStrikethrough)
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/CreateOrChangeListActionTest.kt
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/MarkdownCreateLinkActionTest.kt
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/MarkdownStylingActionsConsistencyTest.kt
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/MarkdownToggleBoldTest.java
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/MarkdownToggleCodeSpanTest.java
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/MarkdownToggleStrikeThroughTest.java
// - plugins/markdown/test/src/org/intellij/plugins/markdown/actions/SetHeaderLevelActionTest.kt

use super::*;

const BOLD: Styling = Styling::Style(Style::Bold);
const ITALIC: Styling = Styling::Style(Style::Italic);
const STRIKETHROUGH: Styling = Styling::Style(Style::Strikethrough);
const CODE: Styling = Styling::Style(Style::Code);
const BULLETS: Styling = Styling::List(ListKind::Bullets);
const NUMBERS: Styling = Styling::List(ListKind::Numbers);
const TASKS: Styling = Styling::List(ListKind::Tasks);

/// A text with its marks for selections and carets.
fn draft(marked: &str) -> Draft {
    let (mut text, mut rest) = (String::new(), marked);
    let mut carets: Vec<CaretState<usize>> = Vec::new();
    let (mut start, mut caret) = (None, None);
    while !rest.is_empty() {
        let at = text.chars().count();
        if let Some(after) = rest.strip_prefix("<selection>") {
            (start, caret, rest) = (Some(at), None, after);
        } else if let Some(after) = rest.strip_prefix("<caret>") {
            match start {
                Some(_) => caret = Some(at),
                None => carets.push(CaretState::at(at)),
            }
            rest = after;
        } else if let Some(after) = rest.strip_prefix("</selection>") {
            let start = start.take().expect("a start");
            carets.push(CaretState::selecting((start, at), caret.unwrap_or(at)));
            rest = after;
        } else {
            let c = rest.chars().next().expect("a character");
            text.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    Draft::new(&Document::from_text(&text), carets)
}

/// The text with marks, the carets of selections only where they are asked for.
fn marked(draft: &Draft, with_carets: bool) -> String {
    let mut marks: Vec<(usize, u8, &str)> = Vec::new();
    for caret in &draft.carets {
        let (start, end) = caret.selection();
        if caret.selects() {
            marks.extend([(start, 1, "<selection>"), (end, 3, "</selection>")]);
        }
        if !caret.selects() || with_carets {
            marks.push((caret.caret, 2, "<caret>"));
        }
    }
    marks.sort();
    let mut text: Vec<char> = draft.chars();
    let mut out = String::new();
    let end = text.len();
    text.push('\0');
    for (at, c) in text.iter().enumerate() {
        out.extend(marks.iter().filter(|mark| mark.0 == at).map(|mark| mark.2));
        if at < end {
            out.push(*c);
        }
    }
    out
}

fn state(styling: Styling, text: &str) -> State {
    let draft = draft(text);
    client::states(&mut jolt_plugins::client::Runtime::new(Default::default()).session(), &draft.document, &draft.carets, [styling])
        .unwrap()[0]
}

fn performed(styling: Styling, text: &str) -> String {
    let mut draft = draft(text);
    let mut session = jolt_plugins::client::Runtime::new(Default::default()).session();
    client::perform(&mut session, "markdown", styling.id(), &draft.document.clone(), &mut draft, || None).unwrap();
    marked(&draft, text.contains("<caret></selection>"))
}

#[track_caller]
fn check(styling: Styling, before: &str, after: &str) {
    assert!(state(styling, before).enabled, "{styling:?} of {before:?}");
    assert_eq!(performed(styling, before), after, "{styling:?} of {before:?}");
}

#[test]
fn whole_lines_become_code_between_fences() {
    for (before, after) in [
        ("before <selection>one\n\n<caret></selection>after", "before `<selection>one`\n\n<caret></selection>after"),
        (
            "> first\n><selection>second<caret></selection>\n> after",
            "> first\n> ```\n><selection>second<caret></selection>\n> ```\n> after",
        ),
        (
            "> Before\n> <selection>print(1)\n> print(2)<caret></selection>",
            "> Before\n> ```\n> <selection>print(1)\n> print(2)<caret></selection>\n> ```",
        ),
        (
            "> Prefix:<selection>print(1)\n> print(2)<caret></selection>.",
            "> Prefix:\n> ```\n> <selection>print(1)\n> print(2)<caret></selection>\n> ```\n> .",
        ),
        ("<selection>-<caret></selection>", "```\n<selection>-<caret></selection>\n```"),
        ("# <selection>Title<caret></selection>", "# `<selection>Title<caret></selection>`"),
        ("Text\n\n<selection>  a\n  b<caret></selection>", "Text\n\n```\n<selection>  a\n  b<caret></selection>\n```"),
        ("- <selection>one\ntwo<caret></selection>\n  after", "- ```\n  <selection>one\n  two<caret></selection>\n  ```\n  after"),
        ("<selection>print(1)\n<caret></selection>After", "```\n<selection>print(1)\n<caret></selection>```\nAfter"),
        ("- <selection>one\n  two<caret></selection>\n- next", "- ```\n  <selection>one\n  two<caret></selection>\n  ```\n- next"),
        ("> - <selection>one\n> two<caret></selection>", "> - ```\n>   <selection>one\n>   two<caret></selection>\n>   ```"),
        (
            "- Item:\n<selection>  print(1)\n  print(2)<caret></selection>\n- Next",
            "- Item:\n  ```\n<selection>  print(1)\n  print(2)<caret></selection>\n  ```\n- Next",
        ),
        (
            "-\t<selection>one\n\ttwo<caret></selection>\n- next",
            "-\t```\n     <selection>one\n     two<caret></selection>\n     ```\n- next",
        ),
        (
            "Before\n<selection>if ready:\n    print(\"```\")<caret></selection>\nAfter",
            "Before\n````\n<selection>if ready:\n    print(\"```\")<caret></selection>\n````\nAfter",
        ),
        ("- <selection>one\n- two<caret></selection>", "```\n- <selection>one\n- two<caret></selection>\n```"),
        (
            "Prefix:<selection>print(1)\nprint(2)<caret></selection>.",
            "Prefix:\n```\n<selection>print(1)\nprint(2)<caret></selection>\n```\n.",
        ),
        ("Before<selection>\nprint(1)<caret></selection>", "Before<selection>\n```\nprint(1)<caret></selection>\n```"),
        ("> <selection>one\n\n> two<caret></selection>\n> after", "```\n> <selection>one\n\n> two<caret></selection>\n```\n> after"),
        ("<caret>", "`<caret>`"),
        (
            "```<selection>This is markdown sample: `` code `monospace` ``;<caret></selection>```",
            "<selection>This is markdown sample: `` code `monospace` ``;<caret></selection>",
        ),
        (
            "Example: <selection>This is markdown sample: `` code `monospace` ``;<caret></selection>",
            "Example: ```<selection>This is markdown sample: `` code `monospace` ``;<caret></selection>```",
        ),
        ("> <selection>one\n\n<caret></selection>> after", "> ```\n> <selection>one\n> ```\n\n<caret></selection>> after"),
        ("Before\n<selection>print(1)<caret></selection>", "Before\n```\n<selection>print(1)<caret></selection>\n```"),
    ] {
        check(CODE, before, after);
    }
}

#[test]
fn italic() {
    for (before, after) in [
        (
            "An _<selection>h1<caret></selection>_ header\n============\n\nParagraphs are _<selection>separated<caret></selection>_ by a blank line.\n\n2nd paragraph. *Italic*, **bold**, and `monospace`. Itemized lists\nlook like:\n\n  * this _<selection>one<caret></selection>_\n  * that _<selection>one<caret></selection>_\n  * the other one\n\nNote that --- not considering the asterisk --- the actual text\ncontent starts at 4-columns in.\n\n> Block _<selection>quotes<caret></selection>_ are\n> _<selection>written<caret></selection>_ like so.\n>\n> They can span multiple paragraphs,\n> if you _<selection>like<caret></selection>_.\n",
            "An <selection>h1<caret></selection> header\n============\n\nParagraphs are <selection>separated<caret></selection> by a blank line.\n\n2nd paragraph. *Italic*, **bold**, and `monospace`. Itemized lists\nlook like:\n\n  * this <selection>one<caret></selection>\n  * that <selection>one<caret></selection>\n  * the other one\n\nNote that --- not considering the asterisk --- the actual text\ncontent starts at 4-columns in.\n\n> Block <selection>quotes<caret></selection> are\n> <selection>written<caret></selection> like so.\n>\n> They can span multiple paragraphs,\n> if you <selection>like<caret></selection>.\n",
        ),
        (
            "An <selection>h1<caret></selection> header\n============\n\nParagraphs are <selection>separated<caret></selection> by a blank line.\n\n2nd paragraph. *Italic*, **bold**, and `monospace`. Itemized lists\nlook like:\n\n  * this <selection>one<caret></selection>\n  * that <selection>one<caret></selection>\n  * the other one\n\nNote that --- not considering the asterisk --- the actual text\ncontent starts at 4-columns in.\n\n> Block <selection>quotes<caret></selection> are\n> <selection>written<caret></selection> like so.\n>\n> They can span multiple paragraphs,\n> if you <selection>like<caret></selection>.\n",
            "An *<selection>h1<caret></selection>* header\n============\n\nParagraphs are *<selection>separated<caret></selection>* by a blank line.\n\n2nd paragraph. *Italic*, **bold**, and `monospace`. Itemized lists\nlook like:\n\n  * this *<selection>one<caret></selection>*\n  * that *<selection>one<caret></selection>*\n  * the other one\n\nNote that --- not considering the asterisk --- the actual text\ncontent starts at 4-columns in.\n\n> Block *<selection>quotes<caret></selection>* are\n> *<selection>written<caret></selection>* like so.\n>\n> They can span multiple paragraphs,\n> if you *<selection>like<caret></selection>*.\n",
        ),
        (
            "<selection>Aa<caret></selection>aaaa <selection>aa<caret></selection>aaaa aa<selection>aa<caret></selection>aa\naaaaa<selection>aa<caret></selection> aaaa<selection>aa<caret></selection>",
            "*<selection>Aa<caret></selection>*aaaa *<selection>aa<caret></selection>*aaaa aa*<selection>aa<caret></selection>*aa\naaaaa*<selection>aa<caret></selection>* aaaa*<selection>aa<caret></selection>*",
        ),
        (
            "*Ab<selection>ac<caret></selection>aba* *<selection>dab<caret></selection>acaba* *eaba<selection>caba<caret></selection>*\n\n*Two <selection>words<caret></selection>*\n\n_Two <selection>words<caret></selection>_",
            "*Ab*<selection>ac<caret></selection>*aba* <selection>dab<caret></selection>*acaba* *eaba*<selection>caba<caret></selection>\n\n*Two* <selection>words<caret></selection>\n\n_Two_ <selection>words<caret></selection>",
        ),
        ("F<caret>oo <caret>", "F*<caret>*oo *<caret>*"),
        ("Simple <selection>test</selection> text", "Simple *<selection>test</selection>* text"),
    ] {
        check(ITALIC, before, after);
    }
}

#[test]
fn bold_and_strikethrough() {
    check(BOLD, "<caret>\n", "**<caret>**\n");
    check(STRIKETHROUGH, "F<caret>oo", "F~~<caret>~~oo");
    check(STRIKETHROUGH, "<selection>abc</selection> abc", "~~<selection>abc</selection>~~ abc");
    check(STRIKETHROUGH, "- <selection>abc</selection>", "- ~~<selection>abc</selection>~~");
    check(STRIKETHROUGH, "><selection>abc</selection>", ">~~<selection>abc</selection>~~");
    check(STRIKETHROUGH, "a<selection>b</selection>c", "a~~<selection>b</selection>~~c");
    assert!(state(BOLD, "**fo<caret>o**").on);
    check(CODE, "See `<selection>one-two`</selection> here", "See <selection>one-two</selection> here");
}

#[test]
fn each_goes_on_and_off_again() {
    for (styling, sign) in [(BOLD, "**"), (ITALIC, "*"), (STRIKETHROUGH, "~~")] {
        let with = |text: &str| text.replace('$', sign);
        for (without, on) in [
            (
                "Some <selection>arbitrary</selection> text\nSome other line",
                "Some $<selection>arbitrary</selection>$ text\nSome other line",
            ),
            (
                "<selection>Some arbitrary text</selection>\nSome other line",
                "$<selection>Some arbitrary text</selection>$\nSome other line",
            ),
            ("Same <selection>as `One-To-Many`, but</selection> allowing", "Same $<selection>as `One-To-Many`, but</selection>$ allowing"),
        ] {
            check(styling, without, &with(on));
            check(styling, &with(on), without);
        }
        let line = "<selection>Some arbitrary text\n<caret></selection>Some other line";
        let on = with("$<selection>Some arbitrary text$\n<caret></selection>Some other line");
        check(styling, line, &on);
        check(styling, &on, line);
        let inner = if sign == "**" { "_" } else { "**" };
        let nested = format!("{sign}{inner}<selection>arbitrary</selection>{inner}{sign}");
        check(styling, &nested, &format!("{inner}<selection>arbitrary</selection>{inner}"));
    }
}

#[test]
fn some_places_get_no_style() {
    for (styling, sign) in [(BOLD, "**"), (ITALIC, "*"), (STRIKETHROUGH, "~~")] {
        for text in [
            "Some `arbi<caret>trary` text",
            "Some text\n\n```python\nsome_cal<caret>l()\n```",
            "Click [<selection>JetBrains</selection>](https://jetbrains.com) here",
            "Click [text](https://exa<caret>mple.com) here",
            "Visit <https://exa<caret>mple.com>",
            "Visit https://exa<caret>mple.com",
            "[@test] ../path/he<caret>re.py",
            "@path/he<caret>re.py",
            "Same as `One-To-<selection>Many`, but allowing</selection> to reference",
            "Same <selection>as `One-To</selection>-Many`, but allowing",
            "Same as $One-To-<selection>Many$, but allowing</selection>",
            "Click [Jet<selection>Brains](https://jetbrains.com) here</selection>",
            "See `one-<selection>two`</selection> here",
            "See $one-<selection>two$</selection> here",
            "See <selection>[one-two]</selection>(https://example.com) here",
            "![alt][file:ima<caret>ge.png] [text][file:ima<caret>ge.png]\n\n[file:image.png]: image.png",
        ] {
            assert!(!state(styling, &text.replace('$', sign)).enabled, "{styling:?} of {text:?}");
        }
    }
    assert!(!state(CODE, "Some text\n\n```python\nsome_cal<caret>l()\n```").enabled);
    assert!(!state(CODE, "See `one-<selection>two`</selection> here").enabled);
}

#[test]
fn each_selected_cell_of_a_table_gets_it() {
    let table = |row: &str| format!("| Feature | Markdown | MDX |\n|---------|----------|-----|\n{row}\n| React | no | yes |");
    let selected = |row: &str| table(&format!("<selection>{row}</selection>"));
    let steps = |row: &str, stylings: &[Styling]| {
        let mut draft = draft(&selected(row));
        for styling in stylings {
            assert!(styling.native_state(&draft).enabled, "{styling:?} of {row:?}");
            styling.perform(&mut draft, None);
        }
        draft.document.contents()
    };
    let plain = "| Headings | yes | yes |";
    assert_eq!(steps(plain, &[STRIKETHROUGH]), table("| ~~Headings~~ | ~~yes~~ | ~~yes~~ |"));
    assert_eq!(steps(plain, &[CODE]), table("| `Headings` | `yes` | `yes` |"));
    assert_eq!(steps(plain, &[STRIKETHROUGH, STRIKETHROUGH]), table(plain));
    assert_eq!(steps(plain, &[BOLD, ITALIC, BOLD]), table("| *Headings* | *yes* | *yes* |"));
    assert_eq!(steps("| Headings | ~~yes~~ | no |", &[STRIKETHROUGH]), table("| ~~Headings~~ | ~~yes~~ | ~~no~~ |"));
    assert_eq!(steps("| Headings |   | no |", &[STRIKETHROUGH]), table("| ~~Headings~~ |   | ~~no~~ |"));
    assert_eq!(steps("| ==**Headings**== | ==**yes**== | ==**yes**== |", &[BOLD]), table("| ==Headings== | ==yes== | ==yes== |"));
}

#[test]
fn links_come_and_go() {
    let wrapped = |text: &str, copied: Option<&str>| {
        let mut draft = draft(text);
        let mut session = jolt_plugins::client::Runtime::new(Default::default()).session();
        client::perform(&mut session, "markdown", Styling::Link.id(), &draft.document.clone(), &mut draft, || copied.map(str::to_owned))
            .unwrap();
        marked(&draft, false)
    };
    assert_eq!(wrapped("Some <selection>read more</selection> text", None), "Some [read more](<caret>) text");
    assert_eq!(
        wrapped("Some <selection>read more</selection> text", Some("https://a.b")),
        "Some [read more](<selection>https://a.b</selection>) text"
    );
    assert_eq!(wrapped("Some <selection>https://example.com</selection> text", None), "Some [<caret>](https://example.com) text");
    assert_eq!(wrapped("Some [re<selection>ad</selection> more](a) text", None), "Some re<selection>ad</selection> more text");
    assert_eq!(wrapped("Some [read<caret> more](a) text", None), "Some read<caret> more text");
    assert!(!state(Styling::Link, "Some [read<caret> more](a) te<caret>xt").enabled);
}

#[test]
fn headings() {
    let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit.\n$Phasellus posuere fermentum.</selection>\nDonec blandit dolor.";
    let set = |before: &str, level: u8, after: &str| check(Styling::Heading(level), before, after);
    set("# Some first<selection> level header</selection>", 0, "Some first<selection> level header</selection>");
    set("Some first<selection> level header</selection>", 1, "# Some first<selection> level header</selection>");
    set(
        &long.replace('$', "<selection>"),
        2,
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit.\n\n## <selection>Phasellus posuere fermentum.</selection>\n\nDonec blandit dolor.",
    );
    set(
        "* First item\n* <selection>Second item</selection>\n* Third",
        3,
        "* First item\n* ### <selection>Second item</selection>\n* Third",
    );
    let nested = "* First\n  * One\n  * $<selection>Two</selection>\n  * Three\n* Last";
    set(&nested.replace('$', ""), 3, &nested.replace('$', "### "));
    let two = "$<selection>First line</selection>\n\n$<selection>Second line</selection>";
    set(&two.replace('$', ""), 1, &two.replace('$', "# "));
    set(&two.replace('$', "# "), 0, &two.replace('$', ""));
    assert!(state(Styling::Heading(2), "Ti<caret>tle\n-----").on);
    assert!(!state(Styling::Heading(1), "<selection>one\n\ntwo</selection>").enabled);
}

/// Performs with a selection of part of the text, or of all of it.
#[track_caller]
fn list(styling: Styling, text: &str, selected: Option<Range<usize>>, after: &str) {
    let selected = selected.unwrap_or(0..text.chars().count());
    let mut draft = Draft::new(&Document::from_text(text), vec![(selected.start, selected.end).into()]);
    client::perform(
        &mut jolt_plugins::client::Runtime::new(Default::default()).session(),
        "markdown",
        styling.id(),
        &draft.document.clone(),
        &mut draft,
        || None,
    )
    .unwrap();
    assert_eq!(draft.document.contents(), after, "{styling:?} of {text:?}");
}

#[test]
fn lists_come_and_go() {
    let at = |text: &str, word: &str| {
        let at = text.find(word).expect("the word") + word.len();
        Some(at..at)
    };
    let two = "$<selection>First line</selection>\n\n$<selection>Second line</selection>";
    check(BULLETS, &two.replace('$', ""), "<selection>* First line</selection>\n\n<selection>* Second line</selection>");
    check(BULLETS, &two.replace('$', "* "), &two.replace('$', ""));
    for (styling, text, word, after) in [
        (BULLETS, "* First\n* Second\n* Third", "Third", "* First\n* Second\nThird"),
        (NUMBERS, "1. First\n2. Second\n3. Third", "Third", "1. First\n2. Second\nThird"),
        (NUMBERS, "1. First\n2. Second\n3. Third", "First", "First\n1. Second\n2. Third"),
        (NUMBERS, "9. Ninth\n10. Tenth\n    more", "Ninth", "Ninth\n1.  Tenth\n    more"),
        (NUMBERS, "* Alpha\n  1. Beta\n  2. Gamma", "Beta", "* Alpha\n  Beta\n  1. Gamma"),
        (NUMBERS, "1. Parent\n   * Child\n2. Sibling", "Parent", "Parent\n* Child\n2. Sibling"),
    ] {
        list(styling, text, at(text, word), after);
    }
    for (styling, text, after) in [
        (BULLETS, "* Alpha\n  * Beta\n* Gamma", "Alpha\nBeta\nGamma"),
        (NUMBERS, "1.  Item\n    more", "Item\nmore"),
        (BULLETS, "* Item\n  > quote", "Item\n> quote"),
        (BULLETS, "> * Item\n>   more", "> Item\n> more"),
        (BULLETS, "First\nSecond", "* First\n* Second"),
        (NUMBERS, "First\nSecond", "1. First\n2. Second"),
        (TASKS, "First\nSecond", "1. [ ] First\n2. [ ] Second"),
        (BULLETS, "1. First\n2. Second", "* First\n* Second"),
        (BULLETS, "- First\n- Second", "First\nSecond"),
        (BULLETS, "+ First\n+ Second", "First\nSecond"),
    ] {
        list(styling, text, None, after);
    }
    let four = "* First\n* Second\n* Third\n* Fourth";
    list(BULLETS, four, Some(8..25), "* First\nSecond\nThird\n* Fourth");
}

#[test]
fn component_matches_native_text_and_caret_affinity() {
    let mut session = jolt_plugins::client::Runtime::new(Default::default()).session();
    for text in [
        "<caret>",
        "🐈 <selection>café 中文</selection>!",
        "<selection><caret>one</selection> and <selection>two</selection>",
        "x<caret>y z<caret>",
        "**<selection>bold</selection>**",
        "*<selection>italic</selection>*",
        "**a <selection>part</selection> left**",
        "[<selection>text</selection>](url)",
        "`<selection>code</selection>`",
        "| <selection>one | two</selection> |\n| --- | --- |\n| a | b |",
    ] {
        for style in [BOLD, ITALIC, STRIKETHROUGH, CODE, Styling::Link] {
            let mut native = draft(text);
            let mut guest = draft(text);

            let state = style.native_state(&native);
            assert_eq!(client::states(&mut session, &native.document, &native.carets, [style]).unwrap()[0], state, "{text}");
            client::perform(&mut session, "markdown", style.id(), &native.document, &mut guest, || None).unwrap();
            if state.enabled {
                style.perform(&mut native, None);
            }
            assert_eq!(guest.document.contents(), native.document.contents(), "{text}");
            assert_eq!(guest.carets, native.carets, "{text}");
        }
    }
}

#[test]
fn only_link_labels_request_a_destination() {
    let mut session = jolt_plugins::client::Runtime::new(Default::default()).session();
    let requests = std::cell::Cell::new(0);
    for (before, expected, count) in [
        ("<selection>https://example.org/é</selection>", "[<caret>](https://example.org/é)", 0),
        ("[é<caret>té](target)", "é<caret>té", 0),
        (
            "<selection>é</selection> <selection>日</selection>",
            "[é](<selection>résumé.md</selection>) [日](<selection>résumé.md</selection>)",
            1,
        ),
    ] {
        let mut d = draft(before);
        client::perform(&mut session, "markdown", Styling::Link.id(), &d.document.clone(), &mut d, || {
            requests.set(requests.get() + 1);
            Some("résumé.md".into())
        })
        .unwrap();
        assert_eq!(marked(&d, false), expected);
        assert_eq!(requests.get(), count);
    }
}

#[test]
fn list_state_follows_the_active_caret_and_heading_state_requires_agreement() {
    let mut session = jolt_plugins::client::Runtime::new(Default::default()).session();
    let text = Document::from_text("* é\n\n1. 日");
    for (caret, selected) in [(0, 0), (text.rope().len_chars(), 1)] {
        let carets = [CaretState::selecting((0, text.rope().len_chars()), caret)];
        let states = client::states(&mut session, &text, &carets, [BULLETS, NUMBERS, TASKS]).unwrap();
        assert_eq!(states.map(|s| s.on), std::array::from_fn(|i| i == selected));
    }
    assert!(!state(Styling::Heading(1), "# A<caret>\n\n## B<caret>").enabled);
}
