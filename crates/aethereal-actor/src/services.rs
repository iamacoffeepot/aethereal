//! The host's services a running job reaches by type: each defined by the capability whose jobs need it, and carried
//! here without being named (ADR-0034).

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::any::{Any, TypeId};
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

/// The services a host serves its jobs, at most one of each type: each an `Arc` of the capability's own trait object,
/// such as `dyn Storage` (ADR-0034). Built once, as the host makes its runners, and never changed after. Copying it
/// copies only the `Arc`s it holds.
#[derive(Default, Clone)]
pub struct Services {
    by_type: BTreeMap<TypeId, Arc<dyn Any + Send + Sync>>,
}

impl Services {
    /// None served.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// These and `service`, which replaces one of its type served before.
    #[must_use]
    pub fn with<S: ?Sized + Send + Sync + 'static>(mut self, service: Arc<S>) -> Self {
        self.by_type.insert(TypeId::of::<S>(), Arc::new(service));

        self
    }

    /// The service of type `S`, when one is served.
    #[must_use]
    pub fn get<S: ?Sized + 'static>(&self) -> Option<&S> {
        let served = self.by_type.get(&TypeId::of::<S>())?;

        served.downcast_ref::<Arc<S>>().map(|service| &**service)
    }
}

/// One service on its way into a host's set, as a capability's bootstrap serves it (ADR-0029: `cx.serve`). A host
/// serves every service the same way, whatever its type, so it names none (ADR-0034).
pub struct Service<S: ?Sized> {
    service: Arc<S>,
}

impl<S: ?Sized + Send + Sync + 'static> Service<S> {
    /// `service`, to serve as the service of type `S`.
    #[must_use]
    pub const fn of(service: Arc<S>) -> Self {
        Self { service }
    }

    /// `services` with this one added.
    #[must_use]
    pub fn added_to(self, services: Services) -> Services {
        services.with(self.service)
    }
}

/// The future a host service method returns when it does not need `Send` (such as browser promises or single-threaded
/// I/O runners): already ready inline with no heap allocation when the service answered synchronously (such as an
/// in-memory fake or an immediate refusal), or a boxed future when asynchronous I/O completes later (ADR-0034).
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct ServiceFuture<'a, T>(ServiceFutureState<'a, T>);

/// Backing state of [`ServiceFuture`].
enum ServiceFutureState<'a, T> {
    Ready(Option<T>),
    Pending(Pin<Box<dyn Future<Output = T> + 'a>>),
}

impl<'a, T> ServiceFuture<'a, T> {
    /// Returns a completed service operation without allocating on the heap.
    pub const fn ready(value: T) -> Self {
        Self(ServiceFutureState::Ready(Some(value)))
    }

    /// Wraps an asynchronous future whose work completes later.
    pub fn pending<F>(future: F) -> Self
    where
        F: Future<Output = T> + 'a,
    {
        Self(ServiceFutureState::Pending(Box::pin(future)))
    }

    /// Returns whether this future holds an unpolled ready value inline without heap allocation.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self.0, ServiceFutureState::Ready(Some(_)))
    }
}

impl<T: Unpin> Future for ServiceFuture<'_, T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.get_mut().0 {
            ServiceFutureState::Ready(value) => {
                Poll::Ready(value.take().expect("service future polled after completion"))
            }
            ServiceFutureState::Pending(future) => future.as_mut().poll(cx),
        }
    }
}

/// The future a host service method returns when it must cross threads (`Send`): already ready inline with no heap
/// allocation when the service answered synchronously (such as an in-memory service or an immediate refusal), or a
/// boxed `Send` future when disk or worker I/O completes off the polling thread (ADR-0034).
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct SendServiceFuture<'a, T>(SendServiceFutureState<'a, T>);

/// Backing state of [`SendServiceFuture`].
enum SendServiceFutureState<'a, T> {
    Ready(Option<T>),
    Pending(Pin<Box<dyn Future<Output = T> + Send + 'a>>),
}

impl<'a, T> SendServiceFuture<'a, T> {
    /// Returns a completed service operation without allocating on the heap.
    pub const fn ready(value: T) -> Self {
        Self(SendServiceFutureState::Ready(Some(value)))
    }

    /// Wraps an asynchronous `Send` future whose work completes off the caller's thread.
    pub fn pending<F>(future: F) -> Self
    where
        F: Future<Output = T> + Send + 'a,
    {
        Self(SendServiceFutureState::Pending(Box::pin(future)))
    }

    /// Returns whether this future holds an unpolled ready value inline without heap allocation.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self.0, SendServiceFutureState::Ready(Some(_)))
    }
}

impl<T: Unpin> Future for SendServiceFuture<'_, T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.get_mut().0 {
            SendServiceFutureState::Ready(value) => {
                Poll::Ready(value.take().expect("service future polled after completion"))
            }
            SendServiceFutureState::Pending(future) => future.as_mut().poll(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::rc::Rc;
    use core::task::Waker;

    struct YieldOnce<T> {
        yielded: bool,
        value: Option<T>,
    }

    impl<T> YieldOnce<T> {
        const fn new(value: T) -> Self {
            Self { yielded: false, value: Some(value) }
        }
    }

    impl<T: Unpin> Future for YieldOnce<T> {
        type Output = T;

        fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            if self.yielded {
                Poll::Ready(self.value.take().expect("yield future polled after completion"))
            } else {
                self.yielded = true;
                Poll::Pending
            }
        }
    }

    fn poll_once<F: Future + Unpin>(future: &mut F) -> Poll<F::Output> {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);

        Pin::new(future).poll(&mut cx)
    }

    const fn assert_send<T: Send>(_: &T) {}

    #[test]
    fn service_future_ready_completes_inline_for_local_values() {
        // Catches ServiceFuture::ready boxing or failing to support !Send local values.
        let mut future = ServiceFuture::ready(Rc::new(42_u32));
        assert!(future.is_ready());
        assert_eq!(poll_once(&mut future), Poll::Ready(Rc::new(42_u32)));
        assert!(!future.is_ready());
    }

    #[test]
    fn service_future_pending_drives_local_async_polls_to_completion() {
        // Catches ServiceFuture::pending dropping polls or requiring Send on local futures.
        let mut future = ServiceFuture::pending(YieldOnce::new(Rc::new(7_u32)));
        assert!(!future.is_ready());
        assert_eq!(poll_once(&mut future), Poll::Pending);
        assert_eq!(poll_once(&mut future), Poll::Ready(Rc::new(7_u32)));
    }

    #[test]
    fn send_service_future_ready_and_pending_preserve_send_and_completion() {
        // Catches SendServiceFuture losing Send or mishandling inline vs multi-poll completion.
        let mut ready = SendServiceFuture::ready(99_u32);
        assert_send(&ready);
        assert!(ready.is_ready());
        assert_eq!(poll_once(&mut ready), Poll::Ready(99_u32));
        assert!(!ready.is_ready());

        let mut pending = SendServiceFuture::pending(YieldOnce::new(11_u32));
        assert_send(&pending);
        assert!(!pending.is_ready());
        assert_eq!(poll_once(&mut pending), Poll::Pending);
        assert_eq!(poll_once(&mut pending), Poll::Ready(11_u32));
    }
}
