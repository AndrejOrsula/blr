//! Crate-internal, dependency-free tracing capture harness for unit tests.
//!
//! Implements [`tracing::Subscriber`] directly (the workspace `tracing` has
//! `default-features = false, features = ["std"]`; `tracing-subscriber` is deliberately not a
//! dev-dependency). Production code never installs any subscriber; this harness exists only under
//! `#[cfg(test)]`.
//!
//! # Why one global subscriber instead of `with_default`
//!
//! `tracing::subscriber::with_default` is thread-scoped, but the per-callsite interest cache it
//! feeds is process-global and is rebuilt whenever a scoped dispatcher is registered or dropped.
//! Under a full parallel test run that churn can leave a callsite cached as disabled while a
//! capture on another thread still needs it, and the capture silently loses events. That was
//! observed twice — a lost pair of rollback warnings, then a lost session-release event — and
//! serializing captures against each other did not fix it, because the churn also races against
//! ordinary un-captured emissions on other threads.
//!
//! So the harness installs exactly one process-wide subscriber, once, and never registers or drops
//! another. Interest is computed a single time and is always `always`, so there is nothing left to
//! invalidate. Routing stays thread-scoped through a thread-local sink: only the thread inside
//! [`with_capture`] records, everyone else's events are dropped, which preserves the previous
//! semantics. Captures on different threads are therefore independent and need no lock.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

use tracing::{
    Event, Level, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
    subscriber::Interest,
};

/// One span observed by [`with_capture`], in creation order.
#[derive(Clone, Debug)]
pub(crate) struct CapturedSpan {
    pub(crate) name: String,
    pub(crate) level: Level,
    /// Field keys and rendered values, in declaration order.
    pub(crate) fields: Vec<(String, String)>,
}

/// One event observed by [`with_capture`], in emission order.
#[derive(Clone, Debug)]
pub(crate) struct CapturedEvent {
    pub(crate) level: Level,
    /// The event's `message` field.
    pub(crate) message: String,
    /// Non-message field keys and rendered values, in declaration order.
    pub(crate) fields: Vec<(String, String)>,
    /// Name of the innermost entered span at emission time, if any.
    pub(crate) span: Option<String>,
}

/// Everything captured while the closure passed to [`with_capture`] ran.
#[derive(Clone, Debug, Default)]
pub(crate) struct CaptureLog {
    pub(crate) spans: Vec<CapturedSpan>,
    pub(crate) events: Vec<CapturedEvent>,
}

