#!/usr/bin/env python3
"""Run the existing BubbleWM end-to-end scenarios on a prepared Debian VM."""

import argparse
import ast
from contextlib import ExitStack
import dataclasses
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import socket
import subprocess as sp
import sys
import tarfile
import tempfile
import time


HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
UNIT = "bubblewm-session@2.service"
BOOT_ID = "cat /proc/sys/kernel/random/boot_id"
DEBIAN_VERSION = "13.7"
BINARIES = {
    "bubblewm": "/usr/bin/bubblewm",
    "bubblewm-session": "/usr/bin/bubblewm-session",
    "bubblewm-session-worker": "/usr/libexec/bubblewm-session-worker",
    "bubblewm-greeter": "/usr/libexec/bubblewm-greeter",
    "bubblewm-config": "/usr/bin/bubblewm-config",
}
SESSION = (
    "greeter", "crash", "sockets-reconnect", "worker-crash", "pam-stall",
    "exec-failure", "pam-open-failure", "pam-close-failure", "scope-stop-failure",
    "dual-scope-stop", "guardian-crash", "guardian-supervisor-crash",
)
COLD = (
    "boot", "hard-reset-during-cleanup", "hard-reset-active-session",
    "hard-reset-pam-auth", "hard-reset-pam-open", "hard-reset-pam-close",
    "hard-reset-compositor-start", "hard-reset-compositor-stop",
    "hard-reset-greeter-start", "hard-reset-greeter-stop",
)
GRAPHICS = (
    "fullscreen-native", "fullscreen-maximized", "fullscreen-video",
    "fullscreen-video-windowed", "fullscreen-video-windowed-native",
    "fullscreen-video-windowed-native-exit", "fullscreen-video-maximized-native-exit",
    "fullscreen-video-maximized-native-restore", "fullscreen-video-maximized-native-repeat",
    "fullscreen-video-maximized-native-varied", "fullscreen-video-maximized-native-alternating",
    "fullscreen-video-maximized-native-alternating-varied", "fullscreen-video-maximized-native-stacked",
    "fullscreen-video-maximized-native-stacked-inverse",
)
PAM = ("pam-policy-yes", "pam-policy-no")
DISPLAY_LIFECYCLE = ("display-transfer", "display-hotplug", "display-lock", "display-mixed")
MULTIHEAD = ("fullscreen-dual", *DISPLAY_LIFECYCLE)
LOTS = {"graphics": GRAPHICS, "multihead": MULTIHEAD, "session": SESSION, "cold": COLD, "pam": PAM}


class VMError(RuntimeError):
    pass


def wait_for(probe, label, seconds=90):
    start = time.monotonic()
    while time.monotonic() - start < seconds:
        if value := probe():
            return value
        time.sleep(0.5)
    raise VMError(f"Timeout: {label}")


def run_checked(argv, **kwargs):
    child = sp.run(argv, stdout=sp.PIPE, stderr=sp.PIPE, **kwargs)
    if child.returncode:
        raise VMError(child.stderr.decode(errors="replace").strip() or
                      f"{argv[0]} exited with status {child.returncode}")
    return child.stdout.decode(errors="replace").strip()


