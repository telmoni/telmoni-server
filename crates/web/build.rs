fn main() {
    // Tailwind from the standalone CLI (no Node), over this crate's sources.
    topcoat::tailwind::BuildConfig::new()
        .input("style/main.css")
        .render()
        .unwrap();
    // Icon sets, checked at compile time: Lucide for the interface, Simple
    // Icons for the GitHub mark. Each is pinned to an `@iconify-json` release,
    // so every build stages the same icons.
    topcoat::icon::iconify::BuildConfig::new()
        .icon_set_version("lucide", "1.2.157")
        .icon_set_version("simple-icons", "1.2.103")
        .stage()
        .unwrap();
}
