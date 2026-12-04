"""Validate Firefox movement, DRM hotplug, locking, and per-output scaling."""

import re
import secrets
import socket
import sys

import run as vm


SCENARIOS = {"display-transfer", "display-hotplug", "display-lock", "display-mixed"}
MIXED = {"A": (683, 0, 1280, 800), "B": (0, 64, 683, 512)}
CONNECTOR = "/sys/class/drm/card0-Virtual-2/status"


def reprobe(mode):
    vm.ssh(f"echo {mode} | sudo tee {CONNECTOR} >/dev/null && "
           "sudo udevadm trigger --action=change --subsystem-match=drm --sysname-match=card0")


def park(qmp):
    vm.pointer(qmp, "A", 20, 33)


def floating(qmp, head, page, background, label):
    other = "B" if head == "A" else "A"
    park(qmp)
    return vm.wait_frames(qmp, label, lambda frames: (
        vm.page_bounds(frames[head], page)
        and vm.page_bounds(frames[other], page) is None
        and vm.frame_bounds(frames[head], background[head])
        and vm.on_desktop(frames[head], background[head])
    ))


def geometry(frame, background, page):
    return vm.frame_bounds(frame, background), vm.page_bounds(frame, page)


def fullscreen(qmp, head, page, background, label):
    other = "B" if head == "A" else "A"
    size = vm.SIZES[head]
    return vm.wait_frames(qmp, label, lambda frames: (
        vm.page_bounds(frames[head], page) == (0, 0, *size)
        and vm.page_bounds(frames[other], page) is None
        and vm.on_desktop(frames[other], background[other])
    ))


def drag(qmp, source, target, frame):
    left, top, _, _ = frame
    # Use the empty part of Firefox's client-side title bar.
    start = (left + 370, top + 22)
    end = (520, 175)
    start_x = vm.layout[source][0] + start[0]
    end_x = vm.layout[target][0] + end[0]
    vm.pointer(qmp, source, *start)
    vm.button(qmp, True)
    try:
        for step in range(1, 21):
            x = round(start_x + (end_x - start_x) * step / 20)
            y = round(start[1] + (end[1] - start[1]) * step / 20)
            head = "A" if x < vm.layout["B"][0] else "B"
            vm.pointer(qmp, head, x - vm.layout[head][0], y)
    finally:
        vm.button(qmp, False)


def transfer(qmp, background):
    frames = floating(qmp, "A", "A", background, "01-before-transfer")
    for source, target in (("A", "B"), ("B", "A")):
        label = f"{source}-to-{target}"
        drag(qmp, source, target, vm.frame_bounds(frames[source], background[source]))
        frames = floating(qmp, target, "A", background, f"{label}-windowed")
        previous = geometry(frames[target], background[target], "A")
        x, y = previous[1][:2]
        vm.click(qmp, target, x + 150, y + 120)
        park(qmp)
        vm.press(qmp, "f11")
        fullscreen(qmp, target, "A", background, f"{label}-fullscreen")
        vm.press(qmp, "f11")
        frames = vm.wait_frames(qmp, f"{label}-restored", lambda images: (
            geometry(images[target], background[target], "A") == previous
            and vm.page_bounds(images[source], "A") is None
            and vm.on_desktop(images[target], background[target])
        ))
        print(f"PASS {label} frame and page restored exactly {previous}", flush=True)


