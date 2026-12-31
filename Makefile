# Local entry points for the checks and publish path the workflows run.
#
#   make lint                                    Rust formatting and clippy
#   HEW_SOURCE=<hew checkout> make toolchain     build the pinned hew binary
#   make check                                   hew fmt and hew check, every source
#   make test                                    every package's Hew tests and examples
#   make test-native                             the same for NATIVE_PACKAGES
#   make test-crates                             the native crates' Rust tests
#   make publish-check                           dry-run the workspace publish
#   make publish                                 publish every new member version
#   make native-sqlite                           build a Linux x86_64 native archive
#
# `make test`, `make test-native` and `make test-crates` need the
# docker-compose.yml services: `docker compose up --detach --wait`. `make test-native` also needs the
# system libraries its packages link: ImageMagick 7 development files with
# pkg-config.

SHELL := /bin/bash
.SHELLFLAGS := -eu -o pipefail -c

include toolchain.env

TOOLCHAIN_TARGET := $(CURDIR)/.tooling/target
HEW_BIN := $(TOOLCHAIN_TARGET)/release-lib/hew
# The compiler every Hew target runs; set HEW to use another build.
HEW ?= $(HEW_BIN)
# The MQTT test broker's host port. docker-compose.yml holds the default; set
# HEW_MQTT_PORT for both `docker compose up` and make to use another port.
HEW_MQTT_PORT ?= $(shell sed -n 's/.*HEW_MQTT_PORT:-\([0-9]*\)}.*/\1/p' docker-compose.yml)
export HEW_MQTT_PORT

# The S3 test endpoint's host port, read from docker-compose.yml the same way.
HEW_S3_PORT ?= $(shell sed -n 's/.*HEW_S3_PORT:-\([0-9]*\)}.*/\1/p' docker-compose.yml)
export HEW_S3_PORT
# Where publish credentials come from: `credentials` (hew pkg login and hew pkg key
# generate) or `github-actions` (trusted publishing from publish.yml).
PUBLISH_AUTH ?= credentials
# Optional archives matched to their source packages by the publisher.
NATIVE_ARCHIVES ?=
# Archive construction is independent of registry authentication/publication.
NATIVE_SQLITE_ARCHIVE ?= $(CURDIR)/.tooling/native-packages/hew.db.sqlite.tar.zst

