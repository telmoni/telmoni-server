//! Test the actual process environment without changing it for other tests.

use std::{fs, io, process::Command};

fn docs() -> Command {
    let mut docs = Command::new(env!("CARGO_BIN_EXE_telmoni-docs"));
    docs.env("SITE_URL", "https://published.example")
        .env("CONSOLE_URL", "https://console.example")
        .env("HOST", "127.0.0.1")
        .env("PORT", "0");
    docs
}

#[test]
fn export_uses_public_origins_and_ignores_listener_settings() -> io::Result<()> {
    let out = tempfile::tempdir()?;
    let result = docs()
        .env("HOST", "")
        .env("PORT", "invalid")
        .env("FOOTER_LINKS", "Terms=https://console.example/terms")
        .arg("export")
        .arg(out.path())
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let robots = fs::read_to_string(out.path().join("robots.txt"))?;
    assert!(robots.contains("Sitemap: https://published.example/sitemap.xml"));
    let home = fs::read_to_string(out.path().join("index.html"))?;
    assert!(home.contains("https://console.example/auth/sign-in"));
    assert!(home.contains("https://console.example/auth/sign-up"));
    assert!(home.contains(r#"href="https://console.example/terms""#));
    Ok(())
}

#[test]
fn invalid_preview_settings_fail_before_binding() -> io::Result<()> {
    for (name, value) in [
        ("HOST", ""),
        ("HOST", "not a host"),
        ("PORT", "65536"),
        ("PORT", "invalid"),
        ("FOOTER_LINKS", "Terms"),
    ] {
        let result = docs().env(name, value).output()?;
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(name), "{error}");
    }
    Ok(())
}

#[test]
fn an_empty_export_path_cannot_write_to_the_working_directory() -> io::Result<()> {
    let cwd = tempfile::tempdir()?;
    let result = docs()
        .current_dir(cwd.path())
        .args(["export", ""])
        .output()?;
    assert!(!result.status.success());
    assert!(fs::read_dir(cwd.path())?.next().is_none());
    Ok(())
}