class Guest:
    def __init__(self, directory, temporary, port, expected_debian=DEBIAN_VERSION):
        self.directory = directory
        self.expected_debian = expected_debian
        self.control = temporary / f"ssh-{port}"
        self.qmp_path = temporary / f"qmp-{port}"
        self.qmp_path.symlink_to(directory / "qmp.sock")
        self.fixture_script = (HERE / "vm-fixtures.sh").read_bytes()
        self.options = [
            "ssh", "-i", str(directory / "id_ed25519"), "-o", "IdentitiesOnly=yes",
            "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new",
            "-o", f"UserKnownHostsFile={directory / 'known_hosts'}",
            "-o", "ConnectTimeout=4", "-o", "ServerAliveInterval=3",
            "-o", "ServerAliveCountMax=2", "-o", "ControlMaster=auto",
            "-o", "ControlPersist=180", "-S", str(self.control), "-p", str(port),
        ]
        self.address = "debian@127.0.0.1"

    def ssh(self, command, *, data=None, timeout=20):
        return run_checked([*self.options, self.address, command], input=data, timeout=timeout)

    def probe(self, command):
        try:
            return self.ssh(command, timeout=9)
        except (VMError, sp.TimeoutExpired):
            return ""

    def close(self):
        if self.control.exists():
            sp.run([*self.options, "-O", "exit", self.address], capture_output=True, timeout=8)

    def qmp_active(self):
        address = str(self.qmp_path)
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(4)
            try:
                client.connect(address)
            except (FileNotFoundError, ConnectionRefusedError):
                return False
            with client.makefile("rb") as stream:
                if "QMP" not in json.loads(stream.readline()):
                    raise VMError(f"Invalid QMP greeting at {address}")
        return True

    def qmp(self, command, arguments=None):
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(10)
            client.connect(str(self.qmp_path))
            with client.makefile("rwb") as stream:
                if "QMP" not in json.loads(stream.readline()):
                    raise VMError("Invalid QMP greeting")

                def execute(request):
                    stream.write(json.dumps(request).encode() + b"\n")
                    stream.flush()
                    for line in stream:
                        response = json.loads(line)
                        if "error" in response:
                            raise VMError(str(response["error"]))
                        if "return" in response:
                            return response["return"]
                    raise VMError("QMP closed before responding")

                execute({"execute": "qmp_capabilities"})
                return execute({"execute": command, "arguments": arguments or {}})

    def reset_pointer(self):
        self.qmp("input-send-event", {"events": [
            {"type": "btn", "data": {"button": button, "down": False}}
            for button in ("left", "right", "middle")
        ] + [
            {"type": "abs", "data": {"axis": axis, "value": 1500}}
            for axis in ("x", "y")
        ]})

    def press(self, *keys):
        self.qmp("send-key", {
            "keys": [{"type": "qcode", "data": key} for key in keys],
            "hold-time": 40,
        })

    def start(self):
        if not self.qmp_active():
            pid_file = self.directory / "qemu.pid"
            if pid_file.exists():
                try:
                    os.kill(int(pid_file.read_text()), 0)
                except ProcessLookupError:
                    pass
                else:
                    raise VMError(f"QEMU PID still alive without QMP: {pid_file}")
            (self.directory / "qmp.sock").unlink(missing_ok=True)
            run_checked([str(self.directory / "start-vm")], timeout=30)
        wait_for(lambda: self.probe(BOOT_ID), "Debian SSH")
        self.check_debian(self.ssh("cat /etc/debian_version"))
        self.ssh("sudo -n true")

    def check_debian(self, version):
        if version != self.expected_debian:
            raise VMError(f"Expected Debian {self.expected_debian}, got {version}")

    def wrapper(self, path):
        path.write_text("#!/bin/sh\nexec " + shlex.join([*self.options, self.address]) + ' "$@"\n')
        path.chmod(0o700)

    def fixture(self, action, name, output, shadow_backup=""):
        command = (shlex.join(["sudo", "-n", "bash", "-s", "--", action, name])
                   + ' "$HOME/.cache/bubblewm-vm/fixtures" ' + shlex.quote(shadow_backup))
        with output.open("ab") as log:
            exec_logged([*self.options, self.address, command], log,
                        data=self.fixture_script, timeout=95)

    def idle(self):
        return wait_for(lambda: self.probe(
            f"systemctl is-active --quiet {UNIT} && "
            "pid=$(pgrep -u bubble-greeter -f '^/usr/libexec/bubblewm-greeter ' | head -n1) && "
            'test -n "$pid" && test "$(cat /sys/class/tty/tty0/active)" = tty2 && '
            'sudo journalctl -b _PID="$pid" -q --no-pager --grep="BubbleGreeter is ready" '
            "| grep -q 'BubbleGreeter is ready' && "
            "uid=$(id -u bubbletest) && "
            "test -z \"$(loginctl list-sessions --no-legend | awk '$3 == \"bubbletest\" && $4 == \"seat0\"')\" && "
            "! ps -u bubbletest -o stat=,comm= | awk '$1 !~ /^Z/ && $2 !~ /^(systemd|\\(sd-pam\\))$/ {found=1} END {exit !found}' && "
            "sudo test ! -e /run/bubblewm/tty2.pending && "
            "sudo test -f /run/bubblewm/tty2.lock && "
            "sudo flock -n /run/bubblewm/tty2.lock true && "
            "guardians=$(systemctl list-units 'bubblewm-guardian-*.service' "
            '--state=active,activating,deactivating --no-legend --plain) && test -z "$guardians" && '
            'test -z "$(sudo find /run/user/$uid -maxdepth 2 '
            "\\( -name 'wayland-bubblewm-*' -o -path '*/bubblewm/control.sock' \\) -print 2>/dev/null)\" && echo clean"
        ), "clean BubbleGreeter on tty2", seconds=25)


