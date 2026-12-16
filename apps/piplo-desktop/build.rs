fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let root = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo package directory");
        println!("cargo:rerun-if-changed=Info.plist");
        println!(
            "cargo:rustc-link-arg-bin=piplo-desktop=-Wl,-sectcreate,__TEXT,__info_plist,{root}/Info.plist"
        );
    }
}
