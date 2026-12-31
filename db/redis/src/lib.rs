//! Native Redis support for `hew.db.redis`.
//!
//! Text crosses the boundary as managed Hew strings: inbound handles are
//! borrowed for the call and returned handles are freshly allocated owners.
//! A single actor owns the connection. Result keys are monotonic so
//! cleanup can reclaim discarded replies without aliasing a later result.

#[cfg(test)]
use hew_cabi::string::string_release;
use hew_cabi::string::{string_as_str, string_from_str, HewString};
use redis::{Commands, ConnectionLike};
use std::cell::RefCell;
use std::collections::HashMap;
use std::slice;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Hew's C-ABI representation for an owned `bytes` value.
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
    // The shared allocator aborts on allocation failure before any writes.
    let base = hew_cabi::mem::buf_alloc(allocation_len).cast::<u8>();
    // SAFETY: `base` names an allocation of `8 + capacity` bytes. Header
    // writes use byte copies, so they do not impose an alignment requirement.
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

unsafe fn bytes_arg<'a>(value: *const BytesTriple, what: &str) -> Option<&'a [u8]> {
    // SAFETY: the caller promises that a non-null pointer addresses a valid
    // Hew bytes triple for the duration of this call.
    let Some(value) = (unsafe { value.as_ref() }) else {
        set_error(
            ErrorKind::InvalidInput,
            format!("{what} bytes pointer is null"),
        );
        return None;
    };
    if value.len == 0 {
        return Some(&[]);
    }
    if value.ptr.is_null() {
        set_error(
            ErrorKind::InvalidInput,
            format!("{what} bytes data is null"),
        );
        return None;
    }
    // SAFETY: the Hew bytes ABI guarantees `ptr + offset` addresses at least
    // `len` initialized bytes; null pointers were rejected above.
    unsafe {
        Some(slice::from_raw_parts(
            value.ptr.add(value.offset as usize),
            value.len as usize,
        ))
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ErrorKind {
    None = 0,
    Connection = 1,
    InvalidInput = 2,
    Command = 3,
    Timeout = 4,
    Closed = 5,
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

#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_last_error_kind() -> i32 {
    LAST_ERROR.with(|state| state.borrow().kind as i32)
}

#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_last_error() -> *mut HewString {
    LAST_ERROR.with(|state| string_from_str(&state.borrow().message))
}

fn command_error(operation: &str, error: &redis::RedisError) {
    set_error(
        ErrorKind::Command,
        format!("Redis {operation} failed: {error}"),
    );
}

#[derive(Default)]
pub struct RedisConnection {
    session: Option<Session>,
}

struct Session {
    inner: redis::Connection,
    url: String,
    pending: Option<Pending>,
}

enum Pending {
    String(i64),
    Hash(i64),
    Set(i64),
}

impl Drop for Pending {
    fn drop(&mut self) {
        match *self {
            Self::String(id) => free_shared(id, &STRING_RESULTS),
            Self::Hash(id) => free_shared(id, &HASH_RESULTS),
            Self::Set(id) => free_shared(id, &SET_RESULTS),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for RedisConnection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RedisConnection")
            .finish_non_exhaustive()
    }
}

type SharedRegistry<T> = OnceLock<Mutex<HashMap<i64, Arc<Mutex<T>>>>>;

static OPEN: AtomicI64 = AtomicI64::new(0);
static PIPELINES: SharedRegistry<Pipeline> = OnceLock::new();
static STRING_RESULTS: SharedRegistry<StringResult> = OnceLock::new();
static HASH_RESULTS: SharedRegistry<HashResult> = OnceLock::new();
static SET_RESULTS: SharedRegistry<SetResult> = OnceLock::new();
static NEXT_SHARED_HANDLE: AtomicI64 = AtomicI64::new(1);

fn shared_registry<T>(
    cell: &'static SharedRegistry<T>,
) -> &'static Mutex<HashMap<i64, Arc<Mutex<T>>>> {
    cell.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_shared<T>(value: T, cell: &'static SharedRegistry<T>) -> i64 {
    let handle = NEXT_SHARED_HANDLE.fetch_add(1, Ordering::Relaxed);
    if handle <= 0 {
        std::process::abort();
    }
    if let Ok(mut handles) = shared_registry(cell).lock() {
        handles.insert(handle, Arc::new(Mutex::new(value)));
        handle
    } else {
        set_error(
            ErrorKind::Connection,
            "Redis handle registry is unavailable",
        );
        0
    }
}

fn registered_shared<T>(
    handle: i64,
    cell: &'static SharedRegistry<T>,
    what: &str,
) -> Option<Arc<Mutex<T>>> {
    let handles = shared_registry(cell).lock().ok()?;
    let value = handles.get(&handle).cloned();
    drop(handles);
    if value.is_none() {
        set_error(ErrorKind::Closed, format!("{what} is closed"));
    }
    value
}

fn free_shared<T>(handle: i64, cell: &'static SharedRegistry<T>) {
    if handle == 0 {
        return;
    }
    if let Ok(mut handles) = shared_registry(cell).lock() {
        handles.remove(&handle);
    }
}

#[derive(Debug)]
#[repr(C)]
pub struct NativeReply {
    kind: i32,
    message: *mut HewString,
    value: i64,
    data: BytesTriple,
}

fn reply(value: i64) -> NativeReply {
    NativeReply {
        kind: hew_redis_last_error_kind(),
        message: hew_redis_last_error(),
        value,
        data: empty_bytes(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_connect() -> Box<RedisConnection> {
    Box::default()
}

/// # Safety
/// The URL is a managed Hew string borrowed for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_open(
    conn: &mut RedisConnection,
    url: *const HewString,
) -> NativeReply {
    // SAFETY: the caller keeps the managed string live.
    let url = unsafe { string_as_str(url) };
    let client = match redis::Client::open(url) {
        Ok(client) => client,
        Err(error) => {
            set_error(
                ErrorKind::InvalidInput,
                format!("invalid Redis URL: {error}"),
            );
            return reply(0);
        }
    };
    match client.get_connection() {
        Ok(inner) => {
            clear_error();
            OPEN.fetch_add(1, Ordering::Relaxed);
            conn.session = Some(Session {
                inner,
                url: url.to_owned(),
                pending: None,
            });
        }
        Err(error) => set_error(
            ErrorKind::Connection,
            format!("Redis connection failed: {error}"),
        ),
    }
    reply(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_disconnect(conn: &mut RedisConnection) -> i32 {
    conn.session.take();
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_close(conn: Box<RedisConnection>) {
    drop(conn);
}

#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_connection_count() -> i64 {
    OPEN.load(Ordering::Relaxed)
}

fn run(conn: &mut RedisConnection, command: impl FnOnce(&mut Session) -> i64) -> NativeReply {
    let Some(session) = conn.session.as_mut() else {
        set_error(ErrorKind::Closed, "Redis connection is closed");
        return reply(-1);
    };
    session.pending = None;
    reply(command(session))
}

macro_rules! binary_arg {
    ($value:expr, $name:literal) => {
        // SAFETY: each enclosing FFI entry point requires the pointer to name
        // a valid Hew bytes triple for the duration of the call.
        match unsafe { bytes_arg($value, $name) } {
            Some(value) => value,
            None => return -1,
        }
    };
}

fn int_reply(result: redis::RedisResult<i64>, operation: &str) -> i64 {
    match result {
        Ok(value) => {
            clear_error();
            value
        }
        Err(error) => {
            command_error(operation, &error);
            -1
        }
    }
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_set(
    c: &mut RedisConnection,
    k: *const HewString,
    v: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let v = binary_arg!(v, "value");
        match c.inner.req_command(redis::cmd("SET").arg(k).arg(v)) {
            Ok(_) => {
                clear_error();
                0
            }
            Err(error) => {
                command_error("SET", &error);
                -1
            }
        }
    })
}

#[derive(Debug)]
struct StringResult {
    status: i32,
    value: Option<Vec<u8>>,
}

fn string_reply(result: redis::RedisResult<Option<Vec<u8>>>, operation: &str) -> i64 {
    let reply = match result {
        Ok(Some(value)) => {
            clear_error();
            StringResult {
                status: 1,
                value: Some(value),
            }
        }
        Ok(None) => {
            clear_error();
            StringResult {
                status: 0,
                value: None,
            }
        }
        Err(error) => {
            command_error(operation, &error);
            StringResult {
                status: -1,
                value: None,
            }
        }
    };
    register_shared(reply, &STRING_RESULTS)
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_get(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let key = string_reply(c.inner.get(k), "GET");
        c.pending = Some(Pending::String(key));
        key
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_del(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        int_reply(c.inner.del(k), "DEL")
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_set_ex(
    c: &mut RedisConnection,
    k: *const HewString,
    v: *const BytesTriple,
    ttl: i64,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let v = binary_arg!(v, "value");
        if ttl <= 0 {
            set_error(ErrorKind::InvalidInput, "TTL must be positive");
            return -1;
        }
        match c
            .inner
            .req_command(redis::cmd("SETEX").arg(k).arg(ttl).arg(v))
        {
            Ok(_) => {
                clear_error();
                0
            }
            Err(e) => {
                command_error("SETEX", &e);
                -1
            }
        }
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_expire(
    c: &mut RedisConnection,
    k: *const HewString,
    ttl: i64,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        if ttl <= 0 {
            set_error(ErrorKind::InvalidInput, "TTL must be positive");
            return -1;
        }
        int_reply(
            redis::cmd("EXPIRE").arg(k).arg(ttl).query(&mut c.inner),
            "EXPIRE",
        )
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_ttl(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        match redis::cmd("TTL").arg(k).query(&mut c.inner) {
            Ok(v) => {
                clear_error();
                v
            }
            Err(e) => {
                command_error("TTL", &e);
                -3
            }
        }
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_incr(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        match c.inner.incr(k, 1) {
            Ok(v) => {
                clear_error();
                v
            }
            Err(e) => {
                command_error("INCR", &e);
                0
            }
        }
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_lpush(
    c: &mut RedisConnection,
    k: *const HewString,
    v: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let v = binary_arg!(v, "value");
        int_reply(c.inner.lpush(k, v), "LPUSH")
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_rpop(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let key = string_reply(c.inner.rpop(k, None), "RPOP");
        c.pending = Some(Pending::String(key));
        key
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hset(
    c: &mut RedisConnection,
    k: *const HewString,
    f: *const HewString,
    v: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        // SAFETY: the field is a managed handle borrowed for this call.
        let f = unsafe { string_as_str(f) };
        let v = binary_arg!(v, "value");
        int_reply(
            redis::cmd("HSET").arg(k).arg(f).arg(v).query(&mut c.inner),
            "HSET",
        )
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hget(
    c: &mut RedisConnection,
    k: *const HewString,
    f: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        // SAFETY: the field is a managed handle borrowed for this call.
        let f = unsafe { string_as_str(f) };
        let key = string_reply(redis::cmd("HGET").arg(k).arg(f).query(&mut c.inner), "HGET");
        c.pending = Some(Pending::String(key));
        key
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hdel(
    c: &mut RedisConnection,
    k: *const HewString,
    f: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        // SAFETY: the field is a managed handle borrowed for this call.
        let f = unsafe { string_as_str(f) };
        int_reply(redis::cmd("HDEL").arg(k).arg(f).query(&mut c.inner), "HDEL")
    })
}

#[derive(Debug)]
struct HashResult {
    entries: Vec<(String, Vec<u8>)>,
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hgetall(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        match redis::cmd("HGETALL")
            .arg(k)
            .query::<Vec<(String, Vec<u8>)>>(&mut c.inner)
        {
            Ok(entries) => {
                clear_error();
                let key = register_shared(HashResult { entries }, &HASH_RESULTS);
                c.pending = Some(Pending::Hash(key));
                key
            }
            Err(e) => {
                command_error("HGETALL", &e);
                0
            }
        }
    })
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hgetall_count(h: i64) -> i64 {
    registered_shared::<HashResult>(h, &HASH_RESULTS, "hash result").map_or(-1, |result| {
        i64::try_from(
            result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entries
                .len(),
        )
        .unwrap_or(-1)
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hgetall_key(h: i64, i: i64) -> *mut HewString {
    let Some(result) = registered_shared::<HashResult>(h, &HASH_RESULTS, "hash result") else {
        return std::ptr::null_mut();
    };
    let result = result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    usize::try_from(i)
        .ok()
        .and_then(|index| result.entries.get(index))
        .map_or_else(std::ptr::null_mut, |entry| string_from_str(&entry.0))
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hgetall_value(h: i64, i: i64) -> BytesTriple {
    let Some(result) = registered_shared::<HashResult>(h, &HASH_RESULTS, "hash result") else {
        return empty_bytes();
    };
    let result = result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    usize::try_from(i)
        .ok()
        .and_then(|index| result.entries.get(index))
        .map_or_else(empty_bytes, |entry| owned_bytes(&entry.1))
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_hgetall_free(h: i64) {
    free_shared::<HashResult>(h, &HASH_RESULTS);
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_sadd(
    c: &mut RedisConnection,
    k: *const HewString,
    m: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let m = binary_arg!(m, "member");
        int_reply(redis::cmd("SADD").arg(k).arg(m).query(&mut c.inner), "SADD")
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_srem(
    c: &mut RedisConnection,
    k: *const HewString,
    m: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let m = binary_arg!(m, "member");
        int_reply(redis::cmd("SREM").arg(k).arg(m).query(&mut c.inner), "SREM")
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_sismember(
    c: &mut RedisConnection,
    k: *const HewString,
    m: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        let m = binary_arg!(m, "member");
        int_reply(
            redis::cmd("SISMEMBER").arg(k).arg(m).query(&mut c.inner),
            "SISMEMBER",
        )
    })
}

#[derive(Debug)]
struct SetResult {
    members: Vec<Vec<u8>>,
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_smembers(
    c: &mut RedisConnection,
    k: *const HewString,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the key is a managed handle borrowed for this call.
        let k = unsafe { string_as_str(k) };
        match redis::cmd("SMEMBERS").arg(k).query(&mut c.inner) {
            Ok(members) => {
                clear_error();
                let key = register_shared(SetResult { members }, &SET_RESULTS);
                c.pending = Some(Pending::Set(key));
                key
            }
            Err(e) => {
                command_error("SMEMBERS", &e);
                0
            }
        }
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_smembers_count(h: i64) -> i64 {
    registered_shared::<SetResult>(h, &SET_RESULTS, "set result").map_or(-1, |result| {
        i64::try_from(
            result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .members
                .len(),
        )
        .unwrap_or(-1)
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_smembers_get(h: i64, i: i64) -> BytesTriple {
    let Some(result) = registered_shared::<SetResult>(h, &SET_RESULTS, "set result") else {
        return empty_bytes();
    };
    let result = result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    usize::try_from(i)
        .ok()
        .and_then(|index| result.members.get(index))
        .map_or_else(empty_bytes, |value| owned_bytes(value))
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_smembers_free(h: i64) {
    free_shared::<SetResult>(h, &SET_RESULTS);
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_publish(
    c: &mut RedisConnection,
    ch: *const HewString,
    m: *const BytesTriple,
) -> NativeReply {
    run(c, |c| {
        // SAFETY: the channel is a managed handle borrowed for this call.
        let ch = unsafe { string_as_str(ch) };
        let m = binary_arg!(m, "message");
        int_reply(c.inner.publish(ch, m), "PUBLISH")
    })
}

fn subscribe_once(
    conn: &mut RedisConnection,
    channel: &str,
    timeout_ms: i64,
) -> Result<Vec<u8>, ErrorState> {
    if timeout_ms <= 0 {
        return Err(ErrorState {
            kind: ErrorKind::InvalidInput,
            message: "timeout must be positive".to_owned(),
        });
    }
    let session = conn.session.as_mut().ok_or_else(|| ErrorState {
        kind: ErrorKind::Closed,
        message: "Redis connection is closed".to_owned(),
    })?;
    session.pending = None;
    let url = &session.url;
    let failure = |error: redis::RedisError| {
        if error.is_timeout() {
            ErrorState {
                kind: ErrorKind::Timeout,
                message: format!("Redis subscription timed out after {timeout_ms} ms"),
            }
        } else {
            ErrorState {
                kind: ErrorKind::Command,
                message: format!("Redis SUBSCRIBE failed: {error}"),
            }
        }
    };
    let timeout = Duration::from_millis(timeout_ms.cast_unsigned());
    let client = redis::Client::open(url.as_str()).map_err(failure)?;
    let mut socket = client
        .get_connection_with_timeout(timeout)
        .map_err(failure)?;
    socket.set_write_timeout(Some(timeout)).map_err(failure)?;
    let mut pubsub = socket.as_pubsub();
    pubsub.set_read_timeout(Some(timeout)).map_err(failure)?;
    pubsub.subscribe(channel).map_err(failure)?;
    pubsub
        .get_message()
        .and_then(|message| message.get_payload())
        .map_err(failure)
}

/// # Safety
/// The channel must be null or a live managed Hew string for the call.
/// The connection handle must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_subscription_reply(
    connection: &mut RedisConnection,
    channel: *const HewString,
    timeout_ms: i64,
) -> NativeReply {
    // SAFETY: the channel is borrowed for the duration of this call.
    let channel = unsafe { string_as_str(channel) };
    match subscribe_once(connection, channel, timeout_ms) {
        Ok(payload) => NativeReply {
            value: 0,
            kind: ErrorKind::None as i32,
            message: std::ptr::null_mut(),
            data: owned_bytes(&payload),
        },
        Err(error) => NativeReply {
            value: 0,
            kind: error.kind as i32,
            message: string_from_str(&error.message),
            data: empty_bytes(),
        },
    }
}

/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_string_status(h: i64) -> i32 {
    registered_shared::<StringResult>(h, &STRING_RESULTS, "string result").map_or(-1, |r| {
        r.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .status
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_string_value(h: i64) -> BytesTriple {
    let Some(result) = registered_shared::<StringResult>(h, &STRING_RESULTS, "string result")
    else {
        return empty_bytes();
    };
    let result = result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    result
        .value
        .as_ref()
        .map_or_else(empty_bytes, |value| owned_bytes(value))
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_string_free(h: i64) {
    free_shared::<StringResult>(h, &STRING_RESULTS);
}

#[derive(Debug)]
struct Pipeline {
    inner: redis::Pipeline,
}
#[unsafe(no_mangle)]
pub extern "C" fn hew_redis_pipeline_new() -> i64 {
    clear_error();
    register_shared(
        Pipeline {
            inner: redis::pipe(),
        },
        &PIPELINES,
    )
}

fn pipeline_add(h: i64, command: &str, args: &[&str]) -> i64 {
    let Some(p) = registered_shared(h, &PIPELINES, "Redis pipeline") else {
        return -1;
    };
    let Ok(mut p) = p.lock() else {
        set_error(ErrorKind::Connection, "Redis pipeline is unavailable");
        return -1;
    };
    let mut cmd = redis::cmd(command);
    for arg in args {
        cmd.arg(arg);
    }
    p.inner.add_command(cmd);
    clear_error();
    0
}
fn pipeline_add_bytes(h: i64, command: &str, args: &[&[u8]]) -> i64 {
    let Some(p) = registered_shared(h, &PIPELINES, "Redis pipeline") else {
        return -1;
    };
    let Ok(mut p) = p.lock() else {
        set_error(ErrorKind::Connection, "Redis pipeline is unavailable");
        return -1;
    };
    let mut cmd = redis::cmd(command);
    for arg in args {
        cmd.arg(*arg);
    }
    p.inner.add_command(cmd);
    clear_error();
    0
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_add0(h: i64, c: *const HewString) -> i64 {
    // SAFETY: the command is a managed handle borrowed for this call.
    let c = unsafe { string_as_str(c) };
    pipeline_add(h, c, &[])
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_add1(
    h: i64,
    c: *const HewString,
    a: *const BytesTriple,
) -> i64 {
    // SAFETY: the command is a managed handle borrowed for this call.
    let c = unsafe { string_as_str(c) };
    let a = binary_arg!(a, "argument");
    pipeline_add_bytes(h, c, &[a])
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_add2(
    h: i64,
    c: *const HewString,
    a: *const BytesTriple,
    b: *const BytesTriple,
) -> i64 {
    // SAFETY: the command is a managed handle borrowed for this call.
    let c = unsafe { string_as_str(c) };
    let a = binary_arg!(a, "argument 1");
    let b = binary_arg!(b, "argument 2");
    pipeline_add_bytes(h, c, &[a, b])
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_add3(
    handle: i64,
    command: *const HewString,
    argument_a: *const BytesTriple,
    argument_b: *const BytesTriple,
    argument_c: *const BytesTriple,
) -> i64 {
    // SAFETY: the command is a managed handle borrowed for this call.
    let command = unsafe { string_as_str(command) };
    let argument_a = binary_arg!(argument_a, "argument 1");
    let argument_b = binary_arg!(argument_b, "argument 2");
    let argument_c = binary_arg!(argument_c, "argument 3");
    pipeline_add_bytes(handle, command, &[argument_a, argument_b, argument_c])
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_pack(p: i64) -> BytesTriple {
    let Some(p) = registered_shared(p, &PIPELINES, "Redis pipeline") else {
        return empty_bytes();
    };
    let packed = p
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .inner
        .get_packed_pipeline();
    owned_bytes(&packed)
}

/// # Safety
/// The packed bytes must contain exactly the given number of commands.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_exec(
    c: &mut RedisConnection,
    packed: *const BytesTriple,
    count: i64,
) -> NativeReply {
    run(c, |session| {
        let packed = binary_arg!(packed, "pipeline");
        let Ok(count) = usize::try_from(count) else {
            set_error(ErrorKind::InvalidInput, "invalid pipeline count");
            return -1;
        };
        if count == 0 {
            clear_error();
            return 0;
        }
        if packed.is_empty() {
            set_error(ErrorKind::InvalidInput, "missing pipeline commands");
            return -1;
        }
        let result = session
            .inner
            .req_packed_commands(packed, 0, count)
            .and_then(|values| redis::Value::Array(values).extract_error())
            .map(|_| 0);
        int_reply(result, "pipeline")
    })
}
/// # Safety
/// Each string argument must be null (the empty string) or a live managed
/// Hew string handle, and each bytes argument must name a valid Hew bytes
/// triple. Handle arguments must originate from this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hew_redis_pipeline_free(h: i64) {
    free_shared(h, &PIPELINES);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_string_input_preserves_embedded_nul() {
        let value = string_from_str("a\0b");
        // SAFETY: `value` is a live managed string owned by this test.
        assert_eq!(unsafe { string_as_str(value) }, "a\0b");
        // SAFETY: this is the unique release of the managed allocation.
        unsafe { string_release(value) };
    }

    #[test]
    fn bytes_abi_round_trips_embedded_nul() {
        let expected = b"left\0right";
        let value = owned_bytes(expected);
        assert_eq!(
            // SAFETY: `value` is a live bytes triple produced by `owned_bytes`.
            unsafe { bytes_arg(&raw const value, "value") },
            Some(expected.as_slice())
        );
        // SAFETY: `owned_bytes` allocated this block with `buf_alloc`; subtracting
        // its fixed header yields the original allocation address.
        unsafe { hew_cabi::mem::buf_free(value.ptr.sub(8).cast()) };
    }

    #[test]
    fn invalid_url_reports_typed_error() {
        let url = string_from_str("not-a-redis-url");
        // SAFETY: `url` is a live managed string borrowed for this call.
        let result = unsafe { hew_redis_open(&mut hew_redis_connect(), url) };
        // SAFETY: this is the unique release of the managed allocation.
        unsafe { string_release(url) };
        assert_eq!(result.kind, ErrorKind::InvalidInput as i32);
        // SAFETY: the test owns this reply.
        unsafe { string_release(result.message) };
        assert_eq!(hew_redis_last_error_kind(), ErrorKind::InvalidInput as i32);
    }

    #[test]
    fn package_string_return_uses_the_managed_string_abi() {
        set_error(ErrorKind::Command, "sonde d’allocation — 雪");
        let message = hew_redis_last_error();
        assert!(!message.is_null());
        // SAFETY: the export returns a freshly allocated managed string owner.
        let text = unsafe { string_as_str(message) };
        assert_eq!(text, "sonde d’allocation — 雪");
        // SAFETY: Hew releases package string returns through the managed ABI.
        unsafe { string_release(message) };
    }

    #[test]
    fn empty_error_message_returns_the_canonical_null_string() {
        clear_error();
        let message = hew_redis_last_error();
        assert!(message.is_null());
        // SAFETY: null is the canonical empty string and reads as empty.
        assert_eq!(unsafe { string_as_str(message) }, "");
    }

    #[test]
    fn subscription_failure_owns_its_diagnostic() {
        // SAFETY: null denotes the empty channel. A closed handle is rejected.
        let reply = unsafe {
            hew_redis_subscription_reply(&mut hew_redis_connect(), std::ptr::null(), 100)
        };
        clear_error();
        assert_eq!(reply.kind, ErrorKind::Closed as i32);
        assert_eq!(reply.data.len, 0);
        assert_eq!(
            // SAFETY: the reply owns this string until the release below.
            unsafe { string_as_str(reply.message) },
            "Redis connection is closed"
        );
        // SAFETY: this test is the sole owner of the returned message.
        unsafe { string_release(reply.message) };
    }

    #[test]
    fn resources_close_idempotently() {
        let pipeline = hew_redis_pipeline_new();
        assert_ne!(pipeline, 0);
        // SAFETY: `pipeline` originated from this module; close is explicitly
        // idempotent and validates the registry before reclamation.
        unsafe {
            hew_redis_pipeline_free(pipeline);
            hew_redis_pipeline_free(pipeline);
        }
        assert!(!shared_registry(&PIPELINES)
            .lock()
            .unwrap()
            .contains_key(&pipeline));
    }

    #[test]
    fn unopened_connection_fails_with_a_typed_error() {
        // SAFETY: null is the empty key and the connection is freshly allocated.
        let result = unsafe { hew_redis_del(&mut hew_redis_connect(), std::ptr::null()) };
        assert_eq!(result.kind, ErrorKind::Closed as i32);
        // SAFETY: the test owns this reply.
        unsafe { string_release(result.message) };
    }

    #[test]
    fn concurrent_pipeline_use_and_close_never_alias_or_dereference_freed_memory() {
        use std::sync::{Arc, Barrier};
        let pipeline = hew_redis_pipeline_new();
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = barrier.clone();
        let worker = std::thread::spawn(move || {
            worker_barrier.wait();
            let command = string_from_str("PING");
            // SAFETY: `command` is a live managed string and `pipeline`
            // originated from this module.
            let status = unsafe { hew_redis_pipeline_add0(pipeline, command) };
            // SAFETY: this is the unique release of the managed allocation.
            unsafe { string_release(command) };
            status
        });
        barrier.wait();
        // SAFETY: `pipeline` originated from this module; removing the shared
        // handle cannot reclaim it while the worker retains an `Arc` clone.
        unsafe { hew_redis_pipeline_free(pipeline) };
        let status = worker.join().unwrap();
        assert!(status == 0 || status == -1);
        // SAFETY: repeated close is an intentional idempotence assertion.
        unsafe { hew_redis_pipeline_free(pipeline) };
    }
}
