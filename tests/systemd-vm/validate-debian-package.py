#!/usr/bin/env python3
"""Exercise two .deb revisions on a disposable, previously unconfigured Debian VM."""

from argparse import ArgumentParser
from pathlib import Path
import runpy
import secrets
import shlex
import subprocess
import sys
import tempfile
import time


HERE = Path(__file__).resolve().parent
runner = runpy.run_path(str(HERE / "validate-vm.py"))
Guest = runner["Guest"]
wait_for = runner["wait_for"]
UNIT = runner["UNIT"]


def package_metadata(path, field):
    return subprocess.check_output(["dpkg-deb", "-f", path, field], text=True).strip()


def validate(guest, output, first, upgrade, *, mixed_displays_port=None):
    first_version = package_metadata(first, "Version")
    upgrade_version = package_metadata(upgrade, "Version")
    assert all(package_metadata(path, "Package") == "bubblewm" for path in (first, upgrade))
    subprocess.run(["dpkg", "--compare-versions", first_version, "lt", upgrade_version], check=True)
    guest.start()
    (output / "debian-before.txt").write_text(guest.ssh("cat /etc/debian_version") + "\n")
    journal_start = guest.ssh("date +%s")
    conf = "/etc/bubblewm/greeter-2.conf"
    comment = "# VM validation local edit"
    guest.ssh("! dpkg-query -W bubblewm 2>/dev/null && ! getent passwd bubble-greeter "
              "&& ! getent passwd bubbletest && test ! -e /etc/bubblewm")
    if mixed_displays_port is not None:
        guest.ssh("command -v firefox-esr && command -v wayland-info")

    def screenshot(name):
        guest.qmp("screendump", {"filename": str(output / f"{name}.png"), "format": "png"})

    def apt(label, *args):
        command = "sudo env DEBIAN_FRONTEND=noninteractive apt-get -y " + shlex.join(args)
        with (output / f"{label}.log").open("wb") as log:
            child = subprocess.run([*guest.options, guest.address, command], stdout=log,
                                   stderr=subprocess.STDOUT, timeout=240)
        if child.returncode:
            raise RuntimeError(f"{label} failed, see {output / (label + '.log')}")

    def install(label, package, expected):
        remote = f"/var/tmp/{package.name}"
        with package.open("rb") as binary:
            subprocess.run([*guest.options, guest.address, f"cat > {shlex.quote(remote)}"],
                           stdin=binary, check=True, timeout=90)
        apt(label, "install", remote)
        assert guest.ssh("dpkg-query -W -f='${Version}' bubblewm") == expected

    def login(label):
        guest.idle()
        for key in password:
            guest.press(key)
            time.sleep(.10)
        guest.press("ret")

        def session():
            return guest.probe(
                "loginctl list-sessions --no-legend | awk '$3 == \"bubbletest\" && $4 == \"seat0\" {print $1}'")

        number = wait_for(session, "BubbleSession native logind session", seconds=30)
        assert number.isdecimal()
        scope = f"session-{number}.scope"
        pid = wait_for(lambda: guest.probe(
            "pid=$(pgrep -u bubbletest -x bubblewm) && "
            'sudo journalctl -b _PID="$pid" -q --no-pager --grep="BubbleWM DRM compositor is ready" '
            '| grep -q "BubbleWM DRM compositor is ready" && echo "$pid"'
        ), "native DRM compositor", seconds=30)
        assert guest.ssh(f"cat /proc/{pid}/cgroup").endswith("/" + scope)
        assert guest.ssh(f"loginctl show-session {number} -p Type --value") == "wayland"
        runtime = f"/run/user/{guest.ssh('id -u bubbletest')}"
        sockets = (f"{runtime}/wayland-bubblewm-{number}", f"{runtime}/bubblewm/control.sock")
        guest.ssh(" && ".join(f"sudo test -S {path}" for path in sockets))
        (output / f"{label}.log").write_text(f"PID {pid}\n{scope}\n" + "\n".join(sockets) + "\n")
        screenshot(label)
        return scope, sockets

    def clean(scope, sockets):
        wait_for(lambda: guest.probe(
            f"! systemctl is-active --quiet {scope} && "
            + " && ".join(f"sudo test ! -e {path}" for path in sockets)
            + " && ! pgrep -u bubbletest -x bubblewm >/dev/null && echo clean"
        ), "closed logind scope and removed sockets", seconds=35)

    password = secrets.token_hex(12)
    try:
        install("01-install", first, first_version)
        guest.ssh("getent passwd bubble-greeter | grep -q '/nologin$' && "
                  f"test \"$(systemctl is-enabled {UNIT})\" = disabled && "
                  f"! systemctl is-active --quiet {UNIT}")
        guest.ssh("sudo useradd -m -s /bin/bash bubbletest")
        guest.ssh("sudo chpasswd", data=f"bubbletest:{password}\n".encode())
        guest.ssh(f"sudo tee {conf} >/dev/null", data=b"BUBBLEWM_USERS=bubbletest\n")
        guest.ssh("sudo systemctl mask getty@tty2.service autovt@tty2.service")
        guest.ssh("sudo systemctl set-default graphical.target")
        guest.ssh(f"sudo systemctl enable --now {UNIT}")
        guest.idle()
        screenshot("02-first-greeter")
        scope, sockets = login("03-first-session")
        guest.press("meta_l", "shift", "esc")
        guest.idle()
        clean(scope, sockets)
        screenshot("04-after-logout")
        print(f"PASS install {first_version}, BubbleGreeter login and clean logout", flush=True)

        config = "/etc/bubblewm/session.toml"
        guest.ssh(f"sudo tee -a {config} >/dev/null", data=f"\n{comment}\n".encode())
        install("05-upgrade", upgrade, upgrade_version)
        assert comment in guest.ssh(f"cat {config}")
        assert guest.ssh(f"systemctl is-enabled {UNIT}") == "enabled"
        scope, sockets = login("06-upgraded-session")
        print(f"PASS upgrade {upgrade_version}, local config preserved, login works", flush=True)

        if mixed_displays_port is not None:
            guest.press("meta_l", "shift", "esc")
            guest.idle()
            clean(scope, sockets)
            with (output / "06-mixed-displays.log").open("wb") as log:
                subprocess.run([
                    sys.executable, HERE / "validate-vm.py",
                    "--vm-dir", guest.directory, "--ssh-port", str(mixed_displays_port),
                    "--debian-version", guest.expected_debian, "--installed",
                    "--scenario", "display-mixed", "--results-dir", output / "mixed-displays",
                ], stdout=log, stderr=subprocess.STDOUT, check=True, timeout=240)
            print(f"PASS installed {upgrade_version} on mixed 100% and 150% native outputs", flush=True)
            scope, sockets = login("06-before-removal")

        apt("07-remove", "remove", "bubblewm")
        clean(scope, sockets)
        guest.ssh(f"test ! -x /usr/bin/bubblewm && ! systemctl is-active --quiet {UNIT} && "
                  "test ! -e /etc/systemd/system/graphical.target.wants/bubblewm-session@2.service && "
                  f"grep -Fx {shlex.quote(comment)} {config}")
        apt("08-purge", "purge", "bubblewm")
        guest.ssh(f"test ! -e {config} && test -f {conf} && test ! -e /etc/pam.d/bubblewm && "
                  "test ! -e /etc/pam.d/bubblewm-greeter && ! dpkg-query -W bubblewm 2>/dev/null")
        print("PASS removal during active session, scope and sockets cleaned, purge removed packaged config",
              flush=True)
    finally:
        (output / "guest-journal.log").write_text(guest.probe(
            f"sudo journalctl -b --since=@{journal_start} --no-pager "
            f"-u {UNIT} -u systemd-logind.service -u 'bubblewm-guardian-*.service'") + "\n")
        (output / "debian-after.txt").write_text(guest.probe("cat /etc/debian_version") + "\n")


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--vm-dir", type=Path, required=True, help="fresh disposable Debian test VM")
    parser.add_argument("--ssh-port", type=int, required=True)
    parser.add_argument("--debian-version", default="13.7")
    parser.add_argument("--mixed-displays", action="store_true",
                        help="exercise the installed upgrade on two VirtIO outputs with Firefox and wayland-info")
    parser.add_argument("first", type=Path)
    parser.add_argument("upgrade", type=Path)
    args = parser.parse_args()
    directory = args.vm_dir.resolve()
    output = Path(tempfile.mkdtemp(prefix="package-", dir=directory)).resolve()
    print(f"Results: {output}", flush=True)
    with tempfile.TemporaryDirectory(prefix="bwm-package-") as temporary:
        guest = Guest(directory, Path(temporary), args.ssh_port, args.debian_version)
        try:
            validate(guest, output, args.first.resolve(), args.upgrade.resolve(),
                     mixed_displays_port=args.ssh_port if args.mixed_displays else None)
        finally:
            guest.close()


if __name__ == "__main__":
    main()
