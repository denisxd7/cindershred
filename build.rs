//! Writes the app icon to `assets/cindershred.ico` and puts it in the .exe.

#[path = "src/icon.rs"]
mod icon;

use std::fs;

const ICO: &str = "assets/cindershred.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed={ICO}");

    let bytes = icon::ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256]);
    if fs::read(ICO).ok().as_ref() != Some(&bytes) {
        fs::create_dir_all("assets").expect("could not create the assets folder");
        fs::write(ICO, bytes).expect("could not write the icon file");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon(ICO)
            .compile()
            .expect("could not add the icon to the .exe");
    }
}
