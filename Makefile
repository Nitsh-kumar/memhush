.PHONY: verify check unit integration smoke plan audit
verify: check smoke plan
	python3 eval/validate.py
check: unit integration
	./scripts/cargo fmt --all -- --check
	./scripts/cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
	./scripts/cargo test --locked --workspace --all-features --doc
unit:
	python3 -m unittest discover -s eval -p "test_*.py" -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts/tests -p 'test_unit.py' -v
	./scripts/cargo test --locked --workspace --all-features --lib --bins
integration:
	PYTHONPATH=scripts python3 -m unittest discover -s scripts/tests -p 'test_integration.py' -v
	./scripts/cargo test --locked --workspace --all-features --test '*'
smoke:
	./scripts/smoke.sh
	python3 -m unittest discover -s scripts/tests -p test_socket.py -v
plan:
	python3 scripts/fleet.py plan
audit:
	python3 scripts/fleet.py audit
