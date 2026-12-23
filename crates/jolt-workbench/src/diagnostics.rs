// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp/src/api/customization/LspDiagnosticsCustomizer.kt.

//! A language server's diagnostics as the editor shows them (`LspDiagnosticsSupport`).

use jolt_editor::{Diagnostic, Severity, Tag};
use jolt_lsp::Highlighting;
use jolt_lsp::types::{self, DiagnosticSeverity, DiagnosticTag, NumberOrString};
use jolt_ui::notification_balloon::escape_html;

/// `createAnnotation`.
pub(crate) fn editor_diagnostic(Highlighting { range, info, .. }: Highlighting<types::Diagnostic>) -> Diagnostic {
    // `getHighlightSeverity`.
    let severity = match info.severity {
        Some(DiagnosticSeverity::ERROR) => Severity::Error,
        Some(DiagnosticSeverity::WARNING) => Severity::Warning,
        _ => Severity::WeakWarning,
    };
    // `getSpecialHighlightType`.
    let has = |tag| info.tags.as_ref().is_some_and(|tags| tags.contains(&tag));
    let tag = if has(DiagnosticTag::UNNECESSARY) { Some(Tag::Unused) } else { has(DiagnosticTag::DEPRECATED).then_some(Tag::Deprecated) };
    Diagnostic { range, severity, tag, tooltip: tooltip(&info).into(), message: info.message.into() }
}

/// `formatTooltip`: the message, and where it comes from in gray, the code linked to its
/// description.
fn tooltip(diagnostic: &types::Diagnostic) -> String {
    let gray = |text: &str| format!("<span style=\"color: gray\">{}</span>", escape_html(text));
    let code = diagnostic.code.as_ref().map(|code| match code {
        NumberOrString::Number(number) => number.to_string(),
        NumberOrString::String(code) => code.clone(),
    });
    let href = diagnostic.code_description.as_ref().map(|description| description.href.as_str());
    let link = |code: &str, href: &str| format!("<a href=\"{}\">{}</a>", escape_html(href), escape_html(code));
    let suffix = match (&diagnostic.source, &code, href) {
        (Some(source), Some(code), Some(href)) => Some(format!("{}{}{}", gray(&format!("{source}(")), link(code, href), gray(")"))),
        (Some(source), Some(code), None) => Some(gray(&format!("{source}({code})"))),
        (Some(source), None, _) => Some(gray(source)),
        (None, Some(code), Some(href)) => Some(link(code, href)),
        (None, Some(code), None) => Some(gray(code)),
        (None, None, _) => None,
    };
    // Leading spaces would be lost.
    let mut lines = diagnostic.message.split('\n');
    let mut html = escape_html(lines.next().unwrap_or_default());
    for line in lines {
        let text = line.trim_start_matches(' ');
        html += "<br/>";
        html += &"\u{a0}".repeat(line.len() - text.len());
        html += &escape_html(text);
    }
    if let Some(suffix) = suffix {
        html += "&nbsp;";
        html += &suffix;
    }
    html
}

/// For the debug port: shows made-up problems in an editor, from
/// `START|END|SEVERITY|TAG|TOOLTIP|MESSAGE ;; ...`, as the reference's `diagnose` does.
pub(crate) fn parse(spec: &str) -> Result<Vec<Diagnostic>, String> {
    let items = spec.split(" ;; ").filter(|item| !item.trim().is_empty());
    items
        .map(|item| {
            let [start, end, severity, tag, tooltip, message] = item.splitn(6, '|').collect::<Vec<_>>()[..] else {
                return Err("expected START|END|SEVERITY|TAG|TOOLTIP|MESSAGE".to_owned());
            };
            let offset = |text: &str| text.parse::<usize>().map_err(|_| format!("not an offset: {text}"));
            Ok(Diagnostic {
                range: offset(start)?..offset(end)?,
                severity: match severity {
                    "ERROR" => Severity::Error,
                    "WARNING" => Severity::Warning,
                    "WEAK_WARNING" => Severity::WeakWarning,
                    _ => return Err(format!("not a severity: {severity}")),
                },
                tag: match tag {
                    "unused" => Some(Tag::Unused),
                    "deprecated" => Some(Tag::Deprecated),
                    _ => None,
                },
                tooltip: tooltip.replace("\\n", "\n").into(),
                message: message.replace("\\n", "\n").into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(json: serde_json::Value) -> Diagnostic {
        editor_diagnostic(Highlighting { range: 1..2, info: serde_json::from_value(json).unwrap(), is_of_saved_text: false })
    }

    #[test]
    fn tooltips_say_where_a_problem_comes_from() {
        let range = serde_json::json!({"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}});
        let plain = of(serde_json::json!({"range": range, "message": "a < b\n  found c", "severity": 1, "source": "rustc", "code": "E1"}));
        assert_eq!(plain.tooltip, "a &lt; b<br/>\u{a0}\u{a0}found c&nbsp;<span style=\"color: gray\">rustc(E1)</span>");
        assert_eq!((plain.severity, plain.tag), (Severity::Error, None));
        let linked = of(serde_json::json!({"range": range, "message": "m", "source": "rustc", "code": 7, "tags": [1],
            "codeDescription": {"href": "https://example.org/7"}}));
        assert_eq!(
            linked.tooltip,
            "m&nbsp;<span style=\"color: gray\">rustc(</span><a href=\"https://example.org/7\">7</a><span style=\"color: gray\">)</span>"
        );
        assert_eq!((linked.severity, linked.tag), (Severity::WeakWarning, Some(Tag::Unused)));
    }
}
