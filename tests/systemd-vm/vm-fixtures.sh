#!/usr/bin/env bash
# Read from stdin by sudo in the dedicated graphical Debian VM.
set -euo pipefail
action=$1
name=$2
unit=bubblewm-session@2.service
state=/var/lib/bubblewm-vm-validation
fixtures=$3
scenario_shadow=${4:-}
case "$name" in
    hard-reset-*) dropin_name="${name#hard-reset-}-reset" ;;
    *) dropin_name="$name" ;;
esac
dropin="/run/systemd/system/$unit.d/90-bubblewm-$dropin_name.conf"
guardian_dropin="/run/systemd/system/bubblewm-guardian-.service.d/90-bubblewm-$dropin_name.conf"
uid=$(id -u bubbletest)
runtime=/run/user/$uid
foreign=$runtime/wayland-1
foreign_unit=bubblewm-vm-validation-socket.service

if [[ "$action" == restore ]]; then
    [[ -f "$state/scenario" && $(cat "$state/scenario") == "$name" ]] || exit 0
    failure=0
    if [[ -f "$state/pam" ]] && ! cmp -s "$state/pam" /etc/pam.d/bubblewm; then
        echo "Scenario left the PAM profile modified; restoring the saved profile" >&2
        cp -p "$state/pam" /etc/pam.d/bubblewm
        failure=1
    fi
    if [[ -f "$state/shadow" ]]; then
        if ! cmp -s "$state/shadow" <(getent shadow bubbletest | cut -d: -f1-3); then
            cut -d: -f1,2 "$state/shadow" | chpasswd -e
            last_change=$(cut -d: -f3 "$state/shadow")
            if [[ -n "$last_change" ]]; then
                chage -d "$last_change" bubbletest
            fi
        fi
        if [[ -f "$state/scenario-shadow" ]]; then
            read -r scenario_shadow < "$state/scenario-shadow"
            rm -f -- "$scenario_shadow"
        fi
    fi
    if [[ -f "$state/compositor-mode" && ! -x /usr/bin/bubblewm ]]; then
        chmod "$(cat "$state/compositor-mode")" /usr/bin/bubblewm
        echo "Scenario left BubbleWM non-executable; restored mode" >&2
        failure=1
    fi
    if [[ -f "$state/foreign" ]]; then
        systemctl stop "$foreign_unit"
        rm -f -- "$foreign" "$runtime/bubblewm/keep-me"
    fi
    if [[ -f "$state/session-config" ]]; then
        cp -p "$state/session-config" /etc/bubblewm/session.toml
    fi
    if [[ -f "$state/drm-connector" ]]; then
        echo detect > /sys/class/drm/card0-Virtual-2/status
        udevadm trigger --action=change --subsystem-match=drm --sysname-match=card0
    fi
    if [[ -f "$state/linger_changed" ]]; then
        linger_restore=$(cat "$state/linger_changed")
        loginctl "$linger_restore" bubbletest
        # After lingering is disabled, logind can forget the account while
        # the test's per-user manager and its D-Bus service are still alive.
        # Stop only that infrastructure, after the session under test is gone.
        if [[ "$linger_restore" == disable-linger && ! -e /run/bubblewm/tty2.pending ]] &&
            [[ -z $(loginctl list-sessions --no-legend |
                awk '$3 == "bubbletest" && $6 !~ /^manager/ {print $1}') ]] &&
            ps -u bubbletest -o stat=,comm= |
                awk '$1 !~ /^Z/ && $2 !~ /^(systemd|\(sd-pam\)|dbus-daemon)$/ {invalid=1} END {exit invalid}'; then
            systemctl stop "user@$uid.service"
        fi
    fi
    if [[ -f "$state/policy" ]]; then
        rm -f -- "$(cat "$state/policy")"
    fi
    if [[ -f "$state/dropin" && ( -e "$dropin" || -e "$guardian_dropin" ) ]]; then
        # A live guardian may still have the test shim mounted. Release the
        # fault and let recovery finish while the shim's real tools still exist.
        if [[ -f "$state/armed-scope" ]]; then
            rm -f -- "$(cat "$state/armed-scope")"
        fi
        for ((retry=0; retry<80; retry++)); do
            guardians=$(systemctl list-units 'bubblewm-guardian-*.service' \
                --state=active,activating,deactivating --no-legend --plain)
            [[ -z "$guardians" ]] && break
            sleep .5
        done
        if [[ -n "$guardians" ]]; then
            echo "Guardian still using scenario fixtures; preserving the recovery state" >&2
            exit 1
        fi
        rm -f -- "$dropin" "$guardian_dropin"
        systemctl daemon-reload
        systemctl restart "$unit"
    fi
    if [[ -f "$state/probe" ]]; then
        while IFS= read -r path; do
            rm -rf -- "${path:?}"
        done < "$state/probe"
    fi
    rm -rf "$state"
    exit "$failure"