def exec_logged(argv, log, *, timeout, data=None, env=None, cwd=None):
    # A new group lets us stop the scenario and its local children on timeout.
    with sp.Popen(argv, stdin=sp.PIPE if data is not None else sp.DEVNULL,
                  stdout=log, stderr=sp.STDOUT, start_new_session=True,
                  env=env, cwd=cwd) as child:
        try:
            child.communicate(data, timeout=timeout)
        except (sp.TimeoutExpired, KeyboardInterrupt):
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
            raise
        if child.returncode:
            raise VMError(f"{Path(argv[0]).name} exited with status {child.returncode}")


def source_snapshot():
    paths = sp.check_output([
        "git", "ls-files", "-cz", "-oz", "--exclude-standard",
    ], cwd=REPO).split(b"\0")
    source_roots = {"src", "assets", ".cargo", "vendor", "bubble-greeter", "bubble-ipc", "bubblepanel"}
    snapshot = {}
    for name in sorted(set(os.fsdecode(path) for path in paths if path)):
        path = REPO / name
        if not path.is_file():
            continue
        if path.suffix == ".md":
            continue
        if name.split("/")[0] in source_roots or name in {
            "Cargo.toml", "Cargo.lock", "build.rs", "rust-toolchain", "rust-toolchain.toml",
        }:
            snapshot[name] = path.read_bytes()
    return snapshot


def archive(files):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as bundle:
        for name, contents in files.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(contents)
            bundle.addfile(entry, io.BytesIO(contents))
    return buffer.getvalue()


def build(guest, log_path):
    snapshot = source_snapshot()
    wanted = {name: hashlib.sha256(data).hexdigest() for name, data in snapshot.items()}
    stored = guest.ssh('cat "$HOME/.cache/bubblewm-vm/sources.json" 2>/dev/null || printf "{}"')
    previous = json.loads(stored)
    changed = {name for name in previous.keys() | wanted.keys() if previous.get(name) != wanted.get(name)}
    if changed:
        # Sync into a stable source path, writing only changed files to preserve Cargo fingerprints.
        payload = {name: snapshot[name] for name in changed if name in snapshot}
        payload[".vm-generations.json"] = json.dumps({"files": wanted, "removed": sorted(previous.keys() - wanted.keys())}).encode()
        guest.ssh(
            'set -e; directory="$HOME/.cache/bubblewm-vm"; mkdir -p "$directory"; '
            'pending=$(mktemp "$directory/update-XXXXXX"); cat > "$pending"; '
            'mv "$pending" "$directory/update.tar.gz"',
            data=archive(payload), timeout=60,
        )
    script = (HERE / "vm-build.sh").read_bytes()
    with log_path.open("wb") as log:
        log.write(f"Changed source paths: {len(changed)}\n".encode())
        log.flush()
        exec_logged([*guest.options, guest.address, "bash -s"], log, data=script, timeout=1800)


def original_script(fixtures, name):
    if name in MULTIHEAD:
        entrypoint = "lifecycle.py" if name in DISPLAY_LIFECYCLE else "run.py"
        return HERE / "scenarios" / "fullscreen-dual" / entrypoint
    return fixtures / (f"{name}/run.py" if name in GRAPHICS else f"{name}-e2e.py")


def unclassified_scripts(fixtures):
    known = {original_script(fixtures, name) for name in SESSION + COLD + GRAPHICS}
    local = set(fixtures.glob("*-e2e.py")) | set(fixtures.glob("fullscreen*/run.py"))
    return {f"unclassified-{index}": path for index, path in enumerate(sorted(local - known), 1)}


