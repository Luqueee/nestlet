# The four commands of sdks/README.md. Needs PROTOC and the protoc plugins (NESTLET_GO_BIN or PATH)
# for generate and check-generated, and a built nestlet-host (NESTLET_HOST_BIN) for conformance-fake.
.PHONY: generate check-generated conformance-fake verify

generate:
	scripts/generate.sh

check-generated:
	scripts/generate.sh --check

conformance-fake:
	go run ./conformance --host fake

verify:
	@test -z "$$(gofmt -l .)" || { gofmt -l .; echo "gofmt: format the files above" >&2; exit 1; }
	go vet ./...
	go test ./...
	$(MAKE) check-generated
	$(MAKE) conformance-fake
