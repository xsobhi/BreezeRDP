#!/usr/bin/env bash
# Two private X servers keep synthetic input away from the invoking desktop.
set -euo pipefail
export TEST_ROOT="$(mktemp -d)"
dpkg-deb --extract package/breezerdp_*_amd64.deb "$TEST_ROOT"
unset WAYLAND_DISPLAY
export XDG_SESSION_TYPE=x11
exec xvfb-run -a -s '-screen 0 1024x768x24 -nolisten tcp' bash -ec '
  export HOST_DISPLAY="$DISPLAY" HOST_AUTH="$XAUTHORITY"
  exec xvfb-run -a -s "-screen 0 1280x960x24 -nolisten tcp" /usr/bin/python3 tests/desktop.py
'
