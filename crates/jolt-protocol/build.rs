//! Makes the types of the messages from the .proto files.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    let files = protox::compile(["proto/connection.proto", "proto/session.proto", "proto/terminal_process.proto"], ["proto"])?;
    prost_build::Config::new().bytes([".jolt.worker.NumberedMessage"]).compile_fds(files)?;
    Ok(())
}
