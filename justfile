default: check

fmt:
    ./scripts/cargo fmt --all

check:
    make check

smoke:
    make smoke

harness:
    make verify
