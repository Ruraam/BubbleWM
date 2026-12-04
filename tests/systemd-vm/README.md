# Real PAM + systemd-logind integration test (Debian 13)

This test is intentionally destructive to a disposable VM only: it installs
build dependencies, adds and removes a temporary local account, and installs
`/etc/pam.d/bubblewm` only when that service file does not already exist; it
refuses to proceed if the path is already occupied.
Do not run it on a workstation or production login host.

## VM requirements

- Debian 13, booted normally with systemd as PID 1;
- active `systemd-logind.service`;
- a local console/VT (the test sets PAM_TTY to `/dev/tty1`);
- root access and network access for apt.

Take a VM snapshot first. Log in on the VM's local console as root, then run:

```sh
git clone https://github.com/Ruraam/BubbleWM.git
cd BubbleWM
git checkout codex/bubblewm-visual-theme-engine
BUBBLEWM_EXPECT_KILL_USER_PROCESSES=yes sh tests/systemd-vm/run-debian.sh
```

The harness verifies that Debian's `common-session` contains exactly one
`pam_systemd.so` entry, compiles a small C probe against libpam/libsystemd,
creates a disposable unprivileged account, and exercises the actual
`bubblewm` PAM service:

1. PAM authentication and account policy;
2. `pam_open_session` and PAM-provided `XDG_SESSION_ID` /
   `XDG_RUNTIME_DIR`;
3. independent logind resolution of the probe PID, UID and session scope;
4. an active `session-*.scope` while PAM is open;
5. rejection of an invalid password without reporting an opened session;
6. a child that calls `setsid()` and escapes the worker's process group while
   remaining in the logind session cgroup;
7. both effective `KillUserProcesses` policies:
   - `yes`: logind removes the escaped child and session scope during logout;
   - `no`: the child survives PAM close, then the supervisor's explicit
     `systemctl stop` must remove it;
8. scope deactivation and removal of the escaped child in either policy.

The password is generated for the temporary account and passed to the probe
through stdin, never through argv. The account and temporary files are removed
on exit.

## Running the policy matrix

Run the harness twice, from separate disposable VM snapshots or clean boots.
Set the policy in a logind drop-in before booting the VM; do not restart
`systemd-logind` from the active console session just to change the setting.

For the first boot, configure:

```ini
[Login]
KillUserProcesses=yes
```

Then run:

```sh
BUBBLEWM_EXPECT_KILL_USER_PROCESSES=yes sudo -E sh tests/systemd-vm/run-debian.sh
```

For the second boot, configure `KillUserProcesses=no` and run:

```sh
BUBBLEWM_EXPECT_KILL_USER_PROCESSES=no sh tests/systemd-vm/run-debian.sh
```

The harness reads the merged `systemd/logind.conf` configuration with
`systemd-analyze cat-config`, checks the expected value, and refuses ambiguous
`KillOnlyUsers` or test-user `KillExcludeUsers` overrides. The `yes` case
validates logind's automatic logout cleanup; the `no` case specifically
validates the supervisor's explicit scope-stop cleanup. Both must pass.

This test validates PAM/logind registration and cleanup of a descendant that
escaped its original process group under both supported logind policies. It
does **not** yet validate the full BubbleWM compositor startup, greeter/VT
handoff, DRM seat acquisition, or supervisor crash recovery. Those require
separate VM scenarios and must not be inferred from this probe.

## Grouped VM validation

Use `validate-vm.py` on the host with the dedicated Debian **13.7** QEMU
image already configured for BubbleSession on tty2. It starts the image once
if needed and leaves it running. Keep its QMP socket, PID file, SSH identity,
and launcher in one directory. The default is `target/bubblesession-vm`, which
also holds the original local E2E scripts and video fixtures. Pass
`--fixtures-dir` if they are stored separately.

```sh
# Inventory without starting a VM
python3 tests/systemd-vm/validate-vm.py --list

# Graphical checks in one running VM
python3 tests/systemd-vm/validate-vm.py --lot graphics

# Greeter, compositor, worker and guardian recovery without guest reboot
python3 tests/systemd-vm/validate-vm.py --lot session

# System boot and abrupt resets at the existing lifecycle checkpoints
python3 tests/systemd-vm/validate-vm.py --lot cold

# One scenario against the installed binaries
python3 tests/systemd-vm/validate-vm.py --installed --scenario fullscreen-native

# Full matrix, with an isolated guest for the PAM policy probe
python3 tests/systemd-vm/validate-vm.py --pam-vm-dir /path/to/debian-pam-vm
```

Both `--lot` and `--scenario` can be repeated. The script schedules 14
graphical scenarios, 12 session scenarios, 10 boot/reset scenarios, and both
PAM policies by default. Some scenario scripts cover several transitions in
one run, including crash/reconnection and repeated or interleaved Firefox
window operations. Their individual checkpoints remain in `scenario.log`
and their captures in `artifacts/`. A missing scenario or a new local scenario
without a lot and reboot policy produces a nonzero inventory result. The
archived `--baseline` variants
target specific historical broken builds and remain available in the original
scripts.

The runner expects Debian 13.7 by default and records the version before and
after each scenario. For a prepared graphical guest updated to another
Debian 13 point release, pass its actual version with `--debian-version`.

### Requirements

- Host Python 3.10 or newer, OpenSSH, QEMU/KVM, and Git. The original
  graphical scenarios need Pillow, and the session scenarios need
  ImageMagick's `magick` executable.
