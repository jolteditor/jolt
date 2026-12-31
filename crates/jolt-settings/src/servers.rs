//! The servers that the user has added, in `servers.json` of the configuration directory.

use std::sync::RwLock;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeptServer {
    /// What the user calls it, which is in the paths of its files. No two have the same.
    pub name: String,
    /// A name of the SSH configuration or a host, with the user's name before it if that is another than here: `me@example.com`.
    pub address: String,
    /// Another port than that of the configuration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Whether programs on the server may use the keys of the user's SSH agent.
    pub passes_agent_on: bool,
}

/// None until they are read.
static SERVERS: RwLock<Option<Vec<KeptServer>>> = RwLock::new(None);

fn file() -> Option<std::path::PathBuf> {
    Some(crate::config_dir()?.join("servers.json"))
}

fn read() -> Vec<KeptServer> {
    let text = file().and_then(|path| std::fs::read_to_string(path).ok());
    let servers = text.map(|text| serde_json::from_str(&text).inspect_err(|error| log::warn!("cannot read the servers: {error}")));
    servers.and_then(Result::ok).unwrap_or_default()
}

/// In the order in which the user has added them.
pub fn all() -> Vec<KeptServer> {
    if let Some(servers) = &*SERVERS.read().unwrap_or_else(|e| e.into_inner()) {
        return servers.clone();
    }
    SERVERS.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(read).clone()
}

pub fn find(name: &str) -> Option<KeptServer> {
    all().into_iter().find(|server| server.name == name)
}

/// Keeps a server, in the place of the one with the same name.
pub fn keep(server: KeptServer) {
    change(|servers| match servers.iter_mut().find(|kept| kept.name == server.name) {
        Some(kept) => *kept = server,
        None => servers.push(server),
    });
}

pub fn remove(name: &str) {
    change(|servers| servers.retain(|kept| kept.name != name));
}

fn change(update: impl FnOnce(&mut Vec<KeptServer>)) {
    let mut servers = all();
    update(&mut servers);
    if let Some(path) = file() {
        let text = serde_json::to_string_pretty(&servers).unwrap_or_default();
        let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text));
        if let Err(error) = result {
            log::error!("cannot save the servers to {}: {error}", path.display());
        }
    }
    *SERVERS.write().unwrap_or_else(|e| e.into_inner()) = Some(servers);
}
