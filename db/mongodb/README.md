# hew.db.mongodb

`hew.db.mongodb` is an actor-owned MongoDB client. Documents, filters, and
updates are JSON objects. Every operation fails with a typed `MongoError`,
which a call reports as `.Err(.Failed(error))`; missing
documents are represented by `DocumentLookup.Missing`, separately from
connection and query failures.

```hew
import hew.db.mongodb;

fn main() {
    let db = spawn mongodb.Conn { uri: "mongodb://127.0.0.1:27017/?serverSelectionTimeoutMS=2000", database: "example" };
    match db.insert_one("users", "{\"name\":\"Alice\",\"age\":30}") {
        .Ok(id) => println(f"inserted {id}"),
        .Err(.Failed(error)) => println(mongodb.error_message(error)),
        .Err(_) => println("MongoDB actor did not reply"),
    }
    match db.find_with_timeout("users", "{\"name\":\"Alice\"}", 2s) {
        .Ok(result) => println(f"found {result.documents.len()} users"),
        .Err(.Failed(.Timeout(message))) => println(message),
        .Err(.Failed(error)) => println(mongodb.error_message(error)),
        .Err(_) => println("MongoDB actor did not reply"),
    }
    stop(db);
    stopped(db);
}
```

The checked example lives at [`examples/basic.hew`](examples/basic.hew). Run
it from the ecosystem checkout with a MongoDB server listening locally:

```sh
hew run --pkg-path . db/mongodb/examples/basic.hew
```

Construction performs a server ping. The `serverSelectionTimeoutMS` URI option
sets how long it waits for a server; without it, the MongoDB driver waits 30
seconds. The example waits two. An unreachable server is preserved as
`MongoError.Connect`; later calls do not disguise it as an empty result.
The native package accepts direct `mongodb://` seed-list URIs; DNS SRV
discovery through `mongodb+srv://` is not enabled in this portable static-link
profile.

`find_one` returns `DocumentLookup.Missing` when no document matches. `find`
returns an immutable `QueryResult` containing every matching document. The
native MongoDB cursor is a private Hew `#[resource]`: it is always closed
before the actor replies, including query-row and serialization failure paths.
The actor closes its client in its stop hook.

All Hew-to-native string inputs cross as managed Hew strings, which carry an
exact byte length, and all native data results return as owned Hew `bytes`
triples before Hew decodes their UTF-8 JSON or identifier text. Document
values are therefore never truncated at embedded NUL bytes; valid JSON escapes
are preserved, while invalid raw NUL in JSON is reported as
`MongoError.InvalidJson` instead of changing the submitted value.

Native unit tests run without a server:

```sh
cargo test --locked -p hew-ecosystem-db-mongodb
```

The public Hew test deliberately uses an unreachable bounded-time URI to cover
connection failure and post-close behaviour without external services:

```sh
hew test db/mongodb/tests/public_api.hew
```

With MongoDB listening on `127.0.0.1:27017`, the service-backed suite covers
successful CRUD, missing documents, invalid JSON for every operation, exact
counts, query contents, and repeated cursor lifecycle behaviour:

```sh
hew test db/mongodb/tests/integration.hew
```

## Deadlines and cancellation

The actor owns one `MongoConnection` resource. Opening the session, running
commands and disconnecting on stop use `#[blocking_on]`, so other actors can
run even with one worker.

Use `find_with_timeout(collection, filter, budget)` with a `duration` such as
`2s` to limit the native operation. An expired budget returns
`.Err(.Failed(.Timeout(message)))`. If the blocking pool cannot run the call,
the handler returns `MongoError.Internal`. A shorter deadline on the actor
call itself can end the caller’s wait before the handler replies.

The synchronous MongoDB client has no thread-safe interrupt for a running find
or cursor read. The call finishes before the handler reports the timeout.
