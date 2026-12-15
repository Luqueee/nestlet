# The four commands of sdks/README.md. Needs PROTOC and the protoc plugins (NESTLET_GO_BIN or PATH)
# for generate and check-generated, and a built nestlet-host (NESTLET_HOST_BIN) for conformance-fake.
# conformance-real is opt-in: it needs QEMU/KVM and the NESTLET_* lab variables (see README.md).
.PHONY: generate check-generated conformance-fake conformance-real verify

generate:
	scripts/generate.sh

check-generated:
	scripts/generate.sh --check

conformance-fake:
	go run ./conformance --host fake

conformance-real:
	go run ./conformance --host real

verify:
	@test -z "$$(gofmt -l .)" || { gofmt -l .; echo "gofmt: format the files above" >&2; exit 1; }
	go vet ./...
	go test ./...
	$(MAKE) check-generated
	$(MAKE) conformance-fake
