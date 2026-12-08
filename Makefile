# The targets and why they wrap uv run: CONTRIBUTING.md, Context.
# --directory is uv's flag and moves the process first, so -C is `.`, never the directory again.

.PHONY: check quality test build quality-rust quality-python quality-docs test-rust test-python

check: quality test

quality: quality-rust quality-python quality-docs

quality-rust:
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run quality -C vector-bindings

quality-python:
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run quality -C vector-vrl
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run quality -C build

# Root docs/, README and CONTRIBUTING sit outside every component, and lint-docs reads .hyperi-ci.yaml from the directory it lints.
quality-docs:
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci lint-docs .

test: test-rust test-python

test-rust:
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run test -C vector-bindings

test-python:
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run test -C vector-vrl
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run test -C build

build:
	uvx --python 3.15 --from 'hyperi-ci>=2.17.14' hyperi-ci run build -C vector-vrl
