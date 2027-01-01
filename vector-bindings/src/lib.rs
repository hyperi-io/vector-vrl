//! Python bindings for VRL: compile and run programs over JSON events.

#![warn(missing_docs)]
#![warn(rustdoc::broken_intra_doc_links)]
#![warn(rustdoc::private_intra_doc_links)]

mod bounded;
mod enrichment;
mod nesting;
mod secrets;

use pyo3::IntoPyObjectExt;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyDictMethods, PyList, PyType};
use pyo3::{PyTraverseError, PyVisit};
use serde_json::Value as JsonValue;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::num::Saturating;
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};
use vrl::compiler::prelude::{Function, NotNan};
use vrl::compiler::runtime::{Runtime, Terminate};
use vrl::compiler::state::RuntimeState;
use vrl::compiler::{Program, TimeZone, compile};
use vrl::value::{ObjectMap, Value};

use crate::nesting::check_nesting_depth;
use crate::secrets::EventTarget;

/// A secret store as it crosses the Python boundary, and as one event's VRL
/// program sees it.
type SecretMap = BTreeMap<String, String>;

/// VRL execution result with error details
#[pyclass]
#[derive(Clone, Debug)]
struct VrlResult {
    #[pyo3(get)]
    success: bool,
    #[pyo3(get)]
    output: Option<String>,
    #[pyo3(get)]
    error: Option<String>,
    #[pyo3(get)]
    error_type: Option<String>,
}

#[pymethods]
impl VrlResult {
    fn __repr__(&self) -> String {
        format!(
            "VrlResult(success={}, output={:?}, error={:?})",
            self.success, self.output, self.error
        )
    }
}

/// `EventResult`'s constructor arguments, in order.
type EventResultArgs = (
    bool,
    Py<PyList>,
    Option<String>,
    Option<String>,
    Option<SecretMap>,
);

/// What one input event came out as.
///
/// The status sits beside the events, never among their fields, so an event may
/// hold an `error` or `ok` field of its own.
// No Debug: a derived one would print the secret values.
#[pyclass(frozen, module = "vector_vrl._bindings.vector_bindings")]
struct EventResult {
    #[pyo3(get)]
    ok: bool,
    events: Py<PyList>,
    #[pyo3(get)]
    error: Option<String>,
    #[pyo3(get)]
    original: Option<String>,
    #[pyo3(get)]
    secrets: Option<SecretMap>,
}

#[pymethods]
impl EventResult {
    #[new]
    #[pyo3(signature = (ok, events, error=None, original=None, secrets=None))]
    fn new(
        py: Python<'_>,
        ok: bool,
        events: Py<PyList>,
        error: Option<String>,
        original: Option<String>,
        secrets: Option<SecretMap>,
    ) -> PyResult<Self> {
        if ok != error.is_none() || (!ok && !events.bind(py).is_empty()) {
            return Err(PyValueError::new_err(
                "an ok result has no error, and a failed one has an error and no events",
            ));
        }
        Ok(EventResult {
            ok,
            events: copied(events.bind(py)).unbind(),
            error,
            original,
            secrets,
        })
    }

    // A getter method, because `#[pyo3(get)]` on a `Py` field makes a member
    // descriptor where the other attributes are getset descriptors.
    #[getter]
    fn events<'py>(&self, py: Python<'py>) -> Bound<'py, PyList> {
        copied(self.events.bind(py))
    }

    /// The class and its constructor's arguments, which every pickle protocol
    /// rebuilds a result from.
    fn __reduce__<'py>(slf: &Bound<'py, Self>) -> (Bound<'py, PyType>, EventResultArgs) {
        let result = slf.get();
        let args = (
            result.ok,
            copied(result.events.bind(slf.py())).unbind(),
            result.error.clone(),
            result.original.clone(),
            result.secrets.clone(),
        );
        (slf.get_type(), args)
    }

    /// Lets Python collect a result that its own events refer to.
    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.events)
    }

    fn __eq__(&self, py: Python<'_>, other: &Bound<'_, Self>) -> PyResult<bool> {
        let other = other.get();
        Ok(self.ok == other.ok
            && self.error == other.error
            && self.original == other.original
            && self.secrets == other.secrets
            && self.events.bind(py).eq(other.events.bind(py))?)
    }

    /// Hides the values in `secrets`, because a repr ends up in logs.
    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let mut text = format!(
            "EventResult(ok={}, events={}, error={}, original={}",
            if self.ok { "True" } else { "False" },
            self.events.bind(py).repr()?,
            self.error.as_deref().into_bound_py_any(py)?.repr()?,
            self.original.as_deref().into_bound_py_any(py)?.repr()?,
        );
        if let Some(secrets) = &self.secrets {
            let hidden: BTreeMap<&str, &str> = secrets
                .keys()
                .map(|key| (key.as_str(), REDACTED_SECRET))
                .collect();
            text.push_str(&format!(
                ", secrets={}",
                hidden.into_bound_py_any(py)?.repr()?
            ));
        }
        text.push(')');
        Ok(text)
    }
}

/// A shallow copy of `list`, so nothing a caller appends reaches a result.
fn copied<'py>(list: &Bound<'py, PyList>) -> Bound<'py, PyList> {
    list.get_slice(0, list.len())
}

/// Stack for compiling, running and dropping a VRL program.
///
/// The compiler and the expression tree recurse once per level of expression
/// depth, and operator chains (`a + b + c ...`, `else if` ladders, `!!!x`) nest
/// without any bracket for `check_nesting_depth` to count. A release build needs
/// about 4 KiB per level, so the 512 KiB a macOS thread gets overflows at 100
/// chained operators and the 8 MiB of a Linux main thread at about 2000. A stack
/// overflow aborts the interpreter, so the work runs on a thread of its own.
const VRL_STACK_BYTES: usize = 256 * 1024 * 1024;

/// Run `work` on a thread with `VRL_STACK_BYTES` of stack and return its result.
///
/// Falls back to the calling thread when the thread cannot be created, which
/// is what an address-space limit (`ulimit -v`) does to a 256 MiB reservation.
/// A panic in `work` resumes on the caller, as it would have without the thread.
fn on_vrl_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let slot = Mutex::new(Some(work));
    let run = || {
        let work = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        work.map(|work| work())
    };
    let result = std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("vrl".into())
            .stack_size(VRL_STACK_BYTES)
            .spawn_scoped(scope, run)
        {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => run(),
        }
    });
    let Some(value) = result else {
        unreachable!("invariant: exactly one thread takes the work closure");
    };
    value
}

/// Every VRL function a program compiled by this crate can call.
///
/// VRL's standard library, plus the enrichment and event-secret functions this
/// crate adds. Which stdlib functions are in the list depends on the features
/// the crate was built with - see the `full-stdlib` feature in Cargo.toml.
/// Some functions are bounded ([`bounded`]).
fn vrl_functions() -> Vec<Box<dyn Function>> {
    let mut functions = bounded::bound(vrl::stdlib::all());
    functions.extend(enrichment::functions());
    functions.extend(secrets::functions());
    functions
}

/// Compile VRL code into a runnable program, after the nesting check.
fn compile_vrl_program(vrl_code: &str) -> Result<Program, String> {
    check_nesting_depth(vrl_code)?;

    // Enrichment table names are resolved against the registry at compile time,
    // so a program naming an unregistered table fails here, not at runtime.
    let functions = vrl_functions();

    compile(vrl_code, &functions)
        .map(|result| result.program)
        .map_err(|diagnostics| {
            let mut errors = Vec::new();
            for diagnostic in diagnostics {
                errors.push(diagnostic_text(&diagnostic, vrl_code));
            }
            errors.join("\n")
        })
}

