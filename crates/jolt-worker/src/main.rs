//! The worker as a program for servers, which Jolt brings there (`jolt-remote`). It has two roles: `connect` is started for each
//! connection and passes its messages on to `serve`, which has the projects and outlives the connections.

#[cfg(unix)]
mod program;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    if let Some(code) = jolt_worker::run_terminal_if_asked() {
        return code;
    }
    let folder = std::env::current_exe().and_then(|program| program.canonicalize());
    let result = folder.and_then(|program| match std::env::args().nth(1).as_deref() {
        Some("connect") => program::connection::run(&program),
        Some("serve") => program::service::start(&program),
        Some("serve-now") => program::service::run(&program),
        _ => Err(std::io::Error::other("Jolt starts this program itself")),
    });
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("jolt-worker: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("jolt-worker: this system is not supported");
    std::process::exit(1);
}
