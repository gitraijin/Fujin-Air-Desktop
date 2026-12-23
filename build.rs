//! Windows: the app icon and file details inside the .exe. Linux: GLib for
//! the screen capture.

fn main() {
    // libwebrtc's screen capture calls GLib/GIO. These go last on the linker's
    // line, after libwebrtc, or they would be dropped as unused.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") && std::env::var_os("CARGO_FEATURE_CALLS").is_some() {
        for lib in ["gio-2.0", "gobject-2.0", "glib-2.0"] {
            println!("cargo:rustc-link-arg=-l{lib}");
        }
    }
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
