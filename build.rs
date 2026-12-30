fn main() {
    println!("cargo:rerun-if-changed=assets");

    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/kilat.ico")
        .set_manifest_file("assets/kilat.manifest")
        .set("ProductName", "Kilat")
        .set("FileDescription", "Kilat")
        .compile()
        .expect("the icon and the manifest could not be added");
}