/// A diagnostic's message, with the function name added to "call to undefined
/// function".
///
/// The compiler keeps that name only in the label's span, so without this a
/// caller cannot tell a typo from a function this build deliberately omits.
fn diagnostic_text(diagnostic: &vrl::diagnostic::Diagnostic, vrl_code: &str) -> String {
    let message = diagnostic.message();
    if message != "call to undefined function" {
        return message.to_string();
    }
    let name = diagnostic
        .labels()
        .iter()
        .find(|label| label.primary)
        .and_then(|label| vrl_code.get(label.span.range()));
    match name {
        Some(name) => format!("{message} `{name}`"),
        None => message.to_string(),
    }
}

/// One event's VRL run: what the program produced, and the secrets it left.
///
/// `result` carries the events the program left on success and the runtime
/// error otherwise. `secrets` is the store as it stood when the program
/// finished, including after an abort - the VRL may have set secrets before
/// failing.
pub(crate) struct EventOutcome<T = Vec<Value>> {
    pub(crate) result: Result<T, String>,
    pub(crate) secrets: SecretMap,
}

/// An event's top-level fields as the Python dict holds them, with every nested
/// array and object already serialised to JSON text.
type FlatEvent = serde_json::Map<String, JsonValue>;

/// Deepest an event may nest arrays and objects, the event itself being level 1.
///
/// Converting and dropping a value recurse once per level, and a program can
/// nest far deeper (`unflatten` on a key with 50,000 dots), so a deeper event
/// fails on the VRL stack rather than overflowing the caller's thread.
const MAX_EVENT_NESTING_DEPTH: usize = 128;

/// Compile `vrl_code` and run it over each event, all on the VRL stack.
///
/// Every event starts from `secrets`. The events come back already flattened,
/// so nothing the caller's thread does with them recurses past
/// `MAX_EVENT_NESTING_DEPTH`. The only error is a compile failure, as the text
/// `compile_vrl_program` produced.
fn run_events(
    vrl_code: &str,
    events: &[String],
    secrets: &SecretMap,
) -> Result<Vec<EventOutcome<Vec<FlatEvent>>>, String> {
    on_vrl_stack(|| {
        let program = compile_vrl_program(vrl_code)?;
        Ok(events
            .iter()
            .map(|event| {
                let outcome = execute_vrl_on_event(&program, event, secrets);
                EventOutcome {
                    result: outcome
                        .result
                        .map(|left| left.into_iter().map(flat_event).collect()),
                    secrets: outcome.secrets,
                }
            })
            .collect())
    })
}

/// `run_events` for the Python entry points, with the GIL released while it
/// runs and a compile failure raised as a `ValueError`.
fn run_events_py(
    py: Python<'_>,
    vrl_code: &str,
    events: &[String],
    secrets: &SecretMap,
) -> PyResult<Vec<EventOutcome<Vec<FlatEvent>>>> {
    py.detach(|| run_events(vrl_code, events, secrets))
        .map_err(compile_error)
}

fn compile_error(error: String) -> PyErr {
    PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("VRL compilation failed: {error}"))
}

thread_local! {
    /// Set while this thread runs a program, whose panic `catch_panic` returns.
    static RESOLVING: Cell<bool> = const { Cell::new(false) };
}

/// `work`'s result, or the message it panicked with.
///
/// The default panic hook prints the message, which can quote event data or a
/// secret, so it stays quiet for a panic caught here.
fn catch_panic<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !RESOLVING.get() {
                previous(info);
            }
        }));
    });
    RESOLVING.set(true);
    let caught = std::panic::catch_unwind(AssertUnwindSafe(work));
    RESOLVING.set(false);
    caught.map_err(|payload| {
        payload
            .downcast_ref::<&str>()
            .map(|message| (*message).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".to_string())
    })
}

/// Run a compiled program over one event.
///
/// `secrets` seeds the event's secret store before the program runs. Pass an
/// empty map for an event with no secrets.
fn execute_vrl_on_event(program: &Program, event_data: &str, secrets: &SecretMap) -> EventOutcome {
    // A string starting with `{` that parses is the event. Anything else is
    // plain text, wrapped as `message`.
    let parsed = event_data
        .trim()
        .starts_with('{')
        .then(|| serde_json::from_str::<JsonValue>(event_data).ok())
        .flatten();
    let event_value = match parsed.map(json_to_vrl_value) {
        Some(Ok(value)) => value,
        Some(Err(out_of_range)) => {
            return EventOutcome {
                result: Err(format!("VRL error: input {out_of_range}")),
                secrets: secrets.clone(),
            };
        }
        None => Value::Object(ObjectMap::from([(
            "message".into(),
            Value::from(event_data),
        )])),
    };

    // EventTarget rather than vrl's TargetValue: its secret store is a map this
    // crate owns, so `execute_vrl_with_secrets` can enumerate what the program
    // set. vrl's own Secrets container has no way to list its keys.
    let mut target = EventTarget::new(event_value, secrets.clone());

    let timezone = TimeZone::default();
    let state = RuntimeState::default();
    let mut runtime = Runtime::new(state);

    // Some stdlib functions panic on event data, which fails that event alone.
    let resolved = catch_panic(|| runtime.resolve(&mut target, program, &timezone));
    let result = match resolved {
        // The program's return value is discarded. Callers get the mutated
        // `target.value`, the event after any `.field = ...` assignments.
        Ok(Ok(_)) => program_events(target.value),
        Ok(Err(terminate)) => Err(match terminate {
            Terminate::Abort(msg) => format!("VRL aborted: {msg}"),
            Terminate::Error(err) => format!("VRL error: {err}"),
            Terminate::Interrupted => "VRL interrupted".to_string(),
        }),
        Err(message) => Err(format!("VRL panicked: {message}")),
    };

    EventOutcome {
        result: result
            .map_err(|error| redact_secrets(error, secrets.values().chain(&target.stored))),
        secrets: target.secrets,
    }
}

/// The events a program left, one per element where it set the event to an array.
///
/// As Vector's `remap` does, an element that is not an object becomes the
/// `message` field of its own event. One element with no dict form fails the
/// whole input. A failed value is dropped here, on the thread the program ran on.
fn program_events(value: Value) -> Result<Vec<Value>, String> {
    match value {
        Value::Object(_) => check_event(&value, None).map(|()| vec![value]),
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let event = match item {
                    Value::Object(_) => item,
                    other => Value::Object(ObjectMap::from([("message".into(), other)])),
                };
                check_event(&event, Some(index)).map(|()| event)
            })
            .collect(),
        other => Err(format!(
            "VRL error: the program replaced the event with a value of type {}, and only an object or an array makes events",
            other.kind_str()
        )),
    }
}

/// Why `event` has no dict form, naming `element` when it came from an array.
fn check_event(event: &Value, element: Option<usize>) -> Result<(), String> {
    let named = |path: String| match element {
        Some(index) => under(format_args!("[{index}]"), path),
        None => path,
    };
    if let Some(path) = first_too_deep(event, MAX_EVENT_NESTING_DEPTH) {
        return Err(format!(
            "VRL error: field `{}` nests past the {MAX_EVENT_NESTING_DEPTH}-level limit for an event",
            named(path)
        ));
    }
    if let Some(path) = first_infinite_float(event) {
        return Err(format!(
            "VRL error: field `{}` is an infinite float, which has no JSON form",
            named(path)
        ));
    }
    Ok(())
}

/// What a secret's value becomes in an event's error text.
pub(crate) const REDACTED_SECRET: &str = "[CREDENTIAL_FIELD_REDACTED]";

