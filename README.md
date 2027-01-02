# Hew ecosystem

Hew is a statically typed language whose concurrency is built from actors:
state is owned by an actor, and callers reach it through a `receive fn` call.
This repository holds the official Hew packages: thin, typed wrappers over the
databases, brokers, and services a service usually needs, plus a few pure Hew
libraries for checking and testing code. Each one is small enough to read in a
sitting.

## Packages

Every package uses a dotted name (`hew.math.stats`) and lives in the directory
that matches it. Each package's source requires Hew 0.16.0 or
later, before 0.17.0.
Prebuilt native libraries must match the compiler, runtime, target and
package source. See the [toolchain guide](docs/toolchain.md#compatibility).
Check a package's published versions with `hew pkg info <PACKAGE>`.

| Package | Directory | What it gives you |
| --- | --- | --- |
| `hew.auth.oauth` | `auth/oauth` | OAuth 2.0 client: PKCE authorization code, state validation, client credentials, refresh |
| [`hew.contracts`](contracts/README.md) | `contracts` | `requires!`, `ensures!` and `invariant!` checks that report the failed condition |
| `hew.dag` | `dag` | Runtime DAG parsing, validation, topological sort, and dependency-ordered routing |
| `hew.db.mongodb` | `db/mongodb` | MongoDB client with typed errors and JSON document queries |
| `hew.db.mysql` | `db/mysql` | MySQL client with typed errors and query snapshots |
| `hew.db.postgres` | `db/postgres` | PostgreSQL client with typed errors and query snapshots |
| `hew.db.redis` | `db/redis` | Redis client with typed errors, explicit misses, pipelines, and bounded pub/sub |
| `hew.db.sql` | `db/sql` | Typed SQL parameters shared by SQLite, MySQL and PostgreSQL |
| `hew.db.sqlite` | `db/sqlite` | SQLite client with typed errors and query snapshots |
| `hew.image.magick` | `image/magick` | ImageMagick 7 images with typed transformation and I/O errors |
| `hew.math.stats` | `math/stats` | Descriptive statistics, correlation, regression, streaming aggregates |
| `hew.metrics` | `metrics` | Prometheus metrics: typed counters, gauges, histograms, labels, export |
| `hew.net.http` | `net/http` | HTTP/1.1 server with typed errors and one-request handling |
| `hew.queue.mqtt` | `queue/mqtt` | MQTT 3.1.1 publish/subscribe client |
| `hew.queue.nats` | `queue/nats` | NATS pub/sub and request/reply client |
| `hew.storage.s3` | `storage/s3` | S3-compatible object storage with byte-exact values and typed errors |
| `hew.template` | `template` | Mustache-lite HTML templating with automatic escaping |
| [`hew.tournament`](tournament/README.md) | `tournament` | Check candidate implementations against a reference and pick the fastest correct one |

## Database deadlines

Each database actor owns one typed connection. A slow command leaves the
Hew worker free to run other actors. [SQLite](db/sqlite/README.md),
[MySQL](db/mysql/README.md) and [PostgreSQL](db/postgres/README.md)
request interruption when a query expires. [Redis](db/redis/README.md)
and [MongoDB](db/mongodb/README.md) wait for the native call to finish.
A timeout does not guarantee that a write was rolled back.

## Two minutes of Hew

Use the compiler pinned in the [toolchain guide](docs/toolchain.md).

`hew.math.stats` is pure Hew with no service behind it, so it is the shortest
thing here that runs. Clone this repository, make a directory beside the clone,
and write `main.hew` in it:

```sh
git clone https://github.com/hew-lang/ecosystem.git
mkdir hello && cd hello
```

```hew
import hew.math.stats;

fn main() {
    let values = [1.0, 2.0, 3.0, 4.0, 5.0];
    match stats.mean(values) {
        .Ok(mean) => println(f"mean = {mean}"),
        .Err(error) => println(stats.error_message(error)),
    }
}
```

Run it against the clone:

```sh
hew run --pkg-path ../ecosystem main.hew
```

```
mean = 3
```

`--pkg-path` points the compiler at the clone, where the `hew/` mirror tree
described in [packaging](docs/packaging.md#layout) resolves
`import hew.math.stats` without anything being installed. For a
registry-backed project, add the published package:

```sh
hew init hello-registry
cd hello-registry
hew add hew.math.stats
hew pkg install
```

Save the program as `main.hew`, then run `hew run main.hew` without `--pkg-path`.

Three things in that snippet carry across every package here. A fallible call
fails with a package-specific error enum, never a sentinel value. Variants are matched in dotted form (`.Ok`, `.Err`) because the
scrutinee's type already selects the enum. And every error enum has an
`error_message` that turns it into a printable string, so a match arm never has
to reach inside the variant to report a failure.

The service-backed packages own their connection in an actor, so a call is
`conn.query(sql)`. Each operation declares `-> T fails E`, and its answer is
`Result<T, ActorError<E, Req>>`. The compiler infers the request type `Req`.
`.Ok` carries the value and `.Err(.Failed(error))` carries the operation's
own error. A full waiter list can reject a call before the handler runs.
In that case `.Err(.Rejected(failure))` gives you the reason in
`failure.reason` and the original request in `failure.message`.

```hew
let conn = spawn postgres.Conn { connstr: "host=127.0.0.1 user=hew password=hew dbname=hew_test" };
match conn.query("select 1") {
    .Ok(query) => println(f"{query.rows.len()} rows"),
    .Err(.Failed(error)) => println(postgres.error_message(error)),
    .Err(_) => println("connection actor did not reply"),
}
stop(conn);
stopped(conn);
```

Those credentials are the ones `docker-compose.yml` starts PostgreSQL with, so
the snippet runs as written after `docker compose up --detach --wait postgres`.

Each package's `README.md` opens with a runnable example of exactly this shape,
and `examples/` holds the same program as a file you can run, with a test
that `make test` runs.

## Build, check, publish

[CONTRIBUTING.md](CONTRIBUTING.md) lists what to run before pushing.
[`docs/toolchain.md`](docs/toolchain.md) covers the pinned compiler, how to
move the pin, and the checks; [`docs/packaging.md`](docs/packaging.md)
covers package layout and the native-crate contract.

`hew.image.magick` needs the ImageMagick 7 development files installed; see
[`image/magick/README.md`](image/magick/README.md).

## Documentation

The language itself is documented at
[hew-lang/hew](https://github.com/hew-lang/hew) — start with
`docs/hew-language-guide.md` there for the type system, actors, and ownership
rules the packages here assume you know.

## Licence

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your
option. See [CONTRIBUTING.md](CONTRIBUTING.md) to add a package and
[SECURITY.md](SECURITY.md) to report a vulnerability.

Native attachment cohorts for official SDK releases are described in
[Native releases](docs/native-releases.md).
