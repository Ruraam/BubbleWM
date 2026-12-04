# System installation

## Debian 13 binary package

Run the package builder from a Debian 13 build environment with the Rust
and system libraries required by BubbleWM, as well as `dpkg-dev` and `make`.
The builder uses the locked Cargo workspace and derives shared library
dependencies from the built executables.

```sh
packaging/debian/build.sh 0.1.0-1
sudo apt install ./target/debian-package/bubblewm_0.1.0-1_amd64.deb
```

Use the architecture printed by `dpkg --print-architecture` in the filename.
The package registers the locked `bubble-greeter` system account and installs
BubbleSession, BubbleGreeter and their PAM profiles. Activate graphical login
on a dedicated VT using the configuration below. Use `apt install` with the
new package file for upgrades. `apt remove bubblewm` stops and disables the
packaged graphical service and keeps package configuration. `apt purge
bubblewm` also removes the package's conffiles. Site-specific greeter
allowlists and manually reserved console VTs are managed by the administrator.

### Staged installation

The repository provides a staged installation target for package builders:

```sh
make -f packaging/Makefile
make -f packaging/Makefile install DESTDIR="$PWD/pkgroot"
```

The staging tree contains:

- `/usr/bin/bubblewm` — Wayland compositor;
- `/usr/bin/bubblewm-session` — privileged session supervisor entry point;
- `/usr/bin/bubblewm-config` — configuration utility;
- `/usr/bin/bubble-settings` — GTK 4 appearance preferences and live preview;
- `/usr/libexec/bubblewm-session-worker` — dedicated PAM-owning worker;
- `/usr/libexec/bubblewm-greeter` — unprivileged graphical login screen;
- `/etc/bubblewm/session.toml` — root-managed system session configuration;
- `/etc/pam.d/bubblewm` — Debian-compatible login profile;
- `/etc/pam.d/bubblewm-greeter` — logind seat registration for the greeter;
- `/usr/lib/systemd/system/bubblewm-session@.service` — optional boot service.

The Debian builder declares the staged PAM profiles and system session
configuration as Debian conffiles so local changes survive upgrades. The
live-host `install-pam` target is for manual installation after reviewing the
host policy and refuses to replace an existing file.

Graphical login requires systemd (including `systemd-run`) and a kernel with
`pidfd_open` support (Linux 5.3 or newer). The Debian profile reuses
`/etc/pam.d/login`. Before enabling graphical login,
verify that the host's included session stack invokes `pam_systemd.so` exactly
once. The profile must be reviewed for the target Debian release and local PAM
policy. Never blindly append another `pam_systemd.so` line.

## Run the graphical login in a Debian VM

When installing staged files manually, copy them as root-owned files at the
paths above and create the dedicated locked system account once.

```sh
sudo useradd --system --no-create-home --home-dir / --shell /usr/sbin/nologin bubble-greeter
```

For automatic startup, install `kbd` (which provides `chvt`) and reserve a VT
for the greeter. For `tty2`, create the root-owned file
`/etc/bubblewm/greeter-2.conf` with the guest accounts allowed to sign in.
Replace `alice` and `bob` with existing account names:

```ini
BUBBLEWM_USERS="alice bob"
```

Reserve `tty2` by masking its getty and logind's automatic getty alias. This
prevents logind from starting a console login as BubbleSession switches to
the VT. Enable only one BubbleSession instance per seat. It starts with
`graphical.target`, which you can select on minimal installations using
`systemctl set-default graphical.target`.

```sh
sudo systemctl daemon-reload
sudo systemctl mask getty@tty2.service autovt@tty2.service
sudo systemctl enable --now bubblewm-session@2.service
```

After reboot, use `journalctl -b -u bubblewm-session@2.service` for supervisor
logs and `journalctl -b _UID=$(id -u bubble-greeter)` for the greeter.
To restore the usual console on the next boot, disable
`bubblewm-session@2.service` and unmask both getty units with
`systemctl unmask getty@tty2.service autovt@tty2.service`.

For a one-off test with the boot service disabled, start the supervisor
on an unused VT using `openvt` from `kbd`:

```sh
sudo systemd-run --unit=bubblewm-greeter-test --collect \
    /usr/bin/openvt -c 2 -s -w -- /usr/bin/bubblewm-session serve /dev/tty2 alice
```

The supervisor shows the configured accounts and starts BubbleWM after PAM
authentication. Use **Se déconnecter** in the desktop menu or
**Super+Shift+Escape** to return to the login screen. The direct
`bubblewm-session run` entry point also remains available for session tests.

## Native display settings

Add a `[displays]` table to `/etc/bubblewm/session.toml` for sessions launched
by BubbleSession. Standalone DRM sessions read the same keys from their own
configuration. Reopen the graphical session to load updated settings.

```toml
[displays]
primary = "DP-1"

[displays.outputs.DP-1]
position = [0, 0]
scale = 1.0

[displays.outputs.HDMI-A-1]
position = [1920, 0]
scale = 1.5
```

Use the connector names advertised by `wayland-info` in the native session.
Positions are coordinates in logical pixels. This example places the right
output after a 1920-pixel-wide left output at 100%. An unspecified position
places the output next to the other displays. When explicit rectangles
overlap, BubbleWM records a warning and falls back to a row. The attached
outputs are refreshed when connectors change on the seat's primary DRM card.