/// The forms an error can quote `value` in: as it is or JSON-encoded, then as
/// it is, `Debug`-escaped or VRL `Display`-escaped.
fn quoted_forms(value: &str) -> Vec<String> {
    let json = JsonValue::from(value).to_string();
    [value, &json[1..json.len() - 1]]
        .into_iter()
        .flat_map(|text| {
            let debug = format!("{text:?}");
            let display = text
                .replace('\\', r"\\")
                .replace('"', r#"\""#)
                .replace('\n', r"\n");
            [
                text.to_string(),
                debug[1..debug.len() - 1].to_string(),
                display,
            ]
        })
        .collect()
}

/// `error` with every value in `values`, and every line of a multi-line one,
/// replaced by `REDACTED_SECRET`.
///
/// A runtime error quotes the value it failed on (`to_int!(get_secret("k"))`),
/// and the error lands in the result.
fn redact_secrets<'a>(error: String, values: impl Iterator<Item = &'a String>) -> String {
    // A shorter line is punctuation, such as the braces of a pretty-printed value.
    const MIN_LINE_BYTES: usize = 4;
    let values: BTreeSet<&str> = values
        .flat_map(|value| {
            let lines = value
                .lines()
                .map(str::trim)
                .filter(|line| line.len() >= MIN_LINE_BYTES);
            std::iter::once(value.as_str()).chain(lines)
        })
        .filter(|value| !value.is_empty())
        .collect();
    let forms: BTreeSet<String> = values
        .into_iter()
        .flat_map(quoted_forms)
        .filter(|form| error.contains(form.as_str()))
        .collect();
    if forms.is_empty() {
        return error;
    }
    let Ok(matcher) = aho_corasick::AhoCorasick::new(&forms) else {
        return REDACTED_SECRET.to_string();
    };
    let mut spans: Vec<(usize, usize)> = matcher
        .find_overlapping_iter(&error)
        .map(|found| (found.start(), found.end()))
        .collect();
    spans.sort_unstable();
    // Matches that overlap are masked as one, so no part of either survives.
    let mut masked = String::new();
    let mut done = 0;
    for (start, end) in spans {
        if start >= done {
            masked.push_str(&error[done..start]);
            masked.push_str(REDACTED_SECRET);
        }
        done = done.max(end);
    }
    masked.push_str(&error[done..]);
    masked
}

/// A JSON integer above `i64::MAX`, which VRL's signed 64-bit integer cannot hold.
///
/// Rejected rather than rounded to a float, which would silently change an id
/// or a counter. An integer past `u64::MAX` reaches here already parsed as a
/// float by serde_json, so that range cannot be told apart from a float.
#[derive(Debug)]
pub(crate) struct IntegerOutOfRange {
    path: String,
    value: u64,
}

impl std::fmt::Display for IntegerOutOfRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "field `{}` holds {}, outside VRL's 64-bit signed integer range",
            self.path, self.value
        )
    }
}

/// `path` with `segment` in front, built only once a lookup has found something.
fn under(segment: impl std::fmt::Display, mut path: String) -> String {
    path.insert_str(0, &segment.to_string());
    path
}

/// Convert a JSON value to a VRL value.
pub(crate) fn json_to_vrl_value(json: JsonValue) -> Result<Value, IntegerOutOfRange> {
    Ok(match json {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Boolean(b),
        JsonValue::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => Value::Integer(i),
            (None, Some(value), _) => {
                return Err(IntegerOutOfRange {
                    path: String::new(),
                    value,
                });
            }
            // serde_json never parses NaN, so the 0.0 floor is never taken.
            (None, None, Some(f)) => Value::Float(NotNan::new(f).unwrap_or_default()),
            (None, None, None) => Value::Null,
        },
        JsonValue::String(s) => Value::Bytes(s.into()),
        JsonValue::Array(arr) => Value::Array(
            arr.into_iter()
                .enumerate()
                .map(|(index, item)| {
                    json_to_vrl_value(item).map_err(|e| IntegerOutOfRange {
                        path: under(format_args!("[{index}]"), e.path),
                        ..e
                    })
                })
                .collect::<Result<Vec<Value>, IntegerOutOfRange>>()?,
        ),
        JsonValue::Object(obj) => Value::Object(
            obj.into_iter()
                .map(|(key, item)| match json_to_vrl_value(item) {
                    Ok(value) => Ok((key.into(), value)),
                    Err(e) => Err(IntegerOutOfRange {
                        path: under(format_args!(".{key}"), e.path),
                        ..e
                    }),
                })
                .collect::<Result<ObjectMap, IntegerOutOfRange>>()?,
        ),
    })
}

/// Path of the first infinite float in `value`, or None when every float is finite.
///
/// VRL floats cannot be NaN but can be infinite (`parse_float!("1e999")`), and
/// JSON has no infinity. The path is built only once one is found, so a clean
/// event allocates nothing here.
fn first_infinite_float(value: &Value) -> Option<String> {
    match value {
        Value::Float(f) if f.is_infinite() => Some(String::new()),
        Value::Array(items) => items.iter().enumerate().find_map(|(index, item)| {
            first_infinite_float(item).map(|path| under(format_args!("[{index}]"), path))
        }),
        Value::Object(fields) => fields.iter().find_map(|(key, field)| {
            first_infinite_float(field).map(|path| under(format_args!(".{key}"), path))
        }),
        _ => None,
    }
}

/// Path of the first array or object `levels` or more levels below `value`.
///
/// Called with `MAX_EVENT_NESTING_DEPTH` on the event, it finds the first
/// container past the limit. It recurses at most `levels` deep however deep
/// `value` goes, so it is safe on any stack.
fn first_too_deep(value: &Value, levels: usize) -> Option<String> {
    let below = |child: &Value| match levels {
        0 | 1 => matches!(child, Value::Array(_) | Value::Object(_)).then(String::new),
        _ => first_too_deep(child, levels - 1),
    };
    match value {
        Value::Array(items) => items.iter().enumerate().find_map(|(index, item)| {
            below(item).map(|path| under(format_args!("[{index}]"), path))
        }),
        Value::Object(fields) => fields
            .iter()
            .find_map(|(key, field)| below(field).map(|path| under(format_args!(".{key}"), path))),
        _ => None,
    }
}

/// `value`'s top-level fields as the Python dict will hold them.
///
/// Runs on the VRL stack, because serialising a nested field recurses once per
/// level. Nested arrays and objects become JSON text, as the Python API
/// reference documents.
fn flat_event(value: Value) -> FlatEvent {
    // vrl's own `Serialize`, so each value reads as Vector writes it.
    let Ok(JsonValue::Object(fields)) = serde_json::to_value(value) else {
        return FlatEvent::new();
    };
    fields
        .into_iter()
        .map(|(key, field)| match field {
            JsonValue::Array(_) | JsonValue::Object(_) => {
                (key, JsonValue::String(field.to_string()))
            }
            scalar => (key, scalar),
        })
        .collect()
}

