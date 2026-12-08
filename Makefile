# The targets and why they wrap uv run: CONTRIBUTING.md, Context.
# hyperi-ci runs as its own tool on its own Python floor, never inside a component's env, which would pin an older release.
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

test-python:
	cd vector-vrl && $(HYPERCI) run test -C .
	cd build && $(HYPERCI) run test -C .

build:
	cd vector-vrl && $(HYPERCI) run build -C .
