# Changelog

## Unreleased

### Errors

- Every package's error type implements `Display` and `Error`, so a failed call propagates with `?` out of a function that `fails dyn Error`, and an error prints with `f"{error}"`.

### Database drivers

- MongoDB, MySQL, PostgreSQL, Redis and SQLite now open and use typed,
  actor-owned connections on Hew’s blocking pool.
- SQL drivers add `query_with_timeout` and request interruption on expiry.
  MongoDB adds `find_with_timeout` and Redis adds `subscribe_once_with_timeout`.
  Both wait for the native operation to finish before reporting expiry.
- Exhaustive matches on `SqliteError`, `MysqlError`, `PostgresError` and
  `MongoError` must handle the new `Timeout(string)` variant. Redis uses
  its existing `Timeout` variant. Pool failures use `Internal`.
