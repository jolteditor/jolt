"""Installs Jolt with the install script, lets it update itself, and offers it an update that doesn't start.

    python packaging/test_update.py SERVE OUT OLD NEW BROKEN

SERVE is jolt-update's example `serve`, and OLD, NEW and BROKEN are packages that the updater takes: two of Jolt built
with the feature `update-test`, and one of broken.rs. The repository jolteditor/updates, whose install scripts it takes, has
to be in the folder `updates`. The log and pictures of the screen go to OUT. It installs to where users have Jolt and stops
the Jolts that run there, so it is only for CI.
"""

import functools
import hashlib
import http.server
import os
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

if sys.platform != "win32":
    import pty

MACOS, WINDOWS = sys.platform == "darwin", sys.platform == "win32"
HOME = pathlib.Path.home()
MACHINE = "aarch64" if platform.machine().lower() in ("arm64", "aarch64") else "x86_64"
SCRIPTS = pathlib.Path(__file__).resolve().parents[1] / "updates/site"
if MACOS:
    PLATFORM, ROOT, CACHES = f"macos-{MACHINE}", pathlib.Path("/Applications/Jolt.app"), HOME / "Library/Caches/Jolt"
    PROGRAM = ROOT / "Contents/MacOS/jolt"
elif WINDOWS:
    LOCAL = pathlib.Path(os.environ["LOCALAPPDATA"])
    PLATFORM, ROOT, CACHES = f"windows-{MACHINE}", LOCAL / "Programs/Jolt", LOCAL / "Jolt"
    PROGRAM = ROOT / "jolt.exe"
else:
    PLATFORM, ROOT, CACHES = f"linux-{MACHINE}", HOME / ".local/share/jolt", HOME / ".cache/jolt"
    PROGRAM = ROOT / "jolt"


def version():
    try:
        return subprocess.run([PROGRAM, "--version"], stdout=subprocess.PIPE, text=True).stdout.strip()
    except OSError as error:
        return str(error)


def helper_log():
    logs = list(CACHES.glob("updates/*/update.log"))
    return logs[0].read_text(errors="replace") if logs else ""


def wait(what, done, seconds=120):
    end = time.monotonic() + seconds
    while not done():
        if time.monotonic() > end:
            sys.exit(f"waited too long until {what}\n{version()}\n{helper_log()}")
        time.sleep(0.25)
    print(f"{what} ({seconds - (end - time.monotonic()):.1f} s)", flush=True)


def is_running():
    if WINDOWS:
        return b"jolt.exe" in subprocess.run(["tasklist", "/FI", "IMAGENAME eq jolt.exe"], stdout=subprocess.PIPE).stdout
    return subprocess.run(["pgrep", "-f", f"^{PROGRAM}"], stdout=subprocess.DEVNULL).returncode == 0


def stop():
    if WINDOWS:
        subprocess.run(["taskkill", "/F", "/IM", "jolt.exe"], stdout=subprocess.DEVNULL)
    else:
        subprocess.run(["pkill", "-f", f"^{PROGRAM}"])
    wait("Jolt is closed", lambda: not is_running(), 20)


def picture(path, may_be_empty=False):
    if MACOS:
        command = ["screencapture", "-x", path]
    elif WINDOWS:
        code = (
            "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; $s = [Windows.Forms.Screen]::PrimaryScreen.Bounds;"
            "$b = New-Object Drawing.Bitmap $s.Width, $s.Height; $g = [Drawing.Graphics]::FromImage($b);"
            f"$g.CopyFromScreen($s.Location, [Drawing.Point]::Empty, $s.Size); $b.Save('{path}')"
        )
        command = ["powershell", "-NoProfile", "-Command", code]
    else:
        command = ["import", "-window", "root", path]
    subprocess.run(command, check=True)
    # One color makes a file of some hundred bytes. On macOS and Windows there is also the desktop: look at the pictures.
    assert may_be_empty or path.stat().st_size > 20_000, f"nothing to see in {path.name}"


def install(package):
    """With the script that users run, which gets the package from a server here."""
    with tempfile.TemporaryDirectory() as folder:
        shutil.copy(package, folder)
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=folder)
        handler.log_message = lambda *_: None
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            address = f"http://127.0.0.1:{server.server_port}"
            line = f"{PLATFORM} {hashlib.sha256(package.read_bytes()).hexdigest()} {address}/{package.name}\n"
            pathlib.Path(folder, "stable.txt").write_text(line)
            shell = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"] if WINDOWS else ["sh"]
            script = SCRIPTS / ("install.ps1" if WINDOWS else "install.sh")
            subprocess.run([*shell, script], env={**os.environ, "JOLT_UPDATES": address}, check=True)
            server.shutdown()


