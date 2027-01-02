//! The project owns one client session, shared by all its editors. Each
//! action works on a private draft until all caret proposals have succeeded.
use super::*;

use jolt_plugins::client::Session;

pub(crate) type States = [State; Style::ACTIONS.len()];

pub(crate) fn index(styling: Styling) -> Option<usize> {
    let Styling::Style(style) = styling else { return None };
    Style::ACTIONS.iter().position(|(candidate, _)| *candidate == style)
}

pub(crate) fn states(session: &mut Session, doc: &Document, carets: &[CaretState<usize>]) -> anyhow::Result<States> {
    let selections: Vec<_> = carets
        .iter()
        .map(|c| {
            let (a, b) = c.selection();
            a..b
        })
        .collect();
    let states = session.action_states("markdown", doc.rope(), &Style::ACTIONS.map(|(_, id)| id), &selections)?;
    Ok(std::array::from_fn(|i| State { enabled: states[i].0, on: states[i].1 }))
}

pub(crate) fn perform(session: &mut Session, index: usize, doc: &Document, draft: &mut Draft) -> anyhow::Result<()> {
    let state = states(session, doc, &draft.carets)?[index];
    if !state.enabled {
        return Ok(());
    }
    for (step, caret) in draft.from_last().into_iter().enumerate() {
        // Reuse the original parse until a preceding caret has changed the draft.
        let text = if step == 0 { doc.rope() } else { draft.document.rope() };
        let changes = session
            .toggle("markdown", text, Style::ACTIONS[index].1, draft.selection(caret), !state.on)?
            .ok_or_else(|| anyhow::anyhow!("Markdown declined an enabled action"))?;
        for (range, text) in changes.edits {
            draft.replace(range, &text);
        }
        if changes.advance > 0 {
            draft.move_caret(caret, draft.carets[caret].caret + changes.advance);
        }
    }
    Ok(())
}
