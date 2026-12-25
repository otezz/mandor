//! Work beside the caller, startable from any thread: the terminals' readers and the timers aren't
//! on the runtime's own.

use std::future::Future;
use std::sync::LazyLock;

use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

static RUNTIME: LazyLock<Runtime> =
    LazyLock::new(|| Runtime::new().expect("threads for the runtime"));

pub fn spawn<F>(work: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    RUNTIME.spawn(work)
}

pub fn spawn_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> JoinHandle<T> {
    RUNTIME.spawn_blocking(work)
}

pub fn block_on<F: Future>(work: F) -> F::Output {
    RUNTIME.block_on(work)
}
