#!/usr/bin/env bash
# Build packages without installing anything on the build host.
set -euo pipefail
binary="$PWD/target/release/breezerdp"
version=$("$binary" --version | awk '{print $2}')
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
src="$PWD/packaging"
dest="$PWD/package"
mkdir -p "$dest"
work=$(mktemp -d)
case "$(uname -s)" in
  Darwin)
    app="$work/root/Applications/BreezeRDP.app/Contents"
    mkdir -p "$work/root/usr/local/bin" "$app/MacOS" "$app/Resources"
    install -m 755 "$binary" "$app/MacOS/breezerdp"
    ln -s /Applications/BreezeRDP.app/Contents/MacOS/breezerdp "$work/root/usr/local/bin/breezerdp"
    sips -z 512 512 -s format icns "$src/icon.png" --out "$app/Resources/BreezeRDP.icns"
    cat > "$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>breezerdp</string>
  <key>CFBundleIconFile</key><string>BreezeRDP</string>
  <key>CFBundleName</key><string>BreezeRDP</string>
  <key>CFBundleIdentifier</key><string>com.github.xsobhi.breezerdp</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSAppNapIsDisabled</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>To reach computers on your network, and to ask the router for a port if you choose that.</string>
</dict>
</plist>
EOF
    plutil -lint "$app/Info.plist"
    # With a certificate of its own, macOS keeps the permissions after an update.
    codesign --force --sign "${BREEZERDP_SIGN:--}" "$work/root/Applications/BreezeRDP.app"
    codesign --verify "$work/root/Applications/BreezeRDP.app"
    pkg="$dest/BreezeRDP-$version-$(uname -m).pkg"
    pkgbuild --root "$work/root" --identifier com.github.xsobhi.breezerdp \
      --version "$version" --install-location / --ownership recommended "$pkg"
    pkgutil --payload-files "$pkg" | grep 'usr/local/bin/breezerdp$'
    pkgutil --payload-files "$pkg" | grep 'Applications/BreezeRDP.app/Contents/MacOS/breezerdp$'
    ;;
  Linux)
    arch=$(dpkg --print-architecture)
    cd "$work"
    mkdir -p root/DEBIAN root/usr/bin debian root/usr/share/applications
    cat > root/usr/share/applications/breezerdp.desktop <<EOF
[Desktop Entry]
Type=Application
Name=BreezeRDP
Comment=Share your desktop or connect to a remote computer
Exec=/usr/bin/breezerdp gui %u
MimeType=x-scheme-handler/breezerdp;
Icon=preferences-desktop-remote-desktop
Terminal=false
Categories=Network;RemoteAccess;
EOF
    install -m 755 "$binary" root/usr/bin/breezerdp
    install -m 755 "$src/breezerdp-session" root/usr/bin/breezerdp-session
    cp root/usr/bin/breezerdp-session "$dest/"
    printf "Source: breezerdp\n\nPackage: breezerdp\nArchitecture: any\n" > debian/control
    deps=$(dpkg-shlibdeps -O root/usr/bin/breezerdp | sed -n 's/^shlibs:Depends=//p')
    [[ -n "$deps" ]]
    cat > root/DEBIAN/control <<EOF
Package: breezerdp
Version: $version
Maintainer: xsobhi <59281574+xsobhi@users.noreply.github.com>
Architecture: $arch
Section: net
Priority: optional
Depends: $deps, libx11-6, libxcursor1, libxkbcommon0
Suggests: xvfb, xauth, dbus-daemon, x11-xserver-utils, x11-xkb-utils, xfce4
Description: Interactive RDP host and desktop viewer
 Shares an active desktop with one authenticated viewer over a private network.
EOF
    deb="$dest/breezerdp_${version}_${arch}.deb"
    dpkg-deb --root-owner-group --build root "$deb"
    dpkg-deb --extract "$deb" verify
    cmp "$binary" verify/usr/bin/breezerdp
    verify/usr/bin/breezerdp --version
    verify/usr/bin/breezerdp-session --help
    ;;
  *) echo "Unsupported system" >&2; exit 1 ;;
esac
