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
//! semantics. Each thread owns its capture state directly, so simultaneous captures are
//! independent.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, Once};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber, subscriber};

/// One span observed by [`with_capture`], in creation order.
#[derive(Clone, Debug)]
pub(crate) struct CapturedSpan {
    pub(crate) name: String,
    pub(crate) level: Level,
    /// Field keys and their latest rendered values, in first-recorded order. A later
    /// `Span::record` of a key replaces its value in place; history is not kept.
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
#[must_use]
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
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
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
    static SINK: RefCell<Option<CaptureState>> = const { RefCell::new(None) };
}

/// Runs `f` against this thread's capture state, or does nothing when the thread is not capturing.
fn with_sink<R>(f: impl FnOnce(&mut CaptureState) -> R) -> Option<R> {
    SINK.with(|sink| {
        let mut sink = sink.borrow_mut();
        Some(f(sink.as_mut()?))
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
                let fields = &mut state.spans[index].fields;
                for (key, value) in renderer.fields {
                    match fields.iter_mut().find(|(name, _)| *name == key) {
                        Some((_, current)) => *current = value,
                        None => fields.push((key, value)),
                    }
                }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureError {
    Nested,
}

/// Runs `f` with a fresh thread-local capture sink routed by the process-wide subscriber, then
/// returns the closure result together with everything captured.
pub(crate) fn with_capture<R>(f: impl FnOnce() -> R) -> (R, CaptureLog) {
    try_with_capture(f).unwrap_or_else(|error| match error {
        CaptureError::Nested => panic!("captures must not nest on one thread"),
    })
}

fn try_with_capture<R>(f: impl FnOnce() -> R) -> Result<(R, CaptureLog), CaptureError> {
    install_router();

    // Nested captures would silently steal each other's events; the harness has no such use.
    // Check before touching the sink, so rejected nesting leaves the outer capture recording.
    let nested = SINK.with(|sink| sink.borrow().is_some());
    if nested {
        return Err(CaptureError::Nested);
    }

    // Create the guard before installing the sink, so the sink is cleared even if `f` (or the
    // installation itself) unwinds and one failing assertion cannot leave this thread recording
    // into a dead capture for the rest of the test binary.
    let restore = SinkGuard;
    SINK.with(|sink| *sink.borrow_mut() = Some(CaptureState::default()));
    let value = f();

    let state = SINK
        .with(|sink| sink.borrow_mut().take())
        .expect("capture state must remain installed until the closure returns");
    drop(restore);
    let CaptureState { spans, events, .. } = state;
    Ok((value, CaptureLog { spans, events }))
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
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let _ = subscriber::set_global_default(RouterSubscriber);
    });
}

/// Serializes host tests that mutate the shared embedded Python interpreter state
/// (for example swapping a fake `bpy` module into `sys.modules`).
///
/// Every non-ignored test that installs or removes interpreter-global fakes must hold this
/// guard for its whole Python interaction, so concurrent test threads cannot observe each
/// other's fakes. In-process tests that clear or invalidate process-wide document caches, or
/// assert on them, hold it too: document transitions clear every evaluated-mesh reservation,
/// and every fenced Python dispatch (`mesh_geometry::fenced`) invalidates them all.
pub(crate) fn python_test_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .expect("Python test lock poisoned after a prior panic")
}

#[cfg(test)]
mod tests {
    use super::CaptureError;
    use std::sync::mpsc::Sender;
    use std::sync::{Barrier, mpsc};
    use std::thread;
    use tracing::Level;
    use tracing::field::Empty;

    #[test]
    fn capture_records_span_fields_events_and_nesting() {
        let ((), log) = super::with_capture(|| {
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
    fn span_record_updates_keep_the_latest_value_per_key() {
        let ((), log) = super::with_capture(|| {
            let span = tracing::debug_span!("test.updated", state = "opened", outcome = Empty);
            span.record("state", "running");
            span.record("outcome", "pending");
            span.record("state", "closed");
            span.record("outcome", "ok");
        });

        let span = &log.spans[0];
        assert_eq!(span.field_keys(), ["state", "outcome"]);
        assert_eq!(span.field("state"), Some("closed"));
        assert_eq!(span.field("outcome"), Some("ok"));
    }

    #[test]
    fn capture_is_scoped_to_the_closure() {
        let ((), log) = super::with_capture(|| {
            tracing::info!("inside");
        });
        tracing::info!("outside");
        assert_eq!(log.event_messages(), ["inside"]);
    }

    #[test]
    fn rejected_nested_capture_keeps_the_outer_sink() {
        let ((), log) = super::with_capture(|| {
            tracing::info!("before nested");
            let nested = super::try_with_capture(|| tracing::info!("nested must not record"));
            assert!(
                matches!(nested, Err(CaptureError::Nested)),
                "nested capture should be rejected"
            );
            tracing::info!("after nested");
        });
        assert_eq!(log.event_messages(), ["before nested", "after nested"]);

        // The outer capture still cleared the sink on exit.
        let ((), log) = super::with_capture(|| tracing::info!("next capture"));
        assert_eq!(log.event_messages(), ["next capture"]);
    }

    #[test]
    #[should_panic(expected = "captures must not nest on one thread")]
    fn nested_capture_wrapper_preserves_panic_contract() {
        let _ = super::with_capture(|| {
            super::with_capture(|| tracing::info!("nested must not record"))
        });
    }

    #[test]
    fn concurrent_captures_are_thread_local() {
        use std::sync::Arc;

        let barrier = Arc::new(Barrier::new(2));
        let left_barrier = Arc::clone(&barrier);
        let left = thread::spawn(move || {
            let ((), log) = super::with_capture(|| {
                left_barrier.wait();
                tracing::info!("left capture");
            });
            log
        });
        let right = thread::spawn(move || {
            let ((), log) = super::with_capture(|| {
                barrier.wait();
                tracing::info!("right capture");
            });
            log
        });

        assert_eq!(
            left.join()
                .expect("left capture thread must finish")
                .event_messages(),
            ["left capture"]
        );
        assert_eq!(
            right
                .join()
                .expect("right capture thread must finish")
                .event_messages(),
            ["right capture"]
        );
    }

    struct PostUnwindProbe {
        sender: Sender<Result<((), super::CaptureLog), CaptureError>>,
    }

    impl Drop for PostUnwindProbe {
        fn drop(&mut self) {
            let capture = super::try_with_capture(|| tracing::info!("capture after unwind"));
            let _ = self.sender.send(capture);
        }
    }

    #[test]
    fn unwind_clears_sink_before_worker_local_drop() {
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _probe = PostUnwindProbe { sender };
            #[allow(
                unreachable_code,
                reason = "the panicking closure makes the result uninhabited; rustc 1.92 reports it \
                          and 1.99+ does not, so no `#[expect]` holds on every gated toolchain"
            )]
            let _ = super::with_capture(|| panic!("injected capture panic payload"));
        });

        let panic = worker
            .join()
            .expect_err("capture worker must report its panic");
        assert_eq!(
            panic.downcast_ref::<&str>().copied(),
            Some("injected capture panic payload")
        );

        let ((), capture) = receiver
            .recv()
            .expect("worker drop probe must report its follow-up capture")
            .expect("sink must be reset before the worker-local drop probe");
        assert_eq!(capture.event_messages(), ["capture after unwind"]);
    }
}
