# The commands of sdks/README.md. Needs uv; PROTOC and cargo (or NESTLET_CODEGEN) for generate and
# check-generated; and a built nestletd (NESTLET_HOST_BIN) for conformance-fake.
# conformance-real and conformance-engine are opt-in: they need QEMU/KVM (see README.md).
# UV_PYTHON selects the interpreter, 3.11 or later.
.PHONY: generate check-generated conformance-fake conformance-real conformance-engine test verify

run := uv run --locked

generate:
	scripts/generate.sh

check-generated:
	scripts/generate.sh --check

conformance-fake:
	$(run) python -m conformance --host fake

conformance-real:
	$(run) python -m conformance --host real

conformance-engine:
	$(run) python -m conformance --host engine

test:
	$(run) python -W error -m unittest discover -s tests -t .

verify:
	$(run) ruff format --check .
	$(run) ruff check .
	$(run) mypy
	$(MAKE) test
	$(MAKE) check-generated
	$(MAKE) conformance-fake
