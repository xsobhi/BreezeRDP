"""Exercise two separately running desktop apps in isolated Xvfb sessions."""
import contextlib
import os
import pathlib
import secrets
import select
import socket
import threading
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


def relay(listener, port, drop):
    # Break the first transport without touching the actual host or desktop.
    for attempt in range(2):
        downstream, _ = listener.accept()
        with downstream, socket.create_connection(("127.0.0.1", int(port))) as upstream:
            while attempt or not drop.is_set():
                ready, _, _ = select.select([downstream, upstream], [], [], 0.05)
                for src in ready:
                    try:
                        data = src.recv(65536)
                        if not data:
                            return
                        (downstream if src is upstream else upstream).sendall(data)
                    except OSError:
                        return


def launch_gui(spawn):
    gui = spawn(BINARY, [], dict(os.environ, WINIT_X11_SCALE_FACTOR="1"))
    win = wait_for_window("^BreezeRDP - Remote Desktop$")
    xdo("windowmove", win, "0", "0")
    xdo("windowfocus", win)
    expect_color(gui, (90, 517), (28, 85, 211))
    return gui, win


def click(win, x, y):
    xdo("mousemove", "--window", win, str(x), str(y))
    time.sleep(0.1)
    xdo("click", "1")
    time.sleep(0.1)


def stop_button(gui, win):
    # Scan inside the launcher, away from text and rounded corners.
    for _ in range(90):
        if not gui.isalive():
            raise RuntimeError("The launcher exited")
        image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
        for y in range(170, 590, 4):
            if image.getpixel((95, y))[:3] == (179, 42, 52):
                click(win, 95, y + 15)
                return
        time.sleep(0.1)
    raise RuntimeError("No disconnect or stop button in the launcher")


def enter(value):
    subprocess.run(["xdotool", "type", "--delay", "15", "--file", "-"],
                   input=value, text=True, timeout=8, check=True)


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

        def verify(host, gui_test=False):
            host.expect("Set a temporary sharing password")
            host.sendline(password)
            host.expect(r"--port ([0-9]+) --pin ([a-f0-9]{64})")
            port, pin = host.match.groups()
            listener = stack.enter_context(socket.socket())
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            drop = threading.Event()
            worker = threading.Thread(target=relay, args=(listener, port, drop), daemon=True)
            worker.start()
            viewer = spawn(BINARY, ["connect", "127.0.0.1", "--pin", pin, "--port",
                                    str(listener.getsockname()[1]), "--reconnect"], os.environ.copy())
            viewer.expect("RDP password")
            viewer.sendline(password)
            host.expect("Authenticated viewer connected")
            viewer.expect("Desktop ready")
            exercise(host, viewer, "^BreezeRDP$")
            drop.set()
            viewer.expect("Reconnecting 1/3")
            host.expect("Disconnected")
            host.expect("sharing 1024 x 768")
            viewer.expect("Desktop ready")
            expect_color(viewer, (230, 160), (35, 174, 88))
            print("Verified automatic recovery after a network interruption", flush=True)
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
            if gui_test:
                gui, win = launch_gui(spawn)
                click(win, 120, 236)
                enter(f"breezerdp connect 127.0.0.1 --port {port} --pin {pin}")
                # The invitation switched the form to a shared desktop.
                click(win, 400, 301)
                enter(password)
                expect_color(gui, (90, 560), (28, 85, 211))
                click(win, 140, 560)
                host.expect("Authenticated viewer connected")
                child = wait_for_window("^BreezeRDP$")
                xdo("windowmove", child, "0", "0")
                expect_color(gui, (230, 160), (35, 174, 88))
                xdo("windowraise", win)
                xdo("windowfocus", win)
                stop_button(gui, win)
                host.expect("Disconnected")
                expect_color(gui, (90, 560), (28, 85, 211))
                gui.close(force=True)
                print("Verified graphical login, private password pipe and disconnect", flush=True)
            host.sendcontrol("c")

        host = spawn(BINARY, ["host", *args], host_env)
        verify(host, gui_test=True)
        host.expect("Sharing stopped")

        # Exercise view-only hosting from the menu on the second display.
        gui, win = launch_gui(spawn)
        click(win, 440, 104)
        expect_color(gui, (90, 490), (28, 85, 211))
        click(win, 395, 260)
        enter(password)
        click(win, 90, 490)
        gui.expect(r"VIEW ONLY +127\.0\.0\.1:3390")
        gui.expect(r"--port 3390 --pin [a-f0-9]{64}")
        stop_button(gui, win)
        expect_color(gui, (90, 490), (28, 85, 211))
        with socket.socket() as test:
            test.settimeout(1)
            assert test.connect_ex(("127.0.0.1", 3390)) != 0
        gui.close(force=True)
        print("Verified graphical sharing, stop and listener cleanup", flush=True)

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