fi

[[ "$action" == prepare ]]
umask 077
mkdir -m 0700 "$state"
printf '%s\n' "$name" > "$state/scenario"
getent shadow bubbletest | cut -d: -f1-3 > "$state/shadow"
cp -p /etc/pam.d/bubblewm "$state/pam"
if [[ -n "$scenario_shadow" ]]; then
    [[ ! -e "$scenario_shadow" && ! -L "$scenario_shadow" ]]
    printf '%s\n' "$scenario_shadow" > "$state/scenario-shadow"
fi

case "$name" in
    crash|sockets-reconnect|worker-crash|pam-stall) policy_name=crash ;;
    exec-failure) policy_name=exec ;;
    pam-open-failure|pam-close-failure) policy_name=pam ;;
    scope-stop-failure) policy_name=scope-stop ;;
    dual-scope-stop) policy_name=dual-stop ;;
    guardian-*) policy_name=guardian-crash ;;
    hard-reset-during-cleanup) policy_name=hard-reset ;;
    *) policy_name= ;;
esac
if [[ -n "$policy_name" ]]; then
    policy="/etc/systemd/logind.conf.d/90-bubblewm-$policy_name-test.conf"
    test "$(busctl get-property org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager KillUserProcesses)" = "b false"
    if [[ ! -e "$policy" ]]; then
        printf '%s\n' "$policy" > "$state/policy"
        install -d /etc/systemd/logind.conf.d
        printf '[Login]\nKillUserProcesses=no\n' > "$policy"
    else
        grep -x 'KillUserProcesses=no' "$policy"
    fi
fi

case "$name" in
    sockets-reconnect|worker-crash|pam-stall|exec-failure|pam-open-failure|pam-close-failure|scope-stop-failure|dual-scope-stop|guardian-*|hard-reset-during-cleanup)
        if [[ ! -f /var/lib/systemd/linger/bubbletest ]]; then
            echo disable-linger > "$state/linger_changed"
            loginctl enable-linger bubbletest
        fi
        for ((retry=0; retry<80; retry++)); do
            [[ -d "$runtime" ]] && break
            sleep .1
        done
        test -d "$runtime"
        ;;
    crash|hard-reset-active-session)
        if [[ -f /var/lib/systemd/linger/bubbletest ]]; then
            echo enable-linger > "$state/linger_changed"
            loginctl disable-linger bubbletest
        elif [[ "$name" == hard-reset-active-session ]]; then
            # The test itself enables lingering before login and the hard reset.
            echo disable-linger > "$state/linger_changed"
        fi
        ;;
esac

case "$name" in
    sockets-reconnect|worker-crash|pam-stall)
        test ! -e "$foreign"
        test ! -e "$runtime/bubblewm/keep-me"
        touch "$state/foreign"
        runuser -u bubbletest -- install -d -m 0700 "$runtime/bubblewm"
        printf 'preserved\n' | runuser -u bubbletest -- tee "$runtime/bubblewm/keep-me" >/dev/null
        systemd-run --quiet --collect --unit="$foreign_unit" --uid=bubbletest /usr/bin/python3 -c '
