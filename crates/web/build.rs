fn main() {
    // Tailwind from the standalone CLI (no Node), over this crate's sources.
    topcoat::tailwind::BuildConfig::new()
        .input("style/main.css")
        .render()
        .unwrap();
    // Icon sets, checked at compile time: Lucide for the interface, Simple
    // Icons for the GitHub mark.
    topcoat::icon::iconify::BuildConfig::new()
        .icon_set("lucide")
        .icon_set("simple-icons")
        .stage()
        .unwrap();
}
