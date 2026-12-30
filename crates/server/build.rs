use std::{env, fs, path::PathBuf};

fn main() -> std::io::Result<()> {
    // Cargo reruns this when the docs build dependency changes.
    println!("cargo::rerun-if-changed=build.rs");
    let out = PathBuf::from(
        env::var_os("OUT_DIR").ok_or_else(|| std::io::Error::other("missing Cargo OUT_DIR"))?,
    );
    let guides = tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(telmoni_docs::bundled_docs())?;
    fs::write(out.join("llms-full.txt"), guides)
}
