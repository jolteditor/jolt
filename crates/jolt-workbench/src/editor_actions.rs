// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/SearchWebAction.java
// - platform/util/src/com/intellij/util/io/URLUtil.java
// - platform/platform-impl/src/com/intellij/ide/util/GotoLineNumberDialog.java

/// URLUtil.encodeURIComponent operates on UTF-8 bytes and uses %20 for spaces.
pub(super) fn web_search_url(query: &str) -> String {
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

/// GotoLineNumberDialog.getCoordinates accepts line, line:column and :column.
pub(super) fn coordinates(s: &str, current: usize) -> Option<(usize, usize)> {
    let re = regex::Regex::new(r"^\s*(\d+)?\s*(?:[,:]?\s*(\d+)?)?\s*$").unwrap();
    let m = re.captures(s)?;
    let line = match m.get(1) {
        Some(n) => n.as_str().parse::<usize>().ok()?.checked_sub(1)?,
        None => current,
    };
    let column = match m.get(2) {
        Some(n) => n.as_str().parse::<usize>().ok()?.saturating_sub(1),
        None => 0,
    };
    Some((line, column))
}

#[test]
fn go_to_coordinates() {
    assert_eq!(coordinates("4:6", 0), Some((3, 5)));
    assert_eq!(coordinates(":2", 5), Some((5, 1)));
    assert_eq!(coordinates("0", 0), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_is_one_parameter() {
        assert_eq!(web_search_url("a &b=+#\nβ!()~"), "https://www.google.com/search?q=a%20%26b%3D%2B%23%0A%CE%B2!()~");
    }
}
