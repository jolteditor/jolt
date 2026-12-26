"""Uses Jolt's window buttons with the mouse, and takes pictures of them, a system window's and the installer's pages.

try_windows.py JOLT INSTALLER OUT
"""
import ctypes, os, pathlib, subprocess, sys, time
from ctypes import wintypes
from PIL import ImageGrab

user = ctypes.windll.user32
ctypes.windll.shcore.SetProcessDpiAwareness(2)
user.WindowFromPoint.restype = wintypes.HWND
user.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user.GetForegroundWindow.restype = wintypes.HWND
for name in ("GetWindowRect", "IsZoomed", "IsIconic", "ShowWindow", "SetForegroundWindow", "GetWindowTextW", "IsWindowVisible", "GetWindowThreadProcessId"):
    getattr(user, name).argtypes = None
jolt, installer, out = sys.argv[1], sys.argv[2], pathlib.Path(sys.argv[3])
out.mkdir(parents=True, exist_ok=True)
HIT = {0: "nowhere", 1: "client", 2: "caption", 8: "minimize", 9: "maximize", 20: "close", 12: "top edge", 10: "left edge", 11: "right edge", 14: "top right", 13: "top left"}


def windows(pid=None, text=None):
    found = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def each(window, _):
        owner, title = wintypes.DWORD(), ctypes.create_unicode_buffer(200)
        user.GetWindowThreadProcessId(wintypes.HWND(window), ctypes.byref(owner))
        user.GetWindowTextW(wintypes.HWND(window), title, 200)
        if user.IsWindowVisible(wintypes.HWND(window)) and (pid is None or owner.value == pid) and (text is None or text in title.value):
            found.append((window, title.value))
        return True

    user.EnumWindows(each, 0)
    return found


def rect(window):
    area = wintypes.RECT()
    user.GetWindowRect(wintypes.HWND(window), ctypes.byref(area))
    return area.left, area.top, area.right, area.bottom


def move(x, y):
    user.SetCursorPos(int(x), int(y))
    user.mouse_event(1, 0, 0, 0, 0)  # so that programs get a move
    time.sleep(0.05)


def button(down, right=False):
    user.mouse_event({(True, False): 2, (False, False): 4, (True, True): 8, (False, True): 16}[down, right], 0, 0, 0, 0)
    time.sleep(0.05)


def click(x, y, times=1, right=False):
    move(x, y)
    time.sleep(0.2)
    for _ in range(times):
        button(True, right)
        button(False, right)
    time.sleep(1)


def picture(name, area=None):
    ImageGrab.grab(area).save(out / f"{name}.png")


def hit(window, x, y):
    code = user.SendMessageW(window, 0x84, 0, (int(y) << 16) | (int(x) & 0xFFFF))
    return HIT.get(code, code)


def state(window):
    kind = "minimized" if user.IsIconic(wintypes.HWND(window)) else "maximized" if user.IsZoomed(wintypes.HWND(window)) else "normal"
    left, top, right, bottom = rect(window)
    return f"{kind} {right - left}x{bottom - top} at {left},{top}"


def header(window, name):
    left, top, right, _ = rect(window)
    picture(name, (max(left, 0), max(top, 0), right, max(top, 0) + 120))


