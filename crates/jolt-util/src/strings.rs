// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/base/src/com/intellij/openapi/util/text/NaturalComparator.java
// - platform/util/base/src/com/intellij/openapi/util/text/Strings.java (compare, charsMatch)
// - platform/util-rt/src/com/intellij/openapi/util/text/StringUtilRt.java (toUpperCase, toLowerCase)
// - platform/util/src/com/intellij/openapi/util/text/StringUtil.java (naturalCompare, commonPrefixLength,
//   shortenTextWithEllipsis)
// - platform/editor-ui-api/src/com/intellij/ide/util/treeView/FileNameComparator.java

//! String helpers the IDE's comparators use, and Java's `String.hashCode`. They work on UTF-16 code units, as Java's `char`s,
//! so lengths and differences come out as IntelliJ's do.

use std::cmp::Ordering;

/// `StringUtil.naturalCompare`: case-insensitive, with runs of digits compared as numbers, and
/// case only breaking ties.
pub fn natural_compare(a: &str, b: &str) -> Ordering {
    natural_compare_with(a, b, true, false).cmp(&0)
}

/// `FileNameComparator`: the natural order, with `-` sorting as `_` does.
pub fn file_name_compare(a: &str, b: &str) -> Ordering {
    natural_compare_with(a, b, true, true).cmp(&0)
}

/// `NaturalComparator.naturalCompare`, as the difference it returns.
pub fn natural_compare_with(a: &str, b: &str, ignore_case: bool, like_file_names: bool) -> i32 {
    let s1: Vec<u16> = a.encode_utf16().collect();
    let s2: Vec<u16> = b.encode_utf16().collect();
    compare_units(&s1, &s2, ignore_case, like_file_names)
}

/// `String.hashCode`
pub fn java_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0i32, |hash, unit| hash.wrapping_mul(31).wrapping_add(unit as i32))
}

const SPACE: u16 = b' ' as u16;
const ZERO: u16 = b'0' as u16;
const DASH: u16 = b'-' as u16;
const UNDERSCORE: u16 = b'_' as u16;

fn compare_units(s1: &[u16], s2: &[u16], ignore_case: bool, like_file_names: bool) -> i32 {
    let (length1, length2) = (s1.len(), s2.len());
    let (mut i, mut j) = (0, 0);
    while i < length1 && j < length2 {
        let (ch1, ch2) = (s1[i], s2[j]);
        if (is_decimal_digit(ch1) || ch1 == SPACE) && (is_decimal_digit(ch2) || ch2 == SPACE) {
            let start1 = skip_char(s1, skip_char(s1, i, SPACE), ZERO);
            let start2 = skip_char(s2, skip_char(s2, j, SPACE), ZERO);
            let end1 = skip_digits(s1, start1);
            let end2 = skip_digits(s2, start2);
            // Numbers with more digits are always greater than shorter numbers.
            let length_diff = (end1 - start1) as i32 - (end2 - start2) as i32;
            if length_diff != 0 {
                return length_diff;
            }
            // Numbers with as many digits compare digit by digit.
            let number_diff = compare_range(s1, s2, start1, start2, end1);
            if number_diff != 0 {
                return number_diff;
            }
            // The same numbers: the one with more leading spaces and zeroes is greater.
            let full_length_diff = (end1 - i) as i32 - (end2 - j) as i32;
            if full_length_diff != 0 {
                return full_length_diff;
            }
            let leading_diff = compare_range(s1, s2, i, j, start1);
            if leading_diff != 0 {
                return leading_diff;
            }
            i = end1 - 1;
            j = end2 - 1;
        } else if like_file_names {
            // "Super natural" comparison (IDEA-80435): a dash sorts as an underscore.
            if ch1 != ch2 {
                let diff = if ch1 == DASH && ch2 != UNDERSCORE {
                    compare_chars(UNDERSCORE, ch2, ignore_case)
                } else if ch2 == DASH && ch1 != UNDERSCORE {
                    compare_chars(ch1, UNDERSCORE, ignore_case)
                } else {
                    compare_chars(ch1, ch2, ignore_case)
                };
                if diff != 0 {
                    return diff;
                }
            }
        } else {
            let diff = compare_chars(ch1, ch2, ignore_case);
            if diff != 0 {
                return diff;
            }
        }
        i += 1;
        j += 1;
    }
    // One string can be left over when the other ends with a number equal up to its end: the
    // longer one is greater.
    if i < length1 {
        return 1;
    }
    if j < length2 {
        return -1;
    }
    if length1 != length2 {
        return length1 as i32 - length2 as i32;
    }
    // Equal but for case: compare with case.
    if ignore_case { compare_units(s1, s2, false, like_file_names) } else { 0 }
}

fn compare_range(s1: &[u16], s2: &[u16], offset1: usize, offset2: usize, end1: usize) -> i32 {
    (offset1..end1).zip(offset2..).map(|(i, j)| s1[i] as i32 - s2[j] as i32).find(|&diff| diff != 0).unwrap_or(0)
}

