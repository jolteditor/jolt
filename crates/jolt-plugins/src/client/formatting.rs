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

impl Instance {
    fn sync(&mut self, text: &Rope, fuel: u64) -> Result<()> {
        if self.snapshot.as_ref().is_some_and(|old| old.is_instance(text)) {
            return Ok(());
        }
        let revision = self.revision + 1;
        let source = text.to_string();
        self.invoke(fuel, |bindings, store| bindings.call_snapshot(store, revision, &source))?;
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
            (&first.clone(), 2..2, (true, true), 1),
            (&second, 1..2, (false, false), 2),
            (&first, 2..3, (true, true), 3),
        ] {
            assert_eq!(session.action_states("markdown", text, &[action], &[(range.clone(), range.end)]).unwrap(), [state]);
            assert_eq!(session.plugins["markdown"].instance.as_ref().unwrap().revision, revision);
        }
        assert_eq!(session.statistics().next().unwrap().starts, 1);
    }
}
