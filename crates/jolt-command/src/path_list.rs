//! Lists of folders with semicolons between them, as the `PATH` is one, in Windows's UTF-16.

const SEPARATOR: u16 = b';' as u16;

fn is(entry: &[u16], folder: &[u16]) -> bool {
    let plain = |text: &[u16]| {
        let text = String::from_utf16_lossy(text);
        text.trim().trim_matches('"').trim_end_matches('\\').to_lowercase()
    };
    plain(entry) == plain(folder)
}

/// The list with `folder` at its end, or none if it is in it.
pub fn with(list: &[u16], folder: &[u16]) -> Option<Vec<u16>> {
    if list.split(|unit| *unit == SEPARATOR).any(|entry| is(entry, folder)) {
        return None;
    }
    let mut list = list.to_vec();
    if !list.is_empty() && !list.ends_with(&[SEPARATOR]) {
        list.push(SEPARATOR);
    }
    list.extend(folder);
    Some(list)
}

/// The list without `folder`, or none if it isn't in it. The rest stays as it is.
pub fn without(list: &[u16], folder: &[u16]) -> Option<Vec<u16>> {
    let entries: Vec<_> = list.split(|unit| *unit == SEPARATOR).collect();
    let kept: Vec<_> = entries.iter().copied().filter(|entry| !is(entry, folder)).collect();
    (kept.len() < entries.len()).then(|| kept.join(&SEPARATOR))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_folder_is_in_the_list_once() {
        let with = |list: &str, folder: &str| super::with(&wide(list), &wide(folder)).map(|list| String::from_utf16(&list).unwrap());
        assert_eq!(with("", r"C:\Jolt\bin").as_deref(), Some(r"C:\Jolt\bin"));
        assert_eq!(with(r"%USERPROFILE%\a;C:\b", r"C:\Jolt\bin").as_deref(), Some(r"%USERPROFILE%\a;C:\b;C:\Jolt\bin"));
        assert_eq!(with(r"C:\b;", r"C:\Jolt\bin").as_deref(), Some(r"C:\b;C:\Jolt\bin"));
        assert_eq!(with(r"C:\b;c:\jolt\BIN\;C:\d", r"C:\Jolt\bin"), None);
        assert_eq!(with("\"C:\\Jolt\\bin\"", r"C:\Jolt\bin"), None);
    }

    #[test]
    fn the_other_folders_stay() {
        let without = |list: &str, folder: &str| super::without(&wide(list), &wide(folder)).map(|list| String::from_utf16(&list).unwrap());
        assert_eq!(without(r"C:\b;C:\Jolt\bin;%X%\d;", r"C:\Jolt\bin").as_deref(), Some(r"C:\b;%X%\d;"));
        assert_eq!(without(r"C:\Jolt\bin", r"C:\Jolt\bin").as_deref(), Some(""));
        assert_eq!(without(r"C:\Jolt\bin2;C:\b", r"C:\Jolt\bin"), None);
    }

    #[test]
    fn a_folder_that_was_added_can_go_again() {
        let (list, folder) = (wide(r"C:\a;C:\b"), wide(r"C:\Jolt\bin"));
        assert_eq!(without(&with(&list, &folder).unwrap(), &folder).unwrap(), list);
    }
}
