//! Gives sweep.exe its icon and the details Windows shows in its Properties.
fn main() {
    println!("cargo:rerun-if-changed=assets/sweep.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    // The window looks for its icon under the number 1.
    resource.set_icon_with_id("assets/sweep.ico", "1");
    resource.set("ProductName", "SDK Sweep");
    resource.set("FileDescription", "SDK Sweep");
    if let Err(e) = resource.compile() {
        panic!("could not add the icon: {e}");
    }
}
