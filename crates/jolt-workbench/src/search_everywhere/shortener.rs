// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/ide/actions/SETextShortener.kt.

//! Shortening a result's container text to the room it has (`SETextShortener`).

/// `getShortenContainerText`: `text` with parts from its middle left out until `text_width` is
/// under `max_width`, else its middle cut.
pub(super) fn shorten_container_text(text: &str, max_width: f32, text_width: impl Fn(&str) -> f32) -> String {
    let (left, rest) = text.strip_prefix("in ").map_or(("", text), |rest| ("in ", rest));
    if max_width < 0. {
        return text.to_owned();
    }
    let full = text_width(text);
    if full < max_width {
        return text.to_owned();
    }
    let separator = if rest.contains('/') {
        "/"
    } else if cfg!(target_os = "windows") && rest.contains('\\') {
        "\\"
    } else if rest.contains('.') {
        "."
    } else if rest.contains('-') {
        "-"
    } else {
        " "
    };
    let dots = if separator == "." { ".." } else { "..." };
    // `StringUtil.split` leaves empty parts out.
    let mut parts: Vec<&str> = rest.split(separator).filter(|part| !part.is_empty()).collect();
    while parts.len() > 1 {
        let index = parts.len() / 2 - 1;
        parts.remove(index);
        if text_width(&format!("{left}{}{dots}{separator}", parts.join(separator))) < max_width {
            parts.insert(index, dots);
            return format!("{left}{}", parts.join(separator));
        }
    }
    let length = text.encode_utf16().count();
    let adjusted = ((length as f32 * max_width / full) as usize).saturating_sub(1).max(left.len() + 3);
    // `StringUtil.trimMiddle`.
    jolt_ui::strings::shorten_text_with_ellipsis(text, adjusted, adjusted / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shorten(text: &str, max: f32) -> String {
        shorten_container_text(text, max, |text| text.chars().count() as f32)
    }

    #[test]
    fn leaves_out_parts_from_the_middle() {
        assert_eq!(shorten("a/b/c", 10.), "a/b/c");
        assert_eq!(shorten("first/second/third/fourth", 24.), "first/.../third/fourth");
        assert_eq!(shorten("first/second/third/fourth", 17.), ".../third/fourth");
        // The dots join the other parts with a separator too.
        assert_eq!(shorten("in one.two.three", 16.), "in ...two.three");
    }

    #[test]
    fn cuts_a_single_part_in_the_middle() {
        assert_eq!(shorten("abcdefghijklmnopqrst", 11.).chars().count(), 10);
    }
}
