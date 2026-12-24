# BreezeRDP

A small RDP host and desktop viewer for working over a limited connection. One Rust binary can share the primary monitor of a signed-in user, open a resizable viewer, or check local screen capture.

**Experimental.** The host mirrors the current desktop. Anyone at the host can see the same screen. The host has no separate login session, lock-screen access, background service or unattended startup. Use it with a trusted peer over a private network or VPN.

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

## Choosing a profile

| Host profile | Longest edge | Maximum capture rate | Pacing ceiling |
| --- | ---: | ---: | ---: |
| `slow` | 1024 px | 12 fps | 1.2 Mbit/s |
| `balanced` (default) | 1600 px | 25 fps | 8 Mbit/s |
| `native` | 4096 px | 45 fps | 50 Mbit/s |

Start with `slow` on a weak connection. Move up to `balanced` for clearer small text. A profile sets targets. Short bursts, control messages, hardware and the negotiated codec affect the actual rate. The viewer's own `--profile` changes the resolution it requests from hosts that honor client sizing. A BreezeRDP host selects the shared size.

The host compares 64×64 tiles against the pixels already submitted to the encoder. It combines neighboring changes and trims unchanged margins to four-pixel columns. It replaces stale captures and paces later updates using socket writes and RDP network measurements. The viewer advertises RemoteFX and drawing orders. See [measurements and design](docs/measurements.md) for what was tested.

## Connecting to an existing RDP server

```sh
breezerdp connect workstation.example.net --port 3389 --user alice --domain EXAMPLE
```

The viewer requires CredSSP and verifies the certificate against the machine's trusted roots by default. For a self-signed server, obtain the full SHA-256 leaf certificate fingerprint independently from the administrator and pass it as `--pin` followed by 64 hex digits. Pin mode trusts that exact certificate in place of CA, hostname and expiry checks. Automatic redirects are disabled.

The viewer and host have been tested together. Full interactive sessions with native Windows Remote Desktop and third-party clients still need interoperability testing.

## Getting a build

Open [Desktop builds](https://github.com/xsobhi/BreezeRDP/actions/workflows/desktop.yml), select a successful run and download the artifact for your operating system. Extract the archive before running it. The builds are unsigned. Each contains a portable executable and an optional installer for all users.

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
| Windows | Windows Graphics Capture and standard desktop input | Built on Windows 11 x64. Captured a visible 1920×1080 desktop and decoded a 1024×576 version over an authenticated loopback session. Input tests use a test receiver. |
| macOS | ScreenCaptureKit and Accessibility input | Requires Screen Recording permission and Accessibility for control. Pending hardware tests. |
| Linux X11 | XCap and X11 input | Requires a graphical session. Pending hardware tests. |
| Linux Wayland | Experimental view-only capture through the compositor or portal | Use X11 for control. Portal availability depends on the desktop. |

If `check` reports a solid-color frame, open a window on the shared desktop, unlock it, and keep the outer Remote Desktop window visible if applicable. Run the check again before relying on remote control.

One primary display and one viewer are supported. Restart the host after changing display topology. Common physical keys use the host keyboard layout. International input, shortcuts reserved by the OS, multi-monitor coordinates and high-DPI scaling need more testing.

No UDP transport, AVC/H.264 graphics pipeline, audio, clipboard, printer or drive redirection is implemented. Full-screen motion can be bandwidth intensive. No Windows feature or latency parity is claimed.

## Project components

[BreezeRDP uses IronRDP](https://github.com/Devolutions/IronRDP) for RDP protocol handling, [XCap](https://github.com/nashaofu/xcap) for screen capture, [Enigo](https://github.com/enigo-rs/enigo) for local input and [minifb](https://github.com/emoon/rust_minifb) for the viewer. Cargo.lock records the dependency versions. The repository contains no Microsoft binaries or extracted implementation code.
