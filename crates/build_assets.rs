pub fn build() -> Result<(), Box<dyn std::error::Error>> {
    // Tailwind scans the Rust sources listed in style/main.css. Keep changes
    // to tests, documentation and exported files out of the asset build.
    println!("cargo::rerun-if-changed=style");
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=assets");

    // Tailwind from the standalone CLI (no Node), over this crate's sources.
    topcoat::tailwind::BuildConfig::new()
        .input("style/main.css")
        .render()?;
    // Icon sets, checked at compile time: Lucide for the interface, Simple
    // Icons for the GitHub mark. Each is pinned to an `@iconify-json` release,
    // so every build stages the same icons.
    topcoat::icon::iconify::BuildConfig::new()
        .icon_set_version("lucide", "1.2.157")
        .icon_set_version("simple-icons", "1.2.103")
        .stage()?;
    Ok(())
}
