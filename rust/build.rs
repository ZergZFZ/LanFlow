fn main() {
    println!("cargo:rerun-if-changed=preview.rc");
    println!("cargo:rerun-if-changed=../native/FlickD.Desktop/Assets/FlickD.ico");
    embed_resource::compile("preview.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("failed to compile FlickD icon");
}
