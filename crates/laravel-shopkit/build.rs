//! Build script: rebuild when migrations change.
fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
}
