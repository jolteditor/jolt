//! The requests about language servers.

use jolt_lsp::DocumentationLayout;

use crate::WorkerPath;
use crate::messages::{Said, Talk};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LanguageServerId {
    pub plugin: String,
    /// Within the plugin.
    pub server: String,
}

/// Those that the worker's plugins know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListLanguageServers {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageServer {
    pub id: LanguageServerId,
    pub name: String,
    /// What to install for it, if that has another name, such as `TypeScript 7`.
    pub installed_as: Option<String>,
    /// The languages of its files, for the user to read, such as `JavaScript and TypeScript`.
    pub languages: String,
    /// Such as `*.rs`.
    pub file_patterns: Vec<String>,
    pub documentation: DocumentationLayout,
    /// The `source`s of its diagnostics that come from checking the files on the disk.
    pub saved_text_sources: Vec<String>,
    /// What the token of the progress of such a check starts with, if the server reports it.
    pub check_progress: Option<String>,
    pub formats_on_typing: bool,
    pub switches_source_and_header: bool,
    pub action_kinds: Vec<LanguageServerActionKind>,
}

/// The kind of code actions that the server only gives a wider kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageServerActionKind {
    /// What the `id` in the action's `data` starts with.
    pub id_start: String,
    pub kind: String,
}

/// Runs a server for a project that the user trusts, until nobody hears its answers. Once it runs, it is said messages of the
/// Language Server Protocol. The worker is the server's client: it initializes and ends the server, answers what the server asks
/// about settings, folders and registrations, and tells it which files have changed on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunLanguageServer {
    pub folder: WorkerPath,
    pub server: LanguageServerId,
    pub default_exclusions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageServerOutput {
    /// The server isn't there. There is nothing more.
    Missing(LanguageServerSource),
    /// It was found.
    Starting,
    /// It runs. Its answer to `initialize`, as JSON.
    Running(Vec<u8>),
    /// What it says, as JSON.
    Message(Vec<u8>),
    /// What it writes to its error stream.
    Errors(String),
    /// It has ended by itself, and why. There is nothing more.
    Ended(String),
    /// It can't be looked for, and why. There is nothing more.
    Failed(String),
}

/// Where to get a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageServerSource {
    /// [`InstallLanguageServer`] installs it by running this command, which is for the user to read.
    Command(String),
    /// The address of a file to download.
    Download(String),
    /// Why it isn't available.
    Unavailable(String),
}

/// A message to a server that runs, as JSON.
pub struct ToLanguageServer(pub Vec<u8>);

impl From<ToLanguageServer> for Said {
    fn from(message: ToLanguageServer) -> Self {
        Self::ToLanguageServer(message.0)
    }
}

impl Talk for RunLanguageServer {
    type Said = ToLanguageServer;

    fn said(said: Said) -> Option<ToLanguageServer> {
        let Said::ToLanguageServer(message) = said else { return None };
        Some(ToLanguageServer(message))
    }
}

/// Installs a server with the command that its plugin gives, for a project that the user trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallLanguageServer {
    pub folder: WorkerPath,
    pub server: LanguageServerId,
    pub default_exclusions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageServerInstallation {
    Installed,
    /// By the user.
    Stopped,
    Failed(String),
}