/// One flattened event as the dict the Python caller gets.
fn event_dict(py: Python<'_>, fields: FlatEvent) -> PyResult<Bound<'_, PyDict>> {
    let dict = PyDict::new(py);
    for (key, value) in fields {
        let py_value = match value {
            JsonValue::String(s) => s.into_py_any(py)?,
            JsonValue::Number(n) => {
                if let Some(i) = n.as_i64() {
                    i.into_py_any(py)?
                } else if let Some(f) = n.as_f64() {
                    f.into_py_any(py)?
                } else {
                    py.None()
                }
            }
            JsonValue::Bool(b) => b.into_py_any(py)?,
            // flat_event leaves no array or object at the top level.
            JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => py.None(),
        };
        dict.set_item(key, py_value)?;
    }
    Ok(dict)
}

/// Convert one input's outcome into the result the Python caller gets back.
///
/// Every entry point funnels through here, which is what keeps them returning
/// one shape. `input` is kept as `original` only for a failure.
fn event_result(
    py: Python<'_>,
    outcome: Result<Vec<FlatEvent>, String>,
    input: String,
    secrets: Option<SecretMap>,
) -> PyResult<EventResult> {
    let (events, error) = match outcome {
        Ok(events) => (events, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let dicts = events
        .into_iter()
        .map(|fields| event_dict(py, fields))
        .collect::<PyResult<Vec<_>>>()?;
    Ok(EventResult {
        ok: error.is_none(),
        events: PyList::new(py, dicts)?.unbind(),
        original: error.is_some().then_some(input),
        error,
        secrets,
    })
}

/// Batch VRL runner that keeps counters across calls. Its config is stored, never applied.
#[pyclass]
#[derive(Debug)]
struct Vector {
    // Accepted by Vector::new() but never applied to process_logs/initialize -
    // config-driven pipeline behaviour is not implemented, and the Python API
    // reference documents that rather than the dict being silently dropped.
    #[allow(dead_code)]
    config: JsonValue,
    initialized: bool,
    // Counters behind get_stats(), Saturating so telemetry pegs at u64::MAX
    // rather than panicking on overflow. Every input process_logs attempts
    // lands in exactly one of events_processed or errors.
    events_processed: Saturating<u64>,
    events_emitted: Saturating<u64>,
    errors: Saturating<u64>,
    bytes_processed: Saturating<u64>,
    // Set by initialize(), so uptime_seconds is 0.0 on an uninitialized
    // pipeline rather than timed from construction.
    started_at: Option<Instant>,
    // Bumped by initialize(), so a batch still running counts toward no later run.
    run: u64,
}

#[pymethods]
impl Vector {
    #[new]
    fn new(config_dict: &Bound<'_, PyDict>) -> PyResult<Self> {
        // PyDict::to_string() is Python repr() (single-quoted, Python
        // literals), not JSON - only an empty dict happened to parse as
        // valid JSON (`{}`). Round-trip through Python's own `json`
        // module so nested dicts/lists/strings/numbers/bools/None are
        // all serialized correctly.
        let py = config_dict.py();
        let json_module = py.import("json")?;
        let config_str: String = json_module
            .call_method1("dumps", (config_dict,))?
            .extract()?;
        let config: JsonValue = serde_json::from_str(&config_str).map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("Invalid config: {}", e))
        })?;

        Ok(Vector {
            config,
            initialized: false,
            events_processed: Saturating(0),
            events_emitted: Saturating(0),
            errors: Saturating(0),
            bytes_processed: Saturating(0),
            started_at: None,
            run: 0,
        })
    }

    /// Initialize Vector pipeline in-process
    ///
    /// Starts the uptime clock and zeroes the counters, so `get_stats()`
    /// always describes the run since the most recent `initialize()` rather
    /// than mixing two runs' numbers together.
    fn initialize(&mut self) -> PyResult<bool> {
        self.initialized = true;
        self.events_processed = Saturating(0);
        self.events_emitted = Saturating(0);
        self.errors = Saturating(0);
        self.bytes_processed = Saturating(0);
        self.started_at = Some(Instant::now());
        self.run = self.run.wrapping_add(1);
        Ok(true)
    }

    /// Compile `vrl_code` and run it over each log.
    ///
    /// The pipeline is not borrowed while the VRL runs with the GIL released,
    /// so another thread may call it meanwhile. Counters are added once the
    /// batch is converted, unless `initialize()` ran in between.
    fn process_logs(
        slf: &Bound<'_, Self>,
        logs: Vec<String>,
        vrl_code: String,
    ) -> PyResult<Vec<EventResult>> {
        let run = {
            let this = slf.borrow();
            if !this.initialized {
                return Err(PyErr::new::<pyo3::exceptions::PyRuntimeError, _>(
                    "Vector not initialized",
                ));
            }
            this.run
        };

        // No secrets surface on the pipeline API - process_logs seeds an
        // empty store and discards what the program left behind.
        let py = slf.py();
        let outcomes = run_events_py(py, &vrl_code, &logs, &SecretMap::new())?;

        let mut results = Vec::with_capacity(logs.len());
        let mut processed = Saturating(0);
        let mut emitted = Saturating(0);
        let mut errors = Saturating(0);
        // bytes_processed is input volume read, so an event that fails at
        // runtime still counts its bytes.
        let mut bytes = Saturating(0);
        for (log, outcome) in logs.into_iter().zip(outcomes) {
            bytes += Saturating(log.len() as u64);
            match &outcome.result {
                Ok(events) => {
                    processed += Saturating(1);
                    emitted += Saturating(events.len() as u64);
                }
                Err(_) => errors += Saturating(1),
            }
            results.push(event_result(py, outcome.result, log, None)?);
        }

        let mut this = slf.borrow_mut();
        if this.run == run {
            this.events_processed += processed;
            this.events_emitted += emitted;
            this.errors += errors;
            this.bytes_processed += bytes;
        }
        Ok(results)
    }

    /// Get Vector runtime statistics
    ///
    /// Real accumulated counts, measured from the last `initialize()`. A
    /// batch whose VRL fails to COMPILE raises before any event is touched
    /// and so moves no counter. `inputs` counts the logs handed in, `errors` the
    /// ones that failed or aborted, `events_processed` the rest, and
    /// `events_emitted` the events those came out as.
    fn get_stats(&self) -> PyResult<Py<PyAny>> {
        let uptime_seconds = self
            .started_at
            .map_or(0.0, |started| started.elapsed().as_secs_f64());

        Python::attach(|py| {
            let stats_dict = PyDict::new(py);
            stats_dict.set_item("inputs", (self.events_processed + self.errors).0)?;
            stats_dict.set_item("events_processed", self.events_processed.0)?;
            stats_dict.set_item("events_emitted", self.events_emitted.0)?;
            stats_dict.set_item("bytes_processed", self.bytes_processed.0)?;
            stats_dict.set_item("errors", self.errors.0)?;
            stats_dict.set_item("uptime_seconds", uptime_seconds)?;

            Ok(stats_dict.into())
        })
    }
}

/// Compile `vrl_code` once and run it over each input event.
///
/// `secrets` is an optional `dict[str, str]` of event secrets, seeded into
/// EVERY input event's secret store before the program runs. VRL reads them
/// with `get_secret(key)`, which returns None for a key that is not set.
/// Omitting it starts each event with no secrets.
///
/// Returns one `EventResult` per input, in input order. `ok` says whether the
/// program ran to the end, `events` holds what it left, and `error` and
/// `original` are set when it did not. `secrets` is None - use
/// `execute_vrl_with_secrets` to read the program's secrets back.
#[pyfunction]
#[pyo3(signature = (vrl_code, input_data, secrets=None))]
fn execute_vrl(
    py: Python<'_>,
    vrl_code: String,
    input_data: Vec<String>,
    secrets: Option<SecretMap>,
) -> PyResult<Vec<EventResult>> {
    execute_batch(py, &vrl_code, input_data, secrets, Store::Dropped)
}

/// Whether each result hands back the event's secret store.
#[derive(Clone, Copy)]
enum Store {
    Returned,
    Dropped,
}

/// The batch both `execute_vrl` entry points run.
fn execute_batch(
    py: Python<'_>,
    vrl_code: &str,
    input_data: Vec<String>,
    secrets: Option<SecretMap>,
    store: Store,
) -> PyResult<Vec<EventResult>> {
    let outcomes = run_events_py(py, vrl_code, &input_data, &secrets.unwrap_or_default())?;
    input_data
        .into_iter()
        .zip(outcomes)
        .map(|(input, outcome)| {
            let secrets = match store {
                Store::Returned => Some(outcome.secrets),
                Store::Dropped => None,
            };
            event_result(py, outcome.result, input, secrets)
        })
        .collect()
}

