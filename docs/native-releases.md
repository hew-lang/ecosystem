# Native release cohorts

Native attachments are qualified for one Hew SDK version, Rust toolchain and
host: Linux x86_64 and arm64, macOS arm64 and Windows x86_64. Source package versions change when their contents or compatibility
range change. Each compiler release gets its own native attachment identity.
The current source cohort supports the Hew range stated in the
[README](../README.md#packages).

Publish the attachments before the Hew release is public, so that nobody
installs a package without one. An attachment is keyed by the package's source,
the Hew version, and the Rust release and host; it holds nothing of the SDK
itself. One built with the SDK from the release branch therefore serves the
published release too.

Once the release branch's **Release** run in hew has passed, run the
**Publish packages** workflow on `main`, setting:

- `native_packages`: `all`, or package paths such as `net/http db/postgres`.
- `native_hosts`: `all`, `linux`, `x86_64`, `aarch64`, `macos-aarch64` or
  `windows-x86_64`.
- `native_sdk_version`: the exact official release, for example `0.16.0`.
- `native_sdk_run`: the ID of that run, which must be for `release/vX.Y.Z` or
  the tag `vX.Y.Z`. Leave it empty to use the public release.
  Branches cut before hew's `name-release-commit` action build a development
  version, which the workflow refuses; use the tag's run for those, one host at
  a time as its SDK is uploaded.
- `native_source`: leave it empty, unless the packages on `main` no longer
  support that release. Then give the last commit on `main` whose packages do,
  such as `3aa4b1252c1bdca75dd0cda2870ec10226f85e9b` for Hew 0.15.

Then run it again with `native_qualify` checked. It installs every package on a
machine without Rust and runs its tests and examples. Only Linux runners have
the database and queue servers, so on macOS and Windows the packages that need
one are linked but not run.

If the release branch moves to another commit afterwards, run the qualification
again with its new run. The attachments stay, unless the Rust release or the
C ABI that `hew-cabi` describes changed: then the packages need new versions. When the
release is public, qualify once more with `native_sdk_run` empty.

The native jobs use `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15` and
`windows-2022`. They download the
matching official SDK and verify its reported version, and its checksum from the
release or from the run's artifact.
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
  NATIVE_SDK_ROOT=/path/to/official/sdk NATIVE_SDK_VERSION=0.16.0
```

`native-build` builds missing archives locally. `native-publish` additionally
uses the existing GitHub Actions trusted publishing path. The workflow enables
system-dependency installation on its disposable runners; local builds expect
their package prerequisites to be installed already.
