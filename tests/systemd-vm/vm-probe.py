#!/usr/bin/python3
"""Fault hooks for the graphical test VM. Installed transiently by vm-fixtures.sh."""

import ctypes
import json
import os
from pathlib import Path
import pwd
import signal
import socket
import subprocess
import sys
import time


def log(tag, message):
    subprocess.run(["/usr/bin/logger", "-t", tag, "--", message], check=True)


def process_scope():
    return Path("/proc/self/cgroup").read_text().strip().split(":", 2)[2]


def pause_pam(directory, phase):
    if os.environ.get("PAM_USER") != "bubbletest" or os.environ.get("PAM_TYPE") != phase:
        return
    cgroup = process_scope()
    unit = cgroup.rsplit("/", 1)[-1]
    info = {"pam_type": phase, "worker": os.getppid(), "hook": os.getpid(), "cgroup": cgroup}
    if phase != "auth":
        if not unit.startswith("session-") or not unit.endswith(".scope"):
            raise RuntimeError(f"PAM hook outside its expected scope: {cgroup}")
        info.update(session=unit.removeprefix("session-").removesuffix(".scope"), scope=unit)
    if phase == "close_session":
        # The reset scenario deliberately carries stale paths into the running
        # PAM close hook even if the compositor already cleaned up normally.
        stale_sockets(directory, unit)
    info["armed_monotonic_us"] = time.monotonic_ns() // 1000
    marker = directory / "ready.new"
    marker.write_text(json.dumps(info))
    marker.replace(directory / "ready.json")
    time.sleep(25)


def pam_resource(directory, tag, mode):
    if os.environ.get("PAM_USER") != "bubbletest":
        return
    phase = os.environ["PAM_TYPE"]
    if phase == "open_session":
        cgroup = process_scope()
        scope = cgroup.rsplit("/", 1)[-1]
        if not scope.startswith("session-") or not scope.endswith(".scope"):
            raise RuntimeError(f"PAM fixture outside a logind scope: {cgroup}")
        session = scope.removeprefix("session-").removesuffix(".scope")
        user = pwd.getpwnam("bubbletest")
        child = subprocess.Popen(
            ["/usr/bin/sleep", "180"], start_new_session=True, user=user.pw_uid,
            group=user.pw_gid, extra_groups=[], stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        for entry, value in {"session": session, "child": child.pid, "cgroup": cgroup}.items():
            (directory / entry).write_text(f"{value}\n")
        if mode == "open-failure":
            (directory / "lease").touch()
            log(tag, f"resource created for session {session}; child={child.pid}")
        elif mode == "close-failure":
            log(tag, f"open_session succeeded for {session}; child={child.pid}")
    elif phase == "close_session":
        if mode == "open-failure":
            (directory / "lease").unlink()
            (directory / "closed").touch()
            log(tag, "resource released")
        elif mode == "close-failure":
            session = (directory / "session").read_text().strip()
            stale_sockets(directory, f"session-{session}.scope")
            log(tag, "close_session injected failure")
            sys.exit(42)
        else:
            log(tag, "close_session completed normally")


def stale_sockets(directory, scope):
    user = pwd.getpwnam("bubbletest")
    runtime = Path("/run/user") / str(user.pw_uid)
    ipc = runtime / "bubblewm"
    ipc.mkdir(exist_ok=True, mode=0o700)
    os.chown(ipc, user.pw_uid, user.pw_gid)
    display = runtime / ("wayland-bubblewm-" + scope.removeprefix("session-").removesuffix(".scope"))
    for path in (display, ipc / "control.sock"):
        if not path.exists():
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(path))
            os.chown(path, user.pw_uid, user.pw_gid)
    lock = Path(str(display) + ".lock")
    lock.touch(exist_ok=True)
    os.chown(lock, user.pw_uid, user.pw_gid)
    (directory / "stale-ready").touch()


def systemctl(directory, tag, real, mode, arguments):
    arm = directory / "armed-scope"
    if len(arguments) == 3 and arguments[:2] == ["--no-block", "stop"] and arm.is_file():
        scope = arm.read_text().strip()
        if arguments[-1] == scope:
            owner = os.getppid()
            if mode == "once":
                role = "supervisor"
                identity = f"supervisor PID={owner}"
                (directory / "failed-scope").write_text(f"{scope}\n")
                arm.unlink()
            elif str(owner) == (directory / "supervisor").read_text().strip():
                role = "supervisor"
            elif str(owner) == (directory / "guardian").read_text().strip():
                role = "guardian"
            else:
                role = "resume"
            if role == "supervisor":
                stale_sockets(directory, scope)
            if mode != "once":
                identity = f"role={role}; owner PID={owner}"
            child = (directory / "child").read_text().strip()
            log(tag, f"simulated StopUnit failure for {scope}; {identity}; residual child PID={child}")
            sys.exit(42)
    os.execv(real, [real, *arguments])


def trace_worker(pid):
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p]
    libc.ptrace.restype = ctypes.c_long
    if libc.ptrace(16, pid, None, None) == -1:  # PTRACE_ATTACH
        raise OSError(ctypes.get_errno(), "PTRACE_ATTACH")
    _, stopped = os.waitpid(pid, 0)
    if not os.WIFSTOPPED(stopped):
        raise RuntimeError(f"Worker {pid} did not enter a ptrace stop")
    print(f"Worker {pid} held in ptrace-stop", flush=True)
    _, status = os.waitpid(pid, 0)
    if not os.WIFSIGNALED(status) or os.WTERMSIG(status) != signal.SIGKILL:
        raise RuntimeError(f"Unexpected wait status for worker {pid}: {status}")
    print(f"Worker {pid} exited on signal {os.WTERMSIG(status)}", flush=True)


if __name__ == "__main__":
    action, *args = sys.argv[1:]
    if action == "pause":
        pause_pam(Path(args[0]), args[1])
    elif action == "resource":
        pam_resource(Path(args[0]), *args[1:])
    elif action == "reject-open":
        if os.environ.get("PAM_USER") == "bubbletest":
            log("bubblewm-vm-pam", "injecting failure in open_session")
            sys.exit(42)
    elif action == "systemctl":
        systemctl(Path(args[0]), *args[1:4], args[4:])
    elif action == "trace":
        trace_worker(int(args[0]))
    elif action == "stale":
        stale_sockets(Path(args[0]), args[1])
    else:
        sys.exit(f"Unexpected VM probe action: {action}")
