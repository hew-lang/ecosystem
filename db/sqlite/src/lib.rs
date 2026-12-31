#![expect(
    clippy::undocumented_unsafe_blocks,
    reason = "C ABI entry points validate pointer/length and registered-handle contracts before each unsafe call"
)]
#![expect(
    clippy::single_match_else,
    reason = "explicit match arms keep fail-closed registry and numeric conversion paths visible"
)]

//! Native `SQLite` support for `hew.db.sqlite`.
//!
//! The actor owns a boxed connection. Only its independent interrupt
//! capability can race an operation on the session.

#[cfg(test)]
use hew_cabi::string::string_release;
use hew_cabi::string::{string_as_str, string_from_str, HewString};
use std::cell::RefCell;
use std::collections::HashMap;
use std::slice;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BytesTriple {
    ptr: *mut u8,
    offset: u32,
    len: u32,
}

fn empty_bytes() -> BytesTriple {
    BytesTriple {
        ptr: std::ptr::null_mut(),
        offset: 0,
        len: 0,
    }
}

fn owned_bytes(value: &[u8]) -> BytesTriple {
    if value.is_empty() {
        return empty_bytes();
    }
    let capacity = value.len().max(16);
    let Ok(capacity_u32) = u32::try_from(capacity) else {
        std::process::abort();
    };
    let Ok(value_len) = u32::try_from(value.len()) else {
        std::process::abort();
    };
    let Some(allocation_len) = capacity.checked_add(8) else {
        std::process::abort();
    };
    let base = hew_cabi::mem::buf_alloc(allocation_len).cast::<u8>();
    unsafe {
        std::ptr::copy_nonoverlapping(1_u32.to_ne_bytes().as_ptr(), base, 4);
        std::ptr::copy_nonoverlapping(capacity_u32.to_ne_bytes().as_ptr(), base.add(4), 4);
        let data = base.add(8);
        std::ptr::copy_nonoverlapping(value.as_ptr(), data, value.len());
        BytesTriple {
            ptr: data,
            offset: 0,
            len: value_len,
        }
    }
}

unsafe fn bytes_arg<'a>(value: *const BytesTriple, label: &str) -> Option<&'a [u8]> {
    let Some(value) = (unsafe { value.as_ref() }) else {
        set_error(
            ErrorKind::InvalidInput,
            format!("{label} bytes pointer is null"),
        );
        return None;
    };
    if value.len == 0 {
        return Some(&[]);
    }
    if value.ptr.is_null() {
        set_error(
            ErrorKind::InvalidInput,
            format!("{label} bytes data is null"),
        );
        return None;
    }
    unsafe {
        Some(slice::from_raw_parts(
            value.ptr.add(value.offset as usize),
            value.len as usize,
        ))
    }
}

