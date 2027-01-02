# Toolchain pin

Every package in this repository is validated against one exact Hew compiler
build, pinned in [`toolchain.env`](../toolchain.env) together with the LLVM
release; that file's header says what each pin means.
CI builds the pinned revision from source before it checks anything here, so a
green run means the packages work against that compiler and not merely against
whatever the runner happened to have.

## Bumping the pin

1. Edit `toolchain.env`: `HEW_REVISION`, `HEW_VERSION`, and `LLVM_VERSION` if
   the compiler's LLVM requirement moved.
2. Check that the pinned `hew-cabi` still supports every native crate. Keep
   the compatible revision in `Cargo.toml` and `Cargo.lock` when adding SDK
   attachments to published packages. A new `hew-cabi` revision changes the
   packaged dependencies and requires new versions of the affected packages.
3. Rebuild and re-check: `HEW_SOURCE=<hew checkout> make toolchain`, then the
   checks below.

Before the release tag exists, validation runs `make toolchain CHECK_CANDIDATE=1`.
The compiler must report the pinned base version and a clean development
build whose Git suffix resolves to the exact source revision. The commit
count can differ in a shallow checkout. Publication uses `make toolchain`
with the exact version in the pin.

## The Rust dependency closure

`Cargo.lock` is tracked. The compiler is pinned to one revision, so the native
crates' dependency graph is pinned the same way rather than being resolved
afresh on every machine. Every `cargo` build, test and clippy run in the
Makefile, the docs and the workflows passes `--locked`, which fails when the
lockfile would have to change instead of silently changing it. Updating a
dependency is therefore a reviewed edit to `Cargo.lock`, not a side effect of
running a test.

## Compatibility

The `hew` field in each package's `hew.toml` declares the compilers its source
supports, such as `>=0.16.0, <0.17.0`. Raise the minimum when the source needs
a newer language or standard library feature.

The upper limit is the 0.x release after the pinned one. Each 0.x release may
break source, so a package is offered only to the releases it was checked with.
When the pin moves to a new 0.x release, raise the limit and publish every
package before that release ships. Bump the patch version, because a project
that asks for `^0.15.1` never takes `0.16.0`. A project on the earlier Hew keeps
the newest version made for it: `hew pkg install` and `hew update` skip a
version that needs a newer compiler.
`make check-compat` checks the manifests, the [README](../README.md#packages)
and the toolchain pin. CI validates the pinned revision. Release qualification
exercises the published SDKs.

Native attachments are specific to their recorded compiler, runtime, target
and source identities. A source package that supports more than one compiler
version still needs a matching attachment for each version; otherwise a
consumer can build the native crate from source.

## Checks

```sh
# Build the pinned compiler from source.
. ./toolchain.env
hew_source="$(mktemp -d)"
git clone https://github.com/hew-lang/hew.git "$hew_source"
git -C "$hew_source" checkout "$HEW_REVISION"
HEW_SOURCE="$hew_source" make toolchain

make check

# Start the services the tests and examples connect to.
docker compose up --detach --wait
make test test-native

# Native crate tests.
make test-crates
```

The Makefile runs `.tooling/target/release-lib/hew`; set `HEW` to use another
build.

| Target | What it does | Needs |
| --- | --- | --- |
| `check` | `hew fmt --check` and `hew check --Werror` over every tracked `.hew` file | nothing |
| `test` | `hew test` over every package directory except `NATIVE_PACKAGES`: inline module tests, `tests/`, and the test in every example | the `docker-compose.yml` services |
| `test-native` | the same over `NATIVE_PACKAGES` (ImageMagick) | the above, plus ImageMagick 7 development files and `pkg-config` |
| `test-crates` | `cargo test` over every native crate, with the integration tests | the `docker-compose.yml` services and the `test-native` libraries |
| `publish-check` | `hew pkg publish --workspace --dry-run` | read access to the registry |

The MQTT broker listens on the host port `HEW_MQTT_PORT` names, with its
default in `docker-compose.yml`. The Makefile reads that default and exports
`HEW_MQTT_PORT` to the tests, so set the variable for both
`docker compose up` and `make` to move the broker. Running `hew test
queue/mqtt` directly needs `HEW_MQTT_PORT` set.

Packages are found by their `hew.toml`, and `hew test` finds every `#[test]`
below them, so a new package, test file or example needs no list updated.
Before checking or testing, `make` runs `hew pkg install --locked` in each package
that tracks a `hew.lock`, which links the members it depends on into its
`.hew/packages`.

CI also installs the system libraries, builds ImageMagick from a pinned source
archive, and runs `make lint`. Those steps live in
[`.github/workflows/ci.yml`](../.github/workflows/ci.yml).

`make toolchain` builds the pinned binary into `.tooling/` and refuses to build
if the checkout named by `HEW_SOURCE` is not at `HEW_REVISION` or is dirty.

## Database driver tests

Start the four servers from the repository root and use the same compiler
for the driver tests and their controls. Set `HEW` to an absolute path when
overriding the default compiler. The control script uses `TMPDIR` for its
temporary source copy.

```sh
docker compose up --detach --wait mongo mysql postgres redis
HEW_WORKERS=1 make test PACKAGES="db/mongodb db/mysql db/postgres db/redis db/sql db/sqlite"
make test-crates CRATES="hew-ecosystem-db-mongodb hew-ecosystem-db-mysql hew-ecosystem-db-postgres hew-ecosystem-db-redis hew-ecosystem-db-sql hew-ecosystem-db-sqlite"
make test-driver-controls
docker compose stop mongo mysql postgres redis
```

The SQL tests expect an interrupted query to return in under a second.
The controls remove the interrupt hooks and run the same deadline and
reuse checks, expecting the queries to take at least a second. Redis and
MongoDB exercise the wait for completion directly in their normal suites.
