//! Gives the executable what Windows reads from its resources: the icon and the version. The manifest is gpui's (its feature
//! `windows-manifest`), and there can only be one.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=JOLT_VERSION");
    #[cfg(windows)]
    resources();
}

#[cfg(windows)]
fn resources() {
    let version = std::env::var("JOLT_VERSION").unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap());
    let (name, icon) = if version.contains("-canary") { ("Jolt Canary", "jolt-canary") } else { ("Jolt", "jolt") };
    let icon = format!("../../packaging/icon/{icon}.ico");
    println!("cargo::rerun-if-changed={icon}");
    let mut resource = winresource::WindowsResource::new();
    // gpui takes the windows' icon from the resource 1.
    resource.set_icon_with_id(&icon, "1");
    // Task Manager and the like show the description as the name.
    resource.set("ProductName", name).set("FileDescription", name);
    resource.set("ProductVersion", &version).set("FileVersion", &version);
    resource.compile().expect("the resources compile");
}
