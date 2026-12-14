fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/icon.ico")
            .set("ProductName", "Castling")
            .set("FileDescription", "Castling")
            .set("CompanyName", "ALLUSIONS");
        resource.set("LegalCopyright", "MIT License");
        resource.compile().expect("the icon and version details compile");
    }
}
