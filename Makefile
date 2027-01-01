# The targets and why hyperi-ci runs as its own tool: CONTRIBUTING.md.
# Each target enters the component first, so -C is `.`, never the directory again.

HYPERCI ?= uvx --python 3.15 --refresh hyperi-ci

.PHONY: check quality test build quality-rust quality-python quality-docs test-rust test-python

check: quality test

quality: quality-rust quality-python quality-docs

quality-rust:
	cd vector-bindings && $(HYPERCI) run quality -C .

quality-python:
	cd vector-vrl && $(HYPERCI) run quality -C .
	cd build && $(HYPERCI) run quality -C .

# Root docs/, README and CONTRIBUTING sit outside every component, and lint-docs reads .hyperi-ci.yaml from the directory it lints.
quality-docs:
	$(HYPERCI) lint-docs .

test: test-rust test-python

test-rust:
	cd vector-bindings && $(HYPERCI) run test -C .

# `uv run` keeps the built extension when only Rust source changes, so rebuild it first.
test-python:
	cd vector-vrl && uv sync --all-extras --reinstall-package vector-vrl
	cd vector-vrl && $(HYPERCI) run test -C .
	cd build && $(HYPERCI) run test -C .

build:
	cd vector-vrl && $(HYPERCI) run build -C .