def hotplug(qmp, background, info, pid):
    frames = floating(qmp, "A", "A", background, "01-before-hotplug")
    drag(qmp, "A", "B", vm.frame_bounds(frames["A"], background["A"]))
    frames = floating(qmp, "B", "A", background, "02-before-fullscreen")
    x, y = vm.page_bounds(frames["B"], "A")[:2]
    vm.click(qmp, "B", x + 140, y + 110)
    park(qmp)
    vm.press(qmp, "f11")
    fullscreen(qmp, "B", "A", background, "03-B-fullscreen")
    boot = vm.ssh("cat /proc/sys/kernel/random/boot_id")
    try:
        reprobe("off")

        def outputs(count, label):
            def probe():
                text = vm.ssh(info, check=False)
                return text if len(re.findall(r"interface:\s*'wl_output'", text)) == count else None

            (vm.OUT / f"{label}.log").write_text(vm.wait_for(probe, label) + "\n")

        outputs(1, "04-one-output")
        vm.layout.pop("B")
        park(qmp)
        migrated = vm.wait_for(lambda: (images if vm.page_bounds(
            (images := vm.capture(qmp))["A"], "A") == (0, 0, *vm.SIZES["A"]) else None),
            "fullscreen Firefox migrated to A")
        vm.save(migrated, "04-migrated-to-A")
        vm.press(qmp, "f11")

        def restored():
            images = vm.capture(qmp)
            page = vm.page_bounds(images["A"], "A")
            return images if page and 0 < page[0] < page[2] < images["A"].width and page[1] > vm.BAR_HEIGHT else None

        frames = vm.wait_for(restored, "floating Firefox accessible on A")
        vm.save(frames, "05-restored-on-A")
        before_replug = geometry(frames["A"], background["A"], "A")
    finally:
        reprobe("detect")
        vm.layout.update(vm.DEFAULT_LAYOUT)

    outputs(2, "06-two-outputs-restored")
    park(qmp)
    vm.wait_frames(qmp, "06-after-replug", lambda images: (
        geometry(images["A"], background["A"], "A") == before_replug
        and vm.page_bounds(images["B"], "A") is None
        and vm.on_desktop(images["B"], background["B"])
    ))
    log = vm.ssh(f"sudo journalctl -b _PID={pid} --no-pager -q --grep='DRM output layout changed'")
    (vm.OUT / "drm-hotplug.log").write_text(log + "\n")
    assert "outputs=1" in log and "outputs=2" in log, log
    assert vm.ssh("pgrep -u bubbletest -x bubblewm") == pid
    assert vm.ssh("cat /proc/sys/kernel/random/boot_id") == boot
    print(f"PASS kernel DRM disconnect and reconnect, same compositor PID, restored frame {before_replug}", flush=True)


def open_on_b(qmp, background):
    floating(qmp, "A", "A", background, "01-window-A")
    vm.pointer(qmp, "B", 125, 155)
    vm.press(qmp, "ctrl", "n")
    vm.wait_for(lambda: vm.page_bounds(vm.capture(qmp)["B"], "B"), "second Firefox window on B")
    park(qmp)
    return vm.wait_frames(qmp, "02-both-windowed", lambda frames: all(
        vm.page_bounds(frames[head], head) for head in vm.HEADS
    ))


def lock(qmp, background, password):
    frames = open_on_b(qmp, background)
    baseline = {head: geometry(frames[head], background[head], head) for head in vm.HEADS}
    x, y = baseline["B"][1][:2]
    vm.click(qmp, "B", x + 140, y + 110)
    park(qmp)
    vm.press(qmp, "f11")
    vm.wait_frames(qmp, "03-B-fullscreen", lambda images: (
        vm.in_fullscreen(images["B"], "B")
        and geometry(images["A"], background["A"], "A") == baseline["A"]
    ))

    def hidden(images):
        return all(vm.page_bounds(images[head], color) is None
                   for head in vm.HEADS for color in vm.HEADS)

    vm.press(qmp, "meta_l", "l")
    vm.wait_frames(qmp, "04-both-locked", hidden)
    try:
        vm.ssh("sudo chvt 1")
        vm.wait_for(lambda: vm.ssh("cat /sys/class/tty/tty0/active") == "tty1", "VT 1")
        vm.save(vm.capture(qmp), "05-vt1")
    finally:
        vm.ssh("sudo chvt 2")
    vm.wait_for(lambda: vm.ssh("cat /sys/class/tty/tty0/active") == "tty2", "VT 2")
    vm.wait_frames(qmp, "06-still-locked-after-vt", hidden)
    vm.type_text(qmp, password)
    vm.press(qmp, "ret")
    vm.wait_frames(qmp, "07-unlocked", lambda images: (
        vm.in_fullscreen(images["B"], "B")
        and geometry(images["A"], background["A"], "A") == baseline["A"]
    ))
    vm.click(qmp, "B", 345, 260)
    park(qmp)
    vm.press(qmp, "f11")
    vm.wait_frames(qmp, "08-both-restored", lambda images: all(
        geometry(images[head], background[head], head) == baseline[head] for head in vm.HEADS
    ))
    print(f"PASS lock hid both application surfaces across a VT switch; both geometries restored {baseline}", flush=True)


