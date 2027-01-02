// Only for the pinned generated C layout. Work on temporary compiler inputs.
use std::collections::HashSet;

pub fn transform(mut c: String, variant: &str, parser: bool) -> String {
    if matches!(variant, "eof" | "both") {
        // A zero lookahead can also be an embedded NUL. Ask the host in that case.
        c = c.replace("lexer->eof(lexer)", "(lexer->lookahead == 0 && lexer->eof(lexer))");
    }
    if parser && matches!(variant, "marks" | "both") {
        let start = c.find("static bool ts_lex(").unwrap();
        let end = start + c[start..].find("\n}").unwrap();
        let lex = &c[start..end];
        let mut cases = lex.split("\n    case ");
        let mut out = cases.next().unwrap().to_owned();
        let accepting: HashSet<_> = cases
            .clone()
            .filter_map(|case| {
                let (id, _) = case.split_once(":\n      ACCEPT_TOKEN(")?;
                id.parse::<u32>().ok()
            })
            .collect();
        let mut changed = 0;
        for case in cases {
            out.push_str("\n    case ");
            if let Some(updated) = delay_mark(case, &accepting) {
                out.push_str(&updated);
                changed += 1;
            } else {
                out.push_str(case);
            }
        }
        assert!(changed > 0);
        c.replace_range(start..end, &out);
    }
    c
}

// ADVANCE jumps to next_state. Delay ACCEPT_TOKEN until fallthrough only if
// every jump immediately accepts again, overwriting this token and its end.
fn delay_mark(case: &str, accepting: &HashSet<u32>) -> Option<String> {
    let (id, body) = case.split_once(":\n")?;
    id.parse::<u32>().ok()?;
    let (mark, body) = body.split_once('\n')?;
    mark.strip_prefix("      ACCEPT_TOKEN(")?.strip_suffix(");")?;
    let checks = body.strip_suffix("      END_STATE();")?;
    if checks.is_empty() {
        return None;
    }
    for check in checks.lines() {
        let (condition, target) = check.strip_prefix("      if (")?.split_once(") ADVANCE(")?;
        let dest = target.strip_suffix(");")?.parse::<u32>().ok()?;
        if !accepting.contains(&dest) || condition.contains("lexer") {
            return None;
        }
    }
    Some(format!("{id}:\n{checks}{mark}\n      END_STATE();"))
}
