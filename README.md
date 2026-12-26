# BreezeRDP

A small RDP host and desktop viewer for working over a limited connection. One Rust binary can share the primary monitor of a signed-in user, open a resizable viewer, or check local screen capture.

By default the host mirrors the current desktop. Linux also has an optional virtual desktop launcher. Anyone at the host can see the same screen. The host has no separate login session, lock-screen access, background service or unattended startup. Use it with a trusted peer over a private network or VPN.

## Try it on two computers

Download the [latest release](https://github.com/xsobhi/BreezeRDP/releases/latest) on both computers. Open BreezeRDP from the Start menu, Applications or the Linux application menu. You can also double-click the extracted Windows executable or run `breezerdp gui`. The connection window renders on the CPU.

1. Choose **Share this desktop** on the host. Enter its private LAN or VPN address. Leave the port at 3390. For a weak connection, choose **Slow**. Leave mouse and keyboard control off for the first test.
2. Enter a new sharing password of at least 12 characters. Choose **Start sharing**. The app checks capture and shows an invitation after it starts listening.
3. Choose **Copy invitation**. Send it through a trusted channel and give the viewer the password separately.
4. On the other computer, choose **Shared BreezeRDP desktop** and paste the invitation into **Computer**. Check the certificate pin with the host. Enter the password, select **Slow** if needed, and choose **Connect**.
5. The host can see the connected address, round-trip time and outgoing traffic. Choose **Stop sharing** to end the session and invalidate the invitation. Closing the launcher stops its host or viewer.

The default address `127.0.0.1` works locally. If you already have SSH access to the host, you can leave that address in both apps. Run `ssh -N -L 127.0.0.1:3390:127.0.0.1:3390 user@host` on the laptop, substituting your SSH account and host. Keep the tunnel open while connected.

**Reconnect after a network interruption** is optional. With it the viewer can reconnect to the same computer up to three times. The viewer keeps the password in memory while a session is open and erases it afterwards. Every new connection verifies the certificate again and stops on certificate or logon errors. A restarted BreezeRDP host needs a new invitation. The equivalent command-line option is `connect --reconnect`.

## Command line

Use a terminal on each machine. On Windows, run `.\breezerdp.exe` in the folder containing the executable. On macOS or Linux, use `./breezerdp` or install it on your PATH.

1. On the host, run `breezerdp check`. It waits for one frame and prints its dimensions without storing any pixels. For a full screen-to-decoder check on the same machine, use `breezerdp check --roundtrip`.
2. Start a view-only session. Replace the example address with the host's private LAN or VPN address.

   ```sh
   breezerdp host --bind 192.168.1.25:3390 --profile slow
   ```

3. Set a unique temporary password when prompted. Use at least 12 characters. Keep your OS password separate. The host prints a viewer command that contains a SHA-256 certificate fingerprint. Send that command over a trusted channel.
4. On the viewer, run the printed command and enter the temporary password when prompted. The viewer opens the remote screen in a window. The host prints estimated round-trip time and outgoing throughput every three seconds.
5. Close the viewer to disconnect. Press **Ctrl+C on the host** to end sharing and invalidate the temporary certificate. Until then, another connection with the same credentials can take its turn.

For remote keyboard and mouse control, start the host with `--control`. A connected user can then operate applications as the local user. Run it from an ordinary user account. Keep the terminal visible. Stop sharing before opening private documents or entering sensitive information.

```sh
breezerdp host --bind 192.168.1.25:3390 --profile slow --control
```

The default bind address is `127.0.0.1:3390`. The app accepts specific loopback, private, IPv6 ULA and shared-address-space interfaces. It does not configure the system RDP service, firewall or router. Keep port 3390 off the public internet.

## Windows connections

For a Windows PC that already runs Remote Desktop Services, the existing service handles Windows sign-in, session switching and disconnected desktops. The cross-platform viewer can connect to that service with `breezerdp connect`. See [existing servers](#connecting-to-an-existing-rdp-server) below.

On a Windows laptop, choose **Windows sign-in**, enter the Windows computer name or IP and the RDP port (normally 3389), then choose **Open Microsoft Remote Desktop**. Use your Windows account in the separate Microsoft prompt. This connection stays open independently of the BreezeRDP launcher. The equivalent `breezerdp mstsc` command opens [Microsoft Remote Desktop Connection](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/mstsc). This is an explicit handoff to the installed Windows client. Windows handles credentials, certificate prompts and redirection settings. No BreezeRDP password or certificate pin is passed to the application. This command does not enable any service.

```powershell
.\breezerdp.exe mstsc workstation.example.net --fullscreen
.\breezerdp.exe mstsc workstation.example.net --multimon
```

## Windows without a dedicated GPU

The server compares pixels and encodes RDP updates on the CPU. The normal Windows build uses Windows Graphics Capture for the desktop. The Windows ZIP also includes `breezerdp-software.exe`, which reads pixels with GDI BitBlt and skips the Direct3D capture pipeline. Run it from the extracted directory.

```powershell
.\breezerdp-software.exe check --roundtrip
.\breezerdp-software.exe host --profile slow --bind 192.168.1.25:3390
```

The MSI installs the standard executable. To build the software capture variant from source, run `cargo build --release --locked --no-default-features`. Both versions need an unlocked graphical desktop. Neither can create a Windows login session. To connect to an existing Windows RDP service, use the viewer instructions below.

## Running a separate desktop on Linux

On Ubuntu 24.04, install the `.deb` and the optional desktop packages. Start the session from an ordinary user terminal on the host. A terminal over SSH works too. Replace the bind address with the host's private address.

```sh
sudo apt install xvfb xauth dbus-daemon xfce4
breezerdp-session --profile slow --bind 192.168.1.25:3390 --control
```

The launcher runs Xfce on a new X11 display with its own session bus. No attached monitor is required. The session uses the files and privileges of the account running the command. Use a separate ordinary account if another desktop is already open for this user. Keep the terminal open. Viewers can reconnect until the session ends. Save your work before pressing **Ctrl+C** or closing the terminal.

The `slow` desktop starts at 1024×768. Other profiles start at 1600×900. To substitute a different desktop command, append `--` followed by the command and its arguments. The launcher uses [xvfb-run](https://manpages.ubuntu.com/manpages/noble/man1/xvfb-run.1.html) and [dbus-run-session](https://manpages.ubuntu.com/manpages/noble/man1/dbus-run-session.1.html).

## Choosing a profile

| Host profile | Longest edge | Maximum capture rate | Pacing ceiling |
| --- | ---: | ---: | ---: |
| `slow` | 1024 px | 12 fps | 1.2 Mbit/s |
| `balanced` (default) | 1600 px | 25 fps | 8 Mbit/s |
| `native` | 4096 px | 45 fps | 50 Mbit/s |

Start with `slow` on a weak connection. Move up to `balanced` for clearer small text. The viewer's own `--profile` changes the resolution it requests from hosts that honor client sizing. The host sets the maximum shared size.

On the slow profile, pacing starts at 448 kbit/s until the first usable estimate. For a known link, set the host's starting target and ceiling with `--max-kbps` (128 to 50000, bounded by the profile). For example, `breezerdp host --profile slow --max-kbps 300` starts a loopback host suitable for a private tunnel. The target covers screen updates. Short bursts and setup traffic can exceed it.

When you resize the viewer, it waits 300 ms for the window to settle and sends an [RDP display control request](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpedisp/bdc90b21-4b14-43bc-9c03-b7fecbfc6a1f) if the server advertises support. BreezeRDP scales the shared image within the profile, preserves the host's aspect ratio and leaves the physical display settings alone. Other servers can change the remote desktop geometry. Use `connect --fixed-size` to scale the image locally only.

The host compares 64×64 tiles against the pixels already submitted to the encoder. It combines neighboring changes and trims unchanged margins to four-pixel columns. It replaces stale captures and paces later updates using socket writes and RDP network measurements. See [measurements and design](docs/measurements.md) for what was tested.

## Connecting to an existing RDP server

This works with a computer that runs its own Remote Desktop service, such as Windows or xrdp. In the window, choose **Computer**, enter the name or IP address, your account there (`user` or `DOMAIN\user`) and the password, then choose **Connect**. The port is 3389 unless the computer uses another one. On the command line:

```sh
breezerdp connect workstation.example.net --user alice --domain EXAMPLE
```

**Trust on first use.** If your system trusts the server's certificate, the connection goes on. Otherwise, which is normal for your own computers, BreezeRDP shows its name, issuer, dates and SHA-256 fingerprint and waits for **Trust this computer** (or `yes` in the terminal). The password is not sent before that. The answer is remembered for this address and port. If the certificate changes later, you get a warning with both fingerprints.

**Sign-in method.** The viewer offers NLA (CredSSP) and TLS, and the server picks. With NLA the server checks the password before it opens a desktop. A server with TLS only receives the password through the verified connection. If a computer used NLA before and stops offering it, BreezeRDP asks again. The old RDP encryption is never used.

**Graphics.** The viewer offers the RDP graphics pipeline: ClearCodec, planar, RemoteFX and progressive pictures, plus a picture cache of up to 100 MB. A server without the pipeline draws the older way. H.264 is offered only on Windows, and only after the decoder that comes with Windows has decoded a test picture correctly. `breezerdp check` prints whether it did.

**Slow lines.** With `--profile slow` the viewer asks for a desktop without wallpaper, animations and window contents while dragging, and says that the line is slow. `balanced` asks for the same plain desktop and lets the server measure the line. `native` leaves everything on. Font smoothing stays on in all three. The server decides what it follows.

**UDP.** Off for now: over UDP the picture can stop for good when much of it moves and the viewer falls seconds behind. This was seen with Windows 11, and the cause is not yet proven. Everything goes over TCP. With `connect --udp`, if the server offers a UDP connection, the viewer opens it beside TCP on the same port number. Drawing moves there and input stays on TCP. UDP must show exactly the certificate accepted on TCP. If UDP is blocked, the session stays on TCP and sign-in does not wait for it. If the UDP connection breaks later, the viewer signs in again on TCP alone at once and keeps the picture, the window and full screen meanwhile. That computer then gets TCP alone for a week: it is listed in `tcp-only.txt` beside `trusted.txt`, with the reason, and removing its line allows UDP again. When UDP falls silent without a word, the viewer asks over TCP for a small part of the picture that has to come over UDP. Without an answer it changes to TCP, usually within 3 seconds, longer on a slow line, and after a silence for an hour only. Under macOS and on servers that do not redraw on request, silence is noticed after 16 seconds.

**Pins.** `--pin` followed by the 64 hex digits of the server's SHA-256 fingerprint accepts exactly that certificate and asks nothing. With `--pin`, the default port is 3390 and the default user is `breeze`, as in an invitation.

**Drawing.** The connection runs beside the window. The Windows viewer draws only the parts of the desktop that changed, sends a key or click as soon as Windows reports it, and keeps showing the desktop while you drag an edge of its window. The remote desktop takes the new size when you let go.

**Clipboard.** On Windows and Linux, text and pictures can be copied in both directions. As in Microsoft's client, copying only announces what there is, and the content is sent when the other computer pastes. If both hold something when you connect, the copy on your own computer wins. One item can have up to 16 MB towards the server. Untick **Share clipboard**, or use `--no-clipboard`, to keep the two apart. Pictures that a Linux program offers only as PNG are not shared when the server is xrdp 0.9. That xrdp also cannot take emoji: they arrive there as `�`, and the viewer says so.

**Files (Windows viewer).** Copy files or folders in Explorer and paste them on the other computer, or the other way round, if that computer shares files through its clipboard. A desktop shared by BreezeRDP does not yet. Files are read while they are pasted and in parts, so large ones need neither memory nor a temporary copy, and the desktop stays usable. For files that arrive, the program you paste into shows the progress; Explorer can cancel there and asks before it replaces anything. For files that leave, the title bar shows the progress. **Stop copying files** in the menu behind the window's icon stops both directions until something new is copied. Names from the other computer cannot contain folders to escape to, characters or device names that Windows reserves, or marks that disguise the ending.

What you copy, text and pictures included, is announced only while the viewer has the focus. What you copied in other programs follows when you return, and only the last of it. The other computer cannot read it before that.

**Full screen (Windows).** Double-click the title bar, use the maximize button, or press F11 or Ctrl+Alt+Break. The desktop then covers the monitor the window is on. With the `native` profile it has that monitor's exact size, the others scale it up. A bar at the top edge shows the computer's name with buttons to pin, minimize, restore and close. It slides away after a few seconds and comes back when the pointer rests at the top edge. Drag it sideways if it is in the way. In full screen the Windows key, Alt+Tab, Alt+Esc and Ctrl+Esc go to the remote computer, and so does F11. Ctrl+Alt+Break always leaves. Ctrl+Alt+End sends Ctrl+Alt+Del.

**Game mode (Windows viewer, desktop shared by BreezeRDP on Windows).** For games and video: the graphics card of the other computer encodes the screen as HEVC, AV1 or H.264, the first of these that both computers can do in hardware, and it comes as a video stream with as little delay as possible, up to the full size and rate of that screen. Press Ctrl+Alt+Home, choose **Game mode** in the menu behind the window's icon, or start with `connect --game`. The desktop comes back when you end it the same way, or if game mode fails. Ctrl+Alt+Insert shows pictures per second, the time each step takes, bitrate and loss. If the line gets slower, the picture first gets smaller and then slower, and it recovers by itself.

Game mode opens a UDP port on the host, the port of the session plus one (3391), or any other if that one is taken. A firewall in between has to allow it. The port is open only from the first use of game mode until the session ends. It answers nobody without a key that the signed-in session hands out, works once and expires after 15 seconds, and it shows the same certificate. Game mode does not work on a screen that stands on its side. The secure desktop of Windows (permission prompts, lock screen) is not visible in it: the desktop's own picture comes back until it is gone.

Mouse, keyboard, gamepads and sound go the same way as the picture. When a program on the other computer hides the pointer, as most games do, the mouse belongs to the game: it stays in the window and counts by how far it moves. When the pointer comes back, for example in a menu, so does your mouse. **Ctrl+Alt+Page Up** always gets the mouse back, and gives it to the game again; use it for games that do not hide the pointer. When the window loses the focus or the line breaks, all keys and buttons over there are let go of.

Up to four gamepads work, with rumble, if Windows knows them as Xbox controllers. The host needs the free [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases) driver for them. BreezeRDP does not install it and says so when it is missing. The sound is what the host's speakers play, so the host needs speakers or another sound device. The host has to allow control (`--control`), and programs that run there as administrator take input only if BreezeRDP does as well. A host without a mouse of its own gets Windows' mouse keys switched on while game mode runs, because otherwise it has no pointer.

Game mode also goes on by itself when a program fills the screen of the other computer, a game or a video, and off a few seconds after. What you choose with Ctrl+Alt+Home goes first: off stays off until that full screen is over, on stays on until you end it. `--no-auto-game` leaves it to you alone.

**The same on an ordinary Windows computer or server.** Windows does the sign-in with its own accounts, and a small helper in the signed-in session sends the picture from the graphics card: no second password and no other port, because the video goes through the Remote Desktop connection itself. Install BreezeRDP there with `msiexec /i <the installer>.msi SESSION=1`, and the helper starts with every sign-in, or run `breezerdp session` in the session. Updates keep it. `msiexec /i <the installer>.msi REMOVE=Session` takes it off again and leaves the program; helpers that run end when their person signs out. The installer never restarts the computer. Each person sees only their own desktop. Keyboard, mouse, clipboard and sound stay with Windows, except for a mouse that a game holds. Without the helper, and for every other Remote Desktop program, nothing changes. Windows draws at most 30 pictures per second in a remote session; [Microsoft describes](https://learn.microsoft.com/troubleshoot/windows-server/remote/frame-rate-limited-to-30-fps) how an administrator raises that to 60. This part is new and has not been tried on many computers.

`breezerdp game test` measures what a computer can do for game mode. It covers the main screen with a moving picture of its own for up to a minute, runs host and viewer against each other, and writes the time each step takes to `breezerdp-game-test.txt`. The file has the names of the graphics cards, encoders, driver versions and numbers, no pictures.

**Several monitors (Windows).** With **Use all monitors in full screen**, or `--all-monitors`, full screen covers every monitor, and the other computer gets a desktop with the same monitors in the same places. The other computer decides how many it takes. If it takes fewer, or if all of them together have more than 16.7 million pixels (two 4K screens fit, three do not), full screen stays on one monitor. The `slow` and `balanced` profiles make all monitors smaller by the same factor. A desktop shared with BreezeRDP has one monitor. Tried so far against xrdp, not yet with real monitors or a Windows server.

**Sound.** The Windows viewer plays what the other computer plays: Opus, AAC, ADPCM and PCM, whichever the server lists first. It starts with 65 ms ready. What stays unused in the queue for half a second is left out, so the delay does not grow. A line with gaps gets as much more as the gaps needed, up to 240 ms, until it has been calm for a while. Sound waits while the viewer draws a picture, so on a slow or busy computer large moving pictures leave gaps in it. Untick **Play sound**, or use `--no-sound`, to leave it off and save the bandwidth. The viewers for Linux and macOS have no sound, and a shared BreezeRDP desktop sends it only in game mode. The microphone is not passed on.

**Saved password (Windows).** Tick **Save password** and the password goes into the Windows Credential Manager once the desktop has opened with it. Windows encrypts it for your account on this computer. There is one entry for each user and address, and the next connection there needs no typing. **Forget** deletes it, and so does removing the saved computer. Without the tick nothing is saved.

**Kept pictures (Windows).** With **Keep pictures here for a faster start**, or `--keep-pictures`, the picture cache stays on your computer after the session. A server that takes it back need not send those parts of the desktop again. The file is encrypted for your Windows account, holds at most 32 MB for each computer, and only the last eight computers are kept, under `%LOCALAPPDATA%\BreezeRDP\pictures`. It is on by default only where the password is saved. Unticking it, **Delete** and **Forget** remove the file.

**Saved computers** keep a name, address, port, user, profile and the choices for clipboard, sound and pictures, never the password. They are in `computers.txt`, and trusted certificates in `trusted.txt`, in the `BreezeRDP` folder under `%APPDATA%` on Windows, `~/Library/Application Support` on macOS and `~/.config` on Linux.

Automatic redirects to another server are disabled.

The viewer and host have been tested together, and the viewer signed in to a private xrdp 0.9.24 and to FreeRDP's shadow server 3.33 (TLS) with drawing and input checked. H.264 was tested only against IronRDP's own server, with a single small picture. On Windows 10 Pro the viewer (run under Wine) signed in with NLA and showed an exact picture over UDP; typing, the mouse, text, pictures and files on the clipboard and sound worked. The UDP connection broke once there, when the first sound played, and the session went on over TCP. The reason is not proven, and this version has not been tried on Windows 10 again. On Windows 11, over TCP, the released program (under Wine) showed an exact picture and passed the same checks. A large window of moving noise with sound ran for 15 minutes, and after a cut line the viewer signed in again by itself. When the viewer has too little processor time the picture falls 3 to 7 seconds behind and catches up afterwards. A sound that starts after silence is heard there about 0.4 seconds after the key, because Windows itself needs about 0.3 seconds until the first piece arrives. H.264, several monitors and longer sessions with Windows are untested.

## Getting a build

Get a packaged build from [Releases](https://github.com/xsobhi/BreezeRDP/releases). For a specific commit, open [Desktop builds](https://github.com/xsobhi/BreezeRDP/actions/workflows/desktop.yml), select a successful run and download the artifact for your operating system. Extract the archive before running it. The installers are unsigned. The Windows ZIP includes a portable build and the MSI.

| Platform | System-wide installation |
| --- | --- |
| Windows x64 | Run the `.msi` and launch BreezeRDP from Start. It installs in Program Files and adds BreezeRDP to the machine PATH. |
| macOS | Open the `.pkg` for the matching architecture. It installs `/Applications/BreezeRDP.app` and `/usr/local/bin/breezerdp`. macOS may block unsigned packages. You can also build from source. |
| Ubuntu 24.04 x64 | In the extracted directory, run `sudo apt install ./breezerdp_*_amd64.deb` to install `/usr/bin/breezerdp` and its dependencies. |

**Updates (Windows).** **Check for updates** beside the version number asks GitHub for the latest release. It never asks by itself. A new version is offered only if it is newer and its description is signed with the project's own key, and nothing is downloaded before you choose **Install**. The installer must match that description exactly. Then BreezeRDP closes and Windows asks for permission. A copy from the ZIP gets a link to the download page instead.

Run the installed command as your normal desktop user. The installers do not start a host or change firewall settings. For portable use on macOS and Linux, restore execute permission with `chmod +x breezerdp`.

## Building

Use current stable Rust with Cargo and a platform C/C++ toolchain. On Windows, use the MSVC C++ build tools and Windows SDK or a matching MinGW toolchain. On macOS, install Xcode Command Line Tools. On Ubuntu 24.04 install these packages first.

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libclang-dev libxcb1-dev libxcb-randr0-dev libxcb-shm0-dev libxcb-xfixes0-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcursor-dev libxinerama-dev libxi-dev
```

From the source directory, run the following.

```sh
cargo test --locked --release
cargo build --locked --release
```

The executable is in `target/release`. To package a release locally, run `bash packaging/unix.sh` on Ubuntu (requires `dpkg-dev`) or macOS, or `./packaging/windows.ps1` in PowerShell with WiX Toolset 3.14 on Windows x64. Packages are written to `package/`. `windows.ps1` signs the program and the installer if `-Certificate` names the thumbprint of a code signing certificate. `packaging/sign-update.sh` writes `update.txt` and `update.sig`, which belong in the release beside the `.msi`. Without them the program finds no update.

## Platform status

| Platform | Capture and input | Verification |
| --- | --- | --- |
| Windows | Windows Graphics Capture or GDI and standard desktop input | Built on Windows 11 x64. Captured a visible 1920×1080 desktop and decoded a 1024×576 version over an authenticated loopback session. Input tests use a test receiver. |
| macOS | ScreenCaptureKit and Accessibility input | Requires Screen Recording permission and Accessibility for control. Pending hardware tests. |
| Linux X11 | XCap and X11 input | Use an existing desktop or launch a virtual one. CI exercises capture, click and key input on virtual X11 displays. |
| Linux Wayland | Experimental view-only capture through the compositor or portal | Use X11 for control. Portal availability depends on the desktop. |

Windows capture requires a connected desktop. If `check` reports a solid-color frame, open a window on the shared desktop, unlock it, and keep the outer Remote Desktop window visible if applicable. Run the check again before relying on remote control.

One primary display and one viewer are supported. Restart the host after changing display topology. Common physical keys use the host keyboard layout. International input, shortcuts reserved by the OS, several monitors and high-DPI scaling need more testing.

Files on the clipboard work in the Windows viewer only. Microphone, printer and drive redirection are not implemented. A shared BreezeRDP desktop offers no clipboard, sound, UDP or H.264. Full-screen motion can be bandwidth intensive. No Windows feature or latency parity is claimed.

## Project components

[BreezeRDP uses IronRDP](https://github.com/Devolutions/IronRDP) for RDP protocol handling, [XCap](https://github.com/nashaofu/xcap) for screen capture, [Enigo](https://github.com/enigo-rs/enigo) for local input [egui](https://github.com/emilk/egui) with a software renderer for the launcher and [minifb](https://github.com/emoon/rust_minifb) for the viewer. Cargo.lock records the dependency versions. The repository contains no Microsoft binaries or extracted implementation code.

## License

BreezeRDP is open source under the [MIT License](LICENSE).
