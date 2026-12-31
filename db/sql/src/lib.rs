//! Decodes the Hew `Vec<hew.db.sql.Param>` wire representation once for all
//! SQL clients. Driver modules only map these typed values to their own API.

use ciborium::Value;
use std::io::Cursor;

#[derive(Debug, PartialEq)]
pub enum Param {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
}

/// Decode a complete parameter vector, rejecting unknown variants, invalid
/// payloads and trailing data before any database operation.
///
/// # Errors
/// Returns a diagnostic if the input does not match the typed parameter schema.
pub fn decode(data: &[u8]) -> Result<Vec<Param>, String> {
    let mut input = Cursor::new(data);
    let value: Value = ciborium::from_reader(&mut input)
        .map_err(|error| format!("invalid SQL parameter encoding: {error}"))?;
    if input.position() != data.len() as u64 {
        return Err("trailing data after SQL parameters".to_owned());
    }
    let Value::Array(values) = value else {
        return Err("SQL parameters must be an array".to_owned());
    };
    values
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            decode_param(value).map_err(|error| format!("SQL parameter {}: {error}", index + 1))
        })
        .collect()
}

fn decode_param(value: Value) -> Result<Param, &'static str> {
    if let Value::Integer(tag) = &value {
        return if i128::from(*tag) == 0 {
            Ok(Param::Null)
        } else {
            Err("unknown unit variant")
        };
    }
    let Value::Map(mut entry) = value else {
        return Err("expected a typed parameter");
    };
    if entry.len() != 1 {
        return Err("expected one variant");
    }
    let (Value::Integer(tag), payload) = entry.pop().unwrap() else {
        return Err("invalid variant representation");
    };
    match (i128::from(tag), payload) {
        (1, Value::Bool(value)) => Ok(Param::Bool(value)),
        (2, Value::Integer(value)) => i64::try_from(value)
            .map(Param::Int)
            .map_err(|_| "integer exceeds i64"),
        (3, Value::Float(value)) => Ok(Param::Float(value)),
        (4, Value::Text(value)) => Ok(Param::Text(value)),
        (5, Value::Bytes(value)) => Ok(Param::Bytes(value)),
        _ => Err("unknown variant or invalid payload type"),
    }
}

/// Keep the driver session separate from its concurrently usable interrupt.
#[derive(Debug)]
pub struct SessionSlot<T: Send + 'static>(std::sync::Mutex<Option<T>>);

impl<T: Send + 'static> Default for SessionSlot<T> {
    fn default() -> Self {
        Self(std::sync::Mutex::new(None))
    }
}

impl<T: Send + 'static> SessionSlot<T> {
    pub fn lock(&self) -> std::sync::MutexGuard<'_, Option<T>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl<T: Send + 'static> Drop for SessionSlot<T> {
    fn drop(&mut self) {
        // Normal stop already disconnected on the blocking pool. Forced
        // termination skips that hook and resource close cannot suspend.
        // Transfer only the remaining session, never the Hew resource.
        if let Some(session) = self.lock().take() {
            let _ = std::thread::Builder::new().spawn(move || drop(session));
        }
    }
}

/// The hook starts a side request without blocking on the network. The pool
/// job joins it before returning the session to its actor.
#[derive(Default, Debug)]
pub struct Cancellation(std::sync::Mutex<QueryState>);

#[derive(Default, Debug)]
enum QueryState {
    #[default]
    Idle,
    Running,
    Cancelling(std::thread::JoinHandle<()>),
}

impl Cancellation {
    fn state(&self) -> std::sync::MutexGuard<'_, QueryState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Run one statement on the exclusively borrowed session.
    pub fn run<T>(&self, operation: impl FnOnce() -> T) -> T {
        *self.state() = QueryState::Running;
        let value = operation();
        let state = std::mem::take(&mut *self.state());
        if let QueryState::Cancelling(worker) = state {
            let _ = worker.join();
        }
        value
    }

    /// Ignore requests that race the end of a statement or a previous hook.
    pub fn request(&self, cancel: impl FnOnce() + Send + 'static) {
        let mut state = self.state();
        if matches!(*state, QueryState::Running) {
            if let Ok(worker) = std::thread::Builder::new().spawn(cancel) {
                *state = QueryState::Cancelling(worker);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forced_close_runs_the_driver_destructor_off_the_caller() {
        use std::sync::mpsc;
        struct Probe(mpsc::Sender<std::thread::ThreadId>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.send(std::thread::current().id()).unwrap();
            }
        }
        let (tx, rx) = mpsc::channel();
        let slot = SessionSlot::default();
        *slot.lock() = Some(Probe(tx));
        drop(slot);
        assert_ne!(
            rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            std::thread::current().id()
        );
    }

    #[test]
    fn only_the_active_statement_can_be_cancelled() {
        use std::sync::mpsc;
        let cancel = Cancellation::default();
        let (tx, rx) = mpsc::channel();
        let request = || {
            let tx = tx.clone();
            cancel.request(move || tx.send(()).unwrap());
        };
        request();
        cancel.run(|| {
            request();
            request();
        });
        request();
        assert_eq!(rx.try_iter().count(), 1);
    }

    #[test]
    fn rejects_malformed_boundary_data() {
        for data in [
            &b""[..],
            &[0x80, 0],
            &[0x81, 6],
            &[0x81, 0xa1, 2, 0xf5],
            &[0x81, 0xa1, 2, 0x81, 7],
            &[0xa0],
        ] {
            assert!(decode(data).is_err(), "accepted {data:?}");
        }
        assert_eq!(decode(&[0x80]).unwrap(), Vec::new());
        assert_eq!(decode(&[0x81, 0]).unwrap(), vec![Param::Null]);
    }

    #[test]
    fn decodes_the_format_codec_representation() {
        // cbor.encode of [.Null, .Int(7), .Text("a")]: unit variants are their
        // tag, payload variants are a one-entry map from tag to payload.
        let data = [0x83, 0x00, 0xa1, 0x02, 0x07, 0xa1, 0x04, 0x61, 0x61];
        assert_eq!(
            decode(&data).unwrap(),
            vec![Param::Null, Param::Int(7), Param::Text("a".to_owned())]
        );
    }

    #[test]
    fn decodes_every_variant_hew_encodes() {
        // tests/wire.hew asserts that cbor.encode of these six parameters
        // produces exactly these bytes.
        let data = [
            0x86, 0x00, 0xa1, 0x01, 0xf5, 0xa1, 0x02, 0x07, 0xa1, 0x03, 0xf9, 0x3e, 0x00, 0xa1,
            0x04, 0x61, 0x61, 0xa1, 0x05, 0x42, 0x00, 0xff,
        ];
        assert_eq!(
            decode(&data).unwrap(),
            vec![
                Param::Null,
                Param::Bool(true),
                Param::Int(7),
                Param::Float(1.5),
                Param::Text("a".to_owned()),
                Param::Bytes(vec![0x00, 0xff]),
            ]
        );
    }
}