fn compare_chars(ch1: u16, ch2: u16, ignore_case: bool) -> i32 {
    // The transitivity fix for characters between ' ' and '0' (such as '#').
    if ch1 == SPACE && ch2 > SPACE && ch2 < ZERO {
        return 1;
    }
    if ch2 == SPACE && ch1 > SPACE && ch1 < ZERO {
        return -1;
    }
    compare_char(ch1, ch2, ignore_case)
}

/// `Strings.compare(char, char, boolean)`: the difference of the characters, or of their upper
/// case (then lower case, for Georgian) when ignoring case.
pub fn compare_char(c1: u16, c2: u16, ignore_case: bool) -> i32 {
    let d = c1 as i32 - c2 as i32;
    if d == 0 || !ignore_case {
        return d;
    }
    let (u1, u2) = (to_upper_case(c1), to_upper_case(c2));
    let d = u1 as i32 - u2 as i32;
    if d != 0 { to_lower_case(u1) as i32 - to_lower_case(u2) as i32 } else { d }
}

/// `StringUtil.commonPrefixLength`, in UTF-16 units.
pub fn common_prefix_length(s1: &[u16], s2: &[u16], ignore_case: bool) -> usize {
    s1.iter().zip(s2).take_while(|&(&a, &b)| compare_char(a, b, ignore_case) == 0).count()
}

/// `StringUtilRt.toUpperCase(char)`: ASCII directly, other characters by their simple (one
/// character) case mapping.
fn to_upper_case(ch: u16) -> u16 {
    if ch <= 0x7F {
        return if (b'a' as u16..=b'z' as u16).contains(&ch) { ch & 0b1101_1111 } else { ch };
    }
    simple_case(ch, char::to_uppercase)
}

/// `StringUtilRt.toLowerCase(char)`.
fn to_lower_case(ch: u16) -> u16 {
    if ch <= 0x7F {
        return if (b'A' as u16..=b'Z' as u16).contains(&ch) { ch | 0b0010_0000 } else { ch };
    }
    simple_case(ch, char::to_lowercase)
}

/// A character's case mapping when it maps to one character of the same plane; itself otherwise
/// (a surrogate, or a mapping to several characters).
fn simple_case<I: Iterator<Item = char>>(ch: u16, map: impl Fn(char) -> I) -> u16 {
    let Some(c) = char::from_u32(ch as u32) else { return ch };
    let mut mapped = map(c);
    match (mapped.next(), mapped.next()) {
        (Some(only), None) if (only as u32) <= 0xFFFF => only as u16,
        _ => ch,
    }
}

fn is_decimal_digit(ch: u16) -> bool {
    (ZERO..=b'9' as u16).contains(&ch)
}

fn skip_digits(s: &[u16], mut start: usize) -> usize {
    while start < s.len() && is_decimal_digit(s[start]) {
        start += 1;
    }
    start
}

fn skip_char(s: &[u16], mut start: usize, c: u16) -> usize {
    while start < s.len() && s[start] == c {
        start += 1;
    }
    start
}

/// `StringUtil.shortenTextWithEllipsis` with the ellipsis symbol: a text longer than `max_length`
/// (in UTF-16 units, as Java counts) keeps its first `max_length - suffix_length - 1` and last
/// `suffix_length`, "…" between them.
pub fn shorten_text_with_ellipsis(text: &str, max_length: usize, suffix_length: usize) -> String {
    shorten_text_with_symbol(text, max_length, suffix_length, "\u{2026}")
}

/// `StringUtil.shortenTextWithEllipsis` with `symbol` between the kept ends: "..." where Java
/// passes `useEllipsisSymbol = false` (the three-argument overload and `shortenPathWithEllipsis`).
pub fn shorten_text_with_symbol(text: &str, max_length: usize, suffix_length: usize, symbol: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_length {
        return text.to_owned();
    }
    let prefix = max_length.saturating_sub(suffix_length + symbol.encode_utf16().count());
    let mut out = String::from_utf16_lossy(&units[..prefix]);
    out.push_str(symbol);
    out.push_str(&String::from_utf16_lossy(&units[units.len() - suffix_length..]));
    out
}

/// `"%,d"`, and a number in a message (`MessageFormat`): with thousands separators.
pub fn format_int(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// `FilePath.getPath`: separated by '/' on every system.
pub fn system_independent(path: &crate::machine_path::MachinePath) -> String {
    let text = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' { text.into_owned() } else { text.replace(std::path::MAIN_SEPARATOR, "/") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        assert_eq!(natural_compare("a2", "a10"), Ordering::Less);
        assert_eq!(natural_compare("abc", "ABD"), Ordering::Less);
        // Case only breaks ties, upper case first.
        assert_eq!(natural_compare("Abc", "abc"), Ordering::Less);
        // Leading zeroes make the same number greater.
        assert_eq!(natural_compare("a01", "a1"), Ordering::Greater);
    }

    #[test]
    fn file_names_sort_dashes_as_underscores() {
        // '-' (0x2D) would sort before '.', but sorts as '_' (0x5F).
        assert_eq!(natural_compare("a-b", "a.b"), Ordering::Less);
        assert_eq!(file_name_compare("a-b", "a.b"), Ordering::Greater);
        assert_eq!(file_name_compare("jolt", "jolt-settings"), Ordering::Less);
    }
}
