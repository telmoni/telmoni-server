//! The browser suite against this server, as `cargo xtask e2e` runs it.
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    telmoni_e2e::run(telmoni_e2e::Deployment::default()).await
}
