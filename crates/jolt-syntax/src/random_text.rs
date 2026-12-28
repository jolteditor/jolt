//! Every question about code at every place of texts that were edited at random, in all languages and with characters of several
//! bytes: nothing panics, and the answers are whole characters inside of the text. `RUNS=500 cargo test -p jolt-syntax random_text`
//! tries more, `SEED` one of them again.

use std::ops::Range;

use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng};
use ropey::Rope;

use crate::{Language, Syntax};

const TEXTS: &[(&str, &str)] = &[
    (
        "rust",
        "//! é\nuse a::{b, ü};\n\n/// 日\nfn f<T: A>(x: &str, é: u8) -> T {\n    let s = \"日 {x}\\n\"; // 😀\n    if x == 'é' && !é { g(1, |y| y.ü())?; } else { return s }\n    match x { \"é\" => {} _ => () }\n}\n",
    ),
    (
        "c",
        "#include <é.h>\n#if A\nstatic int ü[] = {1, 'é'};\n#endif\n/* 日 */\nint f(char *s) {\n  for (int i = 0; i < 2; i++) { if (s) g(\"日\\n\"); else return -1; }\n}\n",
    ),
    (
        "cpp",
        "namespace é {\nclass A : public B {\n public:\n  A() : x(1) {}\n  std::vector<int> ü;\n};\n}\nauto l = [&](int 日) { return \"é\"; };\n",
    ),
    (
        "python",
        "import é\n@d\ndef f(a, ü=1):\n    \"\"\"日本\"\"\"\n    if a: return f\"é {a!r}\"\n    try:\n        pass\n    except E as 日:\n        x = [i for i in 'é']  # 😀\n",
    ),
    (
        "javascript",
        "// é\nimport { a } from './ü.js';\nconst f = async (é) => {\n  const s = `日 ${é + 1} é`;\n  if (s) { return <A b=\"é\">日{s}</A>; } else f(/é+/g);\n};\n",
    ),
    (
        "typescript",
        "interface É { a: string; ü?: number }\nexport class A<T> implements É {\n  private x: T = 'é' as any;\n  get 日(): number { return this.x! }\n}\n",
    ),
    ("tsx", "const A = ({ é }: P) => (\n  <div className=\"ü\">\n    日 {é.map((x) => <b key={x}>é</b>)}\n  </div>\n);\n"),
    (
        "go",
        "package é\n\nimport \"ü\"\n\ntype A struct { x int `json:\"é\"` }\n\nfunc (a *A) F(日 string) error {\n\tif err := g('é'); err != nil {\n\t\treturn err\n\t}\n\tswitch 日 { case \"é\": go f() }\n}\n",
    ),
    (
        "java",
        "package é;\n/** 日 {@link A} */\n@B(\"ü\")\nclass A extends C<D> {\n  int a = 'é', ü;\n  void f(String 日) {\n    for (var x : 日) { if (x instanceof A) g(\"é\" + 1); }\n    try { f(null); } finally { }\n  }\n}\n",
    ),
    ("json", "{\"é\": [1, true, null, \"日\\u0041\"], \"ü\": {\"a\": -1e3}} // é\n"),
    ("toml", "# é\n[a.\"ü\"]\nb = '日'\nc = [1, 2.0, \"é\"]\n[[d]]\ne = { f = 1979-05-27 }\n"),
    ("yaml", "# é\na: &ü 日\nb:\n  - \"é\"\n  - c: |\n      日本\n      é\n    d: *ü\n"),
    (
        "html",
        "<!DOCTYPE html>\n<p class=\"é\" ü>日<b>é</b><br/>\n<script>let é = \"日\";</script>\n<style>.é { color: red }</style>\n<!-- é --></p>\n",
    ),
    ("xml", "<?xml version=\"1.0\"?>\n<é a='日'><b/>&amp;ü<![CDATA[é]]></é>\n<!-- 日 -->\n"),
    ("css", "@media (min-width: 1px) {\n  .é > a:hover, #ü { color: #ff0000; content: \"日\"; }\n}\n/* é */\n"),
    ("bash", "#!/bin/sh\né=\"日 $1 ${a:-ü}\" # é\nif [ -f 'é' ]; then echo $(f \"$é\") | g; fi\ncat <<E\n日\nE\nf() { return 1; }\n"),
    ("ruby", "# é\nclass É < B\n  def f(a, ü: 1)\n    x = \"日 #{a}\"\n    a.each { |é| puts :é } if x =~ /é/\n  end\nend\n"),
    (
        "php",
        "<p>é</p>\n<?php\nnamespace É;\nfunction f(string $ü = '日'): int {\n  if ($ü) { return $this->a(\"é $ü\"); }\n  foreach ($a as $b => $日) { }\n}\n?>\n日\n",
    ),
    (
        "c_sharp",
        "using É;\nnamespace A {\n  class B : C {\n    public int Ü { get; set; } = 1;\n    void F(string 日) { if (日 == \"é\") { G($\"é {日}\"); } }\n  }\n}\n",
    ),
    (
        "markdown",
        "# é\n\n- 日 *é* `ü`\n  1. [é](日.md) ![a](ü.png)\n\n> é\n\n```rust\nfn é() { \"日\" }\n```\n\n| é | ü |\n|---|---|\n| 日 | <b>é</b> |\n\nhttps://é.com/日\n",
    ),
];