import signal
import socket
import sys

with socket.socket(socket.AF_UNIX) as listener:
    listener.bind(sys.argv[1])
    listener.listen()
    signal.pause()
' "$foreign"
        for ((retry=0; retry<80; retry++)); do
            [[ -S "$foreign" ]] && break
            sleep .1
        done
        test -S "$foreign"
        ;;
esac

owned_path() {
    if [[ -e "$1" || -L "$1" ]]; then
        echo "Fixture path already exists: $1" >&2
        return 1
    fi
    printf '%s\n' "$1" >> "$state/probe"
}

wrapper() {
    local destination=$1
    shift
    {
        printf '#!/bin/bash\nexec'
        printf ' %q' "$@"
        printf ' "$@"\n'
    } > "$destination"
    chmod 0755 "$destination"
}

add_binding() {
    local source=$1 target=$2
    [[ ! -e "$dropin" && ! -L "$dropin" ]]
    [[ ! -e "$guardian_dropin" && ! -L "$guardian_dropin" ]]
    touch "$state/dropin"
    install -d "${dropin%/*}"
    printf '[Service]\nBindReadOnlyPaths=%s:%s\n' "$source" "$target" > "$dropin"
    if [[ "${3:-}" == guardian ]]; then
        install -d "${guardian_dropin%/*}"
        cp "$dropin" "$guardian_dropin"
    fi
    systemctl daemon-reload
    systemctl restart "$unit"
}

case "$name" in
    crash|sockets-reconnect|worker-crash|pam-stall|fullscreen-dual|display-*)
        terminal=/usr/local/libexec/bubblewm-vm-test-terminal
        owned_path "$terminal"
        install -d /usr/local/libexec
        if [[ "$name" == fullscreen-dual ]]; then
            wrapper "$terminal" /usr/bin/foot -- /bin/sh -c \
                'printf "Press Return to launch Firefox\n"; read -r input || exit; /bin/sh "$XDG_RUNTIME_DIR/dual${XDG_SESSION_ID}/start"; exec /bin/bash'
        elif [[ "$name" == display-* ]]; then
            wrapper "$terminal" /bin/sh -c 'exec /bin/sh "$XDG_RUNTIME_DIR/dual${XDG_SESSION_ID}/start"'
            firefox_log=/var/tmp/bubblewm-vm-display-firefox.log
            owned_path "$firefox_log"
            install -m 0600 -o bubbletest /dev/null "$firefox_log"
        else
            wrapper "$terminal" /usr/bin/setsid -f /bin/sh -c \
                'echo "$$" > "$XDG_RUNTIME_DIR/bubblewm-recovery-test.pid"; exec /usr/bin/sleep 180'
        fi
        cp -p /etc/bubblewm/session.toml "$state/session-config"
        python3 - "$state/session-config" "$terminal" <<'PYCFG'
import re
import sys
import tomllib
from pathlib import Path

original, terminal = sys.argv[1:]
content = Path(original).read_text()
core = tomllib.loads(content)["core"]
section = re.search(r"(?ms)^\[core\][ \t]*$.*?(?=^\[|\Z)", content)
if section is None:
    raise RuntimeError("Expected a separate [core] table in the prepared session configuration")
table = section.group()
line = f'terminal = "{terminal}"'
if "terminal" in core:
    table, replacements = re.subn(r"(?m)^\s*terminal\s*=.*$", line, table)
    if replacements != 1:
        raise RuntimeError("Expected a single terminal assignment in the [core] table")
else:
    table = table.replace("[core]", f"[core]\n{line}", 1)
updated = content[:section.start()] + table + content[section.end():]
assert tomllib.loads(updated)["core"]["terminal"] == terminal
Path("/etc/bubblewm/session.toml").write_text(updated)
PYCFG
        ;;
