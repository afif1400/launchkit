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
	cargo test --locked
	cd engine && go test ./...