const TYPED: &[&str] = &[
    "é", "日", "😀", "e\u{301}", "\n", "\n\n", " ", "\t", "\r\n", "{", "}", "(", ")", "[", "]", "<", ">", "</", "/>", "\"", "'", "`", "/",
    "*", "//", "/*", "*/", "#", "\\", ";", ",", ".", ":", "=", "=>", "-", "&", "|", "$", "@", "!", "if ", "x", "1", "", "", "", "",
];

/// The place of a character near byte `at`.
fn place(rope: &Rope, at: usize) -> usize {
    rope.char_to_byte(rope.byte_to_char(at.min(rope.len_bytes())))
}

fn any_range(rope: &Rope, random: &mut StdRng) -> Range<usize> {
    let [one, other] = [(); 2].map(|()| place(rope, random.random_range(0..=rope.len_bytes())));
    one.min(other)..one.max(other)
}

/// Asks everything about `at` and `range`.
fn ask(syntax: &Syntax, rope: &Rope, at: usize, range: Range<usize>, random: &mut StdRng) {
    let whole = |found: Range<usize>, what: &str| {
        assert!(found.start <= found.end && found.end <= rope.len_bytes(), "{what}: {found:?} of {}", rope.len_bytes());
        // Not in a character.
        rope.byte_slice(found);
    };
    let is_selected = random.random();
    syntax.unwrappings(rope, at, None);
    syntax.statement_before(rope, at).into_iter().for_each(|found| whole(found, "statement_before"));
    syntax.expressions_before(rope, at);
    let line = rope.byte_to_line(at);
    let first = rope.line_to_byte(line) + rope.line(line).bytes().take_while(u8::is_ascii_whitespace).count();
    syntax.line_indent(rope, first, is_selected);
    syntax.line_indent_in_markup(rope, first);
    syntax.is_in_script(at);
    syntax.element_split_at(at);
    syntax.owner_of(at);
    syntax.elements(rope, at, is_selected);
    syntax.backdrops(rope, range.clone()).into_iter().for_each(|(_, found)| whole(found, "backdrops"));
    syntax.is_in_link_or_code(rope, at);
    let lines = rope.byte_to_line(range.start)..rope.byte_to_line(range.end) + 1;
    syntax.statement_movement(rope, lines, is_selected.then(|| range.clone()), random.random());
    syntax.path_at(rope, at);
    syntax.highlights(rope, range.clone()).into_iter().for_each(|span| whole(span.range, "highlights"));
    syntax.is_css_name(rope, at);
    syntax.scopes(rope, range.clone());
    syntax.probe(is_selected);
    syntax.place(rope, at);
    syntax.starts_element(at);
    syntax.java_class_names(range.clone());
    syntax.owners(rope, at);
    syntax.declared(rope, at);
    if range.start < range.end {
        syntax.surroundable(rope, range.clone(), is_selected);
    }
    syntax.subject(rope, at);
    syntax.crumbs(rope, at);
    syntax.construct_start(rope, at);
    syntax.folded_start(rope, range.clone());
    syntax.declarations(rope, at).into_iter().for_each(|found| whole(found, "declarations"));
    syntax.literals(rope, range.clone()).into_iter().for_each(|(found, _)| whole(found, "literals"));
    syntax.escapes(range.clone()).into_iter().for_each(|found| whole(found, "escapes"));
    syntax.is_within_token(at);
    syntax.is_type_bracket(at);
    syntax.address_parts(rope, range.clone());
    syntax.separators(rope, range.clone());
    syntax.declared_name(rope, range.clone()).into_iter().for_each(|found| whole(found, "declared_name"));
    syntax.tag_bracket(rope, at);
    syntax.bracket_around(rope, at);
    syntax.tag_names_at(rope, at).into_iter().for_each(|found| whole(found, "tag_names_at"));
    syntax.highlighted_tags(rope, at);
    syntax.movable_elements(range).into_iter().flatten().for_each(|found| whole(found, "movable_elements"));
    syntax.code_blocks(rope, at).into_iter().for_each(|found| whole(found, "code_blocks"));
}

