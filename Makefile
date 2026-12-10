BIN := target/release
ifeq ($(OS),Windows_NT)
EXT := .exe
endif

.PHONY: build test
build:
	cargo build --release --locked
	cd engine && go build -trimpath -o ../$(BIN)/launchkit-engine$(EXT) .

test: build
	python3 tests/workflow.py
	python3 tests/parity/test_capture_config.py
	cargo test --locked
	cargo test --release --locked -- --ignored --exact engine::config::tests::limits::hostile_inputs_stay_within_limits
	cd engine && go test ./...
	python3 tests/parity/test_run.py
	python3 tests/parity/run.py --skip-repos
	python3 tests/parity/run.py --golden --skip-repos
