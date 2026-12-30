//! Docs tasks run without the database or the server's local settings.

use std::process::Command;

use xtask::{bundle_docs, docs_command, run};

#[path = "../../crates/docs/src/environment.rs"]
mod environment;

pub fn task(args: &[String]) -> Result<(), String> {
    match args {
        [task] if task == "dev" => {
            let preview = environment::Preview::from_env()?;
            execute(
                docs_command("topcoat")
                    .args(["dev", "--package", "telmoni-docs", "--bin", "telmoni-docs"])
                    .env("HOST", preview.host)
                    .env("PORT", preview.port.to_string()),
            )
        }
        [task] if task == "build" => {
            bundle_docs(true)?;
            execute(docs_command("cargo").args([
                "run",
                "--locked",
                "--release",
                "-p",
                "telmoni-docs",
                "--",
                "export",
                "dist",
            ]))
        }
        [task] if task == "check" => check(),
        _ => Err("usage: cargo xtask docs <dev|check|build>".into()),
    }
}

pub fn format() -> Result<(), String> {
    run("topcoat", &["fmt", "--check", "crates/docs/src"])
}

fn check() -> Result<(), String> {
    run("cargo", &["fmt", "-p", "telmoni-docs", "--check"])?;
    format()?;
    execute(docs_command("cargo").args([
        "clippy",
        "--locked",
        "-p",
        "telmoni-docs",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]))?;
    test()?;
    if xtask::has("cargo-deny") || std::env::var_os("GITHUB_ACTIONS").is_some() {
        run(
            "cargo",
            &["deny", "--workspace", "--all-features", "--locked", "check"],
        )?;
    }
    Ok(())
}

pub fn test() -> Result<(), String> {
    bundle_docs(false)?;
    // The CLI tests export the built executable to a temporary directory.
    execute(docs_command("cargo").args(["test", "--locked", "-p", "telmoni-docs"]))
}

fn execute(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|error| format!("could not start {program}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}
