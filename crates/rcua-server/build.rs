use std::path::Path;

fn main() {
    // Ensure web/dist exists so rust-embed compiles cleanly even before frontend build.
    let dist = Path::new("../../web/dist");
    if !dist.exists() {
        let _ = std::fs::create_dir_all(dist);
    }
    println!("cargo:rerun-if-changed=../../web/dist");
}