esac

case "$name" in
    display-hotplug)
        test "$(cat /sys/class/drm/card0-Virtual-2/status)" = connected
        touch "$state/drm-connector"
        ;;
    display-mixed)
        python3 - /etc/bubblewm/session.toml <<'PYCFG'
import sys
import tomllib
from pathlib import Path

path = Path(sys.argv[1])
original = path.read_text()
assert "displays" not in tomllib.loads(original)
updated = original + """
[displays]
primary = "Virtual-2"

[displays.outputs.Virtual-1]
position = [683, 0]
scale = 1.0

[displays.outputs.Virtual-2]
position = [0, 64]
scale = 1.5
"""
tomllib.loads(updated)
path.write_text(updated)
PYCFG
        ;;
    exec-failure)
        stat -c %a /usr/bin/bubblewm > "$state/compositor-mode"
        ;;
    pam-stall)
        tracer=/usr/local/libexec/bubblewm-vm-trace-stop
        owned_path "$tracer"
        install -d /usr/local/libexec
        wrapper "$tracer" /usr/bin/python3 "$fixtures/vm-probe.py" trace
        ;;
    pam-open-failure|pam-close-failure|scope-stop-failure|dual-scope-stop|guardian-*|hard-reset-during-cleanup)
        case "$name" in
            pam-open-failure) label=pam-failure; backup=pam-test/original; tag=pam; mode=open-failure ;;
            pam-close-failure) label=pam-close; backup=pam-close-test/original; tag=pam-close; mode=close-failure ;;
            scope-stop-failure) label=scope-stop; backup=scope-stop-test/original-pam; tag=scope-stop; mode=once ;;
            dual-scope-stop) label=dual-stop; backup=dual-stop-test/original-pam; tag=dual-stop; mode=both ;;
            guardian-*) label=guardian-crash; backup=guardian-crash-test/original-pam; tag=guardian-crash; mode=both ;;
            hard-reset-during-cleanup) label=hard-reset; backup=hard-reset-test/original-pam; tag=hard-reset; mode=both ;;
        esac
        probe="/run/bubblewm-$label-probe"
        backup_dir="/root/bubblewm-${backup%/*}"
        tag="bubblewm-vm-$tag"
        owned_path "$probe"
        owned_path "$backup_dir"
        install -d -m 0700 "$probe" "$backup_dir"
        cp -p "$state/pam" "/root/bubblewm-$backup"
        libexec="/usr/local/libexec/$tag"
        install -d /usr/local/libexec
        if [[ "$mode" == open-failure ]]; then
            for hook in resource reject; do
                owned_path "$libexec-$hook"
            done
            wrapper "$libexec-resource" /usr/bin/python3 "$fixtures/vm-probe.py" resource "$probe" "$tag" "$mode"
            wrapper "$libexec-reject" /usr/bin/python3 "$fixtures/vm-probe.py" reject-open
        elif [[ "$mode" == close-failure ]]; then
            libexec+=-failure
            owned_path "$libexec"
            wrapper "$libexec" /usr/bin/python3 "$fixtures/vm-probe.py" resource "$probe" "$tag" "$mode"
        else
            owned_path "$libexec"
            install -d -m 0755 "$libexec"
            wrapper "$libexec/pam-probe" /usr/bin/python3 "$fixtures/vm-probe.py" resource "$probe" "$tag" "$mode"
            cp /usr/bin/systemctl "$libexec/systemctl-real"
            if [[ "$mode" == once ]]; then
                shim="$libexec/systemctl-once"
                role=supervisor
            else
                shim="$libexec/systemctl-fault"
                role=guardian
            fi
            wrapper "$shim" /usr/bin/python3 "$fixtures/vm-probe.py" systemctl "$probe" "$tag" "$libexec/systemctl-real" "$mode"
            printf '%s\n' "$probe/armed-scope" > "$state/armed-scope"
            add_binding "$shim" /usr/bin/systemctl "$role"
        fi
        ;;
    hard-reset-pam-auth|hard-reset-pam-open|hard-reset-pam-close)
        probe="/run/bubblewm-${name#hard-reset-}-reset"
        owned_path "$probe"
        install -d -m 0700 "$probe"
        case "$name" in
            hard-reset-pam-auth) profile=bubblewm; phase=auth; stack=auth ;;
            hard-reset-pam-open) profile=common-session; phase=open_session; stack=session ;;
            hard-reset-pam-close) profile=common-session; phase=close_session; stack=session ;;
        esac
        # Debian mounts /run with noexec. Execute the installed interpreter
        # and keep the input script and checkpoint ephemeral.
        install -m 0644 "$fixtures/vm-probe.py" "$probe/pause.py"
        hook="$stack required pam_exec.so type=$phase /usr/bin/python3 $probe/pause.py pause $probe $phase"
        if [[ "$phase" == auth ]]; then
            cp -p "/etc/pam.d/$profile" "$probe/$profile"
            printf '\n%s\n' "$hook" >> "$probe/$profile"
        else
            awk -v hook="$hook" -v phase="$phase" '
                /^[[:space:]]*session[[:space:]].*pam_systemd\.so/ {
                    if (phase == "close_session") print hook
                    print
                    if (phase == "open_session") print hook
                    count++
                    next
                }
                { print }
                END { if (count != 1) exit 1 }
            ' "/etc/pam.d/$profile" > "$probe/$profile"
        fi
        add_binding "$probe/$profile" "/etc/pam.d/$profile"
        ;;
    hard-reset-compositor-*|hard-reset-greeter-*)
        mode=${name#hard-reset-}
        probe="/usr/local/libexec/bubblewm-vm-$mode-reset"
        owned_path "$probe"
        install -d -m 0755 "$probe/real"
        case "$mode" in
            compositor-*) executable=/usr/bin/bubblewm ;;
            greeter-*) executable=/usr/libexec/bubblewm-greeter ;;
        esac
        binary=${executable##*/}
        ln "$executable" "$probe/real/$binary"
        cache=/var/cache/bubblewm-vm-validation
        install -d -m 0755 "$cache"
        if [[ ! -f "$cache/pause.so" ]] || ! cmp -s "$fixtures/vm-pause.c" "$cache/vm-pause.c"; then
            echo "Building the VM lifecycle pause fixture"
            cc -Wall -Wextra -Werror -shared -fPIC -o "$cache/pause.new" "$fixtures/vm-pause.c" -ldl
            mv "$cache/pause.new" "$cache/pause.so"
            install -m 0644 "$fixtures/vm-pause.c" "$cache/vm-pause.c"
        fi
        install -m 0755 "$cache/pause.so" "$probe/pause.so"
        if [[ "$mode" == greeter-start ]]; then
            # Leave the initial greeter ready. The pause targets the next
            # greeter, after the normal logout of the graphical user.
            cat > "$probe/$binary" <<EOF
#!/bin/sh
if [ "\$1" = ended ]; then
    export BUBBLEWM_VM_PAUSE=greeter-start LD_PRELOAD=$probe/pause.so
fi
exec $probe/real/$binary "\$@"
EOF
            chmod 0755 "$probe/$binary"
        else
            wrapper "$probe/$binary" /usr/bin/env "BUBBLEWM_VM_PAUSE=$mode" "LD_PRELOAD=$probe/pause.so" "$probe/real/$binary"
        fi
        if [[ "$mode" == greeter-stop ]]; then
            armed=/run/bubblewm-vm-greeter-stop-reset
            owned_path "$armed"
            install -d -m 0755 "$armed"
        fi
        add_binding "$probe/$binary" "$executable"
        ;;
esac

# A guest reset can interrupt the test after chpasswd and before its own cleanup.
if [[ "$name" == hard-reset-* || "$name" == boot ]]; then
    sync -f "$state"
fi