def stage_scenario(root, guest, fixtures, name):
    root.mkdir()
    guest.wrapper(root / "ssh-vm")
    for filename in ("qmp.sock", "qemu.pid"):
        (root / filename).symlink_to(guest.directory / filename)
    original = original_script(fixtures, name)
    if name in GRAPHICS + MULTIHEAD:
        directory = root / name
        directory.mkdir()
        for item in original.parent.iterdir():
            if item.is_file() and item.suffix in {".py", ".html", ".webm"}:
                shutil.copyfile(item, directory / item.name)
    else:
        directory = root
    script = directory / original.name
    if not script.exists():
        shutil.copyfile(original, script)
    if name in {"greeter", "boot", "crash"}:
        # Archived early scenarios predate per-logind-session Wayland names.
        # Migrate only the test user's display, not the control socket or the
        # unrelated wayland-1 used by the later socket isolation scenarios.
        contents = script.read_text()
        awk = shlex.quote('$3 == "bubbletest" && $4 == "seat0" {print $1}')
        display = f"WAYLAND_DISPLAY=wayland-bubblewm-$(loginctl list-sessions --no-legend | awk {awk})"
        # The archived scripts embed this assignment in single-quoted Python source.
        contents = contents.replace("WAYLAND_DISPLAY=wayland-1",
                                    display.replace("'", "\\'"))
        old_wayland = "/{uid}/wayland-1" in contents
        contents = contents.replace("/{uid}/wayland-1", "/{uid}/wayland-bubblewm-{session}")
        if name == "crash" and old_wayland:
            # The early scenario expected old sockets to remain after a
            # compositor crash. Cover the same reconnection with explicit
            # stale paths after checking the current cleanup behavior.
            anchor = "                stale = sockets\n"
            replacement = (
                '                assert all(ssh(f"sudo test ! -e {shlex.quote(path)} && echo clean") == "clean" for path in sockets)\n'
                """                ssh(f'sudo python3 "$HOME/.cache/bubblewm-vm/fixtures/vm-probe.py" stale /var/lib/bubblewm-vm-validation {scope}')\n"""
                + anchor
            )
            if contents.count(anchor) != 1:
                raise VMError("The archived crash stale-socket checkpoint has changed")
            contents = contents.replace(anchor, replacement)
        if name == "greeter" and "$runtime/wayland-1" in contents:
            contents = contents.replace(
                "ssh('runtime=/run/user/$(id -u bubbletest);",
                "ssh(f'runtime=/run/user/$(id -u bubbletest);",
            ).replace("$runtime/wayland-1", '$runtime/wayland-bubblewm-{properties["Scope"][8:-6]}')
        compile(contents, str(script), "exec")
        script.write_text(contents)
    if name in {"dual-scope-stop", "guardian-crash", "guardian-supervisor-crash", "hard-reset-during-cleanup"}:
        # A stream handed over to another PID can end on a pid-change fragment.
        # Join and test that final message as well.
        contents = script.read_text()
        anchor = "            first = None\n    return output"
        if contents.count(anchor) == 1:
            contents = contents.replace(anchor, """            first = None
    if first is not None and re.search(pattern, message := " ".join(parts)):
        first["MESSAGE"] = message
        output.append(first)
    return output""")
            compile(contents, str(script), "exec")
            script.write_text(contents)
    return script


@dataclasses.dataclass
class Result:
    name: str
    lot: str
    status: str = "blocked"
    error: str = ""
    boot_before: str = ""
    boot_after: str = ""
    debian_before: str = ""
    debian_after: str = ""
    seconds: float = 0
    checkpoints: list[str] = dataclasses.field(default_factory=list)


def journal(guest, output, newer_than, boot):
    command = (
        f"sudo journalctl --no-pager -o short-precise --since={shlex.quote('@' + newer_than)} "
        f"_BOOT_ID={shlex.quote(boot.replace('-', ''))}"
    )
    with output.open("wb") as log:
        exec_logged([*guest.options, guest.address, command], log, timeout=40)


def install_guest_fixtures(guest):
    files = ("vm-probe.py", "vm-pause.c")
    guest.ssh('directory="$HOME/.cache/bubblewm-vm/fixtures"; mkdir -p "$directory" && tar xzf - -C "$directory"',
              data=archive({name: (HERE / name).read_bytes() for name in files}))


def archived_shadow_backup(script):
    for entry in ast.parse(script.read_bytes(), filename=str(script)).body:
        if isinstance(entry, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "SHADOW_BACKUP" for target in entry.targets
        ):
            value = ast.literal_eval(entry.value)
            if not isinstance(value, str) or not value.startswith("/run/bubblewm-") or \
                    Path(value).parent != Path("/run"):
                raise VMError("Unexpected legacy shadow backup location")
            return value
    return ""