def mixed(qmp, background, info, pid):
    firefox = vm.ssh("pgrep -u bubbletest -x firefox-esr")
    assert firefox.isdecimal()
    frames = open_on_b(qmp, background)
    # A new 670-logical-pixel window cascades past the right edge of B.
    # Drag it entirely onto B so the comparison includes its full frame.
    left, top, _, _ = vm.frame_bounds(frames["B"], background["B"])
    start_x, start_y = left + 555, top + 33
    vm.pointer(qmp, "B", start_x, start_y)
    vm.button(qmp, True)
    try:
        for step in range(1, 9):
            vm.pointer(qmp, "B", start_x + (12 - left) * step / 8,
                       start_y + (98 - top) * step / 8)
    finally:
        vm.button(qmp, False)
    park(qmp)

    def separate(images):
        for head, other in (("A", "B"), ("B", "A")):
            if vm.page_bounds(images[head], other) is not None:
                return False
            frame = vm.frame_bounds(images[head], background[head])
            if frame is None:
                return False
            x, y, right, bottom = frame
            if not (0 < x < right < images[head].width and 0 < y < bottom < images[head].height):
                return False
        return True

    frames = vm.wait_frames(qmp, "02-both-fully-visible", separate)
    baseline = {head: geometry(frames[head], background[head], head) for head in vm.HEADS}
    print(f"Window and content geometry before F11: {baseline}", flush=True)
    for head, scale, cycle in (("A", 1, 1), ("B", 1.5, 1), ("B", 1.5, 2), ("B", 1.5, 3)):
        label = f"{head}-{cycle}"
        x, y = baseline[head][1][:2]
        vm.click(qmp, head, x + 135, y + 120)
        park(qmp)
        vm.press(qmp, "f11")
        other = "B" if head == "A" else "A"

        def only_fullscreen(images):
            return (vm.in_fullscreen(images[head], head)
                    and geometry(images[other], background[other], other) == baseline[other])

        vm.wait_frames(qmp, f"03-{label}-fullscreen", only_fullscreen)
        point = (round(51 * scale), round(51 * scale))
        vm.click(qmp, head, *point)
        park(qmp)
        color = (255, 150, 24) if cycle % 2 else (24, 37, 60)
        vm.wait_frames(qmp, f"04-{label}-pointer", lambda images: (
            only_fullscreen(images)
            and all(abs(channel - target) < 24
                    for channel, target in zip(images[head].getpixel(point), color))
        ))
        vm.press(qmp, "f11")
        vm.wait_frames(qmp, f"05-{label}-restored", lambda images: all(
            geometry(images[output], background[output], output) == baseline[output]
            for output in vm.HEADS
        ))
        assert vm.ssh("pgrep -u bubbletest -x firefox-esr") == firefox
        assert vm.ssh("pgrep -u bubbletest -x bubblewm") == pid
        print(f"PASS {scale:.0%} F11 cycle {cycle}, exact frame and page restored {baseline[head]}", flush=True)
    ready = vm.ssh(f"sudo journalctl -b _PID={pid} --no-pager -q --grep='BubbleWM DRM compositor is ready'")
    assert "output=Virtual-2,Virtual-1" in ready, ready
    assert "wp_fractional_scale_manager_v1" in vm.ssh(info)
    print(f"PASS B primary with custom layout; clicks at 100% and 150%; F11 restored both frames {baseline}", flush=True)


def run(qmp, password, name):
    try:
        mixed_displays = name == "display-mixed"
        background, _, info, pid = vm.prepare_desktop(
            qmp, password, MIXED if mixed_displays else vm.DEFAULT_LAYOUT, launch_firefox=True,
            firefox_height=420 if mixed_displays else 470)
        if name == "display-transfer":
            transfer(qmp, background)
        elif name == "display-hotplug":
            hotplug(qmp, background, info, pid)
        elif name == "display-lock":
            lock(qmp, background, password)
        else:
            mixed(qmp, background, info, pid)
    finally:
        protocol = vm.firefox_protocol(vm.LIFECYCLE_LOG)
    if mixed_displays:
        assert ".preferred_scale(180)" in protocol
        print("PASS Firefox received the fractional-scale event for 150%", flush=True)
    vm.logout(qmp)


if __name__ == "__main__":
    (name,) = sys.argv[1:]
    assert name in SCENARIOS
    password = secrets.token_hex(12)
    vm.ssh("sudo chpasswd", f"{vm.USER}:{password}\n".encode())
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(12)
        connection.connect(str(vm.VM / "qmp.sock"))
        with connection.makefile("rwb") as stream:
            run(vm.connect_qmp(stream), password, name)
