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
    mkdir -p "$work/root/usr/local/bin"
    install -m 755 "$binary" "$work/root/usr/local/bin/breezerdp"
    pkg="$dest/BreezeRDP-$version-$(uname -m).pkg"
    pkgbuild --root "$work/root" --identifier com.github.xsobhi.breezerdp \
      --version "$version" --install-location / --ownership recommended "$pkg"
    pkgutil --payload-files "$pkg" | grep 'usr/local/bin/breezerdp$'
    ;;
  Linux)
    arch=$(dpkg --print-architecture)
    cd "$work"
    mkdir -p root/DEBIAN root/usr/bin debian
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
Suggests: xvfb, xauth, dbus-daemon, xfce4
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
