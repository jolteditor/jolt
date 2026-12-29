fn main() {
    // The embedded files are tracked one by one, which misses new ones.
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=own");
}
