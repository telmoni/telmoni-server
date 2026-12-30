//! `telmoni-docs`: serves the site on `HOST` and `PORT` (127.0.0.1:3000 by
//! default), and `telmoni-docs export <dir>` writes it to the folder `dir`
//! instead. Either reads `SITE_URL`, `CONSOLE_URL` and `FOOTER_LINKS`, and the
//! asset bundle `topcoat asset bundle` writes beside the executable.

use std::{
    env,
    ffi::OsString,
    io::{self, Write as _},
    path::PathBuf,
    process::ExitCode,
};

use telmoni_docs::{Preview, Settings, export, router};
use topcoat::asset::AssetBundle;

const USAGE: &str = "usage: telmoni-docs [export <dir>]";

enum Command {
    Serve(Preview),
    Export(PathBuf),
}

fn command(mut args: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let Some(first) = args.next() else {
        return Preview::from_env().map(Command::Serve);
    };
    match (first.to_str(), args.next(), args.next()) {
        (Some("export"), Some(dir), None) => Ok(Command::Export(dir.into())),
        _ => Err(USAGE.to_owned()),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(io::stderr().lock(), "telmoni-docs: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let command = command(env::args_os().skip(1))?;
    let settings = Settings::from_env()?;
    let assets = AssetBundle::load().map_err(|e| {
        format!("no asset bundle beside the executable ({e}): run `cargo xtask docs dev` or `cargo xtask docs build`")
    })?;
    match command {
        Command::Export(dir) => {
            let site = router(assets.clone(), settings);
            let written = export(&site, &assets, &dir)
                .await
                .map_err(|e| format!("exporting the site: {e}"))?;
            writeln!(io::stdout().lock(), "wrote {written} files")
                .map_err(|e| format!("reporting the export: {e}"))
        }
        Command::Serve(preview) => serve(router(assets, settings), preview).await,
    }
}

async fn serve(site: topcoat::router::Router, preview: Preview) -> Result<(), String> {
    let Preview { host, port } = preview;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port))
        .await
        .map_err(|e| format!("listening on {host}:{port}: {e}"))?;
    let address = listener
        .local_addr()
        .map_err(|e| format!("reading the bound address: {e}"))?;
    writeln!(io::stdout().lock(), "serving on http://{address}")
        .map_err(|e| format!("announcing the preview: {e}"))?;
    topcoat::serve(listener, site)
        .await
        .map_err(|e| format!("serving: {e}"))
}
