#[path = "../build_assets.rs"]
mod assets;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    assets::build()
}
