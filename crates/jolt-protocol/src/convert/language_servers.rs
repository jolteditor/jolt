//! Those of `proto/language_servers.proto`.

use jolt_lsp::DocumentationLayout;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    InstallLanguageServer, LanguageServer, LanguageServerActionKind, LanguageServerId, LanguageServerInstallation, LanguageServerOutput,
    LanguageServerSource, ListLanguageServers, RunLanguageServer,
};
use crate::wire;

messages! {
    LanguageServerId = LanguageServerId { plugin, server }
    ListLanguageServers = ListLanguageServers {}
    LanguageServer = LanguageServer {
        id,
        name,
        installed_as,
        languages,
        file_patterns,
        documentation,
        saved_text_sources,
        check_progress,
        formats_on_typing,
        switches_source_and_header,
        action_kinds,
    }
    LanguageServerActionKind = LanguageServerActionKind { id_start, kind }
    RunLanguageServer = RunLanguageServer { folder, server, default_exclusions }
    InstallLanguageServer = InstallLanguageServer { folder, server, default_exclusions }
}

wrapped! {
    Vec<LanguageServer> = ListLanguageServersAnswer { servers }
}

values! {
    DocumentationLayout = LanguageServerDocumentation {
        SignatureFirst = SignatureFirst,
        PathAndSignature = PathAndSignature,
        SignatureLast = SignatureLast,
    }
}

choices! {
    LanguageServerOutput = RunLanguageServerAnswer in run_language_server_answer {
        Missing(source),
        Starting,
        Running(answer),
        Message(message),
        Errors(text),
        Ended(reason),
        Failed(reason),
    }
    LanguageServerSource = LanguageServerSource in language_server_source {
        Command(line),
        Download(address),
        Unavailable(reason),
    }
    LanguageServerInstallation = InstallLanguageServerAnswer in install_language_server_answer {
        Installed,
        Stopped,
        Failed(reason),
    }
}
