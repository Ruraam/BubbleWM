"""Exercise Firefox fullscreen on two independent native DRM scanouts."""

import json
from pathlib import Path
import re
import secrets
import shlex
import socket
import subprocess
import time

from PIL import Image, ImageChops

OUT = Path(__file__).resolve().parent
VM = OUT.parent
USER = "bubbletest"
HEADS = ("A", "B")
SIZES = {"A": (1280, 800), "B": (1024, 768)}
DEFAULT_LAYOUT = {"A": (0, 0, 1280, 800), "B": (1280, 0, 1024, 768)}
layout = DEFAULT_LAYOUT.copy()
COLORS = {"A": (22, 191, 108), "B": (178, 69, 191)}
BAR_HEIGHT = 50
LOGO = (45, 5, 115, 45)
LOGO_ACCENT = bytes((34, 211, 238))
LIFECYCLE_LOG = "/var/tmp/bubblewm-vm-display-firefox.log"


def ssh(command, data=None, *, check=True):
    result = subprocess.run([VM / "ssh-vm", command], input=data, capture_output=True, timeout=20)
    if check and result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace").strip() or command)
    return result.stdout.decode(errors="replace").strip() if result.returncode == 0 else ""


def wait_for(probe, description, seconds=25):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if result := probe():
            return result
        time.sleep(.25)
    raise RuntimeError(f"Timed out: {description}")


def connect_qmp(stream):
    assert "QMP" in json.loads(stream.readline())

    def qmp(command, arguments=None):
        stream.write(json.dumps({"execute": command, "arguments": arguments or {}}).encode() + b"\n")
        stream.flush()
        for line in stream:
            response = json.loads(line)
            if "error" in response:
                raise RuntimeError(response["error"])
            if "return" in response:
                return response["return"]
        raise RuntimeError("QMP disconnected")

    qmp("qmp_capabilities")
    return qmp


def press(qmp, *keys):
    if keys == ("f11",):
        # Send one complete tap. Under software rendering QEMU's delayed
        # key-up can arrive after Firefox starts auto-repeating the key.
        qmp("input-send-event", {"events": [
            {"type": "key", "data": {"key": {"type": "qcode", "data": "f11"}, "down": down}}
            for down in (True, False)
        ]})
        time.sleep(.09)
        return
    qmp("send-key", {"keys": [{"type": "qcode", "data": key} for key in keys], "hold-time": 40})
    time.sleep(.09)


def type_text(qmp, text):
    special = {" ": "spc", "/": "slash", ".": "dot"}
    for key in text:
        press(qmp, special.get(key, key))


def pointer(qmp, head, x, y):
    left = min(box[0] for box in layout.values())
    top = min(box[1] for box in layout.values())
    width = max(box[0] + box[2] for box in layout.values()) - left
    height = max(box[1] + box[3] for box in layout.values()) - top
    origin_x, origin_y, logical_width, logical_height = layout[head]
    physical_width, physical_height = SIZES[head]
    x = origin_x - left + x * logical_width / physical_width
    y = origin_y - top + y * logical_height / physical_height
    qmp("input-send-event", {"events": [
        {"type": "abs", "data": {"axis": axis, "value": int((coordinate + .5) * 32767 / span)}}
        for axis, coordinate, span in (("x", x, width), ("y", y, height))
    ]})
    time.sleep(.15)


def button(qmp, down):
    qmp("input-send-event", {"events": [{"type": "btn", "data": {"button": "left", "down": down}}]})
    time.sleep(.09)


def click(qmp, head, x, y):
    pointer(qmp, head, x, y)
    for down in (True, False):
        button(qmp, down)


def capture(qmp):
    frames = {}
    for index, head in enumerate(HEADS):
        image = OUT / f"current-{head}.png"
        qmp("screendump", {"device": "gpu", "head": index, "filename": str(image), "format": "png"})
        with Image.open(image) as screenshot:
            frames[head] = screenshot.convert("RGB")
    return frames


def save(frames, name):
    for head, image in frames.items():
        image.save(OUT / f"{name}-{head}.png")


def page_bounds(frame, head):
    channels = frame.split()
    masks = [channel.point([255 if abs(value - target) <= 28 else 0 for value in range(256)])
             for channel, target in zip(channels, COLORS[head])]
    return ImageChops.multiply(ImageChops.multiply(*masks[:2]), masks[2]).getbbox()