def graphical_case(guest, temporary, fixtures, output, result):
    name = result.name
    root = temporary / "case"
    fixture_log = output / "fixture.log"
    prepare_attempted = False
    started = time.monotonic()
    problems = []
    try:
        # boot-e2e intentionally ends with the service stopped. Starting an already
        # running unit is a no-op, and no reboot happens at a scenario boundary.
        guest.ssh(f"sudo systemctl start {UNIT}")
        guest.idle()
        # A failed scenario can stop after entering a password without
        # submitting it. Escape clears the greeter's input buffer.
        guest.press("esc")
        result.boot_before = guest.ssh(BOOT_ID)
        result.debian_before = guest.ssh("cat /etc/debian_version")
        guest.check_debian(result.debian_before)
        started_at = guest.ssh("date +%s")
        script = stage_scenario(root, guest, fixtures, name)
        if name in GRAPHICS + MULTIHEAD:
            guest.reset_pointer()
        prepare_attempted = True
        if name.startswith("hard-reset-"):
            guest.ssh("sudo journalctl --flush")
        guest.fixture("prepare", name, fixture_log, archived_shadow_backup(script))
        env = os.environ.copy()
        env.pop("PYTHONOPTIMIZE", None)
        result.status = "failed"
        with (output / "scenario.log").open("wb") as log:
            arguments = [name] if name in DISPLAY_LIFECYCLE else []
            exec_logged([sys.executable, "-u", str(script), *arguments], log, timeout=320,
                        env=env, cwd=script.parent)
        result.status = "passed"
    except (OSError, VMError, sp.TimeoutExpired, SyntaxError, ValueError) as error:
        problems.append(str(error))
    finally:
        if prepare_attempted:
            if result.status != "passed":
                try:
                    guest.qmp("screendump", {"filename": str(output / "failure.ppm")})
                except (OSError, VMError, ValueError) as error:
                    problems.append(f"Failure screenshot: {error}")
            try:
                result.boot_after = wait_for(lambda: guest.probe(BOOT_ID), "SSH after scenario", seconds=65)
                journal(guest, output / "guest-journal.log", started_at, result.boot_before)
                if result.boot_after != result.boot_before:
                    journal(guest, output / "guest-after-reboot.log", started_at, result.boot_after)
                if (result.boot_after != result.boot_before) != (name in COLD):
                    problems.append("Boot ID did not match the scenario's reboot policy")
                result.debian_after = guest.ssh("cat /etc/debian_version")
                guest.check_debian(result.debian_after)
            except (OSError, VMError, sp.TimeoutExpired) as error:
                problems.append(f"Evidence: {error}")
            try:
                if result.status == "failed" and guest.probe("pgrep -u bubbletest -x bubblewm"):
                    # Preserve the failure evidence first, then attempt the
                    # normal logout shortcut. Never delete suspected stale sockets.
                    guest.press("meta_l", "shift", "esc")
                    wait_for(lambda: guest.probe(
                        "if ! pgrep -u bubbletest -x bubblewm >/dev/null; then echo gone; fi"
                    ), "test user's compositor exited", seconds=15)
            except (OSError, VMError, sp.TimeoutExpired) as error:
                problems.append(f"Logout: {error}")
            try:
                guest.fixture("restore", name, fixture_log)
                guest.ssh(f"sudo systemctl start {UNIT}")
                guest.idle()
            except (OSError, VMError, sp.TimeoutExpired) as error:
                problems.append(f"Isolation: {error}")
        if root.exists():
            for filename in ("qmp.sock", "qemu.pid", "ssh-vm"):
                (root / filename).unlink(missing_ok=True)
            shutil.move(root, output / "artifacts")
        result.seconds = round(time.monotonic() - started, 2)
    if problems:
        if result.status == "passed":
            result.status = "failed"
        result.error = "; ".join(problems)
    return result


