#[path = "../build_assets.rs"]
mod assets;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // What style/main.css takes from the site.
    for path in [
        "src/components/brand.rs",
        "src/components/classes.rs",
        "src/components/header.rs",
        "style/site-shell.css",
        "style/top-row.css",
    ] {
        println!("cargo::rerun-if-changed=../docs/{path}");
    }
    assets::build()
}
