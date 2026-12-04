#!/usr/bin/env bash
# Sent over SSH to the prepared graphical guest by validate-vm.py.
set -euo pipefail
cache="$HOME/.cache/bubblewm-vm"
source="$cache/source"
mkdir -p "$source"
cd "$source"
if [[ -f "$HOME/.cargo/env" ]]; then
    . "$HOME/.cargo/env"
fi
export CARGO_TARGET_DIR="$HOME/bubblewm-source/target"
export CARGO_BUILD_JOBS=4 CARGO_PROFILE_DEV_DEBUG=0
cargo --version

# Keep the stable source directory and its mtimes even across interrupted runs.
python3 - "$cache" <<'PY'
import io
import json
from pathlib import Path
import sys
import tarfile

cache = Path(sys.argv[1])
update = cache / "update.tar.gz"
if update.exists():
    with tarfile.open(fileobj=io.BytesIO(update.read_bytes()), mode="r:gz") as bundle:
        state = bundle.extractfile(".vm-generations.json").read()
        for entry in bundle.getmembers():
            if entry.name == ".vm-generations.json":
                continue
            path = Path(entry.name)
            contents = bundle.extractfile(entry).read()
            if not path.is_file() or path.read_bytes() != contents:
                path.parent.mkdir(parents=True, exist_ok=True)
                pending = path.with_suffix(path.suffix + ".vm-new")
                pending.write_bytes(contents)
                pending.replace(path)
        for name in json.loads(state)["removed"]:
            Path(name).unlink(missing_ok=True)
        pending = cache / "pending.json"
        pending.write_bytes(state)
    update.unlink()
PY

bins=(bubblewm bubblewm-session bubblewm-session-worker bubblewm-greeter bubblewm-config)
# All packaged executables depend on BubbleWM's library. A change to an
# entrypoint alone can limit the build to its one executable.
if [[ -f "$cache/pending.json" && -f "$cache/sources.json" ]]; then
    selected=$(python3 - "$cache" <<'PY'
import json
from pathlib import Path
import sys

cache = Path(sys.argv[1])
old = json.loads((cache / "sources.json").read_text())
new = json.loads((cache / "pending.json").read_text())["files"]
paths = {
    "src/main.rs": "bubblewm",
    **{f"src/bin/{name}.rs": name for name in (
        "bubblewm-session", "bubblewm-session-worker", "bubblewm-greeter", "bubblewm-config",
    )},
}
changed = {name for name in old.keys() | new.keys() if old.get(name) != new.get(name)}
if changed and changed <= paths.keys() and changed <= new.keys():
    print(*sorted(paths[name] for name in changed))
PY
)
    if [[ -n "$selected" ]]; then
        read -ra bins <<< "$selected"
    fi
fi

args=()
for bin in "${bins[@]}"; do
    args+=(--bin "$bin")
done
echo "Checking Cargo targets: ${bins[*]}"
cargo build --locked -p bubblewm "${args[@]}"

pending_restart="$cache/restart-session"
for bin in "${bins[@]}"; do
    case "$bin" in
        bubblewm-session-worker|bubblewm-greeter) destination="/usr/libexec/$bin" ;;
        *) destination="/usr/bin/$bin" ;;
    esac
    artifact="$CARGO_TARGET_DIR/debug/$bin"
    if sudo cmp -s "$artifact" "$destination" && [[ $(stat -c %a "$destination") == 755 ]]; then
        echo "Current: $destination"
        continue
    fi
    case "$bin" in
        bubblewm-session|bubblewm-session-worker|bubblewm-greeter) touch "$pending_restart" ;;
    esac
    temporary=$(sudo mktemp "$destination.vm-XXXXXX")
    if ! sudo install -m 0755 "$artifact" "$temporary" || ! sudo mv -fT "$temporary" "$destination"; then
        sudo rm -f "$temporary"
        exit 1
    fi
    echo "Installed: $(sha256sum "$destination")"
done

# The desktop binary runs only after login. Session processes already live at
# the greeter need a local service restart when their executable changes.
unit=bubblewm-session@2.service
main=$(systemctl show "$unit" -p MainPID --value)
if [[ -f "$pending_restart" || $(sudo readlink "/proc/$main/exe") == *' (deleted)' ]]; then
    sudo systemctl restart "$unit"
    rm -f "$pending_restart"
fi
if [[ -f "$cache/pending.json" ]]; then
    python3 - "$cache" <<'PY'
import json
from pathlib import Path
import sys

cache = Path(sys.argv[1])
pending = cache / "pending.json"
staged = cache / "sources.new"
staged.write_text(json.dumps(json.loads(pending.read_text())["files"]))
staged.replace(cache / "sources.json")
pending.unlink()
PY
fi
