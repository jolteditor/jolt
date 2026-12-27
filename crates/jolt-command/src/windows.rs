use std::io::{self, Read as _, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};

use crate::path_list;

/// Tells Jolt that this waits for it (`terminal.rs` in `crates/jolt`).
const WAITS: &str = "JOLT_COMMAND";
/// What Jolt writes last when it goes on by itself.
const GOES_ON: u8 = 0;

pub fn main() -> ExitCode {
    let done = match std::env::args().nth(1).as_deref() {
        Some("--add-to-path") => change_path(path_list::with),
        Some("--remove-from-path") => change_path(path_list::without),
        _ => run(),
    };
    done.unwrap_or_else(|error| {
        eprintln!("{error}");
        ExitCode::FAILURE
    })
}

/// Runs Jolt, which is in the folder above.
fn run() -> io::Result<ExitCode> {
    let program = std::env::current_exe()?;
    let program = program.parent().and_then(Path::parent).unwrap_or(&program).join("jolt.exe");
    keep_own_handles();
    let (mut output, writer) = io::pipe()?;
    let mut command = Command::new(&program);
    command.args(std::env::args_os().skip(1)).env(WAITS, "1").stdin(Stdio::null()).stdout(writer.try_clone()?).stderr(writer);
    let started = command.spawn();
    // It has the pipe's other end as well.
    drop(command);
    let mut jolt = started.map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", program.display())))?;
    let mut buffer = [0; 4096];
    loop {
        let read = output.read(&mut buffer)?;
        let text = &buffer[..read];
        let end = text.iter().position(|byte| *byte == GOES_ON);
        io::stdout().write_all(&text[..end.unwrap_or(read)])?;
        io::stdout().flush()?;
        if end.is_some() {
            return Ok(ExitCode::SUCCESS);
        }
        if read == 0 {
            break;
        }
    }
    let code = jolt.wait()?.code().unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

/// Keeps this program's input and output from Jolt, which gets every handle that may be inherited, whatever its own are. What
/// reads this program's output, such as a script, would wait for Jolt to quit.
fn keep_own_handles() {
    for handle in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
        // SAFETY: it only changes a flag. Where there is no such handle, it fails.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

/// The user's environment variables in the registry.
struct Environment(HKEY);

impl Environment {
    fn open() -> io::Result<Self> {
        let mut key = null_mut();
        let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
        // SAFETY: the name ends with a zero, and `key` is there for the result.
        check(unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide("Environment").as_ptr(), 0, access, &mut key) })?;
        Ok(Self(key))
    }

    /// The variable's type and text, or an empty one that can name other variables.
    fn read(&self, name: &str) -> io::Result<(u32, Vec<u16>)> {
        let name = wide(name);
        let (mut kind, mut bytes) = (0, 0);
        // SAFETY: without a buffer, it only tells the length.
        let code = unsafe { RegQueryValueExW(self.0, name.as_ptr(), null(), &mut kind, null_mut(), &mut bytes) };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok((REG_EXPAND_SZ, Vec::new()));
        }
        check(code)?;
        let mut text = vec![0u16; (bytes as usize).div_ceil(2)];
        // SAFETY: the buffer has at least `bytes` bytes. If the text got longer in between, this fails.
        check(unsafe { RegQueryValueExW(self.0, name.as_ptr(), null(), &mut kind, text.as_mut_ptr().cast(), &mut bytes) })?;
        text.truncate(bytes as usize / 2);
        while text.last() == Some(&0) {
            text.pop();
        }
        Ok((kind, text))
    }

    fn write(&self, name: &str, kind: u32, mut text: Vec<u16>) -> io::Result<()> {
        text.push(0);
        // SAFETY: the length is the text's, with the zero at its end.
        check(unsafe { RegSetValueExW(self.0, wide(name).as_ptr(), 0, kind, text.as_ptr().cast(), (text.len() * 2) as u32) })
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: the key is open.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Changes the user's `PATH` with `change`, given the list and the folder of this program.
fn change_path(change: fn(&[u16], &[u16]) -> Option<Vec<u16>>) -> io::Result<ExitCode> {
    let program = std::env::current_exe()?;
    let folder: Vec<u16> = program.parent().unwrap_or(&program).as_os_str().encode_wide().collect();
    let environment = Environment::open()?;
    let (kind, list) = environment.read("Path")?;
    if let Some(list) = change(&list, &folder) {
        environment.write("Path", kind, list)?;
        // For the programs that are started from the desktop from now on.
        // SAFETY: the text lives until this returns.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                wide("Environment").as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                null_mut(),
            )
        };
    }
    Ok(ExitCode::SUCCESS)
}
