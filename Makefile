# Harbor mode gates. The workspace has no build system beyond cargo; these targets wrap
# the bc-harbor test binaries so the recall/precision selftest and the cassette-mutation
# regression net can be run by name (and in CI) without remembering the incantations.
.PHONY: harbor-selftest harbor-mutate harbor-test

harbor-selftest:
	cargo test -p bc-harbor --test selftest

harbor-mutate:
	cargo test -p bc-harbor --test mutate

harbor-test: harbor-selftest harbor-mutate