#!/bin/sh
set -eu
./scripts/cargo build --quiet --locked -p pm-daemon -p pm-cli
dir=$(mktemp -d /tmp/memhush.XXXXXXXX)
dir=$(cd "$dir" && pwd -P)
export MEMHUSH_SOCKET="$dir/test.sock"
"${CARGO_TARGET_DIR:-target}/debug/memhush-daemon" &
pid=$!
cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    rm -f "$MEMHUSH_SOCKET"
    rmdir "$dir"
}
trap cleanup EXIT
python3 - <<'PY'
import json, os, socket, time
path = os.environ["MEMHUSH_SOCKET"]
for _ in range(100):
    if os.path.exists(path):
        break
    time.sleep(0.02)
with socket.socket(socket.AF_UNIX) as client:
    client.settimeout(3)
    client.connect(path)
    request = dict(v=1, id="smoke-1", method="memory.health", params={})
    client.sendall(json.dumps(request).encode()+b'\n')
    reply = json.loads(client.makefile().readline())
    if reply != dict(v=1, id="smoke-1", ok=True, result=dict(v=1, locked=True)):
        raise SystemExit(f"unexpected health response {reply}")
    print("Locked daemon health passed")
PY
cli="${CARGO_TARGET_DIR:-target}/debug/memhush"
test "$("$cli" status)" = "locked"
test "$("$cli" doctor)" = "Private socket verified. Protocol v1. Store is locked."
