//! Windows only: the app icon and file details inside the .exe.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/images/icon.ico");
    res.set("ProductName", "Fujin Air");
    res.set("FileDescription", "Fujin Air: groups and channels on Nostr");
    res.set("CompanyName", "RaijinHub");
    // Built on Linux for Windows: MinGW's resource compiler.
    if std::env::var("HOST").is_ok_and(|h| !h.contains("windows")) {
        res.set_windres_path("x86_64-w64-mingw32-windres");
        res.set_ar_path("x86_64-w64-mingw32-ar");
    }
    res.compile().expect("Windows resources");
}
