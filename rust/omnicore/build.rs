//! SQLCipher's build (libsqlite3-sys, `bundled-sqlcipher`) asks the linker for a "crypto"
//! library (OpenSSL's), "libcrypto" on Windows. The engine brings its own crypto to SQLCipher
//! (src/at_rest/sqlcipher.rs), so that library is an empty one made here: nothing in it is
//! used, and no OpenSSL is needed on any target (Android, Linux, Windows).

fn main() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let src = out.join("crypto_stub.c");
    std::fs::write(&src, "int mosaik_crypto_stub(void) { return 0; }\n").expect("stub source");
    for name in ["crypto", "libcrypto"] {
        cc::Build::new().file(&src).cargo_metadata(false).warnings(false).compile(name);
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rerun-if-changed=build.rs");
}
