//! Closing windows whose files have to be saved first.

use std::cell::Cell;
use std::rc::Rc;

use gpui::Window;

/// Whether a window can close now, for the listener that is asked. `save` calls what it is given with whether all is saved: if that
/// is later, the window stays open for now and closes then.
pub(crate) fn closes_after(window: &mut Window, save: impl FnOnce(Box<dyn FnOnce(bool, &mut Window)>, &mut Window)) -> bool {
    let (answer, is_later) = (Rc::new(Cell::new(None)), Rc::new(Cell::new(false)));
    let close = {
        let (answer, is_later) = (answer.clone(), is_later.clone());
        move |is_saved: bool, window: &mut Window| match is_later.get() {
            true if is_saved => window.remove_window(),
            true => {}
            false => answer.set(Some(is_saved)),
        }
    };
    save(Box::new(close), window);
    is_later.set(true);
    answer.get().unwrap_or(false)
}
