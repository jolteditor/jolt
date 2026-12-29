// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/SearchWebAction.java
// - platform/util/src/com/intellij/util/io/URLUtil.java

/// `SearchWebAction`, which copies the text first.
pub(super) fn search_web(text: String, cx: &mut gpui::App) {
    let url = web_search_url(&text);
    jolt_ui::clipboard::write(text, cx);
    cx.open_url(&url);
}

/// URLUtil.encodeURIComponent operates on UTF-8 bytes and uses %20 for spaces.
fn web_search_url(query: &str) -> String {
    use std::fmt::Write;
    let mut url = String::from("https://www.google.com/search?q=");
    for b in query.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            url.push(b as char);
        } else {
            write!(&mut url, "%{b:02X}").unwrap();
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_is_one_parameter() {
        assert_eq!(web_search_url("a &b=+#\nβ!()~"), "https://www.google.com/search?q=a%20%26b%3D%2B%23%0A%CE%B2!()~");
    }
}
