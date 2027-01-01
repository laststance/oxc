fn main() {
    napi_build::setup();

    // Without this the loader rewrites each address of the static tables at every start, and our
    // tables are larger than those of upstream. macOS 11, the oldest for this target, reads it
    // too, but the linker only does it by default from macOS 12 on.
    if std::env::var("TARGET").is_ok_and(|target| target == "aarch64-apple-darwin") {
        println!("cargo:rustc-link-arg=-Wl,-fixup_chains");
    }
}
