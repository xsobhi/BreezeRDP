#!/usr/bin/env python3
"""End-to-end check of `breezerdp session` with FreeRDP 3 as the client.

Uses a throwaway home, its own X displays and a loopback port. Needs Xvfb,
xfreerdp3, ImageMagick and xdotool. Usage: session.py BREEZERDP [-- desktop]
"""
import os, re, shutil, signal, subprocess, sys, tempfile, time

BIN = os.path.abspath(sys.argv[1])
DESKTOP = sys.argv[3:]
PORT = os.environ.get("TEST_PORT", "15010")
ROOT = tempfile.mkdtemp(prefix="breeze-session-")
VIEW = ":" + os.environ.get("TEST_DISPLAY", "190")
env = {k: v for k, v in os.environ.items() if k in ("PATH", "LANG", "USER")}
env |= {"HOME": ROOT + "/home", "XDG_RUNTIME_DIR": ROOT + "/run"}
os.mkdir(ROOT + "/home")
os.mkdir(ROOT + "/run", 0o700)
running = []


def start(*args, log, **extra):
    out = open(f"{ROOT}/{log}.log", "a")
    p = subprocess.Popen(args, env=env | extra, stdout=out, stderr=out, start_new_session=True)
    running.append(p)
    return p


def stop(p, how=signal.SIGTERM):
    if p.poll() is None:
        os.killpg(p.pid, how)
        p.wait(20)


def log(name):
    with open(f"{ROOT}/{name}.log", errors="replace") as f:
        return f.read()


def until(what, check, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if check():
            return
        time.sleep(0.2)
    if "KEEP" in os.environ:
        for name, picture in (("host", host()), ("client", grab(VIEW))):
            (w, h), rgb = picture
            with open(f"{ROOT}/{name}.ppm", "wb") as f:
                f.write(b"P6 %d %d 255\n" % (w, h) + rgb)
    sys.exit(f"FAILED: {what}\n--- host\n{log('host')[-3000:]}")


def grab(display, auth=None):
    e = env | {"DISPLAY": display} | ({"XAUTHORITY": auth} if auth else {})
    raw = subprocess.run(
        ["import", "-silent", "-window", "root", "-depth", "8", "rgb:-"], env=e, capture_output=True, check=True
    ).stdout
    size = subprocess.run(["xdotool", "getdisplaygeometry"], env=e, capture_output=True, text=True).stdout.split()
    return tuple(map(int, size)), raw


def host():
    return grab(open(ROOT + "/run/breezerdp/display").read(), ROOT + "/run/breezerdp/Xauthority")


def same(size, off=0):
    """The client shows the host's screen, no colour further than `off`."""
    (w, h), a = host()
    (vw, _), b = grab(VIEW)
    if (w, h) != size or len(a) != w * h * 3:
        return False
    rows = ((a[y * w * 3 : (y + 1) * w * 3], b[y * vw * 3 : (y * vw + w) * 3]) for y in range(h))
    return all(x == y or off and max(abs(p - q) for p, q in zip(x, y)) <= off for x, y in rows)


def client(password, *more, size=(1280, 800), log="client"):
    return start(
        "xfreerdp3", f"/v:127.0.0.1:{PORT}", "/u:tester", f"/p:{password}", "/cert:ignore", f"/size:{size[0]}x{size[1]}",
        "/log-level:WARN", "-decorations", "/window-position:0x0", "-grab-keyboard", *more, log=log, DISPLAY=VIEW,
    )


def main():
    made = subprocess.run(
        [BIN, "session", "setup", "--generate", "--no-start", "--user", "tester", "--bind", f"127.0.0.1:{PORT}"],
        env=env, capture_output=True, text=True, check=True,
    ).stdout
    password = re.search(r"only now: (\S+)", made)[1]
    for name in ("sign-in", "key.der"):
        assert os.stat(f"{ROOT}/home/.config/breezerdp/{name}").st_mode & 0o777 == 0o600
    units = "".join(open(f"{ROOT}/home/.config/systemd/user/breezerdp-{n}.service").read() for n in ("desktop", "host"))
    assert password not in units
    start("Xvfb", VIEW, "-screen", "0", "2560x1600x24", "-nolisten", "tcp", "-noreset", log="view")
    desktop = start(BIN, "session", "desktop", "--", *DESKTOP, log="desktop")
    until("the desktop starts", lambda: os.path.exists(ROOT + "/run/breezerdp/display"))
    door = start(BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", log="host")
    until("the host listens", lambda: "Ready on" in log("host"))

    # Without the pipeline photos may go through NSCodec, which loses a little.
    for name, off, more in (
        ("exact pixels, graphics pipeline", 0, ["/gfx"]),
        ("exact pixels, small cache", 0, ["/gfx:small-cache"]),
        ("pixels within 16 of 255, no pipeline", 16, ["-gfx"]),
    ):
        a = client(password, *more)
        until(name, lambda: same((1280, 800), off), 40)
        print("ok ", name)
        stop(a)

    a = client(password, "/gfx", "/dynamic-resolution")
    until("sign in again", lambda: same((1280, 800)), 40)
    window = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "FreeRDP"], env=env | {"DISPLAY": VIEW},
                            capture_output=True, text=True).stdout.split()[0]
    for w, h in ((1500, 876), (900, 650)):
        subprocess.run(["xdotool", "windowsize", window, str(w), str(h)], env=env | {"DISPLAY": VIEW}, check=True)
        until(f"resize to {w}x{h}", lambda: same((w, h)), 40)
    print("ok  follows the window size")

    b = client(password, "/gfx", size=(1024, 768), log="second")
    until("a new sign-in takes over", lambda: a.poll() is not None and same((1024, 768)), 40)
    print("ok  a new sign-in takes over")

    stop(b, signal.SIGKILL)
    stop(door, signal.SIGKILL)
    assert desktop.poll() is None
    door = start(BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", log="host")
    until("the host is back", lambda: log("host").count("Ready on") == 2)
    a = client(password, "/gfx")
    until("the desktop survives a dead host", lambda: same((1280, 800)), 40)
    print("ok  the desktop survives client and host being killed")
    stop(a)

    fingerprints = set(re.findall(r"certificate (\w{64})", log("host")))
    assert len(fingerprints) == 1, "The certificate changed"
    for i in range(6):
        bad = client("not the password", "/gfx", log=f"bad{i}")
        until("a wrong password is refused", lambda: bad.poll() is not None)
    right = client(password, "/gfx", log="locked")
    until("closed after five wrong passwords", lambda: right.poll() is not None)
    assert "too many wrong passwords" in log("host")
    assert password not in log("host") + log("desktop")
    print("ok  five wrong passwords close the sign-in")


try:
    main()
    print("All session checks passed.")
finally:
    for p in reversed(running):
        try:
            stop(p)
        except Exception:
            stop(p, signal.SIGKILL)
    if os.environ.get("KEEP"):
        print("Logs in", ROOT)
    else:
        shutil.rmtree(ROOT, ignore_errors=True)
