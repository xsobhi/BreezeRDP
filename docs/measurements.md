# How BreezeRDP handles a limited connection

## Windows reference

The reference machine ran Windows 11 Pro. [Reverse Anything](https://github.com/morluto/rea) 7.2.0 inspected PE imports and printable strings in the installed client and host. The analysis used local, read-only CLI commands. The following table lists what the files expose. Offsets are decimal byte positions in these builds and can change on update.

| Component | File version | Observation |
| --- | --- | --- |
| mstsc.exe | 10.0.26100.8875 | Network and bandwidth detection settings at 924736 and 924832. Persistent bitmap caching at 935184. Graphics counters distinguish cached rectangles and text. |
| mstscax.dll | 10.0.26100.8875 | Bandwidth and minimum RTT counters at 7021936 and 7022016. Graphics and transport references. Imports include Direct3D 11 and DXGI. |
| rdpcorets.dll | 10.0.26100.8737 | References to multiple transports, frame acknowledgment timeouts and display/channel bandwidth controls around 1457248, 1473128 and 1488950. Imports include Direct3D 11 and DXGI. |
| termsrv.dll | 10.0.26100.8115 | Service component examined separately. The same search yielded no useful evidence about graphics pacing. |

Static evidence can identify a feature or a diagnostic counter. It cannot determine which path was active or reproduce the scheduling algorithm. The source and tuning values in this project are independent design choices.

A local X.224 request offering TLS, HYBRID and HYBRID_EX to the installed Windows listener on TCP 3389 returned a negotiation response selecting HYBRID_EX (8). That connection closed before logon. The test `windows_negotiation` sends the same request to an ephemeral BreezeRDP listener and checks the selected protocol. It does not assert equality of every response flag.

Relevant protocol references include Microsoft's [connection sequence](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/023f1e69-cfe8-4ee6-9ee0-7e759fb4e4ee), [security negotiation](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/db98be23-733a-4fd2-b086-002cd2ba02e5), [network auto-detection](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/dc672839-4f4e-40b1-a71c-cd6a959baa38) and [graphics acceleration overview](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegdi/804c3948-3cd0-4169-ac34-3778b672137b).

## Display path

1. After authentication, a capture worker opens the primary screen. It scales frames to the chosen profile. A single latest snapshot replaces any snapshot the encoder hasn't consumed.
2. The damage tracker compares tile rows against the last pixels handed to IronRDP. The first update covers every tile, including black areas. Adjacent dirty tiles share a rectangle. When all the tiles have been sent at least once, the sender trims unchanged rows and four-pixel columns to keep small text edits small on the wire. A full refresh resets the sweep to the top left. A new snapshot discards the old rectangle list and resumes scanning at the last delivery position.
3. The sender measures bytes accepted by the TCP socket after TLS framing. It charges the next update for those bytes at the current target rate. TCP buffers and RDP control traffic can produce bursts. Socket acceptance does not prove a client has displayed the pixels.
4. The host requests network measurements once a second. When the client supports them, observed bandwidth and the difference between current and minimum round-trip time influence capture frequency, rectangle width and pacing. A 65 ms rise above the minimum reduces the target rate by one third. This threshold is a starting point for testing.
5. The viewer processes incoming RDP traffic and submits mouse and key events separately from image updates. It sends key and button releases when the window loses focus. The server discards input in view-only mode.

## Graphics pipeline in the 0.5.0 viewer

Viewer 0.4.0 (drawing orders and RemoteFX, no graphics pipeline) against viewer 0.5.0, both with `--profile slow`. The server is the development version of the Linux host for the next release, which sends its screen through the graphics pipeline when the viewer offers it. The remote screen is 1280×720: a blue desktop with thin diagonal lines, a line of text and a gray box. "Window" is a 640×460 white window with 26 lines of text that opens and closes on a key.

The line is Linux netem on the loopback device of a private network namespace, with a queue for each direction, 1500-byte packets and no segmentation offload. Bytes are what the server side sent, including TCP, IP and Ethernet headers. Times are taken from the screens: from the password, or from pressing the key with xdotool, until every pixel in the viewer's window is within 45 of 255 of the server's screen. They include 20 to 50 ms for the key press and the screenshot. Medians of three runs, on a machine that was busy with other work.

| | 0.4.0, 512 kbit/s, 100 ms | 0.5.0, 512 kbit/s, 100 ms | 0.4.0, 2 Mbit/s, 150 ms, 1 % loss | 0.5.0, 2 Mbit/s, 150 ms, 1 % loss |
| --- | ---: | ---: | ---: | ---: |
| First full picture | 7.6 s | 3.4 s | 3.6 s | 3.4 s |
| Bytes until then | 396,926 | 57,004 | 395,944 | 54,793 |
| Key to a changed 200×100 box | 249 ms | 212 ms | 282 ms | 265 ms |
| Bytes for that | 3,035 | 747 | 2,750 | 727 |
| Window opens, first time | 15.9 s | 0.9 s | 15.3 s | 0.5 s |
| Bytes for that | 257,873 | 25,107 | 258,155 | 25,100 |
| Window opens, second time | 16.4 s | 0.2 s | 16.9 s | 0.2 s |
| Bytes for that | 257,919 | 2,323 | 258,349 | 2,386 |
| Largest difference after settling | 42 of 255 | 0 | 42 of 255 | 0 |

Most of the gain comes from the two ends working together: exact text and fills instead of RemoteFX tiles, and the picture cache when something comes back. The host also paces the older path on purpose, so its 15 seconds do not show what the line could carry.

**Other servers gain little or nothing.** One run each on the same lines:

- xrdp 0.9.24 with xorgxrdp has no graphics pipeline. Both viewers used the older path: 277 KB for the first picture, 163 to 191 ms from key to box at 512 kbit/s, and every pixel exact in both.
- FreeRDP's shadow server 3.33 sends whole RemoteFX tiles either way: about 403 KB before and 415 KB after for the first picture. At 2 Mbit/s with loss the single 0.5.0 run was slower (7.9 s against 4.4 s to the first picture). One run each does not tell whether that is chance.

Decoding was compared with FreeRDP's own client on the same server and picture. RemoteFX and progressive pictures differ by at most 1 of 255 between the two clients. Planar and uncompressed pictures are exact.

**UDP against TCP.** The test `gfx_tests::lateness` sends ten small noise pictures a second from IronRDP's own server and times each one until it is decoded. The range covers three runs of 150 pictures, four for the heavy load.

| Median ms late (95 % value) | TCP | UDP |
| --- | ---: | ---: |
| Light load, 512 kbit/s, 100 ms | 145 (199 to 202) | 93 (97 to 99) |
| Light load, 2 Mbit/s, 150 ms, 1 % loss | 161 to 170 (191 to 332) | 86 (235 to 334) |
| About 540 kbit/s of pictures, 2 Mbit/s, 150 ms, 1 % loss | 180 to 251 (244 to 659) | 325 to 596 (753 to 1179) |

UDP is faster for small changes and slower when much is sent over a line that loses packets. The sender decides how fast it goes on after a loss, so this says something about IronRDP's server, not about Windows. When UDP was cut in a running session, the viewer was back on TCP after 14 seconds (one run).

H.264 was tested on Windows 10 with one small picture through the graphics channel, over TCP and UDP. Not measured: Windows servers, H.264 speed, a real slow line, video, and scrolling.

## Startup pacing and interactive latency in 0.2.0

A Windows x64 release build ran each case five times with the test process restricted to one logical CPU and one Rayon worker. Both cases used the same synthetic 1024×576 desktop, 512 kbit/s FIFO link with 50 ms propagation each way, and a 48×16 update. A key release received at the server triggers the edit. The client times from submitting the key events to decoding the updated pixel.

| Median over five runs | 1200 kbit/s start | 448 kbit/s start |
| --- | ---: | ---: |
| Host network RTT reading during startup | 591 ms | 140 ms |
| First desktop and handshake | 84,163 bytes | 88,555 bytes |
| Key to decoded change after first desktop | 123.0 ms | 123.2 ms |

The slower initial rate reduced queueing during the first screen. It also sent more small rectangles, added about 5% to initial traffic and can increase first-screen time on a fast connection. Steady typing latency was similar in both cases. These tests omit physical keyboard, compositor, capture and monitor latency. No direct comparison with Microsoft or xrdp was performed.

Run each case separately on an otherwise idle machine. Repeat five times for the median. On Windows the measurements above used process affinity mask 1 and `RAYON_NUM_THREADS=1`.

```sh
cargo test --release --locked tests::key_to_pixel -- --exact --nocapture
cargo test --release --locked tests::key_to_pixel_fast_start -- --exact --ignored --nocapture
```

The slow profile starts conservatively whenever a bandwidth sample is unavailable. A supplied `--max-kbps` overrides that starting target within the profile's ceiling. A usable network measurement reserves 10% for other traffic before applying profile, user and congestion limits.

## Reproducing the 0.1.0 tests

```sh
cargo test --locked --release -- --nocapture
cargo test --locked --release shaped_link -- --nocapture
```

The tests use ephemeral TLS certificates, random session passwords, loopback sockets, a synthetic 640×384 desktop and an in-memory input recorder. They need no interactive desktop. The simulated connection places a FIFO queue in each direction and limits delivery to 64,000 bytes/s with 50 ms one-way propagation. The edit changes a 48×16 patch crossing a tile boundary.

The baseline in commit `07e7270` sent 2,058 bytes for the edit. The same test sent 510 bytes with margin trimming, a 75% reduction for this particular patch. One Windows release run with trimming yielded the following measurements.

| Measurement | Loopback, balanced | Simulated 512 kbit/s, slow |
| --- | ---: | ---: |
| Host bytes through first desktop, including handshake | 32,959 | 33,688 |
| Host bytes during 130 ms after identical snapshot | 0 | 0 |
| Host bytes for the edit | 510 | 510 |
| Edit submitted to changed pixel decoded | 0.44 ms | 62.7 ms |

The host measured a 124 ms round-trip time on the simulated path. Scheduling and serialization add to the configured propagation delay. The byte counts cover server-to-client TCP payload, including TLS overhead. The short idle sample excludes later periodic network probes. Certificate and timer variation can change the results.

The edit timing starts when the host publishes its changed image. It excludes user input transit, physical screen capture, compositor presentation and monitor refresh. These are individual observations on a synthetic workload. The tests have no packet loss model, video workload, or side-by-side measurement of xrdp or Windows.

## Desktop checks in 0.2.0

The Linux desktop test in `tests/desktop.sh` starts two Xvfb servers. A fixture on the first changes color in response to a click and a key press. The second runs the viewer, resizes it, clicks a target using the resized coordinates, verifies the resulting pixels and reconnects to check the desktop state. The test repeats with the virtual session launcher and a new display. Both passes use a small Tk application. They do not test the full Xfce environment or physical input devices.

In an X11 session identified by `XDG_SESSION_TYPE=x11`, BreezeRDP requests each image at the current capture rate. This avoids continuously capturing the root window while the encoder is waiting for network capacity. Wayland keeps a single capture stream open to avoid repeated portal requests.

For a separate local display check, run `breezerdp check --roundtrip` from an unlocked desktop. It captures the actual primary monitor, connects a temporary local viewer with input disabled, waits for decoded updates covering every pixel, prints aggregate counts and closes. No files are recorded. The displayed time includes connection setup and first-frame pacing.

## The Linux host beside xrdp

Both on the same computer (4 cores of an ARM server, in use by other programs), one after the other, with FreeRDP 3 as the client of both at 1600×900. xrdp is version 0.9.24 with xorgxrdp 0.9.19, as Ubuntu 24.04 has it, with its own settings except for addresses, folders and the sign-in. The desktop has a terminal and a Chromium window. The line is simulated with `tc netem`. Two runs each, both given. Bytes are what the host sent. "Before" is commit 63d28a8, "now" the code of 26 December in the evening, measured later on the same day with the same script.

| Line | | before | now | xrdp |
| --- | --- | ---: | ---: | ---: |
| 600 kbit/s, 150 ms round trip ±15 each way, 1.7% loss | first exact picture | 4.9 / 4.7 s | 5.8 / 5.4 s | 5.0 / 6.0 s |
| | key to picture, median | 175 / 186 ms | 189 / 202 ms | 198 / 190 ms |
| | 40 scroll steps, exact after the last one | 2.5 / 1.7 s, 225 / 275 kB | 2.2 / 2.5 s, 289 / 277 kB | 11.0 / 3.9 s, 3993 / 4248 kB |
| | photo recognisable | 0.8 / 0.8 s | 0.9 / 0.7 s | 9.8 / 10.1 s |
| | photo exact | 15.1 / 14.4 s | 14.0 / 15.6 s | 11.3 / 11.3 s |
| | video 640×360, pictures a second | 8.3 / 9.1 | 10.3 / 9.1 | 0.9 / 2.1 |
| 512 kbit/s, 100 ms | first exact picture | 3.8 / 3.8 s | 4.1 / 5.3 s | 4.4 / 4.4 s |
| | key to picture, median | 117 / 171 ms | 127 / 168 ms | 130 / 127 ms |
| | 40 scroll steps, exact after the last one | 1.8 / 3.2 s, 303 / 252 kB | 1.9 / 1.9 s, 318 / 373 kB | 21.1 / 21.0 s, 2504 / 2085 kB |
| | photo recognisable | 0.6 / 1.2 s | 0.7 / 0.8 s | – / 11.6 s |
| | photo exact | 14.5 / 16.9 s | 13.7 / 14.0 s | – / 12.7 s |
| | video, pictures a second | 10.2 / 5.9 | 10.4 / – | 1.3 / 1.4 |
| 2 Mbit/s, 150 ms, 1% loss | first exact picture | 4.1 / 5.9 s | 4.0 / 3.7 s | 3.2 / 3.3 s |
| | key to picture, median | 170 / 185 ms | 194 / 220 ms | 172 / 178 ms |
| | 40 scroll steps, exact after the last one | 0.7 / 1.4 s, 359 / 345 kB | 1.6 / 1.8 s, 652 / 563 kB | 3.6 / 2.5 s, 810 / 990 kB |
| | photo recognisable | 0.5 / 0.7 s | 0.6 / 0.7 s | 3.5 / 6.9 s |
| | photo exact | 6.7 / 11.9 s | 10.7 / 8.3 s | 3.9 / 7.7 s |
| | video, pictures a second | 9.0 / 10.3 | 8.4 / 9.1 | 3.6 / 3.0 |
| 20 Mbit/s, 30 ms | first exact picture | 1.3 / 1.7 s | 1.4 / 0.9 s | 1.5 / 0.8 s |
| | key to picture, median | 75 / 49 ms | 54 / 42 ms | 95 / 48 ms |
| | 40 scroll steps, exact after the last one | 1.2 / 0.3 s, 258 / 307 kB | 0.4 / 0.3 s, 344 / 359 kB | 0.8 / 1.2 s, 10301 / 10293 kB |
| | photo recognisable | 0.6 / 0.5 s | 0.6 / 0.5 s | 0.6 / 0.8 s |
| | photo exact | 4.9 / 3.6 s | 0.9 / 0.7 s | 0.6 / 0.8 s |
| | video, pictures a second | 11.9 / 9.2 | 16.9 / 21.7 | 19.9 / 20.1 |

What it shows: scrolling, photos and video are much quicker on slow lines. Keys are not. At 20 Mbit/s a photo is now exact about as soon as with xrdp, and a video of 25 pictures a second has 17 to 22 instead of 9 to 12, with a seventh of the bytes. Up to 2 Mbit/s a photo still becomes exact later than with xrdp, because a rough one is sent first and the exact one waits until nothing moves. At 2 Mbit/s scrolling now costs about twice the bytes of before, with as many pictures and the same median time until it is exact (1.5 s over four and three runs in turns). A missing value is a run in which the page did not change, or in which it was not measured. FreeRDP as used here has no H.264, so these videos went out as pictures. Scrolling was done with the arrow key.

The first picture varies most, because a lost packet costs a round trip. More runs in turns, seconds until it is exact, median:

| Line | runs | before | now | xrdp |
| --- | ---: | ---: | ---: | ---: |
| 2 Mbit/s, 150 ms, 1% loss | 17, 8, 16 | 4.3 | 4.0 | 3.7 |
| 2 Mbit/s, 150 ms, no loss | 4 each | 3.8 | 3.4 | 3.3 |
| 600 kbit/s, 150 ms, 1.7% loss | 7 each | 5.0 | 5.1 | |
| 512 kbit/s, 100 ms | 7 each | 4.1 | 4.0 | |

## H.264 for a video on the Linux host

The BreezeRDP viewer with an H.264 decoder built in for the test, 640×360 at 25 pictures a second beside a terminal, 600 kbit/s, 100 ms round trip, 1.5% loss. Two runs each of 20 s, taken in turns.

| | as pictures | H.264 (OpenH264 2.4.1) |
| --- | ---: | ---: |
| pictures a second | 8.2 / 14.4 | 22.1 / 23.1 |
| kB a second | 35 / 66 | 45 / 51 |
| processor of the host, one core | 11 / 19% | 10 / 11% |
| key to picture, median | 279 / 316 ms | 232 / 272 ms |

The differences between runs come from other programs on this computer.

A video of 60 pictures a second in the same test, runs in turns, before / now. Two of three rounds at most, those with the least load:

| Line | runs | pictures a second | key to picture, median |
| --- | ---: | ---: | ---: |
| 600 kbit/s, 100 ms, 1.5% loss | 2 | 22, 24 / 25, 25 | 227, 202 / 233, 196 ms |
| 3 Mbit/s, 100 ms | 2 | 25, 26 / 56, 44 | 209, 196 / 188, 212 ms |
| 20 Mbit/s, 30 ms | 2 | 25, 27 / 52, 54 | 91, 113 / 116, 114 ms |

Below 1 Mbit/s a video stays at about 25 pictures a second and leaves half of the line to the rest. In the third round, when the speed of the line was taken for higher, it had 40, and the keys were no slower than before (272 against 325 ms).
