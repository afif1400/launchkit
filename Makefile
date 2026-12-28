.PHONY: build test
build:
	cargo build --release --locked

test: build
	python3 tests/workflow.py
	python3 tests/hook.py
	cargo test --locked
	cargo test --release --locked -- --ignored --exact engine::config::tests::limits::hostile_inputs_stay_within_limits
	python3 tests/parity/test_run.py
	python3 tests/parity/run.py --golden --skip-repos
