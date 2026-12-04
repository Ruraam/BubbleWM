#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")"
qemu-system-x86_64 -name bubblewm-debian13-dual -enable-kvm -cpu host -smp 4 -m 3584 \
    -drive file=dual.qcow2,if=virtio,format=qcow2 \
    -drive file=seed.iso,if=ide,media=cdrom,readonly=on \
    -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:22244-:22 \
    -vga none -device '{"driver":"virtio-vga","id":"gpu","max_outputs":2,"outputs":[{"name":"Bubble-A","xres":1280,"yres":800},{"name":"Bubble-B","xres":1024,"yres":768}]}' \
    -display none -serial file:serial.log \
    -qmp unix:qmp.sock,server=on,wait=off -daemonize -pidfile qemu.pid
