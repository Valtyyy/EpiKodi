#!/usr/bin/env bash
# Installs the .deb in a clean Ubuntu 24.04 container and checks it runs.
# Usage: scripts/check-deb.sh path/to/open-mosaik_*.deb
set -euo pipefail

deb=${1:?usage: check-deb.sh <package.deb>}
dir=$(cd "$(dirname "$deb")" && pwd)
name=$(basename "$deb")

# Runs as root inside a throwaway container; only the .deb is mounted, read-only.
# The path goes in through the environment, not spliced into the quoted script.
docker run --rm -v "$dir/$name:/pkg/$name:ro" -e DEBIAN_FRONTEND=noninteractive \
  -e PKG="/pkg/$name" ubuntu:24.04 bash -euo pipefail -c '
    apt-get update -qq
    # No build dependency: `apt install` must resolve every runtime library
    # from the package metadata alone. xvfb/dbus stand in for a desktop session.
    apt-get install -y -qq --no-install-recommends "$PKG" xvfb xauth dbus-x11 \
      libgl1-mesa-dri
    dpkg -s open-mosaik | grep -E "^(Package|Version|Depends):"

    missing=$(ldd /usr/bin/open-mosaik | grep "not found" || true)
    if [ -n "$missing" ]; then
      echo "Unresolved shared libraries:"; echo "$missing"; exit 1
    fi
    echo "ldd: all shared libraries resolved"

    # Smoke launch: the app must still be running after a few seconds. 124 is
    # `timeout` stopping a live process with TERM, 137 the KILL sent 10 s later
    # if TERM is ignored (without -k a stuck shutdown would hang the job).
    # Anything else means the process tree exited on its own: a crash.
    export HOME=/tmp/om-home LIBGL_ALWAYS_SOFTWARE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1
    mkdir -p "$HOME"
    log=/tmp/om-launch.log
    set +e
    timeout -k 10 15 dbus-run-session -- xvfb-run -a -s "-screen 0 1280x720x24" \
      /usr/bin/open-mosaik >"$log" 2>&1
    status=$?
    set -e
    cat "$log"
    if [ "$status" -ne 124 ] && [ "$status" -ne 137 ]; then
      echo "open-mosaik exited early with status $status"; exit 1
    fi
    # A panic in a spawned task does not end the process (no panic = "abort"),
    # so a live process alone does not prove a clean start.
    if grep -q "panicked at" "$log"; then
      echo "open-mosaik panicked during startup"; exit 1
    fi
    echo "launch: still running after 15 s, no panic"
  '