def frame_bounds(frame, background):
    head = "A" if frame.size == SIZES["A"] else "B"
    bar_height = round(BAR_HEIGHT * frame.height / layout[head][3])
    area = (0, bar_height, frame.width, frame.height)
    diff = ImageChops.difference(frame.crop(area), background.crop(area))
    if frame.size == SIZES["A"]:
        # The parked cursor may extend a few pixels below the bar. All
        # floating windows in this scenario are to the right of this patch.
        diff.paste((0, 0, 0), (0, 0, 48, 25))
    if box := diff.point(lambda value: 255 if value >= 32 else 0).getbbox():
        left, top, right, bottom = box
        return left, bar_height + top, right, bar_height + bottom
    return None


def in_fullscreen(frame, head):
    width, height = SIZES[head]
    return (page_bounds(frame, head) == (0, 0, width, height)
            and all(frame.getpixel(point) == COLORS[head] for point in
                    [(45, 0), (width - 1, 45), (0, height - 45), (width - 45, height - 1)]))


def on_desktop(frame, background):
    # Compare the opaque BubbleOS lettering. Its translucent backdrop can
    # change when a window approaches the bar, while the lettering stays put.
    before = background.crop(LOGO).tobytes()
    after = frame.crop(LOGO).tobytes()
    ink = [index for index in range(0, len(before), 3) if before[index:index + 3] == LOGO_ACCENT]
    return len(ink) >= 20 and all(after[index:index + 3] == LOGO_ACCENT for index in ink)


def wait_frames(qmp, name, match):
    previous = False
    frames = {}

    def stable():
        nonlocal previous, frames
        frames = capture(qmp)
        matches = all(frames[head].size == SIZES[head] for head in HEADS) and match(frames)
        result = frames if previous and matches else None
        previous = matches
        return result

    try:
        wait_for(stable, name)
    except RuntimeError:
        if frames:
            save(frames, f"{name}-diagnostic")
        raise
    save(frames, name)
    return frames


def guest_file(directory, name, text):
    ssh(f"sudo -u {USER} tee {shlex.quote(directory + '/' + name)} >/dev/null", text.encode())


def prepare_firefox(directory, protocol_log, height):
    ssh(f"sudo -u {USER} install -d -m 0700 {directory}/profile")
    for head, color in COLORS.items():
        guest_file(directory, f"{head.lower()}.html", f"""<!doctype html>
<meta charset="utf-8"><title>BubbleWM screen {head}</title>
<style>
html, body {{ margin: 0; min-height: 100vh; background: rgb{color}; }}
button {{ position: absolute; top: 35px; left: 35px; width: 34px; height: 34px;
          appearance: none; border: 0; background: #18253c; }}
</style>
<button aria-label="Test input on screen {head}"
        onclick="this.style.background=this.style.background ? '' : '#ff9618'"></button>
""")
    guest_file(directory, "profile/user.js", f"""
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("termsofuse.bypassNotification", true);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("browser.fullscreen.autohide", true);
user_pref("browser.startup.page", 1);
user_pref("browser.startup.homepage", "file://{directory}/b.html");
""")
    guest_file(directory, "start", f"""#!/bin/sh
set -eu
dir=$(dirname -- "$0")
unset DISPLAY
export MOZ_ENABLE_WAYLAND=1 GDK_BACKEND=wayland WAYLAND_DEBUG=client
setsid --fork sh -c '
    dir=$1
    echo "$$" >"$dir/firefox.pid"
    exec /usr/bin/firefox-esr --no-remote --new-instance --profile "$dir/profile" \
        --width 670 --height {height} "file://$dir/a.html"
' sh "$dir" </dev/null >""" + shlex.quote(protocol_log) + " 2>&1\n")


