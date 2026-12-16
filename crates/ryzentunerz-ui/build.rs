use std::{env, fs, path::PathBuf};

#[path = "../icon_resource.rs"]
mod icon_resource;

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../icon_resource.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico = fs::read("../../assets/icon.ico").expect("read application icon");
        let resource = icon_resource::build(&ico).expect("build icon resource");
        let path = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("icon.res");
        fs::write(&path, resource).expect("write icon resource");
        println!("cargo:rustc-link-arg-bins={}", path.display());
    }
}
