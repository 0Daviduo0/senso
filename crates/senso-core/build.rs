//! Gives senso-core.exe the app's icon, for Explorer and Task Manager.

fn main() {
    println!("cargo:rerun-if-changed=assets/senso.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/senso.ico");
        if let Err(e) = res.compile() {
            // A build without the Windows SDK still works, without the icon.
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
