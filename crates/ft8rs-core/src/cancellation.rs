//! Cooperative, per-call cancellation. Install only around a decode operation;
//! an incomplete receiver must be discarded rather than reused for history.
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{Scope, ScopedJoinHandle},
};

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

thread_local! {
    static CURRENT: RefCell<Option<Cancellation>> = const { RefCell::new(None) };
}

struct Restore(Option<Cancellation>);
impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        let _restore = Restore(CURRENT.replace(Some(self.clone())));
        work()
    }
}

pub(crate) fn cancelled() -> bool {
    CURRENT.with_borrow(|token| token.as_ref().is_some_and(Cancellation::is_cancelled))
}

pub(crate) fn inherit<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let token = CURRENT.with_borrow(Clone::clone);
    move || match token {
        Some(token) => token.run(work),
        None => work(),
    }
}

pub(crate) fn spawn<'scope, 'env, T: Send + 'scope>(
    scope: &'scope Scope<'scope, 'env>,
    work: impl FnOnce() -> T + Send + 'scope,
) -> ScopedJoinHandle<'scope, T> {
    scope.spawn(inherit(work))
}
