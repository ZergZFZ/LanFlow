use std::{env, fs, path::PathBuf};

fn main() {
    const ICON: &str = "../native/FlickD.Desktop/Assets/FlickD.ico";
    println!("cargo:rerun-if-changed=preview.rc");
    println!("cargo:rerun-if-changed={ICON}");

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    let rc = out.join("flickd-preview.rc");
    // Use an ASCII basename in the RC text. embed-resource puts OUT_DIR on
    // the resource compiler's search path, even for snapshots with Unicode or spaces.
    fs::copy(ICON, out.join("flickd-application.ico")).expect("failed to stage FlickD icon");
    let version = env!("CARGO_PKG_VERSION"); // Validated as SemVer by Cargo.
    fs::write(
        &rc,
        format!(
            "#define FLICKD_PRODUCT_VERSION \"{version}\\0\"\n{}",
            include_str!("preview.rc"),
        ),
    )
    .expect("failed to generate FlickD resource script");

    // GPUI supplies the existing manifest. Do not embed another here.
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("failed to compile FlickD icon and version information");
}
