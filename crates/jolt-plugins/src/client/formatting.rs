//! Convert editor character positions at the component boundary. The host
//! keeps ownership of the selections and their affinity through each edit.
use super::{Instance, Proposal, Session, Span};
use anyhow::{Context as _, Result, ensure};
use ropey::Rope;
use std::ops::Range;

pub struct Changes {
    pub extend_start: bool,
    pub placement: Option<(Range<usize>, Option<usize>)>,
    pub edits: Vec<(Range<usize>, String)>,
    pub advance: usize,
}

fn span(text: &Rope, range: Range<usize>) -> Result<Span> {
    ensure!(range.start <= range.end && range.end <= text.len_chars(), "invalid selection");
    Ok(Span { start: text.char_to_byte(range.start).try_into()?, end: text.char_to_byte(range.end).try_into()? })
}

// Compare aligned portions of chunks without flattening either rope. Chunk
// boundaries can move independently, even far from the actual edit.
fn common_bytes(a: &Rope, b: &Rope, backwards: bool, limit: usize) -> usize {
    fn chunks(text: &Rope, backwards: bool) -> impl Iterator<Item = &[u8]> {
        let chunks = if backwards { text.chunks_at_byte(text.len_bytes()).0.reversed() } else { text.chunks() };
        chunks.map(str::as_bytes)
    }
    fn take<'a>(bytes: &mut &'a [u8], n: usize, backwards: bool) -> &'a [u8] {
        if backwards {
            let (rest, part) = bytes.split_at(bytes.len() - n);
            *bytes = rest;
            part
        } else {
            let (part, rest) = bytes.split_at(n);
            *bytes = rest;
            part
        }
    }
    let (mut left, mut right) = (chunks(a, backwards), chunks(b, backwards));
    let (mut x, mut y) = (&[][..], &[][..]);
    let mut shared = 0;
    while shared < limit {
        if x.is_empty() {
            let Some(chunk) = left.next() else { break };
            x = chunk;
        }
        if y.is_empty() {
            let Some(chunk) = right.next() else { break };
            y = chunk;
        }
        let n = x.len().min(y.len()).min(limit - shared);
        let (p, q) = (take(&mut x, n, backwards), take(&mut y, n, backwards));
        if p != q {
            let pairs = p.iter().zip(q);
            shared += if backwards { pairs.rev().take_while(|(x, y)| x == y).count() } else { pairs.take_while(|(x, y)| x == y).count() };
            break;
        }
        shared += n;
    }
    shared
}

fn difference(old: &Rope, new: &Rope) -> Option<super::Replacement> {
    let limit = old.len_bytes().min(new.len_bytes());
    let prefix = common_bytes(old, new, false, limit);
    // Shared leading and trailing bytes can belong to different scalars.
    let start = old.char_to_byte(old.byte_to_char(prefix));
    let suffix = common_bytes(old, new, true, limit - start);
    let mut end = old.len_bytes() - suffix;
    if old.char_to_byte(old.byte_to_char(end)) != end {
        end = old.char_to_byte(old.byte_to_char(end) + 1);
    }
    let new_end = new.len_bytes() - (old.len_bytes() - end);
    if start == 0 && new_end == new.len_bytes() && new_end > 0 {
        return None;
    }
    Some(super::Replacement { range: Span { start: start as u32, end: end as u32 }, text: new.byte_slice(start..new_end).to_string() })
}

impl Instance {
    fn sync(&mut self, text: &Rope, fuel: u64) -> Result<()> {
        if self.snapshot.as_ref().is_some_and(|old| old.is_instance(text)) {
            return Ok(());
        }
        ensure!(u32::try_from(text.len_bytes()).is_ok(), "document exceeds component offset range");
        let base = self.revision;
        let revision = base.checked_add(1).context("component revision exhausted")?;
        let accepted = if let Some(change) = self.snapshot.as_ref().and_then(|old| difference(old, text)) {
            if change.range.start == change.range.end && change.text.is_empty() {
                self.snapshot = Some(text.clone());
                return Ok(());
            }
            self.transfers.bytes += change.text.len() as u64;
            self.transfers.updates += 1;
            self.invoke(fuel, |bindings, store| bindings.call_update(store, base, revision, &change))?
        } else {
            false
        };
        if !accepted {
            let source = text.to_string();
            self.invoke(fuel, |bindings, store| bindings.call_snapshot(store, revision, &source))?;
            self.transfers.snapshots += 1;
            self.transfers.bytes += source.len() as u64;
        }
        self.snapshot = Some(text.clone());
        self.revision = revision;
        Ok(())
    }
}

