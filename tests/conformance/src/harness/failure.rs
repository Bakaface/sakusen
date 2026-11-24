//! Failure bookkeeping: the printed markers the reporter classifies, the typed
//! panics that carry them, and subtest isolation.

use std::any::Any;
use std::cell::RefCell;
use std::fmt::Debug;
use std::panic::{self, AssertUnwindSafe, PanicHookInfo, panic_any};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

pub const SETUP_MARKER: &str = "CONFORMANCE-SETUP-FAILURE";
pub const ASSERTION_MARKER: &str = "CONFORMANCE-ASSERTION-FAILURE";
pub const PANIC_MARKER: &str = "CONFORMANCE-PANIC";
pub const SKIP_MARKER: &str = "CONFORMANCE-SKIP";

const MAX_SUBTEST_THREADS: usize = 4;

struct SetupFailure;
pub(crate) struct AssertionFailure;
struct SubtestFailure;

static MARKED_PANIC_SEEN: AtomicBool = AtomicBool::new(false);
static HOOK: Once = Once::new();

thread_local! {
    static LABEL: RefCell<String> = const { RefCell::new(String::new()) };
}

fn label() -> String {
    LABEL.with(|l| {
        let l = l.borrow();
        if l.is_empty() {
            String::new()
        } else {
            format!("[{l}] ")
        }
    })
}

fn set_label(value: &str) -> String {
    LABEL.with(|l| std::mem::replace(&mut *l.borrow_mut(), value.to_string()))
}

/// Prints the setup marker and stops the test.
pub fn setup_fail(msg: &str) -> ! {
    eprintln!("{SETUP_MARKER}: {}{msg}", label());
    MARKED_PANIC_SEEN.store(true, Ordering::SeqCst);
    panic_any(SetupFailure)
}

pub(crate) fn assertion_fail(msg: &str) -> ! {
    eprintln!("{ASSERTION_MARKER}: {}{msg}", label());
    MARKED_PANIC_SEEN.store(true, Ordering::SeqCst);
    panic_any(AssertionFailure)
}

fn is_marked(payload: &(dyn Any + Send)) -> bool {
    payload.is::<SetupFailure>()
        || payload.is::<AssertionFailure>()
        || payload.is::<SubtestFailure>()
}

fn payload_text(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "(non-text panic payload)".to_string()
    }
}

/// True for the panic std raises when it re-reports a scoped thread's marked
/// failure, which must not count as a new unmarked panic.
fn is_propagated_marked_failure(text: &str) -> bool {
    MARKED_PANIC_SEEN.load(Ordering::SeqCst)
        && (text.contains("a scoped thread panicked") || text.contains("Any {"))
}

fn hook(info: &PanicHookInfo<'_>) {
    let payload = info.payload();
    if is_marked(payload) {
        return;
    }
    let text = payload_text(payload);
    if is_propagated_marked_failure(&text) {
        return;
    }
    let location = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_default();
    eprintln!("{PANIC_MARKER}: {}{text} at {location}", label());
}

pub(crate) fn install_panic_hook() {
    HOOK.call_once(|| panic::set_hook(Box::new(hook)));
}

impl super::H {
    /// Records a soft failure; the test keeps running.
    pub fn errorf(&self, msg: String) {
        eprintln!("{ASSERTION_MARKER}: {}{msg}", label());
        self.soft_failures.lock().unwrap().push(msg);
    }

    /// Stops the test with an assertion failure.
    pub fn fatal(&self, msg: String) -> ! {
        assertion_fail(&msg)
    }

    /// Records a failure during teardown. It never counts as an expected
    /// failure.
    pub(crate) fn cleanup_error(&self, msg: String) {
        eprintln!("{SETUP_MARKER}: {}{msg}", label());
        self.cleanup_failures.lock().unwrap().push(msg);
    }

    /// Runs `f` as a named part of this test. A failure inside it, including
    /// `fatalf!`, ends only this part and fails the test at teardown.
    pub fn sub(&self, name: &str, f: impl FnOnce()) {
        let previous = set_label(name);
        let result = panic::catch_unwind(AssertUnwindSafe(f));
        set_label(&previous);
        if result.is_err() {
            self.soft_failures
                .lock()
                .unwrap()
                .push(format!("subtest {name} failed"));
        }
    }

    /// Panics at teardown when the test recorded failures.
    pub(crate) fn raise_recorded_failures(&self) {
        if std::thread::panicking() {
            return;
        }
        if !self.soft_failures.lock().unwrap().is_empty()
            || !self.cleanup_failures.lock().unwrap().is_empty()
        {
            panic_any(AssertionFailure);
        }
    }
}

/// Runs `body` for each case, a few at a time. Each case normally creates its
/// own `H`; a failing case does not stop the others, and the test fails after
/// all of them finish.
pub fn subtests<T, F>(cases: &[T], body: F)
where
    T: Debug + Sync,
    F: Fn(&T) + Sync,
{
    install_panic_hook();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..MAX_SUBTEST_THREADS.min(cases.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(case) = cases.get(index) else { return };
                    set_label(&format!("{case:?}"));
                    if panic::catch_unwind(AssertUnwindSafe(|| body(case))).is_err() {
                        failed.store(true, Ordering::SeqCst);
                    }
                }
            });
        }
    });
    if failed.load(Ordering::SeqCst) {
        MARKED_PANIC_SEEN.store(true, Ordering::SeqCst);
        panic_any(SubtestFailure);
    }
}

/// Records a soft failure against `h`; the test keeps running.
#[macro_export]
macro_rules! errorf {
    ($h:expr, $($arg:tt)*) => {
        $h.errorf(format!($($arg)*))
    };
}

/// Stops the test with an assertion failure.
#[macro_export]
macro_rules! fatalf {
    ($h:expr, $($arg:tt)*) => {
        $h.fatal(format!($($arg)*))
    };
}

/// Skips the rest of the test unless the platform matches. Use only for a real
/// platform gate.
#[macro_export]
macro_rules! skip_unless_platform {
    ($os:literal, $reason:literal) => {
        if std::env::consts::OS != $os {
            eprintln!("{}: {}", $crate::harness::SKIP_MARKER, $reason);
            return;
        }
    };
}
