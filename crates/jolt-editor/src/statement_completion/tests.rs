use jolt_util::machine_path::MachinePath;

use super::complete;
use crate::{Document, SmartKeysSettings};

/// Completes at `|` in a file with that name; the caret is `|` in the result too.
fn completed(name: &str, text: &str, is_chosen: bool) -> String {
    let caret = text.find('|').expect("a caret");
    let mut document = Document::from_text(&text.replacen('|', "", 1));
    document.set_language(MachinePath::new(name));
    document.parse(None);
    let caret = text[..caret].chars().count();
    let done = complete(&document, caret, is_chosen, SmartKeysSettings::default()).expect("a known language");
    document.replace(done.range.start, done.range.end, &done.text);
    let mut text: Vec<char> = document.rope().chars().collect();
    text.insert(done.caret, '|');
    text.into_iter().collect()
}

#[track_caller]
fn check(name: &str, text: &str, expected: &str) {
    assert_eq!(completed(name, text, false), expected, "{text}");
}

/// The same in a function of Rust.
#[track_caller]
fn check_rust(text: &str, expected: &str) {
    let around = |text: &str| format!("fn f() {{\n{text}\n}}\n");
    check("a.rs", &around(text), &around(expected));
}

#[test]
fn an_empty_file_gets_a_line() {
    check("a.rs", "|", "\n|");
}

#[test]
fn closes_what_is_open_and_ends_statements() {
    check_rust("    foo(1|", "    foo(1);|");
    check_rust("    foo(bar(a|\n    b();", "    foo(bar(a));|\n    b();");
    check_rust("    let a = vec![1, 2|", "    let a = vec![1, 2];|");
    check_rust("    a.map(b, {\n        x.foo(|\n    });", "    a.map(b, {\n        x.foo();|\n    });");
    check("a.go", "func f() {\n\tfoo(bar(a|\n}\n", "func f() {\n\tfoo(bar(a))|\n}\n");
    check("a.ts", "foo(1|\nbar();\n", "foo(1);|\nbar();\n");
    check("a.js", "const x = foo(1|\nconst y = 2\nbar()\n", "const x = foo(1)|\nconst y = 2\nbar()\n");
    check("a.php", "<?php\n$x = foo($a|\n$y = 1;\n", "<?php\n$x = foo($a);|\n$y = 1;\n");
    check("a.c", "int x = foo(1|\n", "int x = foo(1);|\n");
}

#[test]
fn starts_a_new_line_after_what_is_complete() {
    check_rust("    foo(|1);\n    b();", "    foo(1);\n    |\n    b();");
    check_rust("    if a {|\n        b();\n    }", "    if a {\n        |\n        b();\n    }");
}

#[test]
fn gives_conditions_and_declarations_their_blocks() {
    check_rust("    if a == b|", "    if a == b {\n        |\n    }");
    check_rust("    for i|", "    for i in | {\n    }");
    check_rust("    if a {\n    } else|", "    if a {\n    } else {\n        |\n    }");
    check("a.rs", "struct A|\n", "struct A {\n    |\n}\n");
    check("a.rs", "fn f(a: u8|\n", "fn f(a: u8) {\n    |\n}\n");
    check("a.go", "func f(a int|\n", "func f(a int) {\n\t|\n}\n");
    check("a.cpp", "class A|\n", "class A {\n    |\n};\n");
    check("a.h", "int f(int a|\n", "int f(int a);|\n");
    check("a.ts", "if a|\n", "if (a) {\n    |\n}\n");
    check("a.ts", "const f = (a) =>|\n", "const f = (a) => {\n    |\n};\n");
    check("a.py", "def f(a|\n", "def f(a):\n    |\n");
    check("a.py", "if a|\n", "if a:\n    |\n");
}

#[test]
fn completes_in_java() {
    let around = |text: &str| format!("class A {{\n    void f() {{\n        {text}\n    }}\n}}\n");
    for (text, expected) in [
        ("foo(\"a|", "foo(\"a\");|"),
        ("if (a|\n        b();", "if (a) {\n            |\n        }\n        b();"),
        ("while|", "while (|) {\n        }"),
        ("for (int i = 0|", "for (int i = 0; |) {\n        }"),
        ("for (int i = 0;|", "for (int i = 0; |) {\n        }"),
        ("for (int i = 0; i < 3; |", "for (int i = 0; i < 3; |) {\n        }"),
        ("for (int i = 0; i < 3;|) g();", "for (int i = 0; i < 3; |) g();"),
        ("for (;|", "for (;) {\n            |\n        }"),
        ("do\n        switch (a|\n        b();", "do\n        switch (a) {\n            |\n        }\n        b();"),
        (
            "switch (a) {\n            case 1|\n        }",
            "switch (a) {\n            case 1 -> {\n                |\n            }\n        }",
        ),
        ("a() // text|", "a(); // text|"),
        ("// te|xt", "// text\n        // |"),
        ("// text|", "// text\n        |"),
        ("list.forEach(x ->|)", "list.forEach(x -> {\n            |\n        });"),
        ("A a = new A() {|}", "A a = new A() {\n            |\n        }"),
    ] {
        check("A.java", &around(text), &around(expected));
    }
}

#[test]
fn puts_commas_after_entries() {
    check("a.json", "{\n  \"a\": 1|\n}\n", "{\n  \"a\": 1,\n  |\n}\n");
    check("a.go", "var x = Foo{\n\tA: 1|\n}\n", "var x = Foo{\n\tA: 1,\n\t|\n}\n");
    check("a.rs", "struct A {\n    a: u8|\n}\n", "struct A {\n    a: u8,\n    |\n}\n");
    check_rust("    foo(\n        a,\n        b|\n    );", "    foo(\n        a,\n        b,\n        |\n    );");
}

#[test]
fn stays_in_the_line_after_a_suggestion() {
    let around = |text: &str| format!("fn f() {{\n    {text}\n    b();\n}}\n");
    for (text, expected) in [("foo(a|);", "foo(a);|"), ("foo(a|", "foo(a);|"), ("return a|;", "return a;|")] {
        assert_eq!(completed("a.rs", &around(text), true), around(expected));
    }
}