impl CapturedSpan {
    pub(crate) fn field_keys(&self) -> Vec<&str> {
        self.fields.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub(crate) fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

impl CapturedEvent {
    pub(crate) fn field_keys(&self) -> Vec<&str> {
        self.fields.iter().map(|(key, _)| key.as_str()).collect()
    }

    pub(crate) fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

impl CaptureLog {
    pub(crate) fn event_messages(&self) -> Vec<&str> {
        self.events
            .iter()
            .map(|event| event.message.as_str())
            .collect()
    }

    pub(crate) fn events_named(&self, message: &str) -> Vec<&CapturedEvent> {
        self.events
            .iter()
            .filter(|event| event.message == message)
            .collect()
    }

    pub(crate) fn warn_events(&self) -> Vec<&CapturedEvent> {
        self.events
            .iter()
            .filter(|event| event.level == Level::WARN)
            .collect()
    }

    pub(crate) fn spans_named(&self, name: &str) -> Vec<&CapturedSpan> {
        self.spans.iter().filter(|span| span.name == name).collect()
    }
}

#[derive(Debug, Default)]
struct CaptureState {
    spans: Vec<CapturedSpan>,
    events: Vec<CapturedEvent>,
    /// Indices into `spans` for currently entered spans (innermost last).
    stack: Vec<usize>,
    /// Span index by tracing span id. Ids come from one process-wide counter, so they are not
    /// dense per capture and cannot index a `Vec`.
    by_id: HashMap<u64, usize>,
}

/// Renders every field into a `(key, value)` string pair.
///
/// `%`-recorded (Display) and `?`-recorded (Debug) values both arrive through `record_debug`;
/// plain strings arrive through `record_str` and are stored without quoting.
#[derive(Default)]
struct FieldRenderer {
    message: Option<String>,
    fields: Vec<(String, String)>,
}

impl FieldRenderer {
    fn store(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = Some(value);
        } else {
            self.fields.push((field.name().to_owned(), value));
        }
    }
}

impl Visit for FieldRenderer {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.store(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.store(field, value.to_owned());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.store(field, value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.store(field, value.to_string());
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.store(field, value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.store(field, value.to_string());
    }
}

/// Span ids are handed out process-wide so an id is never ambiguous across captures. Starts at 1
/// because `tracing` forbids a zero id.
static NEXT_SPAN_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The capture this thread is recording into, if any.
    static SINK: RefCell<Option<Arc<Mutex<CaptureState>>>> = const { RefCell::new(None) };
}

/// Runs `f` against this thread's capture state, or does nothing when the thread is not capturing.
fn with_sink<R>(f: impl FnOnce(&mut CaptureState) -> R) -> Option<R> {
    SINK.with(|sink| {
        let sink = sink.borrow();
        let state = sink.as_ref()?;
        let mut state = match state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        Some(f(&mut state))
    })
}

/// The one subscriber installed for the whole test process; it records into the calling thread's
/// [`SINK`] and drops everything else.
struct RouterSubscriber;

impl Subscriber for RouterSubscriber {
    fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
        // Constant interest: nothing this subscriber does depends on the callsite, so the global
        // cache is filled once and never needs rebuilding.
        Interest::always()
    }

    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, attributes: &Attributes<'_>) -> Id {
        let id = NEXT_SPAN_ID.fetch_add(1, Ordering::Relaxed);
        let mut renderer = FieldRenderer::default();
        attributes.record(&mut renderer);
        let metadata = attributes.metadata();
        with_sink(|state| {
            state.spans.push(CapturedSpan {
                name: metadata.name().to_owned(),
                level: *metadata.level(),
                fields: renderer.fields,
            });
            let index = state.spans.len() - 1;
            state.by_id.insert(id, index);
        });
        Id::from_u64(id)
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        let mut renderer = FieldRenderer::default();
        values.record(&mut renderer);
        with_sink(|state| {
            // A span opened before this capture started has no entry; ignore it rather than panic.
            if let Some(&index) = state.by_id.get(&span.into_u64()) {
                state.spans[index].fields.extend(renderer.fields);
            }
        });
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut renderer = FieldRenderer::default();
        event.record(&mut renderer);
        with_sink(|state| {
            let span = state
                .stack
                .last()
                .map(|&index| state.spans[index].name.clone());
            state.events.push(CapturedEvent {
                level: *event.metadata().level(),
                message: renderer.message.unwrap_or_default(),
                fields: renderer.fields,
                span,
            });
        });
    }

    fn enter(&self, span: &Id) {
        with_sink(|state| {
            if let Some(&index) = state.by_id.get(&span.into_u64()) {
                state.stack.push(index);
            }
        });
    }

    fn exit(&self, _span: &Id) {
        with_sink(|state| {
            state.stack.pop();
        });
    }
}

/// Runs `f` with a fresh capture subscriber installed as this thread's default subscriber and
/// returns the closure result together with everything captured.
pub(crate) fn with_capture<R>(f: impl FnOnce() -> R) -> (R, CaptureLog) {
    install_router();

    // Nested captures would silently steal each other's events; the harness has no such use.
    // Check before touching the sink, so a caught nesting panic leaves the outer capture
    // recording.
    let nested = SINK.with(|sink| sink.borrow().is_some());
    assert!(!nested, "captures must not nest on one thread");

    // Create the guard before installing the sink, so the sink is cleared even if `f` (or the
    // installation itself) unwinds and one failing assertion cannot leave this thread recording
    // into a dead capture for the rest of the test binary.
    let restore = SinkGuard;
    let state = Arc::new(Mutex::new(CaptureState::default()));
    SINK.with(|sink| *sink.borrow_mut() = Some(Arc::clone(&state)));
    let value = f();
    drop(restore);

    let state = match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    (
        value,
        CaptureLog {
            spans: state.spans.clone(),
            events: state.events.clone(),
        },
    )
}

/// Clears this thread's sink on drop, including during an unwind.
struct SinkGuard;

impl Drop for SinkGuard {
    fn drop(&mut self) {
        SINK.with(|sink| sink.replace(None));
    }
}

/// Installs the process-wide subscriber exactly once.
///
/// A failure means something else already claimed the global default; the capture then records
/// nothing, which surfaces as an empty log rather than as silent partial data.
fn install_router() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let _ = tracing::subscriber::set_global_default(RouterSubscriber);
    });
}

/// Serializes host tests that mutate the shared embedded Python interpreter state
/// (for example swapping a fake `bpy` module into `sys.modules`).
///
/// Every non-ignored test that installs or removes interpreter-global fakes must hold this
/// guard for its whole Python interaction, so concurrent test threads cannot observe each
/// other's fakes.
pub(crate) fn python_test_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    match LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[cfg(test)]
mod tests {
    use super::with_capture;
    use tracing::Level;

    #[test]
    fn capture_records_span_fields_events_and_nesting() {
        let ((), log) = with_capture(|| {
            let span = tracing::debug_span!("test.span", kind = "unit", count = 2usize);
            let _entered = span.enter();
            tracing::debug!(detail = %"rendered", "inner event");
        });

        assert_eq!(log.spans.len(), 1);
        let span = &log.spans[0];
        assert_eq!(span.name, "test.span");
        assert_eq!(span.level, Level::DEBUG);
        assert_eq!(span.field_keys(), ["kind", "count"]);
        assert_eq!(span.field("kind"), Some("unit"));
        assert_eq!(span.field("count"), Some("2"));

        assert_eq!(log.events.len(), 1);
        let event = &log.events[0];
        assert_eq!(event.message, "inner event");
        assert_eq!(event.field("detail"), Some("rendered"));
        assert_eq!(event.span.as_deref(), Some("test.span"));
    }

    #[test]
    fn capture_is_scoped_to_the_closure() {
        let ((), log) = with_capture(|| {
            tracing::info!("inside");
        });
        tracing::info!("outside");
        assert_eq!(log.event_messages(), ["inside"]);
    }

    #[test]
    fn caught_nested_capture_panic_keeps_the_outer_sink() {
        let ((), log) = with_capture(|| {
            tracing::info!("before nested");
            let nested = std::panic::catch_unwind(|| {
                with_capture(|| tracing::info!("nested must not record"))
            });
            let payload = nested.expect_err("a nested capture must panic");
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
            assert_eq!(message, Some("captures must not nest on one thread"));
            tracing::info!("after nested");
        });
        assert_eq!(log.event_messages(), ["before nested", "after nested"]);

        // The outer capture still cleared the sink on exit.
        let ((), log) = with_capture(|| tracing::info!("next capture"));
        assert_eq!(log.event_messages(), ["next capture"]);
    }
}
