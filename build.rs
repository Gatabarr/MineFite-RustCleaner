fn main() {
    slint_build::compile("ui/main.slint").unwrap();

    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let mut res = winres::WindowsResource::new();
        res.set("FileDescription", "LogCleaner");
        if std::path::Path::new("app_icon.ico").is_file() {
            println!("cargo:rerun-if-changed=app_icon.ico");
            res.set_icon("app_icon.ico");
        }
        res.compile().unwrap();
    }
}
