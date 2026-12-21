use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/KrakenLite.rc");
    println!("cargo:rerun-if-changed=assets/KrakenLite.ico");

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let (mut compiler, object) = if env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc" {
        let mut rc = Command::new("rc.exe");
        rc.args(["/nologo", "/fo"]);
        (rc, out.join("KrakenLite.res"))
    } else {
        let mut rc = Command::new("windres");
        rc.args(["-O", "coff", "-o"]);
        (rc, out.join("KrakenLite.o"))
    };
    let result = compiler
        .current_dir("assets")
        .arg(&object)
        .arg("KrakenLite.rc")
        .status()
        .expect("Install the Windows resource compiler (windres or rc.exe)");
    assert!(result.success(), "Failed to build the Kraken Lite icon");
    println!("cargo:rustc-link-arg={}", object.display());
}
