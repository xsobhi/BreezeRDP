# BreezeRDP

A small RDP host and desktop viewer for working over a limited connection. One Rust binary can share the primary monitor of a signed-in user, open a resizable viewer, or check local screen capture.

**Experimental.** By default the host mirrors the current desktop. Linux also has an optional virtual desktop launcher. Anyone at the host can see the same screen. The host has no separate login session, lock-screen access, background service or unattended startup. Use it with a trusted peer over a private network or VPN.

## Try it on two computers

Use a terminal on each machine. On Windows, run `.\breezerdp.exe` in the folder containing the executable. On macOS or Linux, use `./breezerdp` or install it on your PATH.

1. On the host, run `breezerdp check`. It waits for one frame and prints its dimensions without storing any pixels. For a full screen-to-decoder check on the same machine, use `breezerdp check --roundtrip`.
2. Start a view-only session. Replace the example address with the host's private LAN or VPN address.

   ```sh
   breezerdp host --bind 192.168.1.25:3390 --profile slow
   ```

3. Set a unique temporary password when prompted. Use at least 12 characters. Keep your OS password separate. The host prints a viewer command that contains a SHA-256 certificate fingerprint. Send that command over a trusted channel.
4. On the viewer, run the printed command and enter the temporary password when prompted. The viewer opens the remote screen in a window. The host prints estimated round-trip time and outgoing throughput every ten seconds.
5. Close the viewer to disconnect. Press **Ctrl+C on the host** to end sharing and invalidate the temporary certificate. Until then, another connection with the same credentials can take its turn.

For remote keyboard and mouse control, start the host with `--control`. A connected user can then operate applications as the local user. Run it from an ordinary user account. Keep the terminal visible. Stop sharing before opening private documents or entering sensitive information.

```sh
breezerdp host --bind 192.168.1.25:3390 --profile slow --control
```

The default bind address is `127.0.0.1:3390`. The app accepts specific loopback, private, IPv6 ULA and shared-address-space interfaces. It does not configure the system RDP service, firewall or router. Keep port 3390 off the public internet.

## Windows connections

For a Windows PC that already runs Remote Desktop Services, the existing service handles Windows sign-in, session switching and disconnected desktops. The cross-platform viewer can connect to that service with `breezerdp connect`. See [existing servers](#connecting-to-an-existing-rdp-server) below.

On a Windows laptop, `breezerdp mstsc` opens [Microsoft Remote Desktop Connection](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/mstsc). This is an explicit handoff to the installed Windows client. Windows handles credentials, certificate prompts and redirection settings. No BreezeRDP password or certificate pin is passed to the application. This command does not enable any service.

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

The host compares 64×64 tiles against the pixels already submitted to the encoder. It combines neighboring changes and trims unchanged margins to four-pixel columns. It replaces stale captures and paces later updates using socket writes and RDP network measurements. The viewer advertises RemoteFX and drawing orders. See [measurements and design](docs/measurements.md) for what was tested.

## Connecting to an existing RDP server

```sh
breezerdp connect workstation.example.net --port 3389 --user alice --domain EXAMPLE
```

The viewer requires CredSSP and verifies the certificate against the machine's trusted roots by default. For a self-signed server, obtain the full SHA-256 leaf certificate fingerprint independently from the administrator and pass it as `--pin` followed by 64 hex digits. Pin mode trusts that exact certificate in place of CA, hostname and expiry checks. Automatic redirects are disabled.

The viewer and host have been tested together. A local Windows test verified the BreezeRDP viewer's negotiation and certificate pin against the installed Microsoft service before logon. Full interactive sessions with that service and third-party clients still need interoperability testing.

## Getting a build

Get a packaged build from [Releases](https://github.com/xsobhi/BreezeRDP/releases). For a specific commit, open [Desktop builds](https://github.com/xsobhi/BreezeRDP/actions/workflows/desktop.yml), select a successful run and download the artifact for your operating system. Extract the archive before running it. The builds are unsigned. Each contains a portable executable and an optional installer for all users.

| Platform | System-wide installation |
| --- | --- |
| Windows x64 | Run the `.msi` and open a new terminal. It installs in Program Files and adds BreezeRDP to the machine PATH. |
| macOS | Open the `.pkg` for the matching architecture. It installs `/usr/local/bin/breezerdp`. macOS may block unsigned packages. You can also build from source. |
| Ubuntu 24.04 x64 | In the extracted directory, run `sudo apt install ./breezerdp_*_amd64.deb` to install `/usr/bin/breezerdp` and its dependencies. |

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

The executable is in `target/release`. To package a release locally, run `bash packaging/unix.sh` on Ubuntu (requires `dpkg-dev`) or macOS, or `./packaging/windows.ps1` in PowerShell with WiX Toolset 3.14 on Windows x64. Packages are written to `package/`.

## Platform status

| Platform | Capture and input | Verification |
| --- | --- | --- |
| Windows | Windows Graphics Capture or GDI and standard desktop input | Built on Windows 11 x64. Captured a visible 1920×1080 desktop and decoded a 1024×576 version over an authenticated loopback session. Input tests use a test receiver. |
| macOS | ScreenCaptureKit and Accessibility input | Requires Screen Recording permission and Accessibility for control. Pending hardware tests. |
| Linux X11 | XCap and X11 input | Use an existing desktop or launch a virtual one. CI exercises capture, click and key input on virtual X11 displays. |
| Linux Wayland | Experimental view-only capture through the compositor or portal | Use X11 for control. Portal availability depends on the desktop. |

Windows capture requires a connected desktop. If `check` reports a solid-color frame, open a window on the shared desktop, unlock it, and keep the outer Remote Desktop window visible if applicable. Run the check again before relying on remote control.

One primary display and one viewer are supported. Restart the host after changing display topology. Common physical keys use the host keyboard layout. International input, shortcuts reserved by the OS, multi-monitor coordinates and high-DPI scaling need more testing.

No UDP transport, AVC/H.264 graphics pipeline, audio, clipboard, printer or drive redirection is implemented. Full-screen motion can be bandwidth intensive. No Windows feature or latency parity is claimed.

## Project components

[BreezeRDP uses IronRDP](https://github.com/Devolutions/IronRDP) for RDP protocol handling, [XCap](https://github.com/nashaofu/xcap) for screen capture, [Enigo](https://github.com/enigo-rs/enigo) for local input and [minifb](https://github.com/emoon/rust_minifb) for the viewer. Cargo.lock records the dependency versions. The repository contains no Microsoft binaries or extracted implementation code.
