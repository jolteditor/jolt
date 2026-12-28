//! What Jolt runs on, for the About dialog, the log and reports of crashes.

/// The operating system and its version, such as "macOS 27.2".
#[cfg(target_os = "macos")]
pub fn name() -> String {
    let version = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok().and_then(|text| {
        let value = text.split_once("<key>ProductVersion</key>")?.1.split_once("<string>")?.1;
        Some(value.split_once("</string>")?.0.to_owned())
    });
    format!("macOS {}", version.unwrap_or_default()).trim_end().to_owned()
}

/// The distribution, and the kernel's version.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn name() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let kernel = format!("Linux {}", kernel.trim());
    match pretty_name(&release) {
        Some(name) => format!("{name}, {kernel}"),
        None => kernel,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn pretty_name(release: &str) -> Option<&str> {
    Some(release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?.trim_matches('"'))
}

#[cfg(windows)]
pub fn name() -> String {
    let mut version = windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: it fills in the structure, whose size is set.
    let status = unsafe { windows_sys::Wdk::System::SystemServices::RtlGetVersion(&mut version) };
    if status < 0 {
        return "Windows".into();
    }
    // Windows 11 still says that it is version 10.
    let major = if version.dwBuildNumber >= FIRST_BUILD_OF_11 { 11 } else { version.dwMajorVersion };
    format!("Windows {major}, build {}", version.dwBuildNumber)
}

#[cfg(windows)]
const FIRST_BUILD_OF_11: u32 = 22000;

/// What the program was built for, as the downloads name it. Windows and macOS run programs for x64 on ARM64 too.
pub fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "ARM64",
        "x86_64" => "x64",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_system_has_a_name_and_a_version() {
        let name = super::name();
        assert!(["macOS ", "Windows ", "Linux "].iter().any(|system| name.contains(system)), "{name}");
        assert!(name.chars().any(|ch| ch.is_ascii_digit()), "{name}");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_distribution_names_itself() {
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\nID=ubuntu\n";
        assert_eq!(super::pretty_name(release), Some("Ubuntu 26.04 LTS"));
        assert_eq!(super::pretty_name("ID=arch\n"), None);
    }
}
