# BreezeRDP

A small RDP host and desktop viewer for working over a limited connection. One Rust binary can share the primary monitor of a signed-in user, open a resizable viewer, or check local screen capture.

By default the host mirrors the current desktop. Linux also has an optional virtual desktop launcher. Anyone at the host can see the same screen. Apart from [a Linux desktop that stays](#a-linux-desktop-that-stays), the host has no separate login session, lock-screen access, background service or unattended startup. Use it with a trusted peer over a private network or VPN.

## Try it on two computers

Download the [latest release](https://github.com/xsobhi/BreezeRDP/releases/latest) on both computers. Open BreezeRDP from the Start menu, Applications or the Linux application menu. You can also double-click the extracted Windows executable or run `breezerdp gui`. The connection window renders on the CPU.

1. Choose **More**, then **Share this computer** on the host. Enter its private LAN or VPN address. Leave the port at 3390. For a weak connection, choose **Slow**. Leave mouse and keyboard control off for the first test.
2. Enter a new sharing password of at least 12 characters. Choose **Start sharing**. The app checks capture and shows an invitation after it starts listening.
3. Choose **Copy invitation**. Send it through a trusted channel and give the viewer the password separately.
4. On the other computer, paste the invitation into **Computer**. **Show options**, **Advanced** shows the certificate pin: compare it with the host. For a weak connection choose **Slow line** under **Experience**. Choose **Connect** and enter the password.
5. The host can see the connected address, round-trip time and outgoing traffic. Choose **Stop sharing** to end the session and invalidate the invitation. Closing the launcher stops its host or viewer.

The default address `127.0.0.1` works locally. If you already have SSH access to the host, you can leave that address in both apps. Run `ssh -N -L 127.0.0.1:3390:127.0.0.1:3390 user@host` on the laptop, substituting your SSH account and host. Keep the tunnel open while connected.

**Reconnect if the connection is dropped** (under **Experience**) is optional. With it the viewer can reconnect to the same computer up to three times. The viewer keeps the password in memory while a session is open and erases it afterwards. Every new connection verifies the certificate again and stops on certificate or logon errors. A restarted BreezeRDP host needs a new invitation. The equivalent command-line option is `connect --reconnect`.

## Reach a computer from any network (Link)

Link connects your own devices to a computer behind a home router. No port is opened there. Both sides meet at a small server that you run yourself. Traffic is encrypted between the two ends, and a session goes on when the network changes.

1. On a server with a domain name, run `breezerdp-meet` behind nginx: `meet/nginx.conf` and `meet/breezerdp-meet.service` are ready but for the name. The unit's first lines say how to add a computer. That prints one line for it.
2. On the computer you want to reach, run `breezerdp link on` and paste that line. On Windows with the installed program, Windows asks for an administrator once and Link then also runs with nobody signed in. Remote Desktop has to be on.
3. Run `breezerdp link show` there. Open the link it prints on your other device, or paste it into **Computer**. It pairs one device and is good for ten minutes.
4. The computer is now in the list on that device. Your user name and password for it are still needed.

`breezerdp link devices` lists the paired devices, `breezerdp link remove NAME` ends the access of one at once, and `breezerdp link off` ends it for all. Link leads to the remote desktop port chosen with `link on` and nowhere else.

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

## Sharing a Mac

On a Mac, sign-in uses the name and password of the Mac user who runs BreezeRDP. Choose **Share this computer**: the address on your network, port 3390 and mouse and keyboard control are filled in. **Start sharing** asks macOS for Screen Recording and Accessibility the first time. Allow BreezeRDP under **System Settings**, **Privacy & Security**, and start sharing again. macOS 27 calls Accessibility **Device Control and Data Access** there. After an update without an Apple certificate, remove BreezeRDP from both lists with **−** first, because the old entry stays switched on without effect. On the other computer enter the shown address, your Mac user name and your Mac password. Remote Desktop Connection of Windows can connect as well.

```sh
/Applications/BreezeRDP.app/Contents/MacOS/breezerdp host --bind 192.168.1.25:3390 --control --system-password
```

- The password goes to the Mac inside TLS, macOS checks it, and nothing of it is stored, unless you choose the next point. The certificate stays the same: compare its fingerprint when a client first asks (Windows shows the SHA-1 thumbprint under **View certificate**, **Details**), because whoever you accept there gets this password.
- **Let Remote Desktop ask for the password first** offers NLA, so Windows' own client and its apps ask for the name and the password before they connect. NLA needs a hash of the password on this side. BreezeRDP makes it at the first sign-in, for which you fill in name and password in the client, and keeps it in the keychain of the Mac until you share without this option. Whoever can read it there could sign in with it and could find out a short password. macOS still checks every password. After a refusal the next try from that address goes without NLA for five minutes, so a changed password is learned by signing in with it. On the command line it is `--nla`. Without it, clients that insist on NLA cannot sign in.
- After five wrong passwords in a row, sign-in closes for that address for a minute, then for longer each time. Addresses from which nobody has signed in yet share one check at a time, so many of them guess no faster than one.
- Everybody signs in separately, so nobody has to wait for a connection that says nothing. Whoever signs in takes the place of the one before.
- Only your own network gets that far. To come in from outside through a port of the router, list your addresses in `~/Library/Application Support/BreezeRDP/allowed.txt`, one address or range such as `203.0.113.0/24` on each line. `!` in front refuses one. Everybody else is hung up on before sign-in begins. The router itself does not count as your network, because some routers put their own address in place of the visitor's. If the log then says that the router was hung up on, do not list it: that would let everybody in. Never forward the port without such a list.
- **Offer UDP too, for lines that lose packets** lets clients that ask for it, such as Microsoft's, take the picture over UDP on the same port number. If UDP does not get through, everything stays on TCP. With **Open a port at the router** that port is opened for UDP as well. On the command line it is `--udp`. If the picture stops for good, leave it out.
- **Open a port at the router, for outside** asks the router over UPnP to lead a port of its own, 53390 unless you change it, to this Mac. The window then shows the address for outside. While you share, BreezeRDP looks every minute whether the router still has that port and asks for it again. The port closes when you stop, and is forgotten by the router within the hour after a crash. Without UPnP add the port in the router yourself. On the command line it is `--open-port 53390`.
- From outside the password needs 8 characters or more, unless you put a file named `short-password-outside.txt` next to `allowed.txt`, which is not a good idea for long. It is the only thing in the way of whoever comes from an address in `allowed.txt`, so take a long one. A second step with a code exists only for [Linux](#a-linux-desktop-that-stays).
- If a relay or router makes everybody look like one address, their wrong passwords count together and can close sign-in for you as well. Do not put such a relay in front of it.
- **Scale** gives a Mac without a monitor a screen of its own while you share, where everything is larger by 25 to 100 percent and stays sharp. On the command line it is `--scale 150`. It uses a part of macOS that Apple does not document, so another version may not have it. With a monitor choose the size in **System Settings**, **Displays**.
- The other device draws the pointer in its present shape. Apps on phones show it only when they work as a mouse, not when they pass on touches.
- **Ctrl** works as **⌘**, and so does the Windows key, so Ctrl+C copies. The Mac's own Control is the right Ctrl, or Ctrl together with the Windows key, for example to stop a program in Terminal. Ctrl with ←, →, Backspace or Delete goes by words, Ctrl+Y is redo, Ctrl+Tab the next tab and Alt+Tab the next program. Text from phones arrives as typed, in any language, whatever layout the Mac has.
- Untick **Sign in as … with this Mac's password**, or leave out `--system-password`, for a temporary password and an invitation as on other systems.
- Somebody has to be signed in to the Mac. If its screen sleeps or is locked, signing in wakes and unlocks it, with the password you sent. The display stays on while somebody is connected, and the Mac locks by itself again as usual afterwards. Sharing ends with the window and does not start by itself.
- Video is made and shown by the media engine of the Mac (VideoToolbox). A BreezeRDP viewer on a Mac gets it as HEVC, which needs about 40 percent less data for the same picture than H.264 (measured on an M4). Everybody else gets H.264: how Microsoft's apps want HEVC is not published.
- Builds without an Apple certificate count as a new program after each update, so macOS asks for the permissions again.

## Windows connections

For a Windows PC that already runs Remote Desktop Services, the existing service handles Windows sign-in, session switching and disconnected desktops. The cross-platform viewer can connect to that service with `breezerdp connect`. See [existing servers](#connecting-to-an-existing-rdp-server) below.

To use Windows' own client instead, enter the computer, choose **Show options**, **Advanced**, **Open in Remote Desktop Connection**. Full screen and all monitors are taken from **Display**. Use your Windows account in the separate Microsoft prompt. This connection stays open independently of the BreezeRDP launcher. The equivalent `breezerdp mstsc` command opens [Microsoft Remote Desktop Connection](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/mstsc). This is an explicit handoff to the installed Windows client. Windows handles credentials, certificate prompts and redirection settings. No BreezeRDP password or certificate pin is passed to the application. This command does not enable any service.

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

## A Linux desktop that stays

`breezerdp session` gives one ordinary user a desktop on a server, like Remote Desktop Services on Windows. The desktop starts with the computer and keeps running when you disconnect. Signing in again, from the same or another computer, picks up where you were and closes the older connection. Any RDP client that supports Network Level Authentication can sign in.

```sh
sudo apt install xvfb dbus-daemon x11-xserver-utils x11-xkb-utils lxqt   # or xfce4
breezerdp session setup --bind 192.168.1.25:3390
loginctl enable-linger   # start with the computer, without anyone signed in
```

`setup` asks for a sign-in password, or makes one up with `--generate`, and keeps it with the certificate in `~/.config/breezerdp`, readable only by you. It prints the certificate fingerprint, which stays the same from then on. Run `setup` again to change the password or the address. The desktop and its programs keep running.

`setup --system-password` uses the password your Linux user already has and stores none. NLA cannot do that, so the client sends the password inside TLS and `unix_chkpwd` of PAM checks it before anything is shown. Compare the certificate fingerprint when a client first asks: whoever you accept there gets this password. Clients that insist on NLA cannot sign in this way, and most show a general connection error for a wrong password.

`breezerdp session code` adds a second step to that: it shows a key for an app like Google Authenticator, and from then on a page asks for the app's six digits after the password. Until they are right there is no desktop, no list of displays, no clipboard and no sound, and whoever is signed in stays. A code counts once, and five wrong ones close sign-in for that address like wrong passwords do. `--trust 10.0.0.0/8` asks nobody at those addresses, `--off` ends it. After a right code the same address is not asked again for 12 hours; `--remember 0` asks every time, another number sets the hours. The password is always needed, and restarting the host forgets all addresses. The clock of the computer has to be right.

- The desktop is `~/.xsession` if you have one, otherwise LXQt or Xfce. To choose another, append `--` and the command.
- The desktop never counts as idle, so no screensaver starts on it and it does not lock itself. It is behind the sign-in, and no monitor shows it.
- The screen takes the size of the client's window, up to 5120×2880. Programs started after that use its scale.
- The keyboard layout follows the client. `--keyboard us,ara` sets fixed layouts, switched with Alt+Shift.
- If other X displays of your user are open, a page after signing in lets you choose one. Ctrl+Alt+Shift+D returns to it. Displays that BreezeRDP did not start keep their size and settings.
- Copied text, files and folders travel both ways, up to 1000 files at a time. Those from the client are fetched when you paste, into a private folder that is emptied a minute after the client has gone. What takes longer than four seconds needs a second paste, and a small window tells how far it is. Sound needs `pulseaudio-utils` and plays with clients that know Opus or IMA ADPCM. `--no-sound` keeps it off.
- After five wrong passwords in a row, sign-in closes for a minute, then for longer each time. With `--system-password` it closes only for the address they came from.
- `--link`, together with `--system-password`, lets devices in that come through a tunnel of ours: over a socket in the user's runtime folder that nobody else can open, with the device's key in front. Wrong passwords count for each device, and a device is always asked for the code if there is one. Off unless you ask for it.
- `--udp` offers UDP on the same port to clients that support it, and needs that port open for UDP too. On a line that loses packets typing gets faster, but the first picture does not.
- Two user services do the work: `breezerdp-desktop` holds the desktop, `breezerdp-host` lets you in. `systemctl --user restart breezerdp-host` leaves the desktop alone. `systemctl --user disable --now breezerdp-host breezerdp-desktop` ends both. Save your work first.

Clients that open the RDP graphics pipeline get only what changed: fills, moved areas, tiles they already have and exact text. Tiles a client kept from an earlier session are not sent again. Photos arrive as a rough picture first and become exact when the line is free. Below 1 Mbit/s with a delay of 40 ms or more they stay a last step short of that, which can hardly be seen and saves most of their bytes; text is always exact. A video goes to clients with H.264 as H.264, if this computer has the OpenH264 library (`libopenh264-7` on Ubuntu 24.04, or [Cisco's](https://github.com/cisco/openh264/releases)); it is not part of BreezeRDP. Without it a video is sent as pictures. Other clients get compressed bitmaps.

## Running a temporary desktop on Linux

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

On a Mac, `balanced` starts the same way. Once the line has carried 3 Mbit/s for a few seconds, the viewer gets the size it asked for, up to the full size of the screen, at up to 60 fps. If the line falls below 1 Mbit/s, it goes back.

Start with `slow` on a weak connection. Move up to `balanced` for clearer small text. The viewer's own `--profile` changes the resolution it requests from hosts that honor client sizing. The host sets the maximum shared size.

On the slow profile, pacing starts at 448 kbit/s until the first usable estimate. For a known link, set the host's starting target and ceiling with `--max-kbps` (128 to 50000, bounded by the profile). For example, `breezerdp host --profile slow --max-kbps 300` starts a loopback host suitable for a private tunnel. The target covers screen updates. Short bursts and setup traffic can exceed it.

When you resize the viewer, it waits 300 ms for the window to settle and sends an [RDP display control request](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpedisp/bdc90b21-4b14-43bc-9c03-b7fecbfc6a1f) if the server advertises support. BreezeRDP scales the shared image within the profile, preserves the host's aspect ratio and leaves the physical display settings alone. Other servers can change the remote desktop geometry. Use `connect --fixed-size` to scale the image locally only.

The host compares 64×64 tiles against the pixels already submitted to the encoder. It combines neighboring changes and trims unchanged margins to four-pixel columns. It replaces stale captures and paces later updates using socket writes and RDP network measurements. See [measurements and design](docs/measurements.md) for what was tested.

## Connecting to an existing RDP server

This works with a computer that runs its own Remote Desktop service, such as Windows or xrdp. In the window, enter the name or IP address and choose **Connect**. BreezeRDP asks for your account there (`user` or `DOMAIN\user`) and the password. The port is 3389; write another one behind the name, as in `pc.example.com:3390`. On the command line:

```sh
breezerdp connect workstation.example.net --user alice --domain EXAMPLE
```

**Trust on first use.** If your system trusts the server's certificate, the connection goes on. Otherwise, which is normal for your own computers, BreezeRDP shows its name, issuer, dates and SHA-256 fingerprint and waits for **Trust this computer** (or `yes` in the terminal). The password is not sent before that. The answer is remembered for this address and port. If the certificate changes later, you get a warning with both fingerprints.

**Sign-in method.** The viewer offers NLA (CredSSP) and TLS, and the server picks. With NLA the server checks the password before it opens a desktop. A server with TLS only receives the password through the verified connection. If a computer used NLA before and stops offering it, BreezeRDP asks again. The old RDP encryption is never used.

**Graphics.** The viewer offers the RDP graphics pipeline: ClearCodec, planar, RemoteFX and progressive pictures, plus a picture cache of up to 100 MB. A server without the pipeline draws the older way. H.264 is offered only on Windows, and only after the decoder that comes with Windows has decoded a test picture correctly. `breezerdp check` prints whether it did.

**Slow lines.** With `--profile slow` the viewer asks for a desktop without wallpaper, animations and window contents while dragging, and says that the line is slow. `balanced` asks for the same plain desktop and lets the server measure the line. `native` leaves everything on. Font smoothing stays on in all three. The server decides what it follows.

**UDP.** Off unless chosen: over UDP the picture can stop for good when much of it moves and the viewer falls seconds behind. This was seen with Windows 11, and the cause is not yet proven. Everything goes over TCP. With **Take the picture over UDP** under **Advanced**, or `connect --udp`, if the server offers a UDP connection, the viewer opens it beside TCP on the same port number. Drawing moves there and input stays on TCP. UDP must show exactly the certificate accepted on TCP. If UDP is blocked, the session stays on TCP and sign-in does not wait for it. If the UDP connection breaks later, the viewer signs in again on TCP alone at once and keeps the picture, the window and full screen meanwhile. That computer then gets TCP alone for a week: it is listed in `tcp-only.txt` beside `trusted.txt`, with the reason, and removing its line allows UDP again. When UDP falls silent without a word, the viewer asks over TCP for a small part of the picture that has to come over UDP. Without an answer it changes to TCP, usually within 3 seconds, longer on a slow line, and after a silence for an hour only. Under macOS and on servers that do not redraw on request, silence is noticed after 16 seconds.

**Pins.** `--pin` followed by the 64 hex digits of the server's SHA-256 fingerprint accepts exactly that certificate and asks nothing. With `--pin`, the default port is 3390 and the default user is `breeze`, as in an invitation.

**Drawing.** The connection runs beside the window. The Windows viewer draws only the parts of the desktop that changed, sends a key or click as soon as Windows reports it, and keeps showing the desktop while you drag an edge of its window. The remote desktop takes the new size when you let go.

**Clipboard.** On Windows and Linux, text and pictures can be copied in both directions. As in Microsoft's client, copying only announces what there is, and the content is sent when the other computer pastes. If both hold something when you connect, the copy on your own computer wins. One item can have up to 16 MB towards the server. Untick **Share clipboard**, or use `--no-clipboard`, to keep the two apart. Pictures that a Linux program offers only as PNG are not shared when the server is xrdp 0.9. That xrdp also cannot take emoji: they arrive there as `�`, and the viewer says so.

**Files (Windows viewer).** Copy files or folders in Explorer and paste them on the other computer, or the other way round, if that computer shares files through its clipboard. A desktop shared by BreezeRDP does not yet. Files are read while they are pasted and in parts, so large ones need neither memory nor a temporary copy, and the desktop stays usable. For files that arrive, the program you paste into shows the progress; Explorer can cancel there and asks before it replaces anything. For files that leave, the title bar shows the progress. **Stop copying files** in the menu behind the window's icon stops both directions until something new is copied. Names from the other computer cannot contain folders to escape to, characters or device names that Windows reserves, or marks that disguise the ending.

What you copy, text and pictures included, is announced only while the viewer has the focus. What you copied in other programs follows when you return, and only the last of it. The other computer cannot read it before that.

**Full screen (Windows).** Double-click the title bar, use the maximize button, or press F11 or Ctrl+Alt+Break. The desktop then covers the monitor the window is on. With the `native` profile it has that monitor's exact size, the others scale it up. A bar at the top edge shows the computer's name with buttons to pin, minimize, restore and close. It slides away after a few seconds and comes back when the pointer rests at the top edge. Drag it sideways if it is in the way. In full screen the Windows key, Alt+Tab, Alt+Esc and Ctrl+Esc go to the remote computer, and so does F11. Ctrl+Alt+Break always leaves. Ctrl+Alt+End sends Ctrl+Alt+Del.

**Window (Windows).** The slider under **Display** sets the size of the session's window, up to full screen (`--size 1280x800`, `--full-screen`). A new computer opens in full screen. One saved with 0.7.2 or older opens in a window as before. With several monitors it can start on another one (`--monitor 2`; the main one is 1). **Local resources** decides who gets Alt+Tab, the Windows key and Ctrl+Esc: the other computer in full screen, always, or never (`--windows-keys full-screen|always|never`).

**Several monitors (Windows).** With **Use all my monitors in full screen**, or `--all-monitors`, full screen covers every monitor, and the other computer gets a desktop with the same monitors in the same places. The other computer decides how many it takes. If it takes fewer, or if all of them together have more than 16.7 million pixels (two 4K screens fit, three do not), full screen stays on one monitor. The `slow` and `balanced` profiles make all monitors smaller by the same factor. A desktop shared with BreezeRDP has one monitor. Tried so far against xrdp, not yet with real monitors or a Windows server.

**Sound.** The Windows viewer plays what the other computer plays: Opus, AAC, ADPCM and PCM, whichever the server lists first. It starts with 65 ms ready. What stays unused in the queue for half a second is left out, so the delay does not grow. A line with gaps gets as much more as the gaps needed, up to 240 ms, until it has been calm for a while. The viewer draws pictures beside it, so sound does not wait for them. Both still share one line and one computer, so large moving pictures can leave short gaps, more of them on a busy computer. Untick **Play sound**, or use `--no-sound`, to leave it off and save the bandwidth. The viewers for Linux and macOS have no sound, and a shared BreezeRDP desktop sends none. The microphone is not passed on.

**Saved password (Windows).** Tick **Save the password** and the password goes into the Windows Credential Manager once the desktop has opened with it. Windows encrypts it for your account on this computer. There is one entry for each user and address, and the next connection there needs no typing. **Forget** deletes it, and so does removing the saved computer. Without the tick nothing is saved.

**Kept pictures (Windows).** With **Keep pictures here for a faster start**, or `--keep-pictures`, the picture cache stays on your computer after the session. A server that takes it back need not send those parts of the desktop again. The file is encrypted for your Windows account, holds at most 32 MB for each computer, and only the last eight computers are kept, under `%LOCALAPPDATA%\BreezeRDP\pictures`. It is on by default only where the password is saved. Unticking it, **Delete** and **Forget** remove the file.

**Data saver.** One switch for each computer, or `--data-saver`. The viewer then confirms at most 10 pictures a second, so that the other computer sends no more, and asks it to leave out wallpaper, animations and window contents while dragging. The switch also unticks **Play sound**. How much a session has used is shown in the window you connected from, and at the end of `breezerdp connect` in a terminal. It counts both directions on TCP with the encryption, and over UDP only the content that arrived.

**Saved computers** keep a name, address, port, user and the choices on all tabs, never the password. **Save**, **Save as** and **Open** are on the **General** tab, and the arrow beside **Computer** lists them. The one used last is there again at the next start. If a part of the file cannot be read, the whole file is kept beside it as `computers.damaged-1.txt`, and the rest stays usable. They are in `computers.txt`, and trusted certificates in `trusted.txt`, in the `BreezeRDP` folder under `%APPDATA%` on Windows, `~/Library/Application Support` on macOS and `~/.config` on Linux.

Automatic redirects to another server are disabled.

The viewer and host have been tested together, and the viewer signed in to a private xrdp 0.9.24 and to FreeRDP's shadow server 3.33 (TLS) with drawing and input checked. H.264 was tested only against IronRDP's own server, with a single small picture. On Windows 10 Pro the viewer (run under Wine) signed in with NLA and showed an exact picture over UDP; typing, the mouse, text, pictures and files on the clipboard and sound worked. The UDP connection broke once there, when the first sound played, and the session went on over TCP. The reason is not proven, and this version has not been tried on Windows 10 again. On Windows 11, over TCP, the released program (under Wine) showed an exact picture and passed the same checks. A large window of moving noise with sound ran for 15 minutes, and after a cut line the viewer signed in again by itself. When the viewer has too little processor time the picture falls 3 to 7 seconds behind and catches up afterwards. A sound that starts after silence is heard there about 0.4 seconds after the key, because Windows itself needs about 0.3 seconds until the first piece arrives. H.264, several monitors and longer sessions with Windows are untested.

## Android

The app in `android/` (Android 8 or newer, arm64) uses the same connection core. It signs in, shows the desktop, and offers touch and trackpad pointers, zoom, the phone keyboard and a key row. Text is shared with the phone's clipboard, sound plays unless the line is Slow, and in the background the connection stays open for 10 minutes with a notification. xrdp older than 0.10.2 ignores Unicode input, so only Latin characters can be typed there.

```sh
cargo rustc --release --lib --crate-type cdylib --target aarch64-linux-android  # with the NDK as linker
cp target/aarch64-linux-android/release/libbreezecore.so android/app/src/main/jniLibs/arm64-v8a/
cd android && gradle testDebugUnitTest assembleRelease -Pbreeze.keystore=/path/to/release.jks
```

## Getting a build

Get a packaged build from [Releases](https://github.com/xsobhi/BreezeRDP/releases). For a specific commit, open [Desktop builds](https://github.com/xsobhi/BreezeRDP/actions/workflows/desktop.yml), select a successful run and download the artifact for your operating system. Extract the archive before running it. The installers are unsigned. The Windows ZIP includes a portable build and the MSI.

| Platform | System-wide installation |
| --- | --- |
| Windows x64 | Run the `.msi` and launch BreezeRDP from Start. It installs in Program Files and adds BreezeRDP to the machine PATH. A shortcut on the desktop is a tick in the installer (`DESKTOP=1` with `msiexec /passive`). An older version is replaced. Uninstalling removes the program and keeps your settings: `%APPDATA%\BreezeRDP`, `%LOCALAPPDATA%\BreezeRDP` and passwords in the Credential Manager. After an update from 0.7.2 or older, pin BreezeRDP to the taskbar again. |
| macOS | Open the `.pkg` for the matching architecture. It installs `/Applications/BreezeRDP.app` and `/usr/local/bin/breezerdp`. macOS may block unsigned packages. You can also build from source. |
| Ubuntu 24.04 x64 | In the extracted directory, run `sudo apt install ./breezerdp_*_amd64.deb` to install `/usr/bin/breezerdp` and its dependencies. |

**Updates (Windows).** **Check for updates** under **More** asks GitHub for the latest release. It never asks by itself. A new version is offered only if it is newer and its description is signed with the project's own key, and nothing is downloaded before you choose **Install**. The installer must match that description exactly. Then BreezeRDP closes and Windows asks for permission. A copy from the ZIP gets a link to the download page instead.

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

The executable is in `target/release`. To package a release locally, run `bash packaging/unix.sh` on Ubuntu (requires `dpkg-dev`) or macOS, or `./packaging/build.ps1` and then `./packaging/windows.ps1` in PowerShell with WiX Toolset 3.14 on Windows x64. The second one also writes `THIRD-PARTY.txt` with the licences of all parts and puts it into the installer and the ZIP. Packages are written to `package/`. `windows.ps1` signs the program and the installer if `-Certificate` names the thumbprint of a code signing certificate. `packaging/sign-update.sh` writes `update.txt` and `update.sig`, which belong in the release beside the `.msi`. Without them the program finds no update.

## Platform status

| Platform | Capture and input | Verification |
| --- | --- | --- |
| Windows | Windows Graphics Capture or GDI and standard desktop input | Built on Windows 11 x64. Captured a visible 1920×1080 desktop and decoded a 1024×576 version over an authenticated loopback session. Input tests use a test receiver. |
| macOS | ScreenCaptureKit and Accessibility input | Requires Screen Recording permission and Accessibility for control. Built and tested on an M4 with macOS 27: sign-in, and video with made-up pictures, and a real 1920×1080 screen decoded at 1024×576, over authenticated loopback sessions. Input is pending. |
| Linux X11 | XCap and X11 input | Use an existing desktop or launch a virtual one. CI exercises capture, click and key input on virtual X11 displays. |
| Linux Wayland | Experimental view-only capture through the compositor or portal | Use X11 for control. Portal availability depends on the desktop. |

Windows capture requires a connected desktop. If `check` reports a solid-color frame, open a window on the shared desktop, unlock it, and keep the outer Remote Desktop window visible if applicable. Run the check again before relying on remote control.

One primary display and one viewer are supported. Restart the host after changing display topology. Common physical keys use the host keyboard layout. International input, shortcuts reserved by the OS, several monitors and high-DPI scaling need more testing.

Files on the clipboard work in the Windows viewer only. Microphone, printer and drive redirection are not implemented. A shared BreezeRDP desktop offers no clipboard or sound, and UDP and H.264 only from a Mac. Full-screen motion can be bandwidth intensive. No Windows feature or latency parity is claimed.

## Project components

[BreezeRDP uses IronRDP](https://github.com/Devolutions/IronRDP) for RDP protocol handling, [XCap](https://github.com/nashaofu/xcap) for screen capture, [Enigo](https://github.com/enigo-rs/enigo) for local input [egui](https://github.com/emilk/egui) with a software renderer for the launcher and [minifb](https://github.com/emoon/rust_minifb) for the viewer. Cargo.lock records the dependency versions. The repository contains no Microsoft binaries or extracted implementation code.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org). This applies to the Windows releases that say so in their notes; earlier ones are unsigned.

- Only the program and the installer of this project are signed, built from this repository by its [workflow](.github/workflows/desktop.yml) on GitHub's machines.
- Committers and reviewers: [xsobhi](https://github.com/xsobhi). Changes from others are reviewed before they are merged.
- Approvers: [xsobhi](https://github.com/xsobhi). Each release is approved by hand.

**Privacy.** This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. It connects to the computers you choose, to the meeting server you set up yourself for Link, and to GitHub when you press **Check for updates**. There is no telemetry.

**Removing it.** Windows: **Settings**, **Apps**, **Installed apps**, BreezeRDP, **Uninstall**. If Link is on, its service goes with it. What stays is listed under [Getting a build](#getting-a-build). macOS: delete `/Applications/BreezeRDP.app` and `/usr/local/bin/breezerdp`. Ubuntu: `sudo apt remove breezerdp`.

## License

BreezeRDP is open source under the [MIT License](LICENSE).