def try_command(project):
    """The command in a terminal ends while Jolt goes on, also for what reads its output. The next ones are for the same Jolt."""
    command = ROOT / ("bin/jolt.exe" if WINDOWS else "Contents/Resources/bin/jolt" if MACOS else "jolt")

    def run(*arguments):
        terminal = subprocess.DEVNULL if WINDOWS else pty.openpty()[1]
        environment = {**os.environ, "JOLT_TRUST_ALL_PROJECTS": "1"}
        started = time.monotonic()
        done = subprocess.run([command, *arguments], env=environment, stdin=terminal, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              text=True, timeout=120)
        print(f"the command ended with {done.returncode} after {time.monotonic() - started:.1f} s: {done.stdout}", flush=True)
        return done

    assert run(project).returncode == 0
    assert is_running(), "Jolt has ended with the command"
    assert run("--line", "2", project / "main.rs").returncode == 0
    missing = run(project / "missing.rs")
    assert missing.returncode == 1 and "missing.rs" in missing.stdout
    stop()


def version_of(package):
    return re.match(r"jolt-(.+?)-(macos|windows|linux)-", package.name)[1]


def update(serve, package, project, log, out):
    """Starts Jolt where there is an update for it. A picture is taken of the window that shows how the update goes."""
    for old_log in CACHES.glob("updates/*/update.log"):
        old_log.unlink()
    server = subprocess.Popen([serve, version_of(package), package], stdout=subprocess.PIPE, text=True)
    variables = dict(server.stdout.readline().strip().split("=", 1) for _ in range(2))
    environment = {**os.environ, **variables, "JOLT_TRUST_ALL_PROJECTS": "1", "RUST_BACKTRACE": "1"}
    jolt = subprocess.Popen([PROGRAM, project], env=environment, stdout=log, stderr=log)
    try:
        wait("Jolt has quit for the update", lambda: jolt.poll() is not None)
        time.sleep(1)
        picture(out, may_be_empty=True)
        wait("the update is over", lambda: re.search(r" done$", helper_log(), re.MULTILINE) and is_running())
    finally:
        server.terminate()
    print(helper_log(), flush=True)


def main():
    if not os.environ.get("CI"):
        sys.exit("This replaces the Jolt you have. It is only for CI.")
    serve, out, *packages = [pathlib.Path(argument).resolve() for argument in sys.argv[1:]]
    old, new, broken = packages
    out.mkdir(parents=True, exist_ok=True)
    project = pathlib.Path(tempfile.mkdtemp(prefix="a project "))
    (project / "main.rs").write_text('fn main() {\n    println!("Hello");\n}\n')

    install(old)
    assert version() == f"Jolt {version_of(old)}", version()
    try_command(project)
    with open(out / "jolt.log", "w") as log:
        update(serve, new, project, log, out / "updating.png")
        assert version() == f"Jolt {version_of(new)}", version()
        time.sleep(3)
        picture(out / "updated.png")
        assert is_running(), "the new version has ended"
        stop()

        update(serve, broken, project, log, out / "updating-broken.png")
        assert version() == f"Jolt {version_of(new)}", version()
        assert "going back" in helper_log()
        time.sleep(3)
        picture(out / "went-back.png")
        assert is_running(), "the old version has ended"
        stop()
    left = [entry.name for entry in ROOT.parent.iterdir() if "jolt-update" in entry.name]
    assert not left, left

    # Over a version that is there, which is newer.
    install(old)
    assert version() == f"Jolt {version_of(old)}", version()
    if WINDOWS:
        subprocess.run([ROOT / "uninstall.exe", "/S"], check=True)
        # A copy of it goes on after it has ended.
        wait("Jolt is uninstalled", lambda: not ROOT.exists(), 30)
        path = subprocess.run(["reg", "query", r"HKCU\Environment", "/v", "Path"], stdout=subprocess.PIPE, text=True).stdout
        assert str(ROOT).lower() not in path.lower(), f"the PATH still has it: {path}"
        found = subprocess.run(["reg", "query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.jolteditor.Jolt"])
        assert found.returncode != 0, "it is still in the list of apps"
    print("ok")


main()