def policy_case(guest, output, result):
    """Use a separate disposable guest to preserve the graphical image's PAM stack."""
    name = result.name
    policy = name.rsplit("-", 1)[-1]
    started = time.monotonic()
    try:
        guest.start()
        guest.ssh("sudo test ! -e /etc/pam.d/bubblewm")
        result.boot_before = guest.ssh(BOOT_ID)
        result.debian_before = guest.ssh("cat /etc/debian_version")
        expected = "true" if policy == "yes" else "false"
        # Explicitly boot each policy from a fresh guest system session.
        guest.ssh("sudo install -d /etc/systemd/logind.conf.d && "
                  f"printf '[Login]\\nKillUserProcesses={policy}\\n' | "
                  "sudo tee /etc/systemd/logind.conf.d/95-bubblewm-pam-probe.conf >/dev/null")
        guest.ssh("sudo systemctl --no-block reboot")
        guest.close()
        result.boot_after = wait_for(
            lambda: (boot := guest.probe(BOOT_ID)) and boot != result.boot_before and boot,
            f"Debian reboot with KillUserProcesses={policy}",
        )
        result.debian_after = guest.ssh("cat /etc/debian_version")
        guest.check_debian(result.debian_after)
        property_value = wait_for(lambda: guest.probe(
            "busctl get-property org.freedesktop.login1 /org/freedesktop/login1 "
            "org.freedesktop.login1.Manager KillUserProcesses"), "effective logind policy")
        if property_value != f"b {expected}":
            raise VMError(f"Effective logind policy differs from {policy}: {property_value}")
        files = ["tests/systemd-vm/run-debian.sh", "tests/systemd-vm/pam-session-probe.c",
                 "packaging/pam/bubblewm.debian"]
        guest.ssh('install -d "$HOME/bubblewm-pam-probe"; tar xzf - -C "$HOME/bubblewm-pam-probe"',
                  data=archive({name: (REPO / name).read_bytes() for name in files}))
        result.status = "failed"
        with (output / "scenario.log").open("wb") as log:
            exec_logged([*guest.options, guest.address,
                         f'sudo systemd-run --wait --collect --unit=bubblewm-{name} '
                         "-p StandardInput=tty-force -p TTYPath=/dev/tty1 "
                         "-p StandardOutput=journal -p StandardError=journal "
                         f'-E BUBBLEWM_EXPECT_KILL_USER_PROCESSES={policy} '
                         'sh "$HOME/bubblewm-pam-probe/tests/systemd-vm/run-debian.sh"'],
                        log, timeout=900)
        result.status = "passed"
    except (OSError, VMError, sp.TimeoutExpired) as error:
        result.error = str(error)
    finally:
        if result.boot_after:
            try:
                (output / "guest-journal.log").write_text(guest.ssh(
                    f"sudo journalctl -b --no-pager -u bubblewm-{name}", timeout=45) + "\n")
            except (OSError, VMError, sp.TimeoutExpired) as error:
                result.status = "failed"
                result.error += f"; Evidence: {error}"
        result.seconds = round(time.monotonic() - started, 2)
    return result