/// Execute VRL and hand back each input's secret store with its result
///
/// Same execution as `execute_vrl`, and each `EventResult` has `secrets` set:
/// a `dict[str, str]` of the event's secrets after the program ran, being the
/// `secrets` argument plus any `set_secret` calls and minus any
/// `remove_secret` calls.
///
/// Secrets are per-event: each input starts from the same `secrets` argument,
/// and one event's `set_secret` is invisible to the next.
///
/// An input whose program fails or aborts still reports its secrets, as they
/// stood when it stopped.
#[pyfunction]
#[pyo3(signature = (vrl_code, input_data, secrets=None))]
fn execute_vrl_with_secrets(
    py: Python<'_>,
    vrl_code: String,
    input_data: Vec<String>,
    secrets: Option<SecretMap>,
) -> PyResult<Vec<EventResult>> {
    execute_batch(py, &vrl_code, input_data, secrets, Store::Returned)
}

/// Compile `vrl_code` without running it, and report whether it compiled.
#[pyfunction]
fn validate_vrl(py: Python<'_>, vrl_code: String) -> PyResult<VrlResult> {
    match py.detach(|| on_vrl_stack(|| compile_vrl_program(&vrl_code).map(drop))) {
        Ok(()) => Ok(VrlResult {
            success: true,
            output: Some("VRL syntax valid".to_string()),
            error: None,
            error_type: None,
        }),
        Err(e) => Ok(VrlResult {
            success: false,
            output: None,
            error: Some(e.clone()),
            error_type: Some("compilation_error".to_string()),
        }),
    }
}

/// Register an enrichment table under `name` for VRL to look up.
///
/// `kind` is "file" (a CSV whose first row is the header) or "geoip" (a
/// GeoIP2/GeoLite2 .mmdb). The file is read here, so a bad path or a malformed
/// CSV raises immediately rather than at VRL runtime. Registering an existing
/// name replaces that table.
///
/// Registration must happen before the VRL that uses the table is compiled -
/// an unknown table name is a compile-time error.
#[pyfunction]
#[pyo3(signature = (name, kind, path, delimiter=None))]
fn register_enrichment_table(
    py: Python<'_>,
    name: String,
    kind: String,
    path: String,
    delimiter: Option<String>,
) -> PyResult<()> {
    let delimiter = match delimiter {
        None => b',',
        Some(d) => {
            let bytes = d.as_bytes();
            match bytes {
                [single] => *single,
                _ => {
                    return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                        "delimiter must be a single ASCII character, got {d:?}"
                    )));
                }
            }
        }
    };

    py.detach(|| enrichment::register_table(&name, &kind, std::path::Path::new(&path), delimiter))
        .map_err(PyErr::new::<pyo3::exceptions::PyValueError, _>)
}

/// Drop every registered enrichment table.
///
/// Programs compiled before keep the table data they captured. Later
/// compilations see the emptied registry.
#[pyfunction]
fn clear_enrichment_tables() {
    enrichment::clear_tables();
}

/// List the registered enrichment tables, name-ordered.
///
/// Each entry is a dict with `name`, `kind`, `path` and `rows` - `rows` is the
/// loaded row count for a "file" table and None for a "geoip" table.
#[pyfunction]
fn list_enrichment_tables() -> PyResult<Vec<Py<PyAny>>> {
    let tables = enrichment::list_tables();
    Python::attach(|py| {
        let mut out = Vec::with_capacity(tables.len());
        for (name, kind, path, rows) in tables {
            let entry = PyDict::new(py);
            entry.set_item("name", name)?;
            entry.set_item("kind", kind)?;
            entry.set_item("path", path)?;
            entry.set_item("rows", rows)?;
            out.push(entry.into());
        }
        Ok(out)
    })
}

/// Run `test_data` through `vrl_code` `iterations` times and report events per second.
#[pyfunction]
#[pyo3(signature = (vrl_code, test_data, iterations=None))]
fn get_vrl_performance(
    py: Python<'_>,
    vrl_code: String,
    test_data: Vec<String>,
    iterations: Option<u32>,
) -> PyResult<Py<PyAny>> {
    let iter_count = iterations.unwrap_or(100);

    // Both factors are caller-controlled, so cap the product to bound the run time.
    const MAX_TOTAL_EVENTS: usize = 1_000_000;
    let total_events = test_data.len().saturating_mul(iter_count as usize);
    if total_events > MAX_TOTAL_EVENTS {
        return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
            "requested {total_events} events (test_data.len() * iterations) exceeds the {MAX_TOTAL_EVENTS} limit"
        )));
    }

    // Each pass over test_data is run and dropped in turn, so memory stays
    // at one event however many iterations are asked for.
    let processing_time = py
        .detach(|| {
            on_vrl_stack(|| -> Result<Duration, String> {
                let start_time = Instant::now();
                let program = compile_vrl_program(&vrl_code)?;
                for event in test_data.iter().cycle().take(total_events) {
                    drop(execute_vrl_on_event(&program, event, &SecretMap::new()));
                }
                Ok(start_time.elapsed())
            })
        })
        .map_err(compile_error)?;

    let events_per_second = if processing_time.as_secs_f64() > 0.0 {
        total_events as f64 / processing_time.as_secs_f64()
    } else {
        0.0
    };

    let metrics_dict = PyDict::new(py);
    metrics_dict.set_item("events_per_second", events_per_second)?;
    metrics_dict.set_item("processing_time_seconds", processing_time.as_secs_f64())?;
    metrics_dict.set_item("total_events", total_events)?;
    metrics_dict.set_item("thg_score", events_per_second.min(1000.0))?;
    Ok(metrics_dict.into())
}

/// The VRL compiler and runtime, for Python.
#[pymodule]
fn vector_bindings(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;

    m.add_class::<Vector>()?;
    m.add_class::<VrlResult>()?;
    m.add_class::<EventResult>()?;

    m.add_function(wrap_pyfunction!(execute_vrl, m)?)?;
    m.add_function(wrap_pyfunction!(execute_vrl_with_secrets, m)?)?;
    m.add_function(wrap_pyfunction!(validate_vrl, m)?)?;
    m.add_function(wrap_pyfunction!(get_vrl_performance, m)?)?;

    // Enrichment table registry - VRL names a table key, never a path.
    m.add_function(wrap_pyfunction!(register_enrichment_table, m)?)?;
    m.add_function(wrap_pyfunction!(clear_enrichment_tables, m)?)?;
    m.add_function(wrap_pyfunction!(list_enrichment_tables, m)?)?;

    Ok(())
}