def check_fullscreen(qmp, background):
    def park():
        pointer(qmp, "A", 20, 33)

    def floating(frames, head):
        frame = frames[head]
        box = page_bounds(frame, head)
        return (box and box[0] > 0 and box[1] > BAR_HEIGHT
                and box[2] < frame.width and box[3] < frame.height
                and on_desktop(frame, background[head]))

    park()
    wait_frames(qmp, "01-window-A", lambda frames: floating(frames, "A"))
    pointer(qmp, "B", 75, 140)
    press(qmp, "ctrl", "n")
    # Firefox creates the toplevel asynchronously. Keep the pointer on B
    # until BubbleWM has placed the second window there.
    wait_for(lambda: page_bounds(capture(qmp)["B"], "B"), "second window on B")
    park()
    initial = wait_frames(qmp, "02-both-windowed",
                          lambda frames: all(floating(frames, head) for head in HEADS))
    baseline = {head: frame_bounds(initial[head], background[head]) for head in HEADS}
    pages = {head: page_bounds(initial[head], head) for head in HEADS}
    assert all(box is not None for box in baseline.values())
    print(f"Windowed frame bounds, per output: {baseline}; page bounds: {pages}", flush=True)
    assert baseline["A"][0] >= 48, "A's window overlaps the parked cursor"

    def normal(frames, head):
        frame = frames[head]
        return (on_desktop(frame, background[head])
                and page_bounds(frame, head) == pages[head]
                and frame_bounds(frame, background[head]) == baseline[head])

    def layout(name, fullscreen=()):
        return wait_frames(qmp, name, lambda frames: all(
            in_fullscreen(frames[head], head) if head in fullscreen else normal(frames, head)
            for head in HEADS
        ))

    def focus(head, fullscreen=False):
        x, y = (SIZES[head][0] // 2, SIZES[head][1] // 2) if fullscreen else pages[head][:2]
        click(qmp, head, x if fullscreen else x + 140, y if fullscreen else y + 130)
        park()

    for head, other in (("A", "B"), ("B", "A")):
        focus(head)
        press(qmp, "f11")
        layout(f"03-only-{head}-fullscreen", (head,))
        # Send real input to the untouched window while the other head stays
        # fullscreen. Its button changes color without moving the window.
        x, y = pages[other][:2]
        click(qmp, other, x + 49, y + 49)
        park()
        input_received = wait_frames(qmp, f"04-{other}-accepts-input", lambda frames: (
            in_fullscreen(frames[head], head) and normal(frames, other)
            and all(abs(actual - expected) <= 30 for actual, expected in
                    zip(frames[other].getpixel((x + 49, y + 49)), (255, 150, 24)))
        ))
        click(qmp, other, 74, 24)
        park()
        region = (260, 160, 760, 600)
        wait_frames(qmp, f"04-{other}-launcher", lambda frames: (
            in_fullscreen(frames[head], head)
            and ImageChops.difference(frames[other].crop(region), input_received[other].crop(region))
                .point(lambda value: 255 if value >= 48 else 0).getbbox()
        ))
        press(qmp, "esc")
        layout(f"04-{other}-launcher-closed", (head,))
        focus(head, fullscreen=True)
        press(qmp, "f11")
        layout(f"05-restored-{head}")
        print(f"PASS {head} fullscreen only; {other} kept its bar, geometry and input; both exact after exit", flush=True)

    focus("A")
    press(qmp, "f11")
    layout("06-A-first", ("A",))
    focus("B")
    press(qmp, "f11")
    layout("07-both-fullscreen", HEADS)
    focus("A", fullscreen=True)
    press(qmp, "f11")
    layout("08-A-restored-B-fullscreen", ("B",))
    focus("B", fullscreen=True)
    press(qmp, "f11")
    layout("09-both-restored")
    print(f"PASS concurrent fullscreen; leaving A kept B fullscreen; restored {baseline}", flush=True)

    _, top, right, _ = baseline["B"]
    click(qmp, "B", right - 59, top + 22)
    park()
    width, height = SIZES["B"]
    maximized = (0, BAR_HEIGHT, width, height)

    def max_b(frames):
        return (normal(frames, "A") and on_desktop(frames["B"], background["B"])
                and frame_bounds(frames["B"], background["B"]) == maximized)

    frames = wait_frames(qmp, "10-B-maximized", max_b)
    max_page = page_bounds(frames["B"], "B")
    press(qmp, "f11")
    layout("11-maximized-B-fullscreen", ("B",))
    press(qmp, "f11")
    wait_frames(qmp, "12-B-maximized-again",
                lambda frames: max_b(frames) and page_bounds(frames["B"], "B") == max_page)
    click(qmp, "B", width - 59, BAR_HEIGHT + 22)
    park()
    layout("13-B-floating-again")
    print(f"PASS B restored to maximized {maximized}, then to exact floating frame {baseline['B']}", flush=True)


def prepare_desktop(qmp, password, expected_outputs=DEFAULT_LAYOUT, *,
                    launch_firefox=False, firefox_height=470):
    connectors = ssh("for p in /sys/class/drm/card*-*/status; do "
                     'test "$(cat "$p")" != connected || basename "$(dirname "$p")"; done')
    (OUT / "drm-connectors.log").write_text(connectors + "\n")
    assert len(connectors.splitlines()) == 2, f"Expected two connected DRM outputs, got {connectors!r}"
    type_text(qmp, password)
    press(qmp, "ret")
    desktop = wait_for(lambda: ssh("pgrep -u bubbletest -x bubblewm", check=False), "native compositor")
    ready = wait_for(lambda: ssh(f"sudo journalctl -b _PID={desktop} --no-pager -q "
                                 "--grep='BubbleWM DRM compositor is ready'", check=False), "native DRM ready")
    print(ready, flush=True)
    session = ssh("loginctl list-sessions --no-legend | awk '$3 == \"bubbletest\" && $4 == \"seat0\" {print $1}'")
    assert session.isdecimal()
    scope = f"session-{session}.scope"
    assert ssh(f"cat /proc/{desktop}/cgroup").endswith("/" + scope)
    assert ssh(f"sudo sha256sum /proc/{desktop}/exe").split()[0] == ssh("sha256sum /usr/bin/bubblewm").split()[0]
    assert ssh(f"loginctl show-session {session} -p Type --value") == "wayland"
    uid = ssh(f"id -u {USER}")
    runtime = f"/run/user/{uid}"
    info_command = (f"sudo -u {USER} env XDG_RUNTIME_DIR={runtime} "
                    f"WAYLAND_DISPLAY=wayland-bubblewm-{session} wayland-info")
    info = ssh(info_command)
    (OUT / "wayland-outputs.log").write_text(info + "\n")
    assert len(re.findall(r"interface:\s*'wl_output'", info)) == 2, "Wayland did not publish two outputs"
    positions = re.findall(
        r"name: '(Virtual-\d+)'\s+(?:description: [^\n]+\s+)?"
        r"logical_x: (-?\d+), logical_y: (-?\d+)\s+"
        r"logical_width: (\d+), logical_height: (\d+)", info,
    )
    assert {name: tuple(map(int, bounds)) for name, *bounds in positions} == {
        f"Virtual-{index}": expected_outputs[head] for index, head in enumerate(HEADS, 1)
    }, positions
    layout.clear()
    layout.update(expected_outputs)
    pointer(qmp, "A", 20, 33)
    background = wait_frames(qmp, "00-desktop", lambda frames: all(
        len(frames[head].crop(LOGO).getcolors(maxcolors=5000) or []) > 20 for head in HEADS
    ))

    directory = f"{runtime}/dual{session}"
    protocol_log = LIFECYCLE_LOG if launch_firefox else f"{directory}/wayland.log"
    prepare_firefox(directory, protocol_log, firefox_height)
    press(qmp, "meta_l", "ret")
    if not launch_firefox:
        terminal = wait_for(lambda: ssh("pgrep -u bubbletest -x foot", check=False), "Wayland terminal")
        assert ssh(f"cat /proc/{terminal}/cgroup").endswith("/" + scope)
        wait_frames(qmp, "00-terminal", lambda frames: frame_bounds(frames["A"], background["A"]))
        click(qmp, "A", 180, 135)
        press(qmp, "ret")
    browser = wait_for(lambda: ssh(f"sudo -u {USER} cat {directory}/firefox.pid", check=False), "Firefox")
    assert ssh(f"cat /proc/{browser}/cgroup").endswith("/" + scope)
    wait_for(lambda: ssh(f"sudo -u {USER} grep -Fm1 xdg_toplevel {protocol_log}", check=False), "Firefox Wayland")
    if not launch_firefox:
        ssh(f"sudo -u {USER} kill -TERM {terminal}")
    return background, protocol_log, info_command, desktop


def firefox_protocol(logfile):
    if logfile == LIFECYCLE_LOG:
        trace = ssh(f"sudo -u {USER} tail -c 262144 {logfile}", check=False)
        (OUT / "firefox-wayland-trace.log").write_text(trace + "\n")
    protocol = ssh(f"sudo -u {USER} grep -E 'xdg_toplevel.*(fullscreen|configure|maximize|move|_size)|"
                   f"wp_fractional_scale_v1.*preferred_scale' {logfile}", check=False)
    (OUT / "firefox-wayland.log").write_text(protocol + "\n")
    return protocol


def logout(qmp):
    press(qmp, "meta_l", "shift", "esc")
    wait_for(lambda: ssh("pgrep -u bubble-greeter -f '^/usr/libexec/bubblewm-greeter ended '",
                         check=False), "BubbleGreeter after logout")
    print("PASS native DRM session logged out cleanly", flush=True)


def run(qmp, password):
    background, logfile, _, _ = prepare_desktop(qmp, password)
    try:
        check_fullscreen(qmp, background)
    finally:
        protocol = firefox_protocol(logfile)
    assert protocol.count(".set_fullscreen(") >= 5 and protocol.count(".unset_fullscreen(") >= 5
    logout(qmp)


if __name__ == "__main__":
    # validate-vm.py saves and restores the dedicated account around this test.
    password = secrets.token_hex(12)
    ssh("sudo chpasswd", f"{USER}:{password}\n".encode())
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(12)
        connection.connect(str(VM / "qmp.sock"))
        with connection.makefile("rwb") as stream:
            run(connect_qmp(stream), password)
