# Native release cohorts

Native attachments are qualified for one Hew SDK version, Rust toolchain and
host: Linux x86_64 and arm64, macOS arm64 and Windows x86_64. Source package versions change when their contents or compatibility
range change. Each compiler release gets its own native attachment identity.
The current source cohort supports the Hew range stated in the
[README](../README.md#packages).

After the next official SDK is published, run the existing **Publish packages**
workflow on `main`, setting:

- `native_packages`: `all`, or package paths such as `net/http db/postgres`.
- `native_hosts`: `all`, `linux`, `x86_64`, `aarch64`, `macos-aarch64` or
  `windows-x86_64`.
- `native_sdk_version`: the exact official release, for example `0.15.0`.

Then run it again with `native_qualify` checked. It installs every package on a
machine without Rust and runs its tests and examples. Only Linux runners have
the database and queue servers, so on macOS and Windows the packages that need
one are linked but not run.

To have the archives ready when a release goes public, build them ahead from the
dry run that hew's Release workflow makes of the release commit. Set
`native_sdk_run` to that run's id; this publishes nothing. Once the release is
public, run the workflow with `native_archives_run` set to the id of the run
that built the archives. Build again if the release commit changes.

The native jobs use `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15` and
`windows-2022`. They download the
matching official SDK and verify its release checksum and reported version.
The repository's pinned Rust toolchain must match the SDK runtime; `hew pkg native
build` checks this before compilation. The SDK supplies the publisher CLI.

For each selected package the batch first checks the local source against its
published version. A fresh consumer install then verifies any existing native
attachment through Hew's ordinary signature, source and native-cache checks.
Verified attachments are recorded and skipped. For a missing attachment,
`hew pkg native build` runs in the installed package so the native descriptor retains
the checksum of the exact published source archive. The trusted workflow then
uploads it with `hew pkg publish --auth github-actions --native-archive`. An unreadable or invalid attachment stops the batch.
Retries use this same path and verify earlier successful uploads before building.

Each host uploads its native archives and `receipt.json`, containing the SDK
archive checksum and each verified, built or published disposition. Existing
source publication and explicit publisher CLI overrides remain available when
`native_packages` is empty.

## Package dispositions

The Linux hosts build every native package. macOS and Windows build all but
`image/magick`, which needs the system's ImageMagick; its users compile it there.

| Package path | Build and consumer prerequisites |
| --- | --- |
| `db/sqlite` | SQLite is bundled in the Rust archive. |
| `db/postgres` | Native Rust client; PostgreSQL service needed for functional tests. |
| `db/mysql` | Rust client with rustls; MySQL service needed for functional tests. |
| `db/redis` | Native Rust client; Redis service needed for functional tests. |
| `db/mongodb` | Rust client with rustls; MongoDB service needed for functional tests. |
| `net/http` | Native HTTP parser/server adapter. |
| `queue/mqtt` | Plain TCP client; MQTT broker needed for functional tests. |
| `queue/nats` | Native client; NATS service needed for functional tests. |
| `storage/s3` | Rustls HTTPS client; S3-compatible service needed for functional tests. |
| `metrics` | Native Prometheus adapter. |
| `image/magick` | ImageMagick 7 MagickWand, delegates and development headers; matching runtime libraries remain required by consumers. |

The existing pinned ImageMagick 7 dependency recipe is shared with package CI.
On disposable publishing runners it runs only when a missing selected package
needs a build. Installing an attachment supplies its Rust archive; external
system libraries and service availability remain ordinary package prerequisites.
Host builds and archive publication establish native availability. Actual
consumer execution with the next SDK is a separate qualification result.

## Local preparation

```sh
make native-plan NATIVE_COHORT=all NATIVE_HOST=all
make test-native-release
make native-build NATIVE_COHORT=net/http NATIVE_HOST=x86_64 \
  NATIVE_SDK_ROOT=/path/to/official/sdk NATIVE_SDK_VERSION=0.15.0
```

`native-build` builds missing archives locally. `native-publish` additionally
uses the existing GitHub Actions trusted publishing path. The workflow enables
system-dependency installation on its disposable runners; local builds expect
their package prerequisites to be installed already.