- The graphical guest uses the existing setup with `start-vm`,
  `qmp.sock`, `qemu.pid`, `id_ed25519`, and `known_hosts`. It must expose
  SSH on 127.0.0.1:22242 as `debian` with passwordless sudo, and have
  `bubbletest`, `bubble-greeter`, BubbleSession on tty2, Foot, Firefox ESR,
  and `wayland-info` configured. The build and fault hooks use the VM's
  preinstalled compiler, libseat headers, Python, and Rust toolchain. The
  launcher retains its graphical and input settings, including the native
  DRM test output.
- The PAM policy lot uses a separate disposable Debian 13.7 guest, with the
  same launcher and SSH key layout, SSH on 127.0.0.1:22243, and no existing
  `/etc/pam.d/bubblewm`. The script reboots that guest once per policy,
  verifies the setting via logind, and runs the original probe as root on
  tty1. The guest requires package access for the original probe.
- Test accounts, graphical input, and the tty2 service are reserved for the
  harness while it holds the VM lock. The recovery tests inject real failures
  into this prepared test image. The results directory contains local
  graphical captures and guest logs.

### Isolation, build and evidence

The runner multiplexes SSH commands within a run. It sends only changed
source files and uses the existing guest Cargo target directory. A standalone
Rust entry-point change selects its corresponding binary. Shared changes use
Cargo's dependency tracking to decide which targets need work. Debian
packages and the VM's configured PAM, systemd and session files are
preparation prerequisites. The build compares executable contents and
restarts the tty2 unit when a session component changed. An updated
compositor executable starts with the next graphical login.

Each independent graphical case begins at an idle greeter and logs into a
fresh compositor session, which clears the old windows and workspaces. The
scenarios with repeated cycles and two windows reuse the Firefox process
inside the scenario. Across scenarios the Firefox profiles, display sockets,
and session processes are isolated. Scope/IPC fixtures and any temporary
guest logind or PAM setup are scoped to their scenarios. After a failure
the runner saves evidence before attempting normal graphical logout.
The greeter password field is cleared at every scenario boundary. The early
archived scenarios use the current per-session Wayland socket names in their
staged copies. The archived compositor-crash scenario checks that genuine
socket remnants were removed and then exercises signing in with simulated
stale paths. The runner
blocks subsequent scenarios if the next clean-state check fails. A reboot
is expected only inside a cold scenario or while changing the policy on the
disposable PAM guest.

Each run creates a new directory under `target/bubblesession-vm/validation`
or the directory passed in `--results-dir`. It includes
`summary.json`, per-scenario `result.json`, stdout/stderr, guest journals
across boot IDs, and the captures from the existing scripts. Missing cases
and setup failures are visible as blocked, and assertions and isolation
failures return a nonzero exit status. The local scenario files and previous
results stay in their original directories. The graphical scenario bundle
remains local to the prepared VM and is required to execute that lot on
another host.

### Two-output DRM validation

Use a second copy of the prepared graphical Debian 13.7 guest. The
`start-dual-vm.sh` launcher uses QEMU 11 or later with two enabled VirtIO
scanouts, 1280×800 and 1024×768. In that guest's directory, provide
`dual.qcow2` with its backing files if applicable, `seed.iso`, and
`id_ed25519` as for the original guest. Copy `start-dual-vm.sh` into
the directory as `start-vm`. The launcher forwards SSH on port 22244.

```sh
python3 tests/systemd-vm/validate-vm.py \
    --vm-dir target/bubblewm-dual-vm --ssh-port 22244 --lot multihead
```

The `multihead` lot keeps the VM running and captures both DRM scanouts.
Each scenario uses a fresh native graphical session and Firefox profile.

- `fullscreen-dual` checks independent and simultaneous Firefox fullscreen,
  input and the launcher on the other output, and maximized-to-floating restore.
- `display-transfer` drags the same Firefox window in both directions and
  checks exact window and page geometry after exiting F11 on each destination.
- `display-hotplug` forces a real kernel connector reprobe using the VirtIO
  DRM connector's sysfs status. It checks output removal and addition, then
  verifies that Firefox stays usable on the remaining output.
- `display-lock` puts different content on each screen, locks, changes VT,
  and checks the images and window state after keyboard unlock.
- `display-mixed` selects a non-default primary and explicit output
  positions, exercises pointer input at 100% and 150%, and checks
  fullscreen and restoration in physical screenshots.

Use `--scenario` to select one test and `--debian-version` to select the
point release actually installed in the guest. The default matrix runs on
the original single-output guest.

### Debian package validation

Use a fresh disposable Debian cloud guest with SSH and QMP. Run
`apt-get update` inside it and give the validator the older and newer
packages. It tests install, login, logout, upgrade with an edited
conffile, and removal while a native session is active. It leaves the
guest's test account and console reservation available for inspection.
For a fresh guest configured with the two VirtIO scanouts described
above, install `firefox-esr` and `wayland-utils` and add
`--mixed-displays` to run the Firefox 100%/150% scenario using the
installed upgrade.

```sh
python3 tests/systemd-vm/validate-debian-package.py \
    --vm-dir target/bubblewm-package-vm --ssh-port 22245 \
    target/debian-package/bubblewm_0.1.0-1_amd64.deb \
    target/debian-package/bubblewm_0.1.0-2_amd64.deb
```