# Tracked Hew sources. The hew/ mirror is symlinks, so nothing under it is
# listed twice.
HEW_SOURCES = $(shell git ls-files '*.hew')
# Every package: each directory holding a hew.toml, outside the hew/ mirror.
PACKAGES := $(filter-out hew/%,$(patsubst %/hew.toml,%,$(wildcard */hew.toml */*/hew.toml)))
# Packages whose native crates link system libraries beyond the base image.
NATIVE_PACKAGES := image/magick
# Packages that depend on another member. `hew pkg install` links that member into
# the package's .hew/packages, following the tracked hew.lock.
LOCKED_PACKAGES := $(filter-out hew/%,$(patsubst %/hew.lock,%,$(wildcard */hew.lock */*/hew.lock)))

.PHONY: lint toolchain deps check test test-native test-crates publish-check publish native-sqlite

lint:
	cargo fmt --all -- --check
	cargo clippy --locked --workspace --all-targets -- -D warnings

deps:
	for package in $(LOCKED_PACKAGES); do \
		(cd "$$package" && "$(HEW)" pkg install --locked); \
	done

# `hew check` takes one input, so every source is checked in turn and every
# failure is reported before the target fails.
check: deps
	"$(HEW)" fmt --check $(HEW_SOURCES)
	status=0; \
	for source in $(HEW_SOURCES); do \
		"$(HEW)" check --Werror "$$source" || status=1; \
	done; \
	exit "$$status"

# `hew test` finds every #[test] below each package: inline module tests,
# tests/, and the test in each example that runs it.
test: deps
	"$(HEW)" test $(filter-out $(NATIVE_PACKAGES) db/redis,$(PACKAGES))
	# A blocking subscription would starve its publisher on a single worker.
	HEW_WORKERS=1 "$(HEW)" test db/redis

test-native: deps
	"$(HEW)" test $(NATIVE_PACKAGES)

# Select individual native crates for a service-specific run. CI runs all.
test-crates:
	cargo test --locked $(if $(CRATES),$(addprefix -p ,$(CRATES)),--workspace) --all-features

.PHONY: test-driver-controls
test-driver-controls:
	HEW="$(HEW)" HEW_WORKERS=1 python3 scripts/test-driver-controls.py

# Builds hew at the pinned revision from the checkout named by HEW_SOURCE.
# HEW_SOURCE must already be at HEW_REVISION: this target never moves someone
# else's checkout, it only refuses to build the wrong commit.
toolchain:
	$(if $(HEW_SOURCE),,$(error HEW_SOURCE is unset; point it at a hew checkout at $(HEW_REVISION)))
	git -C "$(HEW_SOURCE)" rev-parse --git-dir >/dev/null
	test "$$(git -C "$(HEW_SOURCE)" rev-parse HEAD)" = "$(HEW_REVISION)"
	@test -z "$$(git -C "$(HEW_SOURCE)" status --porcelain)" || { \
		echo "HEW_SOURCE has uncommitted changes; the built toolchain would not be $(HEW_REVISION)" >&2; \
		git -C "$(HEW_SOURCE)" status --short >&2; \
		exit 1; \
	}
	CARGO_TARGET_DIR="$(TOOLCHAIN_TARGET)" cargo build --locked --profile release-lib \
		-p hew-cli -p hew-lib --manifest-path "$(HEW_SOURCE)/Cargo.toml"
	test -x "$(HEW_BIN)"
	test -s "$(TOOLCHAIN_TARGET)/release-lib/libhew_native.a"
	rm -rf "$(TOOLCHAIN_TARGET)/std"
	cp -a "$(HEW_SOURCE)/std" "$(TOOLCHAIN_TARGET)/std"
	python3 scripts/check_toolchain.py "$(HEW_BIN)" "$(HEW_SOURCE)" \
		"$(HEW_REVISION)" "$(HEW_VERSION)" $(if $(filter 1,$(CHECK_CANDIDATE)),--candidate)
	@echo "pinned toolchain: $(HEW_BIN)"

# Validation, checking, packing and the registry query happen offline or
# read-only; nothing uploads.
publish-check:
	"$(HEW)" pkg publish --workspace --dry-run $(foreach archive,$(NATIVE_ARCHIVES),--native-archive "$(archive)")

publish:
	"$(HEW)" pkg publish --workspace --auth $(PUBLISH_AUTH) $(foreach archive,$(NATIVE_ARCHIVES),--native-archive "$(archive)")

# hew builds from the packed source and records that source checksum, the
# compiler/runtime identity and the target inside the archive.
native-sqlite:
	archive="$(NATIVE_SQLITE_ARCHIVE)"; \
	case "$$archive" in /*) ;; *) archive="$(CURDIR)/$$archive" ;; esac; \
	mkdir -p "$$(dirname "$$archive")"; \
	cd db/sqlite && "$(HEW)" pkg native build \
		--target x86_64-unknown-linux-gnu --output "$$archive"

# Native attachment cohorts use an official SDK, never the source-built publisher.
NATIVE_COHORT ?= all
NATIVE_HOST ?= x86_64
NATIVE_SDK_ROOT ?=
NATIVE_SDK_VERSION ?=
NATIVE_OUTPUT ?= $(CURDIR)/.tooling/native-packages
NATIVE_RELEASE_ARGS ?=

.PHONY: native-plan native-build native-publish native-qualify test-native-release lint-native-release check-compat
native-plan:
	python3 scripts/native-release.py plan --packages "$(NATIVE_COHORT)" --hosts "$(NATIVE_HOST)"

native-build:
	python3 scripts/native-release.py batch --packages "$(NATIVE_COHORT)" --host "$(NATIVE_HOST)" --sdk "$(NATIVE_SDK_ROOT)" --version "$(NATIVE_SDK_VERSION)" --output "$(NATIVE_OUTPUT)" $(NATIVE_RELEASE_ARGS)

native-qualify:
	python3 scripts/native-release.py qualify --packages "$(NATIVE_COHORT)" --host "$(NATIVE_HOST)" --sdk "$(NATIVE_SDK_ROOT)" --version "$(NATIVE_SDK_VERSION)" --output "$(NATIVE_OUTPUT)"

# hew.compiler comes from a Hew release: its source from a checkout of the tag,
# and its runtime module from the SDK, so that what it compiles runs with that
# release's `hew`. It refuses to replace a package that is already written.
COMPILER_PACKAGE := $(CURDIR)/.tooling/compiler
.PHONY: compiler-package compiler-publish
compiler-package:
	$(if $(HEW_SOURCE),,$(error HEW_SOURCE is unset; point it at a hew checkout at v$(NATIVE_SDK_VERSION)))
	test "$$(git -C "$(HEW_SOURCE)" rev-parse HEAD)" = \
		"$$(git -C "$(HEW_SOURCE)" rev-parse "v$(NATIVE_SDK_VERSION)^{commit}")"
	cd "$(HEW_SOURCE)" && cargo run --locked --quiet -p xtask -- compiler-package \
		--output "$(COMPILER_PACKAGE)" --rev "$$(git rev-parse HEAD)" \
		--runtime "$(abspath $(NATIVE_SDK_ROOT))/lib/wasm32-wasip1/hew_runtime.wasm"

compiler-publish:
	cd "$(COMPILER_PACKAGE)" && "$(abspath $(NATIVE_SDK_ROOT))/bin/hew" pkg publish --auth $(PUBLISH_AUTH)

native-publish:
	$(MAKE) native-build NATIVE_RELEASE_ARGS="--publish $(NATIVE_RELEASE_ARGS)"

test-native-release:
	python3 -m unittest discover -s scripts/tests -p 'test_native_release.py'

# The packages' hew range, the pinned toolchain and the README must agree.
check-compat:
	python3 scripts/check-compat.py
	python3 -m unittest discover -s scripts/tests -p 'test_check_*.py'

# Focused checks for the native release adapter and its opt-in workflow.
lint-native-release:
	ruff check scripts/native-release.py scripts/tests/test_native_release.py
	ruff format --check scripts/native-release.py scripts/tests/test_native_release.py
	actionlint .github/workflows/publish.yml .github/workflows/ci.yml
	shellcheck scripts/setup-native-system-deps.sh
	git diff --check