unsafe fn params_input(value: *const BytesTriple) -> Option<Vec<hew_ecosystem_db_sql::Param>> {
    let value = unsafe { bytes_arg(value, "parameter") }?;
    match hew_ecosystem_db_sql::decode(value) {
        Ok(value) => Some(value),
        Err(error) => {
            set_error(ErrorKind::InvalidInput, error);
            None
        }
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ErrorKind {
    None = 0,
    Open = 1,
    InvalidInput = 2,
    Query = 3,
    Closed = 4,
    Internal = 5,
}

#[derive(Debug)]
struct ErrorState {
    kind: ErrorKind,
    message: String,
}

thread_local! {
    static LAST_ERROR: RefCell<ErrorState> = const { RefCell::new(ErrorState {
        kind: ErrorKind::None,
        message: String::new(),
    }) };
}

fn clear_error() {
    LAST_ERROR.with(|state| {
        let mut state = state.borrow_mut();
        state.kind = ErrorKind::None;
        state.message.clear();
    });
}

fn set_error(kind: ErrorKind, message: impl Into<String>) {
    LAST_ERROR.with(|state| {
        let mut state = state.borrow_mut();
        state.kind = kind;
        state.message = message.into();
    });
}

unsafe fn sql_input<'a>(value: *const HewString) -> Option<&'a str> {
    let value = unsafe { string_as_str(value) };
    if value.as_bytes().contains(&0) {
        set_error(ErrorKind::InvalidInput, "SQL contains an embedded NUL byte");
        None
    } else {
        Some(value)
    }
}

#[derive(Debug)]
struct SqliteResult {
    columns: Vec<String>,
    rows: Vec<Vec<Option<Vec<u8>>>>,
}

static OPEN: AtomicI64 = AtomicI64::new(0);
static RESULTS: LazyLock<Mutex<HashMap<i64, Arc<SqliteResult>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_RESULT: AtomicI64 = AtomicI64::new(1);

fn next_handle(counter: &AtomicI64) -> Option<i64> {
    let handle = counter.fetch_add(1, Ordering::Relaxed);
    (handle > 0).then_some(handle)
}

fn register<T>(
    registry: &Mutex<HashMap<i64, Arc<T>>>,
    counter: &AtomicI64,
    value: T,
    label: &str,
) -> i64 {
    let Some(handle) = next_handle(counter) else {
        std::process::abort();
    };
    match registry.lock() {
        Ok(mut values) => {
            values.insert(handle, Arc::new(value));
            handle
        }
        Err(_) => {
            set_error(
                ErrorKind::Internal,
                format!("SQLite {label} registry is unavailable"),
            );
            0
        }
    }
}

fn registered<T>(
    registry: &Mutex<HashMap<i64, Arc<T>>>,
    handle: i64,
    label: &str,
) -> Option<Arc<T>> {
    let value = match registry.lock() {
        Ok(values) => values.get(&handle).cloned(),
        Err(_) => {
            set_error(
                ErrorKind::Internal,
                format!("SQLite {label} registry is unavailable"),
            );
            return None;
        }
    };
    if value.is_none() {
        set_error(ErrorKind::Closed, format!("SQLite {label} is closed"));
    }
    value
}

fn unregister<T>(registry: &Mutex<HashMap<i64, Arc<T>>>, handle: i64) {
    match registry.lock() {
        Ok(mut values) => {
            values.remove(&handle);
        }
        Err(_) => std::process::abort(),
    }
}

fn result(handle: i64) -> Option<Arc<SqliteResult>> {
    registered(&RESULTS, handle, "query result")
}

fn driver_params(params: Vec<hew_ecosystem_db_sql::Param>) -> Vec<rusqlite::types::Value> {
    use hew_ecosystem_db_sql::Param;
    use rusqlite::types::Value;
    params
        .into_iter()
        .map(|param| match param {
            Param::Null => Value::Null,
            Param::Bool(value) => Value::Integer(i64::from(value)),
            Param::Int(value) => Value::Integer(value),
            Param::Float(value) => Value::Real(value),
            Param::Text(value) => Value::Text(value),
            Param::Bytes(value) => Value::Blob(value),
        })
        .collect()
}

fn query_result(
    connection: &mut Session,
    sql: &str,
    params: &[&dyn rusqlite::types::ToSql],
) -> Result<SqliteResult, rusqlite::Error> {
    let mut statement = connection.inner.prepare(sql)?;
    let columns = statement
        .column_names()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let column_count = columns.len();
    let mapped = statement.query_map(params, |row| {
        let mut values = Vec::with_capacity(column_count);
        for index in 0..column_count {
            let value = match row.get_ref(index)? {
                rusqlite::types::ValueRef::Null => None,
                rusqlite::types::ValueRef::Integer(value) => Some(value.to_string().into_bytes()),
                rusqlite::types::ValueRef::Real(value) => Some(value.to_string().into_bytes()),
                rusqlite::types::ValueRef::Text(value) | rusqlite::types::ValueRef::Blob(value) => {
                    Some(value.to_vec())
                }
            };
            values.push(value);
        }
        Ok(values)
    })?;
    let rows = mapped.collect::<Result<Vec<_>, _>>()?;
    Ok(SqliteResult { columns, rows })
}

#[derive(Debug)]
#[repr(C)]
pub struct NativeReply {
    kind: i32,
    message: *mut HewString,
    value: i64,
}

// Capture the diagnostic on the same thread as the driver call.
fn reply(value: i64) -> NativeReply {
    NativeReply {
        kind: hew_sqlite_last_error_kind(),
        message: hew_sqlite_last_error(),
        value,
    }
}

struct Session {
    inner: rusqlite::Connection,
    pending: i64,
}

impl Drop for Session {
    fn drop(&mut self) {
        hew_sqlite_result_free(self.pending);
        OPEN.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct SqliteConnection {
    session: hew_ecosystem_db_sql::SessionSlot<Session>,
    interrupt: std::sync::OnceLock<rusqlite::InterruptHandle>,
}

impl std::fmt::Debug for SqliteConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteConnection").finish_non_exhaustive()
    }
}

#[no_mangle]
pub extern "C" fn hew_sqlite_connect() -> Box<SqliteConnection> {
    Box::default()
}

/// # Safety
/// The actor supplies a live managed string and a fresh connection.
#[no_mangle]
pub unsafe extern "C" fn hew_sqlite_open(
    conn: &SqliteConnection,
    path: *const HewString,
) -> NativeReply {
    clear_error();
    let path = unsafe { string_as_str(path) };
    match rusqlite::Connection::open(path) {
        Ok(inner) => {
            let _ = conn.interrupt.set(inner.get_interrupt_handle());
            OPEN.fetch_add(1, Ordering::Relaxed);
            *conn.session.lock() = Some(Session { inner, pending: 0 });
        }
        Err(error) => set_error(
            ErrorKind::Open,
            format!("could not open SQLite database: {error}"),
        ),
    }
    reply(0)
}

#[no_mangle]
pub extern "C" fn db_sqlite_interrupt(conn: &SqliteConnection) {
    if let Some(handle) = conn.interrupt.get() {
        handle.interrupt();
    }
}

fn run(conn: &SqliteConnection, operation: impl FnOnce(&mut Session) -> i64) -> NativeReply {
    let mut guard = conn.session.lock();
    let Some(session) = guard.as_mut() else {
        set_error(ErrorKind::Closed, "SQLite connection is closed");
        return reply(0);
    };
    // A deadline can discard a successful reply before NativeResult exists.
    // Its monotonic key is safe to retire again after a normal close.
    hew_sqlite_result_free(std::mem::take(&mut session.pending));
    reply(operation(session))
}

unsafe fn execute_impl(connection: &mut Session, sql: *const HewString) -> i64 {
    clear_error();
    let Some(sql) = (unsafe { sql_input(sql) }) else {
        return 0;
    };
    match connection.inner.execute_batch(sql) {
        Ok(()) => match i64::try_from(connection.inner.changes()) {
            Ok(count) => count,
            Err(_) => {
                set_error(ErrorKind::Internal, "SQLite affected-row count exceeds i64");
                0
            }
        },
        Err(error) => {
            set_error(ErrorKind::Query, format!("SQLite execute failed: {error}"));
            0
        }
    }
}

unsafe fn execute_params_impl(
    connection: &mut Session,
    sql: *const HewString,
    params: *const BytesTriple,
) -> i64 {
    clear_error();
    let Some(sql) = (unsafe { sql_input(sql) }) else {
        return 0;
    };
    let Some(params) = (unsafe { params_input(params) }) else {
        return 0;
    };
    let values = driver_params(params);
    let params = values
        .iter()
        .map(|value| value as &dyn rusqlite::types::ToSql)
        .collect::<Vec<_>>();
    match connection.inner.execute(sql, params.as_slice()) {
        Ok(count) => match i64::try_from(count) {
            Ok(count) => count,
            Err(_) => {
                set_error(ErrorKind::Internal, "SQLite affected-row count exceeds i64");
                0
            }
        },
        Err(error) => {
            set_error(ErrorKind::Query, format!("SQLite execute failed: {error}"));
            0
        }
    }
}

unsafe fn query_impl(
    connection: &mut Session,
    sql: *const HewString,
    params: Option<*const BytesTriple>,
) -> i64 {
    clear_error();
    let Some(sql) = (unsafe { sql_input(sql) }) else {
        return 0;
    };
    let parameter_values = if let Some(params) = params {
        let Some(params) = (unsafe { params_input(params) }) else {
            return 0;
        };
        driver_params(params)
    } else {
        Vec::new()
    };
    let parameters = parameter_values
        .iter()
        .map(|value| value as &dyn rusqlite::types::ToSql)
        .collect::<Vec<_>>();
    match query_result(connection, sql, parameters.as_slice()) {
        Ok(value) => {
            connection.pending = register(&RESULTS, &NEXT_RESULT, value, "query result");
            connection.pending
        }
        Err(error) => {
            set_error(ErrorKind::Query, format!("SQLite query failed: {error}"));
            0
        }
    }
}

/// # Safety
/// The SQL string and any parameter bytes are borrowed for this call.
#[no_mangle]
pub unsafe extern "C" fn hew_sqlite_execute(
    conn: &SqliteConnection,
    sql: *const HewString,
) -> NativeReply {
    run(conn, |session| unsafe { execute_impl(session, sql) })
}

/// # Safety
/// The SQL string and any parameter bytes are borrowed for this call.
#[no_mangle]
pub unsafe extern "C" fn hew_sqlite_execute_params(
    conn: &SqliteConnection,
    sql: *const HewString,
    params: *const BytesTriple,
) -> NativeReply {
    run(conn, |session| unsafe {
        execute_params_impl(session, sql, params)
    })
}

/// # Safety
/// The SQL string and any parameter bytes are borrowed for this call.
#[no_mangle]
pub unsafe extern "C" fn hew_sqlite_query(
    conn: &SqliteConnection,
    sql: *const HewString,
) -> NativeReply {
    run(conn, |session| unsafe { query_impl(session, sql, None) })
}

/// # Safety
/// The SQL string and any parameter bytes are borrowed for this call.
#[no_mangle]
pub unsafe extern "C" fn hew_sqlite_query_params(
    conn: &SqliteConnection,
    sql: *const HewString,
    params: *const BytesTriple,
) -> NativeReply {
    run(conn, |session| unsafe {
        query_impl(session, sql, Some(params))
    })
}

#[no_mangle]
pub extern "C" fn hew_sqlite_result_rows(handle: i64) -> i64 {
    clear_error();
    result(handle)
        .and_then(|value| i64::try_from(value.rows.len()).ok())
        .unwrap_or_else(|| {
            if LAST_ERROR.with(|state| state.borrow().kind) == ErrorKind::None {
                set_error(ErrorKind::Internal, "SQLite row count exceeds i64");
            }
            -1
        })
}

#[no_mangle]
pub extern "C" fn hew_sqlite_result_cols(handle: i64) -> i64 {
    clear_error();
    result(handle)
        .and_then(|value| i64::try_from(value.columns.len()).ok())
        .unwrap_or_else(|| {
            if LAST_ERROR.with(|state| state.borrow().kind) == ErrorKind::None {
                set_error(ErrorKind::Internal, "SQLite column count exceeds i64");
            }
            -1
        })
}

#[no_mangle]
pub extern "C" fn hew_sqlite_result_column(handle: i64, index: i64) -> BytesTriple {
    clear_error();
    let Ok(index) = usize::try_from(index) else {
        set_error(
            ErrorKind::InvalidInput,
            "SQLite column index is negative or oversized",
        );
        return empty_bytes();
    };
    let Some(result) = result(handle) else {
        return empty_bytes();
    };
    match result.columns.get(index) {
        Some(value) => owned_bytes(value.as_bytes()),
        None => {
            set_error(
                ErrorKind::InvalidInput,
                "SQLite column index is out of bounds",
            );
            empty_bytes()
        }
    }
}

fn with_result_cell<T>(
    handle: i64,
    row: i64,
    column: i64,
    read: impl FnOnce(Option<&[u8]>) -> T,
) -> Option<T> {
    let Ok(row) = usize::try_from(row) else {
        set_error(
            ErrorKind::InvalidInput,
            "SQLite row index is negative or oversized",
        );
        return None;
    };
    let Ok(column) = usize::try_from(column) else {
        set_error(
            ErrorKind::InvalidInput,
            "SQLite column index is negative or oversized",
        );
        return None;
    };
    let result = result(handle)?;
    match result.rows.get(row).and_then(|values| values.get(column)) {
        Some(value) => Some(read(value.as_deref())),
        None => {
            set_error(
                ErrorKind::InvalidInput,
                "SQLite cell index is out of bounds",
            );
            None
        }
    }
}

#[no_mangle]
pub extern "C" fn hew_sqlite_result_cell_kind(handle: i64, row: i64, column: i64) -> i32 {
    clear_error();
    with_result_cell(handle, row, column, |cell| i32::from(cell.is_some())).unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn hew_sqlite_result_cell(handle: i64, row: i64, column: i64) -> BytesTriple {
    clear_error();
    with_result_cell(handle, row, column, |cell| match cell {
        Some(value) => owned_bytes(value),
        None => {
            set_error(ErrorKind::InvalidInput, "SQLite cell is NULL");
            empty_bytes()
        }
    })
    .unwrap_or_else(empty_bytes)
}

#[no_mangle]
pub extern "C" fn hew_sqlite_result_free(handle: i64) {
    if handle == 0 {
        return;
    }
    unregister(&RESULTS, handle);
}

#[no_mangle]
pub extern "C" fn hew_sqlite_disconnect(conn: &SqliteConnection) -> i32 {
    conn.session.lock().take();
    0
}

#[no_mangle]
pub extern "C" fn hew_sqlite_close(conn: Box<SqliteConnection>) {
    drop(conn);
}

#[no_mangle]
pub extern "C" fn hew_sqlite_connection_count() -> i64 {
    OPEN.load(Ordering::Relaxed)
}

#[no_mangle]
pub extern "C" fn hew_sqlite_last_error_kind() -> i32 {
    LAST_ERROR.with(|state| state.borrow().kind as i32)
}

#[no_mangle]
pub extern "C" fn hew_sqlite_last_error() -> *mut HewString {
    LAST_ERROR.with(|state| string_from_str(&state.borrow().message))
}

#[cfg(test)]
mod tests {
    use super::*;

    impl NativeReply {
        fn into_value(self) -> i64 {
            assert_eq!(self.kind, hew_sqlite_last_error_kind());
            unsafe { string_release(self.message) };
            self.value
        }
    }

    static CONNECTION_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn open_memory() -> Box<SqliteConnection> {
        let path = string_from_str(":memory:");
        let handle = hew_sqlite_connect();
        unsafe { hew_sqlite_open(&handle, path) }.into_value();
        unsafe { string_release(path) };
        assert!(handle.session.lock().is_some());
        handle
    }

    fn execute(handle: &SqliteConnection, sql: &str) -> i64 {
        let sql = string_from_str(sql);
        let result = unsafe { hew_sqlite_execute(handle, sql) }.into_value();
        unsafe { string_release(sql) };
        result
    }

    fn query(handle: &SqliteConnection, sql: &str) -> i64 {
        let sql = string_from_str(sql);
        let result = unsafe { hew_sqlite_query(handle, sql) }.into_value();
        unsafe { string_release(sql) };
        result
    }

    unsafe fn bytes_value(value: BytesTriple) -> Vec<u8> {
        if value.ptr.is_null() {
            return Vec::new();
        }
        let bytes = unsafe { slice::from_raw_parts(value.ptr, value.len as usize) }.to_vec();
        unsafe { hew_cabi::mem::buf_free(value.ptr.sub(8).cast()) };
        bytes
    }

    #[test]
    fn embedded_nul_sql_is_rejected_before_driver_dispatch() {
        let value = string_from_str("SELECT 1\0 trailing");
        assert!(unsafe { sql_input(value) }.is_none());
        unsafe { string_release(value) };
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::InvalidInput as i32);
    }

    #[test]
    fn managed_strings_preserve_empty_unicode_and_errors() {
        let _test_guard = CONNECTION_TEST_LOCK.lock().unwrap();
        let handle = open_memory();
        assert_eq!(execute(&handle, ""), 0);
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::None as i32);
        let result = query(&handle, "SELECT 'Zoë 雪' AS value");
        assert!(result > 0);
        assert_eq!(
            unsafe { bytes_value(hew_sqlite_result_cell(result, 0, 0)) },
            "Zoë 雪".as_bytes()
        );
        hew_sqlite_result_free(result);
        execute(&handle, "雪");
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::Query as i32);
        let error = hew_sqlite_last_error();
        assert!(unsafe { string_as_str(error) }.contains('雪'));
        unsafe { string_release(error) };
        hew_sqlite_disconnect(&handle);
        hew_sqlite_close(handle);
    }

    #[test]
    fn query_preserves_empty_nul_and_null_cells() {
        let _test_guard = CONNECTION_TEST_LOCK.lock().unwrap();
        let handle = open_memory();
        assert_eq!(execute(&handle, "CREATE TABLE t (value TEXT)"), 0);
        assert_eq!(
            execute(
                &handle,
                "INSERT INTO t VALUES (''), (char(65, 0, 66)), (NULL)"
            ),
            3
        );
        let result = query(&handle, "SELECT value FROM t ORDER BY rowid");
        assert!(result > 0);
        assert_eq!(hew_sqlite_result_rows(result), 3);
        assert_eq!(hew_sqlite_result_cols(result), 1);
        assert_eq!(hew_sqlite_result_cell_kind(result, 0, 0), 1);
        assert_eq!(
            unsafe { bytes_value(hew_sqlite_result_cell(result, 0, 0)) },
            b""
        );
        let retained = hew_sqlite_result_cell(result, 1, 0);
        assert_eq!(hew_sqlite_result_cell_kind(result, 2, 0), 0);
        hew_sqlite_result_free(result);
        hew_sqlite_disconnect(&handle);
        hew_sqlite_close(handle);
        assert_eq!(hew_sqlite_result_cell_kind(result, 1, 0), -1);
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::Closed as i32);
        // SAFETY: the accessor returned an owned byte buffer before the free.
        assert_eq!(unsafe { bytes_value(retained) }, b"A\0B");
    }

    #[test]
    fn invalid_sql_sets_typed_query_error() {
        let _test_guard = CONNECTION_TEST_LOCK.lock().unwrap();
        let handle = open_memory();
        assert_eq!(execute(&handle, "NOT SQL"), 0);
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::Query as i32);
        let message = hew_sqlite_last_error();
        assert!(unsafe { string_as_str(message) }.contains("SQLite execute failed"));
        unsafe { string_release(message) };
        let unicode = string_from_str("é🙂");
        assert_eq!(unsafe { string_as_str(unicode) }, "é🙂");
        unsafe { string_release(unicode) };
        hew_sqlite_disconnect(&handle);
        hew_sqlite_close(handle);
    }

    #[test]
    fn disconnect_and_result_free_are_idempotent_and_observable() {
        let _test_guard = CONNECTION_TEST_LOCK.lock().unwrap();
        let before = hew_sqlite_connection_count();
        let handle = open_memory();
        assert_eq!(hew_sqlite_connection_count(), before + 1);
        let result = query(&handle, "SELECT 1 AS value");
        assert_eq!(hew_sqlite_result_rows(result), 1);
        hew_sqlite_result_free(result);
        hew_sqlite_result_free(result);
        assert_eq!(hew_sqlite_result_rows(result), -1);
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::Closed as i32);
        hew_sqlite_disconnect(&handle);
        hew_sqlite_disconnect(&handle);
        assert_eq!(hew_sqlite_connection_count(), before);
        assert_eq!(execute(&handle, "SELECT 1"), 0);
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::Closed as i32);
    }

    #[test]
    fn discarded_snapshots_are_reclaimed_on_reuse_and_disconnect() {
        let _test_guard = CONNECTION_TEST_LOCK.lock().unwrap();
        let handle = open_memory();
        let first = query(&handle, "SELECT 1");
        let second = query(&handle, "SELECT 2");
        assert!(first > 0 && second > first);
        assert_eq!(hew_sqlite_result_rows(first), -1);
        assert_eq!(hew_sqlite_result_rows(second), 1);
        hew_sqlite_disconnect(&handle);
        assert_eq!(hew_sqlite_result_rows(second), -1);
        hew_sqlite_close(handle);
    }

    #[test]
    fn out_of_bounds_cell_sets_invalid_input() {
        let _test_guard = CONNECTION_TEST_LOCK.lock().unwrap();
        let handle = open_memory();
        let result = query(&handle, "SELECT 1");
        assert_eq!(hew_sqlite_result_cell_kind(result, 2, 0), -1);
        assert_eq!(hew_sqlite_last_error_kind(), ErrorKind::InvalidInput as i32);
        hew_sqlite_result_free(result);
        hew_sqlite_disconnect(&handle);
        hew_sqlite_close(handle);
    }
}