def write_json(path, value):
    pending = path.with_suffix(".new")
    pending.write_text(json.dumps(value, indent=2) + "\n")
    pending.replace(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vm-dir", type=Path, default=REPO / "target/bubblesession-vm")
    parser.add_argument("--ssh-port", type=int, default=22242, help="forwarded SSH port of --vm-dir")
    parser.add_argument("--debian-version", default=DEBIAN_VERSION,
                        help="expected Debian 13 point release of the graphical guest")
    parser.add_argument("--fixtures-dir", type=Path, help="defaults to --vm-dir")
    parser.add_argument("--pam-vm-dir", type=Path, help="separate disposable VM, SSH port 22243")
    parser.add_argument("--results-dir", type=Path)
    parser.add_argument("--lot", choices=LOTS, action="append")
    parser.add_argument("--scenario", choices=SESSION + COLD + GRAPHICS + MULTIHEAD + PAM, action="append")
    parser.add_argument("--installed", action="store_true", help="validate binaries already deployed on the VM")
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args()
    if not re.fullmatch(r"13\.\d+", args.debian_version):
        parser.error("--debian-version must name a Debian 13 point release")
    vm_dir = args.vm_dir.resolve()
    fixtures = (args.fixtures_dir or vm_dir).resolve()
    scheduled = [(lot, name) for lot, names in LOTS.items() for name in names
                 if lot in (args.lot or []) or name in (args.scenario or [])
                 or (lot != "multihead" and not (args.lot or args.scenario))]
    unclassified = unclassified_scripts(fixtures) if not (args.lot or args.scenario) else {}
    scheduled.extend(("inventory", name) for name in unclassified)

    def available(lot, name):
        if lot == "inventory":
            return False
        if lot == "pam":
            return bool(args.pam_vm_dir and (args.pam_vm_dir / "start-vm").is_file())
        return original_script(fixtures, name).is_file()

    if args.list:
        for lot, name in scheduled:
            label = "available" if available(lot, name) else "missing prerequisite"
            if lot == "inventory":
                label = f"needs classification: {unclassified[name]}"
            print(f"{lot:10} {name:55} {label}")
        return 0 if all(available(lot, name) for lot, name in scheduled) else 1

    results_parent = (args.results_dir or vm_dir / "validation").resolve()
    results_parent.mkdir(parents=True, exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix=time.strftime("%Y%m%d-%H%M%S-"), dir=results_parent))
    print(f"Results: {output}", flush=True)
    results = [Result(name, lot, status="pending") for lot, name in scheduled]
    overall_start = time.monotonic()

    def summarize():
        write_json(output / "summary.json", {
            "debian": args.debian_version, "expected_debian": args.debian_version,
            "installed_mode": args.installed,
            "seconds": round(time.monotonic() - overall_start, 2),
            "results": [dataclasses.asdict(result) for result in results],
        })

    summarize()
    pam_dir = args.pam_vm_dir.resolve() if args.pam_vm_dir else None
    if pam_dir == vm_dir:
        parser.error("--pam-vm-dir must be separate from --vm-dir")
    has_graphical = any(lot in {"graphics", "multihead", "session", "cold"} and available(lot, name)
                        for lot, name in scheduled)
    has_pam = any(lot == "pam" and available(lot, name) for lot, name in scheduled)
    if has_graphical and has_pam and args.ssh_port == 22243:
        parser.error("the graphical and PAM guests must have different SSH ports")
    with ExitStack() as stack:
        local = stack.enter_context(tempfile.TemporaryDirectory(prefix="bwm-vm-"))
        temporary = Path(local)
        guest = Guest(vm_dir, temporary, args.ssh_port, args.debian_version)
        pam = Guest(pam_dir, temporary, 22243) if pam_dir and has_pam else None
        guests = ([guest] if has_graphical else []) + ([pam] if pam else [])
        for connection in guests:
            path = connection.directory / ".validation.lock"
            lock = stack.enter_context(path.open("a"))
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise VMError(f"Another validation owns {path}") from error
        guest_error = ""
        try:
            if has_graphical:
                try:
                    guest.start()
                    guest.ssh(f"sudo systemctl start {UNIT}")
                    guest.idle()
                    install_guest_fixtures(guest)
                    if not args.installed:
                        build(guest, output / "build.log")
                    if "cold" in {lot for lot, _ in scheduled}:
                        guest.ssh("sudo install -d /var/log/journal; sudo systemd-tmpfiles --create --prefix /var/log/journal; sudo journalctl --flush")
                except (OSError, VMError, sp.TimeoutExpired, ValueError) as error:
                    guest_error = str(error)
            for result in results:
                lot, name = result.lot, result.name
                result.status = "blocked"
                case_output = output / name
                case_output.mkdir()
                if lot == "inventory":
                    result.error = f"Local scenario needs lot and reboot policy: {unclassified[name]}"
                elif lot == "pam" and pam:
                    policy_case(pam, case_output, result)
                elif lot == "pam":
                    result.error = "Requires --pam-vm-dir pointing to a separate disposable Debian guest"
                elif not original_script(fixtures, name).is_file():
                    result.error = f"Missing scenario: {original_script(fixtures, name)}"
                elif guest_error:
                    result.error = guest_error
                else:
                    graphical_case(guest, temporary, fixtures, case_output, result)
                for log_name in ("scenario.log", "guest-journal.log" if lot == "pam" else ""):
                    if log_name and (log_path := case_output / log_name).is_file():
                        with log_path.open(errors="replace") as log:
                            for line in log:
                                if line.startswith("PASS"):
                                    result.checkpoints.append(line.strip())
                                elif lot == "pam" and ": PASS:" in line:
                                    result.checkpoints.append(line.split(": PASS:", 1)[1].strip())
                print(f"{result.status.upper():7} {name} ({result.seconds:.1f}s) {result.error}", flush=True)
                write_json(case_output / "result.json", dataclasses.asdict(result))
                summarize()
        finally:
            summarize()
            for connection in guests:
                connection.close()
    return 0 if all(result.status == "passed" for result in results) else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (VMError, OSError, sp.TimeoutExpired) as error:
        sys.exit(str(error))