/// Asks about the text as a whole.
fn ask_once(syntax: &Syntax, rope: &Rope) {
    if let Some(tags) = syntax.tags(rope) {
        for at in 0..=rope.len_bytes() {
            tags.around(at).for_each(|part| _ = part.has_between(at));
            tags.named_at(at);
        }
    }
    syntax.scripts().into_iter().for_each(|found| _ = rope.byte_slice(found));
    syntax.folds(rope);
}

fn run(seed: u64) {
    let random = &mut StdRng::seed_from_u64(seed);
    let (language, text) = *TEXTS.choose(random).expect("a text");
    let (mut rope, mut syntax) = (Rope::from_str(text), Syntax::new(Language::named(language).expect("a language")));
    for _ in 0..6 {
        assert!(syntax.parse(&rope, None), "it is parsed");
        for _ in 0..random.random_range(1..4) {
            let mut range = any_range(&rope, random);
            // Most edits are small.
            if random.random_bool(0.8) {
                range.end = place(&rope, range.start + random.random_range(0..4)).max(range.start);
            }
            let inserted = *TYPED.choose(random).expect("a text");
            syntax.edit(&rope, range.clone(), inserted);
            let (start, end) = (rope.byte_to_char(range.start), rope.byte_to_char(range.end));
            rope.remove(start..end);
            rope.insert(start, inserted);
        }
        // As long as the tree is the one from before the edits, and then with its own.
        for parses in [false, true] {
            if parses {
                assert!(syntax.parse(&rope, None), "it is parsed");
            }
            ask_once(&syntax, &rope);
            for _ in 0..12 {
                let (at, range) = (any_range(&rope, random).start, any_range(&rope, random));
                let asked = std::panic::AssertUnwindSafe(|| ask(&syntax, &rope, at, range.clone(), random));
                if let Err(panic) = std::panic::catch_unwind(asked) {
                    eprintln!("SEED={seed}: {language}, at {at} and {range:?}, parsed {parses}, in {:?}", rope.to_string());
                    std::panic::resume_unwind(panic);
                }
            }
        }
    }
}

#[test]
fn any_question_has_an_answer() {
    let number = |name: &str| std::env::var(name).ok().and_then(|value| value.parse::<u64>().ok());
    let (from, runs) = match number("SEED") {
        Some(seed) => (seed, 1),
        None => (0, number("RUNS").unwrap_or(40)),
    };
    (from..from + runs).for_each(run);
}
