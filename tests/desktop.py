"""Exercise two separately running desktop apps in isolated Xvfb sessions."""
import contextlib
import os
import pathlib
import secrets
import subprocess
import sys
import time

import pexpect
from PIL import ImageGrab

BIN_DIR = pathlib.Path(os.environ["TEST_ROOT"], "usr/bin")
BINARY = str(BIN_DIR / "breezerdp")


def fixture():
    # Paint the host's whole display. Each kind of input changes its color.
    import tkinter as tk

    window = tk.Tk()
    window.overrideredirect(True)
    window.geometry("1024x768+0+0")
    window.configure(bg="#194db5")
    label = tk.Label(window, text="BreezeRDP input fixture", fg="#ffffff", bg="#121212")
    label.pack()
    # After the viewer resizes, (230,160) lies near (222,273) on the host.
    # A stretched viewport or stale scale factor misses this small target.
    def click(event):
        hit = abs(event.x_root - 222) < 10 and abs(event.y_root - 273) < 10
        window.configure(bg="#bd362d" if hit else "#502567")

    window.bind("<ButtonPress-1>", click)
    window.bind("<KeyPress-a>", lambda e: window.configure(bg="#23ae58"))
    window.after(100, window.focus_force)
    window.mainloop()


def xdo(*args):
    return subprocess.check_output(["xdotool", *args], text=True, timeout=4).strip()


def wait_for_window(name):
    for _ in range(100):
        try:
            return xdo("search", "--onlyvisible", "--name", name).splitlines()[0]
        except (subprocess.CalledProcessError, IndexError):
            time.sleep(0.1)
    raise RuntimeError(f"No window matching {name}")


def expect_color(child, point, expected):
    end = time.monotonic() + 10
    last = None
    while time.monotonic() < end:
        if not child.isalive():
            raise RuntimeError("The viewer exited unexpectedly")
        image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
        last = image.getpixel(point)[:3]
        if max(abs(x - y) for x, y in zip(expected, last)) < 30:
            return
        time.sleep(0.12)
    raise RuntimeError(f"Expected {expected} at {point} but saw {last}")


def exercise(host, viewer, title):
    window = wait_for_window(title)
    xdo("windowmove", window, "0", "0")
    xdo("windowfocus", window)
    point = (230, 160)
    expect_color(viewer, point, (25, 77, 181))
    xdo("windowsize", window, "800", "450")
    host.expect("sharing 600 x 450")
    expect_color(viewer, point, (25, 77, 181))
    expect_color(viewer, (50, 180), (0, 0, 0))
    xdo("mousemove", "--window", window, "230", "160")
    xdo("mousedown", "1")
    time.sleep(0.18)
    xdo("mouseup", "1")
    expect_color(viewer, point, (189, 54, 45))
    xdo("keydown", "a")
    time.sleep(0.18)
    xdo("keyup", "a")
    expect_color(viewer, point, (35, 174, 88))
    print("Verified viewer pixels, native click, keyboard and updated pixels", flush=True)


def run():
    # The wrapper owns both displays. Never run on an existing desktop.
    host_env = dict(os.environ, DISPLAY=os.environ["HOST_DISPLAY"], XAUTHORITY=os.environ["HOST_AUTH"])
    if host_env["DISPLAY"] == os.environ["DISPLAY"] or not os.environ.get("CI"):
        raise RuntimeError("Use tests/desktop.sh on an isolated CI runner")
    password = secrets.token_hex(18)
    with contextlib.ExitStack() as stack:
        def spawn(command, args, env):
            child = pexpect.spawn(command, args, env=env, encoding="utf-8", timeout=30, echo=False)
            stack.callback(child.close, force=True)
            return child

        app = subprocess.Popen([sys.executable, __file__, "fixture"], env=host_env)
        stack.callback(app.wait, timeout=5)
        stack.callback(app.terminate)
        time.sleep(1)
        subprocess.run([BINARY, "check", "--roundtrip"], env=host_env, check=True, timeout=40)
        args = ["--bind", "127.0.0.1:0", "--profile", "slow", "--control"]

        def verify(host):
            host.expect("Set a temporary sharing password")
            host.sendline(password)
            host.expect(r"--port ([0-9]+) --pin ([a-f0-9]{64})")
            port, pin = host.match.groups()
            viewer = spawn(BINARY, ["connect", "127.0.0.1", "--pin", pin, "--port", port], os.environ.copy())
            viewer.expect("RDP password")
            viewer.sendline(password)
            host.expect("Authenticated viewer connected")
            exercise(host, viewer, "^BreezeRDP$")
            viewer.close(force=True)
            host.expect("Disconnected")

            # A new authenticated viewer should still see the work left behind.
            again = spawn(BINARY, ["connect", "127.0.0.1", "--pin", pin, "--port", port], os.environ.copy())
            again.expect("RDP password")
            again.sendline(password)
            host.expect("sharing 1024 x 768")
            window = wait_for_window("^BreezeRDP$")
            xdo("windowmove", window, "0", "0")
            expect_color(again, (230, 160), (35, 174, 88))
            print("Verified resized input and desktop continuity after reconnect", flush=True)
            again.close(force=True)
            host.expect("Disconnected")
            host.sendcontrol("c")

        host = spawn(BINARY, ["host", *args], host_env)
        verify(host)
        host.expect("Sharing stopped")

        # Start a separate display from a terminal with no desktop variables.
        print("Checking a new headless session", flush=True)
        env = os.environ.copy()
        for key in ["DISPLAY", "XAUTHORITY", "HOST_DISPLAY", "HOST_AUTH"]:
            env.pop(key, None)
        session = spawn(str(BIN_DIR / "breezerdp-session"), [
            *args, "--", sys.executable, __file__, "fixture"
        ], env)
        verify(session)
        session.expect(pexpect.EOF, timeout=10)


if __name__ == "__main__":
    if sys.argv[1:] == ["fixture"]:
        fixture()
    else:
        run()
