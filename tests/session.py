#!/usr/bin/env python3
"""End-to-end check of `breezerdp session` with FreeRDP 3 as the client.

Uses a throwaway home, its own X displays and a loopback port. Needs Xvfb,
xfreerdp3, ImageMagick, xdotool and GTK 3 for Python. Usage: session.py BREEZERDP [-- desktop]
"""
import array, base64, hmac, math, os, pwd, re, shutil, signal, socket, ssl, subprocess, sys, tempfile, threading, time, urllib.parse

# The host lists every display of this user and looks at them. Real ones have
# no place in a test: run it as `unshare -m` with an empty /tmp, for example.
SOCKETS = "/tmp/.X11-unix"
if any(os.stat(f"{SOCKETS}/{n}").st_uid == os.getuid() for n in (os.listdir(SOCKETS) if os.path.isdir(SOCKETS) else [])):
    sys.exit("Displays of yours are open. Run this where they cannot be seen.")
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


def until(what, check, seconds=20, seen=lambda: ""):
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
    sys.exit(f"FAILED: {what} {seen()}\n--- host\n{log('host')[-3000:]}")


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


def client(password, *more, size=(1280, 800), log="client", **extra):
    return start(
        "xfreerdp3", f"/v:127.0.0.1:{PORT}", "/u:tester", f"/p:{password}", "/cert:ignore", f"/size:{size[0]}x{size[1]}",
        "/log-level:WARN", "+clipboard", "-decorations", "/window-position:0x0", "-grab-keyboard", *more, log=log, DISPLAY=VIEW, **extra,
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

    # FreeRDP fails without a file to begin with, so it gets an empty one.
    with open(ROOT + "/tiles", "wb") as f:
        f.write(b"RDP8bmp\0" + (6).to_bytes(4, "little"))
    took = []
    for _ in range(2):
        a = client(password, "/gfx", f"/cache:persist-file:{ROOT}/tiles")
        until("exact pixels, with a kept cache", lambda: same((1280, 800)), 40)
        time.sleep(2)  # a tile is kept when it was quiet for a second
        out = subprocess.run(["ss", "-tinH", f"sport = :{PORT}"], capture_output=True, text=True).stdout
        took.append(sum(map(int, re.findall(r"bytes_acked:(\d+)", out))))
        stop(a)
    assert took[1] < took[0] / 4, f"tiles the client kept are sent again: {took}"
    print(f"ok  tiles kept from the last time stay away, {took[0] // 1000} kB then {took[1] // 1000} kB")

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


def page():
    """The client shows the list of displays: its colours are nowhere else."""
    _, b = grab(VIEW)
    return b[:3] == bytes((20, 27, 38)) and bytes((33, 43, 59)) in b


def tool(*args, display=VIEW, auth=None):
    e = env | {"DISPLAY": display} | ({"XAUTHORITY": auth} if auth else {})
    return subprocess.run(args, env=e, capture_output=True, text=True).stdout


def cookie(display, name):
    path = f"{ROOT}/{name}"
    subprocess.run(["xauth", "-f", path, "add", display, ".", os.urandom(16).hex()], env=env, check=True)
    return path


def displays():
    """Two more displays that the host did not start, and the way to them."""
    made = subprocess.run(
        [BIN, "session", "setup", "--generate", "--no-start", "--user", "tester", "--bind", f"127.0.0.1:{PORT}"],
        env=env, capture_output=True, text=True, check=True,
    ).stdout
    password = re.search(r"only now: (\S+)", made)[1]
    start("Xvfb", VIEW, "-screen", "0", "2560x1600x24", "-nolisten", "tcp", "-noreset", log="view")
    desktop = start(BIN, "session", "desktop", "--", *DESKTOP, log="desktop")
    until("the desktop starts", lambda: os.path.exists(ROOT + "/run/breezerdp/display"))
    ours = open(ROOT + "/run/breezerdp/display").read()

    # 171 is like a desktop under xrdp, with its cookie named relative to the
    # folder it runs in and with the key numbers of older servers.
    others = {":170": (cookie(":170", "auth170"), (1000, 700)), ":171": (cookie(":171", "auth171"), (1024, 768))}
    foreign = {":170": start("Xvfb", ":170", "-screen", "0", "1000x700x24", "-auth", others[":170"][0], "-nolisten", "tcp",
                             "-noreset", log="x170")}
    os.mkdir(ROOT + "/sockets")
    xorg = ["/usr/lib/xorg/Xorg", ":171", "-auth", "auth171", "-config", "xrdp/xorg.conf", "-noreset", "-nolisten", "tcp",
            "-logfile", ROOT + "/xorg.log"]
    foreign[":171"] = subprocess.Popen(xorg, env=env | {"XRDP_SOCKET_PATH": ROOT + "/sockets"}, cwd=ROOT, start_new_session=True,
                                       stdout=open(ROOT + "/x171.log", "w"), stderr=subprocess.STDOUT)
    running.append(foreign[":171"])
    for name, (auth, _) in others.items():
        until(f"{name} opens", lambda: tool("xdotool", "getdisplaygeometry", display=name, auth=auth))
        for i, args in enumerate((["openbox"], ["xev", "-geometry", "600x400+100+100", "-event", "keyboard", "-event", "button"])):
            start(*args, log=f"prog{name[1:]}{i}", DISPLAY=name, XAUTHORITY=auth)
    door = start(BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", log="host")
    until("the host listens", lambda: "Ready on" in log("host"))
    before = {n: tool("xset", "q", display=n, auth=a) + tool("setxkbmap", "-query", display=n, auth=a) for n, (a, _) in others.items()}

    def shows(name):
        auth, size = others[name]
        (w, h), a = grab(name, auth)
        (vw, _), b = grab(VIEW)
        return (w, h) == size and all(a[y * w * 3 : (y + 1) * w * 3] == b[y * vw * 3 : (y * vw + w) * 3] for y in range(h))

    def key(*keys):
        # Without a window manager keys go to the window under the pointer.
        tool("xdotool", "mousemove", "20", "20", "key", "--delay", "60", *keys)

    def typed(name):
        return re.findall(r"keysym \S+, (\w+)\)", log(f"prog{name[1:]}1"))

    # A fresh openbox now and then swallows its first click, without us too. And FreeRDP sends the
    # mouse on a channel of its own, which keys can overtake while it is busy.
    def click(name):
        tool("xdotool", "mousemove", "300", "300", "click", "1")
        time.sleep(1)
        return "ButtonRelease" in log(f"prog{name[1:]}1")

    for i in range(3):
        bad = client("not the password", "/gfx", log=f"bad{i}")
        until("a wrong password is refused", lambda: bad.poll() is not None)
    assert "At display" not in log("host")

    for way, more in (("graphics pipeline", ["/gfx"]), ("no pipeline", ["-gfx"])):
        a = client(password, *more, "/dynamic-resolution")
        until(f"the page opens, {way}", page)
        time.sleep(2)
        first = log("host").count("At display") == 0
        key(*(["Right", "Return"] if first else ["Return"]))
        until(f"a display opens by key, {way}", lambda: shows(":170") if more == ["/gfx"] else log("host").count("At display :170") == 2)
        if first:
            until("a click arrives", lambda: click(":170"), seconds=5)
            tool("xdotool", "key", "--delay", "60", "a", "Left", "Delete", "Super_L")
            until("keys arrive", lambda: typed(":170")[::2] == ["a", "Left", "Delete", "Super_L"])
        # FreeRDP itself takes Ctrl+Alt+D, so D goes down first.
        tool("xdotool", *(w for k in ("d", "ctrl", "alt", "shift") for w in ("keydown", k)))
        tool("xdotool", *(w for k in ("shift", "alt", "ctrl", "d") for w in ("keyup", k)))
        until(f"the page comes back, {way}", page)
        stop(a)
    print("ok  the page opens after signing in, by key, and again with Ctrl+Alt+Shift+D")

    a = client(password, "/gfx", "/dynamic-resolution")
    until("the page opens", page)
    time.sleep(2)
    # :170 was used last and comes first, then ours, then :171.
    window = tool("xdotool", "search", "--onlyvisible", "--name", "FreeRDP").split()[0]
    tool("xdotool", "windowsize", window, "1400", "900")
    time.sleep(3)
    before_keys = typed(":170")
    tool("xdotool", "mousemove", "865", "250", "click", "1")
    until("a display opens by click", lambda: "At display :171" in log("host") and shows(":171"))
    until("a click arrives there too", lambda: click(":171"), seconds=5)
    tool("xdotool", "key", "--delay", "60", "b", "Left", "Delete", "KP_Enter", "Super_L")
    until("keys arrive under older key numbers", lambda: typed(":171")[::2] == ["b", "Left", "Delete", "KP_Enter", "Super_L"], seen=lambda: typed(":171"))
    assert typed(":170") == before_keys, "keys went elsewhere too"
    tool("xdotool", "windowsize", window, "1200", "850")
    time.sleep(3)
    assert shows(":171")

    clip = """import sys, gi
gi.require_version("Gdk", "3.0"); gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk
c = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
if sys.argv[1] == "paste":
    sys.stdout.buffer.write((c.wait_for_text() or "").encode())
else:
    c.set_text(open(sys.argv[2], encoding="utf-8", newline="").read(), -1)
    Gtk.main()
"""

    def copy(text, display, auth=None):
        with open(ROOT + "/copy.txt", "w", encoding="utf-8", newline="") as f:
            f.write(text)
        start(sys.executable, "-c", clip, "copy", ROOT + "/copy.txt", log="copy", DISPLAY=display, XAUTHORITY=auth or "")
        time.sleep(4)

    def pasted(display, auth=None):
        e = env | {"DISPLAY": display, "XAUTHORITY": auth or ""}
        return subprocess.run(["timeout", "20", sys.executable, "-c", clip, "paste"], env=e, capture_output=True).stdout.decode()

    auth = others[":171"][0]
    long = "".join(f"{i} \u0633\u0644\u0627\u0645 line\n" for i in range(60000))
    for text in ("one line", "two\nlines \u0645\u0631\u062d\u0628\u0627 \U0001f600", long, "after the long one"):
        copy(text, VIEW)
        got = pasted(":171", auth)
        assert got == text, f"client to desktop: {len(text)} became {len(got)} {got[:40]!r}"
        copy(text[::-1], ":171", auth)
        got = pasted(VIEW).replace("\r\n", "\n")
        assert got == text[::-1], f"desktop to client: {len(text)} became {len(got)} {got[:40]!r}"
    assert shows(":171") and not pasted(":170", others[":170"][0])
    print("ok  copied text goes both ways, and to no other display")
    for n, (auth, _) in others.items():
        now = tool("xset", "q", display=n, auth=auth) + tool("setxkbmap", "-query", display=n, auth=auth)
        assert re.sub("LED mask.*", "", now) == re.sub("LED mask.*", "", before[n]), f"{n} was changed"
    print("ok  a foreign display keeps its size and settings, keys go there alone")

    left = log("host").count(" left after ")
    stop(a, signal.SIGKILL)
    until("the host sees the break", lambda: log("host").count(" left after ") > left)
    # A busy display that misses the first look, and a line that breaks again meanwhile.
    os.kill(foreign[":171"].pid, signal.SIGSTOP)
    a = client(password, "/gfx")
    until("the display is missed", lambda: "where the client was, does not answer" in log("host"))
    stop(a, signal.SIGKILL)
    until("the host sees the second break", lambda: log("host").count(" left after ") > left + 1)
    a = client(password, "/gfx")
    time.sleep(4)
    os.kill(foreign[":171"].pid, signal.SIGCONT)
    until("back at the same display after a break", lambda: log("host").count("At display :171") == 2 and shows(":171"), seen=lambda: (log("host").count("At display :171"), shows(":171")))
    print("ok  a client that lost its line returns to its display")

    stop(foreign[":171"], signal.SIGKILL)
    until("the page opens when a display dies", page)
    assert a.poll() is None and door.poll() is None
    for name in foreign:
        stop(foreign[name], signal.SIGKILL)
    time.sleep(6)
    assert page()
    print("ok  a display that closes leads back to the page")
    stop(a)

    # Also if it is too busy to answer the first look.
    server = int(subprocess.run(["pgrep", "-P", str(desktop.pid), "Xvfb"], capture_output=True, text=True, check=True).stdout)
    os.kill(server, signal.SIGSTOP)
    a = client(password, "/gfx", size=(1200, 800))
    until("the only desktop is missed", lambda: f"Display {ours} does not answer" in log("host"))
    os.kill(server, signal.SIGCONT)
    until("the only desktop opens at once", lambda: same((1200, 800)), 40)
    assert f"At display {ours}" in log("host")
    print("ok  no page when there is one desktop")


FILES = """import sys, gi
gi.require_version("Gdk", "3.0"); gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk
uris = Gdk.Atom.intern("text/uri-list", False)
if sys.argv[1] == "paste":
    got = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).wait_for_contents(Gdk.Atom.intern(sys.argv[2], False))
    sys.stdout.buffer.write(got.get_data() if got else b"nothing")
else:
    w = Gtk.Invisible()
    Gtk.selection_add_target(w, Gdk.SELECTION_CLIPBOARD, uris, 0)
    w.connect("selection-get", lambda w, data, info, time: data.set(uris, 8, sys.argv[2].encode()))
    Gtk.selection_owner_set(w, Gdk.SELECTION_CLIPBOARD, 0)
    Gtk.main()
"""


def files():
    """Copied files and folders, both ways."""
    made = subprocess.run([BIN, "session", "setup", "--generate", "--no-start", "--user", "tester", "--bind", f"127.0.0.1:{PORT}"],
                          env=env, capture_output=True, text=True, check=True).stdout
    password = re.search(r"only now: (\S+)", made)[1]
    left = f"{ROOT}/home/.cache/breezerdp/pasted/999999999-0"
    os.makedirs(left)
    start("Xvfb", VIEW, "-screen", "0", "2560x1600x24", "-nolisten", "tcp", "-noreset", log="view")
    start(BIN, "session", "desktop", "--", *DESKTOP, log="desktop")
    until("the desktop starts", lambda: os.path.exists(ROOT + "/run/breezerdp/display"))
    door = start(BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", log="host")
    until("the host listens", lambda: "Ready on" in log("host"))
    assert not os.path.exists(left), "left over from an old host"
    here = {"DISPLAY": VIEW}
    there = {"DISPLAY": open(ROOT + "/run/breezerdp/display").read(), "XAUTHORITY": ROOT + "/run/breezerdp/Xauthority"}
    a = client(password, "/gfx")
    until("sign in", lambda: same((1280, 800)), 40)

    def copy(where, *paths):
        listed = "".join("file://" + urllib.parse.quote(p) + "\r\n" for p in paths)
        start(sys.executable, "-c", FILES, "copy", listed, log="copy", **where)
        time.sleep(4)

    def paste(where, kind="text/uri-list"):
        got = subprocess.run(["timeout", "100", sys.executable, "-c", FILES, "paste", kind], env=env | where, capture_output=True)
        return [urllib.parse.unquote(u[7:]) for u in got.stdout.decode().splitlines() if u.startswith("file://")]

    def content(top):
        """Names below `top` with what is in the files."""
        if os.path.isfile(top):
            return open(top, "rb").read()
        assert os.path.isdir(top), top
        return {n: content(f"{top}/{n}") for n in os.listdir(top)}

    folder = ROOT + "/mine/My photos \u0635\u0648\u0631"
    os.makedirs(folder + "/.hidden/deep")
    for name, size in (("a b.bin", 3_000_001), (".hidden/deep/c", 5), ("empty.txt", 0)):
        with open(f"{folder}/{name}", "wb") as f:
            f.write(os.urandom(size))
    single = ROOT + "/mine/100%.txt"
    with open(single, "w") as f:
        f.write("one")
    wanted = [content(folder), content(single)]
    os.symlink("/etc/hostname", folder + "/link")
    os.mkfifo(folder + "/pipe")

    copy(there, folder, single)
    got = paste(here)
    assert [content(p) for p in got] == wanted, f"desktop to client: {got}"
    print("ok  a folder and a file go to the client, links and pipes stay")
    os.remove(folder + "/link")
    os.remove(folder + "/pipe")

    pasted = ROOT + "/home/.cache/breezerdp/pasted"
    copy(here, folder, single)
    time.sleep(2)
    assert not os.listdir(pasted), "fetched before anyone pasted"
    got = paste(there)
    assert all(p.startswith(pasted + "/") for p in got) and [content(p) for p in got] == wanted, f"client to desktop: {got}"
    assert os.stat(os.path.dirname(got[0])).st_mode & 0o777 == 0o700
    assert paste(there, "x-special/gnome-copied-files") == got, "not fetched twice"
    print("ok  and from the client, when somebody pastes")

    big = ROOT + "/mine/big"
    with open(big, "wb") as f:
        f.write(os.urandom(int(os.environ.get("TEST_BIG", "40000000"))))
    copy(here, big)
    began, got = time.time(), []

    def again():
        nonlocal got
        got = got or paste(there)
        return got

    until("a large one", again, 100)
    assert content(got[0]) == content(big)
    print(f"ok  a large one is there {time.time() - began:.0f} s after the first try")

    many = ROOT + "/mine/many"
    os.mkdir(many)
    for i in range(1000):
        open(f"{many}/{i}", "w").close()
    noticed = lambda: bytes((88, 160, 255)) * 200 in host()[1]
    until("the window about the large one closes", lambda: not noticed(), 40)
    copy(there, many)
    assert noticed() and not paste(here)
    until("the window about too many files closes", lambda: not noticed())
    print("ok  too many files are not offered, and a window says so")

    stop(a)
    time.sleep(3)
    assert os.path.exists(got[0]), "gone too early"
    until("the folder is emptied", lambda: not os.listdir(pasted), 90)
    assert "photos" not in log("host") and "100%" not in log("host")
    print("ok  the folder is emptied when the client has gone")
    stop(door)


def sound():
    """What plays on a sound server of our own reaches the client's, and silence costs nothing."""
    bus = {"DBUS_SESSION_BUS_ADDRESS": f"unix:path={ROOT}/run/bus"}
    start("dbus-daemon", "--session", "--nofork", "--address=" + bus["DBUS_SESSION_BUS_ADDRESS"], log="bus")
    for program in ("pipewire", "wireplumber", "pipewire-pulse"):
        time.sleep(1)
        start(program, log=program, **bus)

    def pactl(*args):
        return subprocess.run(["pactl", *args], env=env, capture_output=True, text=True)

    until("the sound server runs", lambda: pactl("info").returncode == 0)
    for sink in ("viewer", "desk"):
        pactl("load-module", "module-null-sink", f"sink_name={sink}")
    pactl("set-default-sink", "desk")

    def heard(seconds=2):
        """Loudness and pitch of the left channel at the client."""
        rec = subprocess.Popen(["parec", "--raw", "--format=s16le", "--rate=48000", "--channels=2", "--device=viewer.monitor"],
                               env=env, stdout=subprocess.PIPE)
        left = array.array("h", rec.stdout.read(48000 * 4 * seconds))[::2]
        rec.kill()
        ups = sum(a < 0 <= b for a, b in zip(left, left[1:]))
        return max(map(abs, left)), ups / seconds

    def sent():
        out = subprocess.run(["ss", "-tinH", f"sport = :{PORT}"], capture_output=True, text=True).stdout
        return sum(map(int, re.findall(r"bytes_acked:(\d+)", out)))

    made = subprocess.run([BIN, "session", "setup", "--generate", "--no-start", "--user", "tester", "--bind", f"127.0.0.1:{PORT}"],
                          env=env, capture_output=True, text=True, check=True).stdout
    password = re.search(r"only now: (\S+)", made)[1]
    start("Xvfb", VIEW, "-screen", "0", "2560x1600x24", "-nolisten", "tcp", "-noreset", log="view")
    start(BIN, "session", "desktop", "--", *DESKTOP, log="desktop")
    until("the desktop starts", lambda: os.path.exists(ROOT + "/run/breezerdp/display"))
    tone = array.array("h", (int(9000 * math.sin(i // 2 * 440 * math.tau / 48000)) for i in range(48000 * 2 * 8))).tobytes()
    # FreeRDP as packaged plays Opus but not ADPCM.
    door = start(BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", log="host")
    until("the host listens", lambda: "Ready on" in log("host"))
    a = client(password, "/gfx", "/sound:sys:pulse", log="sound", PULSE_SINK="viewer")
    until("the picture is there", lambda: same((1280, 800)), 40)
    time.sleep(4)
    before = sent()
    time.sleep(5)
    quiet = (sent() - before) * 8 / 5000
    play = subprocess.Popen(["pacat", "--raw", "--format=s16le", "--rate=48000", "--channels=2", "--device=desk"], env=env, stdin=subprocess.PIPE)
    threading.Thread(target=lambda: (play.stdin.write(tone), play.stdin.close()), daemon=True).start()
    time.sleep(2)
    before = sent()
    loud, pitch = heard(4)
    rate = (sent() - before) * 8 / 4000
    assert 7000 < loud < 11000 and abs(pitch - 440) < 3, f"loudness {loud}, pitch {pitch}"
    play.wait(20)
    time.sleep(2)
    assert heard(1)[0] < 50, "it ends"
    print(f"ok  a tone arrives, {rate:.0f} kbit/s; {quiet:.1f} kbit/s in silence")
    assert rate < 130 and quiet < 5
    stop(a)
    time.sleep(1)
    recorders = subprocess.run(["pgrep", "-u", str(os.getuid()), "-P", str(door.pid)], capture_output=True, text=True).stdout
    assert not recorders, "nothing records without a client"
    stop(door)


def account():
    """Signing in with the password of the Linux user."""
    with open("/usr/sbin/unix_chkpwd", "rb") as f:
        if f.read(2) != b"#!":
            sys.exit("This would try passwords of yours. Bind tests/checker over /usr/sbin/unix_chkpwd, in a mount namespace of its own.")
    me = pwd.getpwuid(os.getuid()).pw_name

    def setup(*how):
        return subprocess.run([BIN, "session", "setup", *how, "--no-start", "--bind", f"127.0.0.1:{PORT}"],
                              env=env, capture_output=True, text=True, check=True).stdout

    setup("--generate")
    kept = f"{ROOT}/home/.config/breezerdp/sign-in"
    assert os.path.exists(kept)
    told = setup("--system-password")
    unit = open(f"{ROOT}/home/.config/systemd/user/breezerdp-host.service").read()
    assert not os.path.exists(kept) and me in told and "--system-password" in unit and "NoNewPrivileges=no" in unit
    start("Xvfb", VIEW, "-screen", "0", "2560x1600x24", "-nolisten", "tcp", "-noreset", log="view")
    start(BIN, "session", "desktop", "--", *DESKTOP, log="desktop")
    until("the desktop starts", lambda: os.path.exists(ROOT + "/run/breezerdp/display"))
    door = start(BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", "--system-password", log="host")
    until("the host listens", lambda: "Ready on" in log("host"))
    asked = lambda: log("host").count("failed: wrong name")
    signed = lambda: log("host").count("Signed in")

    def relay(own):
        """A port whose connections reach the host from another address."""
        door = socket.create_server(("127.0.0.1", 0))

        def copy(a, b):
            try:
                while data := a.recv(65536):
                    b.sendall(data)
            except OSError:
                pass
            for s in (a, b):
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

        def work():
            while True:
                a = door.accept()[0]
                b = socket.create_connection(("127.0.0.1", int(PORT)), source_address=(own, 0))
                for pair in ((a, b), (b, a)):
                    threading.Thread(target=copy, args=pair, daemon=True).start()

        threading.Thread(target=work, daemon=True).start()
        return door.getsockname()[1]

    def sign(name, password, *more, size=(1280, 800), sec="tls", port=PORT):
        given = [f"/u:{name}"] * bool(name) + [f"/p:{password}"]
        return start("xfreerdp3", f"/v:127.0.0.1:{port}", *given, "/cert:ignore", f"/size:{size[0]}x{size[1]}", f"/sec:{sec}", "/gfx",
                     "/log-level:WARN", "+clipboard", "-decorations", "/window-position:0x0", "-grab-keyboard", *more, log="sign", DISPLAY=VIEW)

    def refused(what, name, password, checks, **more):
        before = asked(), signed()
        c = sign(name, password, **more)
        until(what, lambda: c.poll() is not None)
        now, want = (asked(), signed()), (before[0] + checks, before[1])
        assert now == want, f"{what}: checks and sign-ins {now}, not {want}\n{log('host')[-1500:]}\n--- client\n{log('sign')[-2500:]}"

    refused("a wrong password", me, "wrong one", 1)
    refused("no password", me, "", 0)
    refused("no name and no password", "", "", 0)
    refused("another name", "root", "right one", 1)
    refused("only NLA", me, "right one", 0, sec="nla")
    refused("only the old encryption", me, "right one", 0, sec="rdp")
    print("ok  wrong and missing passwords, other names and other kinds of security are refused")

    a = sign(me, "right one")
    until("the right password", lambda: same((1280, 800)), 40)
    refused("a wrong password beside a session", me, "wrong two", 1)
    # Through TLS and the first messages, then silent.
    silent = socket.create_connection(("127.0.0.1", int(PORT)))
    silent.sendall(bytes.fromhex("030000130ee000000000000100080001000000"))
    assert silent.recv(100)[11] == 2, "TLS is agreed on"
    trust = ssl.create_default_context()
    trust.check_hostname, trust.verify_mode = False, ssl.CERT_NONE
    silent = trust.wrap_socket(silent)
    dumb = socket.create_connection(("127.0.0.1", int(PORT)))
    began = time.time()
    time.sleep(3)
    assert a.poll() is None and same((1280, 800)) and signed() == 1
    print("ok  they do not disturb a session")
    for s in (silent, dumb):
        s.settimeout(40)
        try:
            assert s.recv(1) == b""
        except OSError as e:
            assert not isinstance(e, TimeoutError), "a silent connection stays"
    assert 25 < time.time() - began < 40 and a.poll() is None and same((1280, 800))
    print("ok  who says nothing has to leave")

    b = sign(me, "right one", size=(1024, 768))
    until("the right password takes over", lambda: a.poll() is not None and same((1024, 768)), 40)
    stop(b, signal.SIGKILL)
    a = sign(me, "right one")
    until("signing in again", lambda: same((1280, 800)), 40)
    print("ok  the right password takes over, and gets in again after a lost line")
    for i in range(5):
        refused(f"wrong password {i + 1}", me, f"wrong one {i}", 1)
    refused("the right one after five wrong ones", me, "right one", 0)
    assert a.poll() is None and same((1280, 800))
    print("ok  five wrong passwords close the sign-in, not the session")
    b = sign(me, "right one", size=(1024, 768), port=relay("127.0.0.2"))
    until("the right password from another address", lambda: a.poll() is not None and same((1024, 768)), 40)
    print("ok  but not for another address")
    crowd = [socket.create_connection(("127.0.0.1", int(PORT)), source_address=(f"127.0.1.{i}", 0)) for i in range(1, 60)]
    time.sleep(2)
    for s in crowd:
        s.setblocking(False)

    def there(s):
        try:
            return s.recv(1) != b""
        except BlockingIOError:
            return True
        except OSError:
            return False

    left = sum(map(there, crowd))
    assert 0 < left <= 32, f"{left} strangers stay"
    a = sign(me, "right one", port=relay("127.0.0.2"))
    until("signing in through a crowd", lambda: b.poll() is not None and same((1280, 800)), 40)
    print("ok  a crowd at the door keeps nobody out who was here before")

    # Two steps. The present session is one that signed in without a code.
    setup = subprocess.Popen([BIN, "session", "code", "--trust", "127.0.0.2"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    for line in setup.stdout:
        if re.fullmatch("[A-Z2-7]{32}\n", line):
            break
    key = base64.b32decode(line.strip())

    def code(after=0):
        """A code of a later time than `after`, and that time."""
        until("the next code", lambda: time.time() // 30 > after, 40)
        step = int(time.time() // 30)
        mac = hmac.new(key, step.to_bytes(8, "big"), "sha1").digest()
        number = int.from_bytes(mac[mac[19] & 15:][:4], "big") & 0x7FFFFFFF
        return f"{number % 10**6:06}", step

    now, step = code()
    told = setup.communicate(f"12\n{now}\n")[0]
    assert setup.returncode == 0 and "a code is needed" in told, told
    assert os.stat(f"{ROOT}/home/.config/breezerdp/code").st_mode & 0o77 == 0
    b = sign(me, "right one", size=(1024, 768), port=relay("127.0.0.2"))
    until("a trusted address needs no code", lambda: a.poll() is not None and same((1024, 768)), 40)
    looked = lambda: log("host").count("At display")
    before = looked()
    wrong = lambda: log("host").count(": wrong code")

    def enter(digits):
        tool("xdotool", "mousemove", "20", "20", "click", "1", "sleep", "0.5", "key", "--delay", "60", *digits)

    c = sign(me, "right one", port=relay("127.0.0.5"))
    until("the page asks", lambda: "Code needed" in log("host"), 40)
    time.sleep(6)
    assert b.poll() is None and looked() == before, "a password alone changes nothing"
    enter(now)
    until("a used code is refused", lambda: wrong() == 1)
    now, step = code(step)
    assert b.poll() is None and looked() == before
    time.sleep(1)
    enter(now)
    until("the right code", lambda: b.poll() is not None and same((1280, 800)), 40)
    assert looked() == before + 1
    a = c
    bad = sign(me, "wrong one", port=relay("127.0.0.5"))
    until("a wrong password after a code", lambda: bad.poll() is not None)
    c = sign(me, "right one", size=(1024, 768), port=relay("127.0.0.5"))
    until("the same address is not asked again", lambda: a.poll() is not None and same((1024, 768)), 40)
    assert log("host").count("Code needed") == 1
    a = c
    subprocess.run([BIN, "session", "code", "--remember", "0"], env=env, check=True, stdout=subprocess.DEVNULL)
    c = sign(me, "right one", port=relay("127.0.0.5"))
    until("but is when that is off", lambda: log("host").count("Code needed") == 2, 40)
    stop(c)
    c = sign(me, "right one", port=relay("127.0.0.6"))
    until("the page asks again", lambda: log("host").count("Code needed") == 3, 40)
    time.sleep(4)
    for i in range(5):
        enter("000000")
        until(f"wrong code {i + 1}", lambda: wrong() == i + 2)
        time.sleep(1)
    until("five wrong codes end it", lambda: c.poll() is not None, 40)
    assert a.poll() is None and same((1024, 768)) and now not in log("host")
    subprocess.run([BIN, "session", "code", "--off"], env=env, check=True, stdout=subprocess.DEVNULL)
    print("ok  a code follows the password, once, and before it nothing changes")
    assert "right one" not in log("host") and "wrong one" not in log("host")
    stop(a)
    assert not os.path.exists(ROOT + "/run/breezerdp/link.sock"), "the door for devices is open without being asked for"
    stop(door)


def link():
    """Devices that come through our tunnel, each with its key in front."""
    me = pwd.getpwuid(os.getuid()).pw_name
    subprocess.run([BIN, "session", "setup", "--system-password", "--link", "--no-start", "--bind", f"127.0.0.1:{PORT}"], env=env, check=True, stdout=subprocess.DEVNULL)
    assert "--link" in open(f"{ROOT}/home/.config/systemd/user/breezerdp-host.service").read()
    start("Xvfb", VIEW, "-screen", "0", "2560x1600x24", "-nolisten", "tcp", "-noreset", log="view")
    start(BIN, "session", "desktop", "--", *DESKTOP, log="desktop")
    until("the desktop starts", lambda: os.path.exists(ROOT + "/run/breezerdp/display"))
    here = [BIN, "session", "host", "--bind", f"127.0.0.1:{PORT}", "--system-password", "--udp", "--link"]
    door = start(*here, log="host")
    until("the host listens", lambda: "Ready on" in log("host"))
    path = ROOT + "/run/breezerdp/link.sock"
    until("the door for devices", lambda: os.path.exists(path))
    time.sleep(0.5)
    assert os.stat(path).st_mode & 0o777 == 0o600 and os.stat(os.path.dirname(path)).st_mode & 0o777 == 0o700
    away = lambda: log("host").count("Turned away")

    # Neither somebody else, nor the system itself.
    for user, want in (("nobody", "PermissionError"), ("root", "closed")):
        code = f"import socket\ns=socket.socket(socket.AF_UNIX)\ntry:\n s.connect({path!r}); s.sendall(b'BRZLINK\\1'+b'k'*32); print('closed' if not s.recv(1) else 'open')\nexcept OSError as e: print('closed' if isinstance(e, ConnectionError) else type(e).__name__)"
        told = subprocess.run(["sudo", "-n", "-u", user, sys.executable, "-c", code], capture_output=True, text=True, timeout=20)
        assert told.stdout.strip() == want, (user, told)
    assert away() == 1 and "Another user" in log("host")
    print("ok  only this user can open the door for devices")

    for i, hello in enumerate((b"", b"BRZLINK\1" + b"k" * 31, b"BRZLINK\2" + b"k" * 32, bytes.fromhex("030000130ee000000000000100080001000000") + b"." * 40)):
        s = socket.socket(socket.AF_UNIX)
        s.connect(path)
        s.sendall(hello)
        s.settimeout(3)
        began = time.time()
        try:
            assert s.recv(1) == b"", "an answer"
        except ConnectionError:
            pass
        assert time.time() - began < 2.5, "it stays"
        until("it is turned away", lambda: away() == i + 2)
    s = socket.create_connection(("127.0.0.1", int(PORT)))
    s.sendall(b"BRZLINK\1" + b"k" * 32 + bytes.fromhex("030000130ee000000000000100080001000000"))
    s.settimeout(3)
    try:
        assert s.recv(100) == b"", "the other port knows the header"
    except (TimeoutError, ConnectionError):
        pass
    s.close()
    assert "device" not in log("host").replace("for devices", "") and "Signed in" not in log("host")
    print("ok  who does not say who comes has to leave, and the other port knows nothing of it")

    def tunnel(key):
        """A port that leads to that door, as the tunnel would."""
        front = socket.create_server(("127.0.0.1", 0))

        def copy(a, b):
            try:
                while data := a.recv(65536):
                    b.sendall(data)
            except OSError:
                pass
            for s in (a, b):
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

        def work():
            while True:
                a = front.accept()[0]
                b = socket.socket(socket.AF_UNIX)
                b.connect(path)
                b.sendall(b"BRZLINK\1" + key)
                for pair in ((a, b), (b, a)):
                    threading.Thread(target=copy, args=pair, daemon=True).start()

        threading.Thread(target=work, daemon=True).start()
        return front.getsockname()[1]

    def sign(password, port, size=(1280, 800)):
        return start("xfreerdp3", f"/v:127.0.0.1:{port}", f"/u:{me}", f"/p:{password}", "/cert:ignore", f"/size:{size[0]}x{size[1]}", "/sec:tls", "/gfx",
                     "/log-level:WARN", "-decorations", "/window-position:0x0", "-grab-keyboard", log="sign", DISPLAY=VIEW)

    one, two = tunnel(b"\xaa" * 32), tunnel(b"\xbb" * 32)
    failed = lambda who: log("host").count(f"Sign-in from {who} failed")
    for i in range(5):
        bad = sign(f"wrong one {i}", one)
        until("a wrong password", lambda: bad.poll() is not None)
    assert failed("device aaaaaaaa") == 5, log("host")[-1500:]
    bad = sign("right one", one)
    until("the right one after five wrong ones", lambda: bad.poll() is not None)
    assert "device aaaaaaaa refused, too many" in log("host") and "Signed in" not in log("host")
    a = sign("right one", two)
    until("another device gets in", lambda: same((1280, 800)), 40)
    b = sign("right one", PORT, (1024, 768))
    until("and an address", lambda: a.poll() is not None and same((1024, 768)), 40)
    print("ok  wrong passwords of a device lock only that device")

    with open(f"{ROOT}/home/.config/breezerdp/code", "w") as f:
        f.write("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP\n127.0.0.0/8")
    os.chmod(f"{ROOT}/home/.config/breezerdp/code", 0o600)
    a = sign("right one", PORT)
    until("a trusted address needs no code", lambda: b.poll() is not None and same((1280, 800)), 40)
    b = sign("right one", two)
    until("a device does", lambda: "Code needed" in log("host"), 40)
    time.sleep(3)
    # Its page covers the other window.
    assert a.poll() is None and log("host").count("At display") == 3
    stop(b)
    stop(a)
    print("ok  a trusted address does not spare a device the code")
    second = start(*[w.replace(PORT, str(int(PORT) + 1)) for w in here], log="second")
    assert second.wait(20) and "Another host has" in log("second")
    stop(door, signal.SIGKILL)
    door = start(*here, log="again")
    until("a host that died leaves no closed door", lambda: "Ready on" in log("again") and door.poll() is None)
    print("ok  one host has the door, also after another one died")
    stop(door)


try:
    {"displays": displays, "sound": sound, "files": files, "account": account, "link": link}.get(os.environ.get("ONLY"), main)()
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