/// The single event of a program that left the event an object.
#[cfg(test)]
pub(crate) fn only<T: std::fmt::Debug>(mut events: Vec<T>) -> T {
    assert_eq!(events.len(), 1, "{events:?}");
    events.remove(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vrl::compiler::prelude::*;

    #[test]
    fn compile_rejects_arrays_nested_behind_string_closers() {
        let deep = 1000;
        let vrl = format!(".x = {}1{}", "[\")\", ".repeat(deep), "]".repeat(deep));
        let error = compile_vrl_program(&vrl).expect_err("must be rejected before parsing");
        assert!(error.contains("nests 1000 levels"), "{error}");
    }

    #[test]
    fn compile_rejects_deeply_nested_vrl_before_parsing() {
        // Regression test: this exact shape used to segfault the process
        // (unbounded parser recursion) instead of returning an error.
        let vrl = format!(".x = {}{}{}", "(".repeat(1000), "true", ")".repeat(1000));
        let result = compile_vrl_program(&vrl);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("nests"));
    }

    #[test]
    fn compile_accepts_ordinary_vrl() {
        let program = compile_vrl_program(r#".upper = upcase!(to_string!(.message))"#);
        assert!(program.is_ok());
    }

    #[test]
    fn compile_rejects_invalid_vrl_syntax() {
        let result = compile_vrl_program("this is not valid VRL {{{");
        assert!(result.is_err());
    }

    /// Every VRL function held back by the sandboxed default build.
    ///
    /// `get_env_var` needs enable_env_functions, the next six need
    /// enable_system_functions and the last three need enable_network_functions.
    /// All ten arrive together with the `full-stdlib` feature.
    const FEATURE_GATED_FUNCTIONS: &[&str] = &[
        "get_env_var",
        "encode_proto",
        "get_hostname",
        "get_timezone_name",
        "parse_etld",
        "parse_proto",
        "validate_json_schema",
        "dns_lookup",
        "http_request",
        "reverse_dns",
    ];

    fn function_identifiers() -> Vec<&'static str> {
        vrl_functions().iter().map(|f| f.identifier()).collect()
    }

    #[cfg(not(feature = "full-stdlib"))]
    #[test]
    fn env_system_network_functions_are_unavailable() {
        // Regression test for the vrl sandbox escape: these functions must
        // stay undefined on the default build so caller-supplied VRL cannot
        // read the host environment or make network requests.
        let identifiers = function_identifiers();
        for name in FEATURE_GATED_FUNCTIONS {
            assert!(
                !identifiers.contains(name),
                "{name} must not be compiled into the sandboxed default build"
            );
        }

        // And the compiler agrees - an undefined function is a compile error
        // whatever arguments it is given, and the error names the function.
        for (call, name) in [
            (r#".x = get_env_var!("HOME")"#, "get_env_var"),
            (r#".x = get_hostname!()"#, "get_hostname"),
            (
                r#".x = http_request!("http://169.254.169.254/")"#,
                "http_request",
            ),
            (r#".x = dns_lookup!("example.com")"#, "dns_lookup"),
            (".x = upcasee(.message)", "upcasee"),
        ] {
            let error = compile_vrl_program(call).expect_err("must fail to compile");
            assert_eq!(
                error,
                format!("call to undefined function `{name}`"),
                "for {call:?}"
            );
        }
    }

    /// `parse_groks` reads its `alias_sources` files at compile time, and vrl
    /// refuses the argument only while `enable_system_functions` is off.
    #[cfg(not(feature = "full-stdlib"))]
    #[test]
    fn parse_groks_refuses_an_alias_file() {
        let aliases = std::env::temp_dir().join(format!(
            "vector-bindings-grok-aliases-{}.json",
            std::process::id()
        ));
        std::fs::write(&aliases, r#"{"word": "%{WORD:word}"}"#).expect("temp file is writable");
        let groks = |extra: &str| {
            format!(
                r#".x = parse_groks!(.message, patterns: ["%{{word}}"], aliases: {{"word": "%{{WORD:word}}"}}{extra})"#
            )
        };

        let without_file = compile_vrl_program(&groks(""));
        let with_file = compile_vrl_program(&groks(&format!(
            ", alias_sources: [{:?}]",
            aliases.display()
        )));
        let _ = std::fs::remove_file(&aliases);

        assert!(without_file.is_ok(), "{without_file:?}");
        let error = with_file.expect_err("an alias file must not be read");
        assert!(error.contains("invalid argument"), "{error}");
    }

    /// The mirror image of `env_system_network_functions_are_unavailable`.
    ///
    /// A test asserting those functions are absent cannot pass on a build that
    /// deliberately includes them, so the two are mutually exclusive rather
    /// than one of them being deleted.
    #[cfg(feature = "full-stdlib")]
    #[test]
    fn env_system_network_functions_are_available() {
        let identifiers = function_identifiers();
        for name in FEATURE_GATED_FUNCTIONS {
            assert!(
                identifiers.contains(name),
                "{name} must be compiled in under the full-stdlib feature"
            );
        }
    }

    /// Three of the ten, actually run. Chosen because they need no descriptor
    /// file, no schema and no network - the other seven are proved present by
    /// their identifiers above.
    #[cfg(feature = "full-stdlib")]
    #[test]
    fn full_stdlib_functions_execute() {
        let program = compile_vrl_program(
            r#"
            .path = get_env_var!("PATH")
            .host = get_hostname!()
            .etld = parse_etld!("sub.example.com").etld
            "#,
        )
        .expect("the gated functions compile under full-stdlib");

        let outcome = execute_vrl_on_event(&program, r#"{"message":"seed"}"#, &SecretMap::new());
        let json = flat_event(only(outcome.result.expect("execution succeeds")));
        assert!(
            json.get("path")
                .and_then(|v| v.as_str())
                .is_some_and(|p| !p.is_empty()),
            "get_env_var returned nothing usable: {json:?}"
        );
        assert!(
            json.get("host")
                .and_then(|v| v.as_str())
                .is_some_and(|h| !h.is_empty()),
            "get_hostname returned nothing usable: {json:?}"
        );
        assert_eq!(json.get("etld").and_then(|v| v.as_str()), Some("com"));
    }

    #[test]
    fn secret_functions_are_always_available() {
        // Unlike the ten above, the event-secret functions are in every build.
        let identifiers = function_identifiers();
        for name in ["get_secret", "set_secret", "remove_secret"] {
            assert!(identifiers.contains(&name), "{name} must be compiled in");
        }
    }

    #[test]
    fn execute_vrl_on_event_runs_parse_json_and_mutates_event() {
        let program = compile_vrl_program(
            r#"
            parsed, err = parse_json(.message)
            if err == null {
                .level = parsed.level
            }
            "#,
        )
        .expect("valid VRL compiles");

        let outcome = execute_vrl_on_event(
            &program,
            r#"{"message": "{\"level\": \"info\"}"}"#,
            &SecretMap::new(),
        );
        let json = flat_event(only(outcome.result.expect("execution succeeds")));
        assert_eq!(json.get("level").and_then(|v| v.as_str()), Some("info"));
    }

    #[test]
    fn execute_vrl_on_event_reports_runtime_errors() {
        // parse_json! (fallible-fn-without-handling) aborts at runtime when
        // the input isn't valid JSON.
        let program = compile_vrl_program(r#".parsed = parse_json!(.message)"#).expect("compiles");
        let outcome =
            execute_vrl_on_event(&program, r#"{"message": "not json"}"#, &SecretMap::new());
        assert!(outcome.result.is_err());
    }

    #[test]
    fn a_function_returning_a_guaranteed_utf8_string_reaches_the_output() {
        // sha1 returns vrl's Value::String variant, distinct from Value::Bytes.
        let program = compile_vrl_program(r#".digest = sha1("abc")"#).expect("compiles");
        let outcome = execute_vrl_on_event(&program, r#"{"message":"seed"}"#, &SecretMap::new());
        let fields = flat_event(only(outcome.result.expect("program runs")));
        assert_eq!(fields["digest"], "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn a_failed_event_still_reports_the_secrets_it_set() {
        let program = compile_vrl_program(
            r#"
            set_secret("touched", "yes")
            .parsed = parse_json!(.message)
            "#,
        )
        .expect("compiles");
        let outcome =
            execute_vrl_on_event(&program, r#"{"message": "not json"}"#, &SecretMap::new());
        assert!(outcome.result.is_err(), "the program must abort");
        assert_eq!(
            outcome.secrets.get("touched").map(String::as_str),
            Some("yes")
        );
    }

    /// The stack of a thread spawned by Python's `threading` on macOS is 512 KiB
    /// and `std::thread::spawn` gives 2 MiB. Nothing the VRL runs may depend on
    /// the caller's stack, and an overflow aborts the test process.
    const CALLER_STACK: usize = 2 * 1024 * 1024;

    fn on_caller_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(CALLER_STACK)
            .spawn(work)
            .expect("spawn test thread")
            .join()
            .expect("test thread panicked")
    }

    #[test]
    fn expressions_chained_without_brackets_run_on_a_small_caller_stack() {
        // None of these nests a bracket, so `check_nesting_depth` passes them.
        // At this depth the sum overflows a 2 MiB stack when the VRL stack is no
        // bigger. Compile time grows with the square of the depth.
        let depth = 400;
        for (name, vrl, expected) in [
            (
                "sum",
                format!(".x = {}1", "1 + ".repeat(depth)),
                json!(depth + 1),
            ),
            (
                "not",
                format!(".x = {}true", "!".repeat(depth)),
                json!(true),
            ),
            (
                "and",
                format!(".x = {}true", "true && ".repeat(depth)),
                json!(true),
            ),
            (
                "else if",
                format!(
                    "if .message == \"a\" {{ .x = 0 }}{} else {{ .x = 3 }}",
                    " else if .message == \"b\" { .x = 1 }".repeat(depth)
                ),
                json!(3),
            ),
        ] {
            let outcomes = on_caller_stack(move || {
                run_events(
                    &vrl,
                    &[r#"{"message":"seed"}"#.to_string()],
                    &SecretMap::new(),
                )
            })
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            let events = outcomes.into_iter().next().unwrap().result.unwrap();
            assert_eq!(only(events)["x"], expected, "{name}");
        }
    }

    /// The first outcome of running `vrl` over `event` from a small caller stack.
    fn run_on_caller_stack(vrl: &'static str, event: String) -> Result<Vec<FlatEvent>, String> {
        on_caller_stack(move || run_events(vrl, &[event], &SecretMap::new()))
            .expect("compiles")
            .into_iter()
            .next()
            .expect("one event in, one outcome out")
            .result
    }

    #[test]
    fn an_event_nested_past_the_limit_fails_instead_of_overflowing_the_caller() {
        let dotted = |dots: usize| format!(r#"{{"{}a": 1}}"#, "a.".repeat(dots));
        let at_limit = run_on_caller_stack(". = unflatten(.)", dotted(MAX_EVENT_NESTING_DEPTH - 1))
            .expect("an event nesting exactly to the limit comes back");
        assert!(
            only(at_limit)["a"]
                .as_str()
                .is_some_and(|text| text.starts_with(r#"{"a":"#))
        );

        for dots in [MAX_EVENT_NESTING_DEPTH, 50_000] {
            let error = run_on_caller_stack(". = unflatten(.)", dotted(dots))
                .expect_err("an event nesting past the limit fails");
            assert!(
                error.contains("nests past the 128-level limit"),
                "{dots} dots: {error}"
            );
        }
    }

    #[test]
    fn deeply_nested_xml_fails_instead_of_overflowing_the_caller() {
        let depth = 100_000;
        let xml = format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
        let error = run_on_caller_stack(". = parse_xml!(.message)", xml)
            .expect_err("an event nesting past the limit fails");
        assert!(error.contains("nests past the 128-level limit"), "{error}");
    }

    #[test]
    fn secret_values_are_redacted_from_runtime_errors() {
        let secrets = SecretMap::from([
            ("token".to_string(), "hunter2".to_string()),
            ("longer".to_string(), "hunter2-and-more".to_string()),
        ]);
        for vrl in [
            r#".n = to_int!(get_secret("token"))"#,
            r#".t = parse_timestamp!(get_secret("token"), "%Y-%m-%d")"#,
            r#"v = get_secret("token"); remove_secret("token"); .n = to_int!(v)"#,
            r#".n = to_int!(get_secret("longer"))"#,
            r#"set_secret("new", "swordfish"); v = get_secret("new"); remove_secret("new"); .n = to_int!(v)"#,
            r#"set_secret("new", "swordfish"); v = get_secret("new"); set_secret("new", "x"); .n = to_int!(v)"#,
        ] {
            let program = compile_vrl_program(vrl).expect("compiles");
            let error = execute_vrl_on_event(&program, r#"{"message":"seed"}"#, &secrets)
                .result
                .expect_err("the value is not an integer or a timestamp");
            assert!(!error.contains("hunter2"), "{vrl}: {error}");
            assert!(!error.contains("swordfish"), "{vrl}: {error}");
            assert!(
                error.contains("[CREDENTIAL_FIELD_REDACTED]"),
                "{vrl}: {error}"
            );
            assert!(!error.contains("-and-more"), "{vrl}: {error}");
        }
    }

    #[test]
    fn a_secret_an_error_quotes_escaped_is_redacted() {
        let secret = "first\"\\line\n\tsecond\u{8}\u{1b}third";
        let secrets = SecretMap::from([("token".to_string(), secret.to_string())]);
        for vrl in [
            r#".n = to_int!(get_secret("token"))"#,
            r#".t = parse_timestamp!(get_secret("token"), "%Y-%m-%d")"#,
            r#"assert!(false, message: encode_json(get_secret("token")))"#,
            r#".n = to_int!(encode_json(get_secret("token")))"#,
        ] {
            let program = compile_vrl_program(vrl).expect("compiles");
            let error = execute_vrl_on_event(&program, r#"{"message":"seed"}"#, &secrets)
                .result
                .expect_err("the program fails");
            for part in ["first", "second", "third"] {
                assert!(!error.contains(part), "{vrl}: {error}");
            }
            assert!(error.contains(REDACTED_SECRET), "{vrl}: {error}");
        }
        // What Rust, `encode_json` and VRL each print, not what `quoted_forms` returns.
        let json = serde_json::to_string(secret).expect("a string serialises");
        for quoted in [
            format!("{secret:?}"),
            format!("{json:?}"),
            json,
            Value::from(secret).to_string(),
        ] {
            let error = redact_secrets(format!("bad {quoted}"), secrets.values());
            assert!(error.contains(REDACTED_SECRET), "{quoted}: {error}");
            assert!(!error.contains("first"), "{quoted}: {error}");
        }
    }

    #[test]
    fn redaction_leaves_an_error_without_secrets_unchanged() {
        let secrets = SecretMap::from([("empty".to_string(), String::new())]);
        let error = "VRL error: nothing secret here".to_string();
        assert_eq!(redact_secrets(error.clone(), secrets.values()), error);
    }

    #[test]
    fn the_mask_covers_each_secret_an_error_holds() {
        for (values, error, expected) in [
            (&["abc", "abcdef"][..], "bad abcdef", "bad *"),
            (&["abcdef", "defghi"], "bad abcdefghi here", "bad * here"),
            (&["abcdef"], "abcdef then abcdef", "* then *"),
            (&["first-part\n  second-part\n"], "bad second-part", "bad *"),
            (&["{\nkey-material\n}"], "bad {}", "bad {}"),
        ] {
            let values: Vec<String> = values.iter().map(ToString::to_string).collect();
            assert_eq!(
                redact_secrets(error.to_string(), values.iter()),
                expected.replace('*', REDACTED_SECRET),
                "for {values:?}"
            );
        }
    }

    /// Every function the default build compiles, reviewed and checked in.
    ///
    /// vrl tracks its main branch, so a new stdlib function arrives with any
    /// lock update. This fails until someone has checked what it reaches.
    #[cfg(not(feature = "full-stdlib"))]
    #[test]
    fn the_function_set_matches_the_reviewed_list() {
        let reviewed: std::collections::BTreeSet<&str> =
            include_str!("../tests/default_functions.txt")
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .collect();
        let built: std::collections::BTreeSet<&str> = function_identifiers().into_iter().collect();
        let added: Vec<_> = built.difference(&reviewed).collect();
        let removed: Vec<_> = reviewed.difference(&built).collect();
        assert!(
            added.is_empty() && removed.is_empty(),
            "the default build's VRL functions changed. Added {added:?}, removed {removed:?}. \
             Check what each added function can reach, then update tests/default_functions.txt"
        );
    }

    #[test]
    fn a_panic_on_the_vrl_stack_reaches_the_caller() {
        assert_eq!(on_vrl_stack(|| 7), 7);
        let caught =
            std::panic::catch_unwind(|| on_vrl_stack(|| -> u8 { panic!("from the vrl stack") }));
        assert!(caught.is_err());
    }

    /// `test_panic(value)`, which panics with `value` in its message.
    #[derive(Clone, Copy, Debug)]
    struct TestPanic;

    impl Function for TestPanic {
        fn identifier(&self) -> &'static str {
            "test_panic"
        }

        fn description(&self) -> &'static str {
            "panic with a value in the message"
        }

        fn category(&self) -> &'static str {
            "Debug"
        }

        fn return_kind(&self) -> u16 {
            kind::NULL
        }

        fn parameters(&self) -> &'static [Parameter] {
            const PARAMETERS: &[Parameter] =
                &[Parameter::required("value", kind::ANY, "What to quote.")];
            PARAMETERS
        }

        fn examples(&self) -> &'static [Example] {
            &[]
        }

        fn compile(
            &self,
            _state: &TypeState,
            _ctx: &mut FunctionCompileContext,
            arguments: ArgumentList,
        ) -> Compiled {
            let value = arguments.required("value");
            Ok(TestPanicFn { value }.into())
        }
    }

    #[derive(Debug, Clone)]
    struct TestPanicFn {
        value: Box<dyn Expression>,
    }

    impl FunctionExpression for TestPanicFn {
        fn resolve(&self, ctx: &mut Context) -> Resolved {
            let value = self.value.resolve(ctx)?;
            panic!("cannot take {value}");
        }

        fn type_def(&self, _: &TypeState) -> TypeDef {
            TypeDef::null().infallible().impure()
        }
    }

    #[test]
    fn a_function_that_panics_fails_its_own_event() {
        let mut functions = vrl_functions();
        functions.push(Box::new(TestPanic));
        let program = compile(
            r#"if .message == "two" { test_panic(get_secret("token")) }"#,
            &functions,
        )
        .expect("compiles")
        .program;
        let secrets = SecretMap::from([("token".to_string(), "s3cr3t-value".to_string())]);

        let results: Vec<_> = ["one", "two", "three"]
            .iter()
            .map(|event| execute_vrl_on_event(&program, event, &secrets).result)
            .collect();

        assert!(results[0].is_ok() && results[2].is_ok(), "{results:?}");
        let error = results[1].as_ref().expect_err("the second event fails");
        assert!(
            error.starts_with("VRL panicked: cannot take")
                && error.contains(REDACTED_SECRET)
                && !error.contains("s3cr3t-value"),
            "{error}"
        );
    }

    fn run_seed(vrl: &str, event: &str) -> Result<Vec<Value>, String> {
        let program = compile_vrl_program(vrl).expect("compiles");
        execute_vrl_on_event(&program, event, &SecretMap::new()).result
    }

    #[test]
    fn an_array_root_is_one_event_per_element() {
        for (vrl, expected) in [
            (r#". = {"a": 1}"#, json!([{"a": 1}])),
            (r#". = [{"a": 1}, {"a": 2}]"#, json!([{"a": 1}, {"a": 2}])),
            (
                r#". = [1, "two", null, [3]]"#,
                json!([{"message": 1}, {"message": "two"}, {"message": null}, {"message": [3]}]),
            ),
            (". = []", json!([])),
        ] {
            let events = run_seed(vrl, r#"{"message":"seed"}"#).expect("an array makes events");
            let got = serde_json::to_value(events).expect("events serialise");
            assert_eq!(got, expected, "for {vrl:?}");
        }
    }

    #[test]
    fn a_bad_array_element_fails_the_input_and_names_the_element() {
        let nested = format!(r#"{{"{}a": 1}}"#, "a.".repeat(MAX_EVENT_NESTING_DEPTH - 1));
        for (vrl, event, expected) in [
            (
                r#". = [{}, {"x": parse_float!("1e999")}]"#,
                "{}",
                "field `[1].x` is an infinite float",
            ),
            (
                r#". = [1, parse_float!("1e999")]"#,
                "{}",
                "field `[1].message` is an infinite float",
            ),
            (
                r#". = [{"w": unflatten(.)}]"#,
                nested.as_str(),
                "field `[0].",
            ),
        ] {
            let error = run_seed(vrl, event).expect_err("one bad element fails the input");
            assert!(error.contains(expected), "for {vrl:?}: {error}");
        }
    }

    #[test]
    fn a_program_that_replaces_the_event_with_a_scalar_fails_the_event() {
        for (vrl, kind) in [(r#". = "value""#, "string"), (". = 3", "integer")] {
            let error = run_seed(vrl, r#"{"message":"seed"}"#)
                .expect_err("a scalar event has no dict form");
            assert!(
                error.contains(&format!("replaced the event with a value of type {kind}")),
                "for {vrl:?}: {error}"
            );
        }
    }

    #[test]
    fn an_input_integer_outside_the_vrl_range_fails_the_event() {
        for (event, path) in [
            (r#"{"id": 18446744073709551615}"#, ".id"),
            (r#"{"a": [1, {"b": 9223372036854775808}]}"#, ".a[1].b"),
        ] {
            let error = run_seed(".seen = true", event).expect_err("must not round to a float");
            assert!(
                error.contains(&format!("field `{path}`")) && error.contains("outside"),
                "for {event}: {error}"
            );
        }
        for edge in [i64::MAX, i64::MIN] {
            let event = format!(r#"{{"id": {edge}}}"#);
            let fields = flat_event(only(run_seed(".seen = true", &event).expect("in range")));
            assert_eq!(fields["id"], json!(edge), "for {edge}");
        }
    }

    #[test]
    fn an_event_value_reads_as_vector_writes_it() {
        let events = run_seed(
            r#"
            .at = t'2025-01-01T00:00:00Z'
            .later = t'2025-01-01T00:00:00.5Z'
            .nested = [t'2025-01-01T10:00:00+10:00']
            .raw = decode_base64!("Yf9i")
            .pattern = r'a+'
            "#,
            "{}",
        )
        .expect("runs");
        assert_eq!(
            JsonValue::Object(flat_event(only(events))),
            json!({
                "at": "2025-01-01T00:00:00Z",
                "later": "2025-01-01T00:00:00.500Z",
                "nested": r#"["2025-01-01T00:00:00Z"]"#,
                "raw": "a\u{fffd}b",
                "pattern": "a+",
            })
        );
    }

    #[test]
    fn an_infinite_float_fails_the_event_wherever_it_sits() {
        for (vrl, expected) in [
            (r#".top = parse_float!("1e999")"#, Err(".top")),
            (
                r#".n = {"list": [1.5, parse_float!("-1e999")]}"#,
                Err(".n.list[1]"),
            ),
            (r#".fine = 2.5"#, Ok(())),
        ] {
            let program = compile_vrl_program(vrl).expect("compiles");
            let outcome =
                execute_vrl_on_event(&program, r#"{"message":"seed"}"#, &SecretMap::new());
            match (outcome.result, expected) {
                (Ok(_), Ok(())) => {}
                (Err(error), Err(path)) => assert!(
                    error.contains(&format!("`{path}` is an infinite float")),
                    "for {vrl:?}: {error}"
                ),
                (got, want) => panic!("for {vrl:?}: got {got:?}, wanted {want:?}"),
            }
        }
    }
}
