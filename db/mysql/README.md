# hew.db.mysql

`hew.db.mysql` owns each MySQL connection in an actor. Operations fail with a
typed `MysqlError`, which a call reports as `.Err(.Failed(error))`; query
replies are immutable wire-safe snapshots, and SQL `NULL` is represented by `CellValue.Null` rather than an empty-string sentinel.
`QueryResult`, `Row` and `CellValue` come from [`hew.db.sql`](../sql/README.md),
shared with SQLite and PostgreSQL.

```hew
import hew.db.mysql;

import std.encoding.utf8;

fn main() {
    let db = spawn mysql.Conn { url: "mysql://hew:hew@127.0.0.1:3306/hew_test" };
    match db.query_with_timeout("SELECT 41 AS value", 2s) {
        .Ok(query) => match query.rows[0].values[0] {
            .Text(value) => println(utf8.decode_lossy(value)),
            .Null => println("value is NULL"),
        }
        .Err(.Failed(.Timeout(message))) => println(message),
        .Err(.Failed(error)) => println(mysql.error_message(error)),
        .Err(_) => println("MySQL actor did not reply"),
    }
    stop(db);
    stopped(db);
}
```

The checked example lives at [`examples/basic.hew`](examples/basic.hew). With
MySQL listening locally and the `hew_test` database/user configured, run it from
the ecosystem checkout:

```sh
hew run --pkg-path . db/mysql/examples/basic.hew
```

Parameterized methods accept `Vec<Param>` from `hew.db.sql`. For example,
`[Param.Int(42), Param.Text("First line\nSecond line"), Param.Null]` binds three
values. Use `Param.Bytes(data)` for arbitrary binary data, including invalid
UTF-8. Empty values and NULL stay distinct. See [typed SQL parameters](../sql/README.md)
for all six variants and database-specific conversions. Cell payloads remain
`bytes`, preserving exact values. SQL strings cross the native boundary with
explicit lengths.

## Deadlines and cancellation

The actor owns one `MysqlConnection` resource. Opening the session, running
commands and disconnecting on stop use `#[blocking_on]`, so other actors can
run even with one worker.

Use `query_with_timeout(sql, budget)` with a `duration` such as `2s` to limit
the native operation. An expired budget returns
`.Err(.Failed(.Timeout(message)))`. If the blocking pool cannot run the call,
the handler returns `MysqlError.Internal`. A shorter deadline on the actor
call itself can end the caller’s wait before the handler replies.

The driver sends `KILL QUERY` for the session ID over a separate connection.
The account must be able to open that connection and cancel its own query.
The driver checks both server UUIDs and skips the request if it cannot
confirm that the session ID belongs to the same MySQL instance.
Cancellation is best effort. The driver waits for the call and any
cancellation request to finish before you can reuse the connection.