def try_jolt():
    project = pathlib.Path(os.environ["TEMP"]) / "project"
    project.mkdir(exist_ok=True)
    (project / "main.rs").write_text("fn main() {}\n")
    log = open(out / "jolt.log", "w")
    process = subprocess.Popen([jolt, str(project)], env={**os.environ, "JOLT_TRUST_ALL_PROJECTS": "1", "RUST_LOG": "info"}, stdout=log, stderr=log)
    for _ in range(60):
        time.sleep(1)
        if any("project" in title for _, title in windows(process.pid)):
            break
    time.sleep(6)
    print("windows", windows(process.pid))
    window = next(w for w, title in windows(process.pid) if "project" in title)
    print("start", state(window))
    picture("start")
    left, top, right, _ = rect(window)
    scale = user.GetDpiForWindow(wintypes.HWND(window)) / 96
    at = lambda n: right - 8 - (23 + 46 * n) * scale  # the middle of the nth button from the right, by the frame's border of 8
    y = top + 20 * scale
    print("scale", scale)
    print("hits", {x: hit(window, x, y) for x in [left + 20, left + 60, left + 90, left + 700, at(4), at(3), at(2), at(1), at(0)]})
    print("edges", hit(window, left + 600, top + 1), hit(window, left + 2, top + 300), hit(window, right - 2, top + 300), hit(window, right - 9, top + 9))
    for n, name in enumerate(["close", "maximize", "minimize"]):
        move(at(n), y)
        time.sleep(1.5)
        header(window, f"hover-{name}")
    move(at(1), y); button(True); time.sleep(0.5); header(window, "pressed-maximize")
    move(at(1) - 400, y + 300); time.sleep(0.5); button(False); time.sleep(0.7); print("released elsewhere", state(window))
    click(at(1), y); print("maximize", state(window)); picture("maximized")
    screen = user.GetSystemMetrics(0)
    move(screen - 69 * scale, 20 * scale); time.sleep(1.5); picture("hover-restore", (0, 0, screen, 120))
    print("maximized hits", {name: hit(window, screen - x * scale, 1) for name, x in [("close", 5), ("maximize", 69), ("minimize", 115)]})
    click(screen - 69 * scale, 20 * scale); print("restore", state(window))
    click(left + 700 * scale, y, 2); print("double click", state(window))
    click(700 * scale, 20 * scale, 2); print("double click", state(window))
    move(left + 700 * scale, y); button(True)
    for step in range(1, 9):
        move(left + 700 * scale - 5 * step, y + 6 * step)
    button(False); time.sleep(0.7); print("drag", state(window))
    left, top, right, _ = rect(window); y = top + 20 * scale
    click(left + 700 * scale, y, right=True); picture("system-menu"); user.keybd_event(27, 0, 0, 0); user.keybd_event(27, 0, 2, 0); time.sleep(0.5)
    click(left + 8 + 20 * scale, y); picture("icon-menu"); user.keybd_event(27, 0, 0, 0); user.keybd_event(27, 0, 2, 0); time.sleep(0.5)
    click(left + 90 * scale, y); picture("project-widget"); user.keybd_event(27, 0, 0, 0); user.keybd_event(27, 0, 2, 0); time.sleep(0.5)
    click(at(2), y); print("minimize", state(window)); user.ShowWindow(wintypes.HWND(window), 9); time.sleep(1); print("back", state(window))
    for key, up in [(17, 0), (18, 0), (83, 0), (83, 2), (18, 2), (17, 2)]:
        user.keybd_event(key, 0, up, 0)
    time.sleep(4)
    dialogs = [w for w, _ in windows(process.pid) if w != window]
    print("dialogs", windows(process.pid))
    picture("settings")
    if dialogs:
        a, b, c, d = rect(dialogs[0])
        print("settings", state(dialogs[0]), hit(dialogs[0], c - 8 - 23, b + 20), hit(dialogs[0], a + 300, b + 20))
        move(c - 31 * scale, b + 20 * scale); time.sleep(1); picture("settings-close")
        click(c - 31 * scale, b + 20 * scale); print("closed", windows(process.pid))
    user.SetForegroundWindow(wintypes.HWND(window)); time.sleep(0.5)
    left, top, right, _ = rect(window)
    click(right - 31 * scale, top + 20 * scale); time.sleep(2)
    print("close", "still running" if process.poll() is None else f"ended with {process.returncode}")
    process.kill()


def try_system():
    code = "import tkinter as t; w = t.Tk(); w.title('system'); w.geometry('900x300+100+100'); w.mainloop()"
    process = subprocess.Popen([sys.executable, "-c", code])
    time.sleep(3)
    window = next(w for w, title in windows(text="system") if title == "system")
    left, top, right, _ = rect(window)
    header(window, "system")
    for n, name in enumerate(["close", "maximize", "minimize"]):
        move(right - 8 - 23 - 46 * n, top + 16); time.sleep(1.5); header(window, f"system-hover-{name}")
    process.kill()


def try_installer():
    process = subprocess.Popen([installer])
    time.sleep(6)
    own = lambda: [w for w, title in windows(text="Setup") if "Jolt" in title]
    window = own()[0]
    user.SetForegroundWindow(wintypes.HWND(window)); time.sleep(1)
    picture("installer-1", rect(window))
    user.keybd_event(13, 0, 0, 0); user.keybd_event(13, 0, 2, 0); time.sleep(0.9)
    if own():
        picture("installer-2", rect(own()[0]))
    time.sleep(15)
    if own():
        picture("installer-3", rect(own()[0]))
    process.kill()


for test in (try_installer, try_system, try_jolt):
    try:
        test()
    except Exception as error:
        print(test.__name__, "failed:", repr(error))
        picture(f"{test.__name__}-failed")