impl Session {
    pub fn action_states(
        &mut self,
        id: &'static str,
        text: &Rope,
        actions: &[&str],
        ranges: &[(Range<usize>, usize)],
    ) -> Result<Vec<(bool, bool)>> {
        let selections = ranges
            .iter()
            .cloned()
            .map(|(range, caret)| Ok(super::SelectionInfo { range: span(text, range)?, caret: span(text, caret..caret)?.start }))
            .collect::<Result<Vec<_>>>()?;
        let actions: Vec<_> = actions.iter().map(|s| s.to_string()).collect();
        let fuel = self.runtime.limits.fuel_per_call;
        self.plugins.entry(id).or_default().call(&self.runtime, id, |instance| {
            instance.sync(text, fuel)?;
            let states = instance.invoke(fuel, |bindings, store| bindings.call_states(store, &actions, &selections))?;
            ensure!(states.len() == actions.len(), "missing action states");
            Ok(states.into_iter().map(|s| (s.enabled, s.checked)).collect())
        })
    }

    pub fn needs_address(&mut self, id: &'static str, text: &Rope, range: Range<usize>) -> Result<bool> {
        let selection = span(text, range)?;
        let fuel = self.runtime.limits.fuel_per_call;
        self.plugins.entry(id).or_default().call(&self.runtime, id, |instance| {
            instance.sync(text, fuel)?;
            instance.invoke(fuel, |bindings, store| bindings.call_needs_address(store, selection))
        })
    }

    pub fn toggle(
        &mut self,
        id: &'static str,
        text: &Rope,
        action: &str,
        range: Range<usize>,
        on: bool,
        address: Option<&str>,
        tab_size: usize,
    ) -> Result<Option<Changes>> {
        let selection = span(text, range)?;
        let tab_size = tab_size.try_into()?;
        let fuel = self.runtime.limits.fuel_per_call;
        self.plugins.entry(id).or_default().call(&self.runtime, id, |instance| {
            instance.sync(text, fuel)?;
            let proposal =
                instance.invoke(fuel, |bindings, store| bindings.call_toggle(store, action, selection, on, address, tab_size))?;
            proposal.map(|p| validate(text, instance.revision, selection, p)).transpose()
        })
    }
}

