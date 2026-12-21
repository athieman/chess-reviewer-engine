/// Thin wrapper around uniffi's bindgen CLI.
///
/// Run with:
///     cargo run --features bindgen-tool --bin chess-analyzer-uniffi-bindgen -- generate ...
fn main() {
    #[cfg(feature = "bindgen-tool")]
    uniffi::uniffi_bindgen_main();
    #[cfg(not(feature = "bindgen-tool"))]
    {
        eprintln!("the bindgen tool requires --features bindgen-tool");
        std::process::exit(1);
    }
}