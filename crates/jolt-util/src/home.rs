//! Where the user's own folder is: on this computer, and on the servers that have said so.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use crate::machine_path::{Machine, MachinePath, MachinePathBuf};

static ON_SERVERS: RwLock<Option<HashMap<Arc<str>, MachinePathBuf>>> = RwLock::new(None);

/// Keeps where it is on the server that `home` is on.
pub fn keep(home: MachinePathBuf) {
    if let Machine::Server(name) = home.machine() {
        ON_SERVERS.write().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().insert(name, home);
    }
}

pub fn on(machine: &Machine) -> Option<MachinePathBuf> {
    match machine {
        Machine::Local => std::env::home_dir().map(Into::into),
        Machine::Server(name) => ON_SERVERS.read().unwrap_or_else(PoisonError::into_inner).as_ref()?.get(name).cloned(),
    }
}

/// The path that the user typed for something on the machine of `near`, where `~` at its start is the user's own folder.
pub fn typed(text: &str, near: &MachinePath) -> MachinePathBuf {
    let rest = text.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
    match rest.zip(on(&near.machine())) {
        Some((rest, home)) => near.on_same_machine(&format!("{}{rest}", home.display())),
        None => near.on_same_machine(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_path_is_on_the_machine_of_the_project() {
        let project = MachinePathBuf::from("ssh://typed/work/app");
        assert_eq!(typed("~/lib", &project), MachinePathBuf::from("~/lib"), "nothing is known of its home");
        keep("ssh://typed/home/dana".into());
        assert_eq!(typed("~/lib", &project), MachinePathBuf::from("ssh://typed/home/dana/lib"));
        assert_eq!(typed("~", &project), MachinePathBuf::from("ssh://typed/home/dana"));
        assert_eq!(typed("/etc", &project), MachinePathBuf::from("ssh://typed/etc"));
        assert_eq!(typed("~else/lib", &project), MachinePathBuf::from("~else/lib"));
        let home = std::env::home_dir().unwrap();
        assert_eq!(typed("~", MachinePath::new("/work")), MachinePathBuf::from(home));
    }
}