fn validate(text: &Rope, revision: u64, selection: Span, proposal: Proposal) -> Result<Changes> {
    ensure!(proposal.revision == revision, "stale plugin edit");
    let index = |byte: u32| -> Result<usize> {
        let byte = byte as usize;
        let at = text.try_byte_to_char(byte)?;
        ensure!(text.char_to_byte(at) == byte, "edit splits UTF-8");
        Ok(at)
    };
    let mut limit = text.len_bytes() as u32;
    let mut edits = Vec::new();
    for edit in proposal.edits {
        let Span { start, end } = edit.range;
        ensure!(start <= end && end <= limit, "invalid or overlapping edits");
        limit = start;
        edits.push((index(start)?..index(end)?, edit.text));
    }
    let mut advance = 0;
    if proposal.advance > 0 {
        let at = index(selection.start)?;
        ensure!(selection.start == selection.end && edits.iter().all(|(range, _)| *range == (at..at)), "invalid caret movement");
        let (_, inserted) = edits.last().context("missing insertion")?;
        advance = inserted.get(..proposal.advance as usize).context("invalid caret offset")?.chars().count();
    }
    let placement = if let Some(place) = proposal.placement {
        ensure!(advance == 0 && edits.len() == 1, "ambiguous result selection");
        let (range, inserted) = &edits[0];
        let offset = |byte: u32| -> Result<usize> {
            Ok(range.start + inserted.get(..byte as usize).context("invalid result offset")?.chars().count())
        };
        let Span { start, end } = place.selection;
        ensure!(start <= end, "inverted result selection");
        Some((offset(start)?..offset(end)?, place.caret.map(offset).transpose()?))
    } else {
        None
    };
    Ok(Changes { extend_start: proposal.extend_start, edits, advance, placement })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Replacement, Runtime};

    #[test]
    fn result_positions_are_boundaries_in_the_replacement() {
        let text = Rope::from_str("日x");
        let check = |start, end, caret| {
            let selection = Span { start: 3, end: 4 };
            let edits = vec![Replacement { range: selection, text: "éx".into() }];
            let placement = Some(crate::client::Placement { selection: Span { start, end }, caret });
            validate(&text, 1, selection, Proposal { extend_start: false, revision: 1, edits, placement, advance: 0 })
        };
        assert_eq!(check(0, 2, Some(2)).unwrap().placement, Some((1..2, Some(2))));
        assert!(check(1, 2, None).is_err());
        assert!(check(2, 0, None).is_err());
        assert!(check(0, 4, None).is_err());
        assert!(check(0, 2, Some(1)).is_err());
    }

    #[test]
    fn a_plain_paragraph_at_the_editor_limit_fits() {
        let text = Rope::from_str(&"a".repeat(2500 * 1024));
        let mut session = Runtime::new(Default::default()).session();
        let bold = "org.intellij.plugins.markdown.ui.actions.styling.ToggleBoldAction";
        assert_eq!(session.action_states("markdown", &text, &[bold], &[(0..4, 4)]).unwrap(), [(true, false)]);
    }

    #[test]
    fn proposals_are_checked_against_the_exact_snapshot() {
        let text = Rope::from_str("äbc");
        let check = |revision, ranges: &[(u32, u32)], advance| {
            let edits = ranges.iter().map(|&(start, end)| Replacement { range: Span { start, end }, text: "*".into() }).collect();
            validate(&text, 2, Span { start: 0, end: 0 }, Proposal { extend_start: false, revision, edits, advance, placement: None })
        };
        assert!(check(1, &[(0, 0)], 0).is_err());
        for ranges in [&[(1, 2)][..], &[(0, 5)], &[(3, 2)], &[(2, 4), (0, 3)], &[(0, 0), (4, 4)]] {
            assert!(check(2, ranges, 0).is_err());
        }
        assert!(check(2, &[(0, 0)], 2).is_err());
        assert_eq!(check(2, &[(0, 0), (0, 0)], 1).unwrap().advance, 1);
        assert_eq!(check(2, &[(2, 4)], 0).unwrap().edits[0].0, 1..3);
    }

    #[test]
    fn switching_views_reuses_the_instance_and_refreshes_the_snapshot() {
        let mut session = Runtime::new(Default::default()).session();
        let first = Rope::from_str("**é**");
        let second = Rope::from_str("[é](url)");
        let action = "org.intellij.plugins.markdown.ui.actions.styling.ToggleBoldAction";
        for (text, range, state, revision) in [
            (&first, 2..3, (true, true), 1),
            (&Rope::from_str("**é**"), 2..3, (true, true), 1),
            (&first.clone(), 2..2, (true, true), 1),
            (&second, 1..2, (false, false), 2),
            (&first, 2..3, (true, true), 3),
        ] {
            assert_eq!(session.action_states("markdown", text, &[action], &[(range.clone(), range.end)]).unwrap(), [state]);
            assert_eq!(session.plugins["markdown"].instance.as_ref().unwrap().revision, revision);
        }
        assert_eq!(session.statistics().next().unwrap().starts, 1);
    }
    #[test]
    fn replacements_reconstruct_text_across_chunk_and_scalar_boundaries() {
        let long = "é日🦀\r\n".repeat(600);
        let cases = ["", "é", "ê", "ĩ", "a", "aa", "aé\r\n", "aĩ\n", "🦀", &long];
        for before in cases {
            for after in cases {
                for context in ["", &long] {
                    let mut source = format!("{context}{before}{context}");
                    let old = Rope::from_str(&source);
                    let mut new = old.clone();
                    let at = context.chars().count();
                    new.remove(at..at + before.chars().count());
                    new.insert(at, after);
                    if let Some(edit) = difference(&old, &new) {
                        source.replace_range(edit.range.start as usize..edit.range.end as usize, &edit.text);
                        assert_eq!(new, source);
                    }
                }
            }
        }
    }

    const BOLD: &str = "org.intellij.plugins.markdown.ui.actions.styling.ToggleBoldAction";

    #[test]
    fn edits_refresh_cached_states_with_only_the_inserted_bytes() {
        let mut session = Runtime::new(Default::default()).session();
        let mut text = Rope::from_str(&format!("**é**\n\n{}", "a".repeat(32768)));
        let bytes = text.len_bytes() as u64;
        let mut checked = |text: &Rope| session.action_states("markdown", text, &[BOLD], &[(2..3, 3)]).unwrap()[0].1;
        assert!(checked(&text));
        text.insert(16384, "日");
        assert!(checked(&text));
        text.remove(0..2);
        assert!(!checked(&text));
        text.insert(0, "**");
        assert!(checked(&text));
        let counts = session.statistics().next().unwrap().transfers;
        assert_eq!((counts.snapshots, counts.updates, counts.bytes), (1, 3, bytes + 5));
    }

    #[test]
    fn invalid_updates_are_rejected_and_a_stale_guest_is_resynchronized() {
        let mut session = Runtime::new(Default::default()).session();
        let mut text = Rope::from_str("**é**");
        let fuel = session.runtime.limits.fuel_per_call;
        let checked = |session: &mut Session, text: &Rope| session.action_states("markdown", text, &[BOLD], &[(2..3, 3)]).unwrap()[0].1;
        assert!(checked(&mut session, &text));
        let instance = session.plugins.get_mut("markdown").unwrap().instance.as_mut().unwrap();
        for (base, revision, start, end) in [(0, 1, 0, 0), (1, 3, 0, 0), (1, 2, 3, 4), (1, 2, 2, 3), (1, 2, 4, 2), (1, 2, 0, 7)] {
            let edit = Replacement { range: Span { start, end }, text: String::new() };
            assert!(!instance.invoke(fuel, |b, s| b.call_update(s, base, revision, &edit)).unwrap());
        }
        instance.invoke(fuel, |b, s| b.call_snapshot(s, 99, "stale")).unwrap();
        text.insert(5, "!");
        assert!(checked(&mut session, &text));
        let counts = session.statistics().next().unwrap().transfers;
        assert_eq!((counts.snapshots, counts.updates), (2, 1));
        session.plugins.get_mut("markdown").unwrap().instance = None;
        assert!(checked(&mut session, &text));
        let status = session.statistics().next().unwrap();
        assert_eq!((status.starts, status.transfers.snapshots, status.transfers.updates), (2, 1, 0));
    }
}
