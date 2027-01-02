//! The project owns one client session, shared by all its editors. Each
//! action works on a private draft until all caret proposals have succeeded.
use super::*;
use crate::editor::markdown_toolbar::ACTIONS;

use jolt_plugins::client::Session;

impl Styling {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Link => ACTIONS[Style::ACTIONS.len()],
            Self::Style(style) => Style::ACTIONS.iter().find(|(s, _)| *s == style).unwrap().1,
            Self::Heading(level) => jolt_markdown::LEVEL_IDS[level as usize],
            Self::List(kind) => jolt_markdown::LIST_IDS[LIST_KINDS.iter().position(|k| *k == kind).unwrap()],
        }
    }
}

pub(crate) fn states<const N: usize>(
    session: &mut Session,
    doc: &Document,
    carets: &[CaretState<usize>],
    stylings: [Styling; N],
) -> anyhow::Result<[State; N]> {
    let states = query(session, "markdown", doc, carets, &stylings.map(Styling::id))?;
    Ok(std::array::from_fn(|i| states[i]))
}

pub(crate) fn query(
    session: &mut Session,
    plugin: &'static str,
    doc: &Document,
    carets: &[CaretState<usize>],
    ids: &[&str],
) -> anyhow::Result<Vec<State>> {
    let selections: Vec<_> = carets
        .iter()
        .map(|c| {
            let (a, b) = c.selection();
            (a..b, c.caret)
        })
        .collect();
    let states = session.action_states(plugin, doc.rope(), ids, &selections)?;
    Ok(states.into_iter().map(|(enabled, on)| State { enabled, on }).collect())
}

pub(crate) fn perform(
    session: &mut Session,
    plugin: &'static str,
    id: &str,
    doc: &Document,
    draft: &mut Draft,
    read_address: impl Fn() -> Option<String>,
) -> anyhow::Result<()> {
    let state = query(session, plugin, doc, &draft.carets, &[id])?[0];
    if !state.enabled {
        return Ok(());
    }
    let link = plugin == "markdown" && id == Styling::Link.id();
    let mut copied = None;
    let order = if link && !state.on { (0..draft.carets.len()).collect() } else { draft.from_last() };
    for (step, caret) in order.into_iter().enumerate() {
        // Reuse the original parse until a preceding caret has changed the draft.
        let text = if step == 0 { doc.rope() } else { draft.document.rope() };
        let address = if link && !state.on && session.needs_address(plugin, text, draft.selection(caret))? {
            copied.get_or_insert_with(&read_address).as_deref()
        } else {
            None
        };
        let changes = session
            .toggle(plugin, text, id, draft.selection(caret), !state.on, address, doc.tab_size())?
            .ok_or_else(|| anyhow::anyhow!("{plugin} declined enabled action {id}"))?;
        for (range, text) in changes.edits {
            if changes.extend_start { draft.replace_lines(range, &text) } else { draft.replace(range, &text) }
        }
        if let Some((range, at)) = changes.placement {
            draft.carets[caret] = CaretState::selecting((range.start, range.end), at.unwrap_or(draft.carets[caret].caret));
        } else if changes.advance > 0 {
            draft.move_caret(caret, draft.carets[caret].caret + changes.advance);
        }
    }
    Ok(())
}
