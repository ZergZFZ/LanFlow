use std::{env, fs, path::PathBuf};

fn main() {
    const ICON: &str = "../native/FlickD.Desktop/Assets/FlickD.ico";
    const DISCLOSURE: &str = "FLICKD_RELEASE_DISCLOSURE";
    println!("cargo:rerun-if-changed=preview.rc");
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-env-changed={DISCLOSURE}");
    println!("cargo:rustc-check-cfg=cfg(flickd_release_disclosure)");

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    let rc = out.join("flickd-preview.rc");
    // Use an ASCII basename in the RC text. embed-resource puts OUT_DIR on
    // the resource compiler's search path, even for snapshots with Unicode or spaces.
    fs::copy(ICON, out.join("flickd-application.ico")).expect("failed to stage FlickD icon");
    let version = env!("CARGO_PKG_VERSION"); // Validated as SemVer by Cargo.
    let [major, minor, patch] = [env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH")]
        .map(|part| part.parse::<u16>().expect("Cargo version part exceeds Windows VERSIONINFO range"));
    let (description, resource) = if let Some(path) = env::var_os(DISCLOSURE) {
        assert_eq!(env::var("PROFILE").as_deref(), Ok("release"), "release disclosures require a release build");
        let path = PathBuf::from(path);
        assert!(path.is_absolute(), "release disclosure path must be absolute");
        println!("cargo:rerun-if-changed={}", path.display());
        let file = fs::read(&path).expect("failed to read release disclosure");
        assert!(file.starts_with(b"FDRDOC1\0") && file.len() > 12 && file.len() <= 16 * 1024 * 1024,
            "invalid release disclosure resource header or size");
        fs::write(out.join("flickd-disclosure.bin"), file).expect("failed to stage release disclosure");
        println!("cargo:rustc-cfg=flickd_release_disclosure");
        ("FlickD", "\n301 RCDATA \"flickd-disclosure.bin\"\n")
    } else {
        ("FlickD (development build)", "")
    };
    fs::write(
        &rc,
        format!(
            "#define FLICKD_PRODUCT_VERSION \"{version}\\0\"\n\
             #define FLICKD_PE_VERSION {major},{minor},{patch},0\n\
             #define FLICKD_FILE_VERSION \"{major}.{minor}.{patch}.0\\0\"\n\
             #define FLICKD_FILE_DESCRIPTION \"{description}\\0\"\n{}{resource}",
            include_str!("preview.rc"),
        ),
    )
    .expect("failed to generate FlickD resource script");

    // GPUI supplies the existing manifest. Do not embed another here.
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("failed to compile FlickD icon and version information");
}
