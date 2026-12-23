//! Futures that a test drives by hand.
//!
//! Every call of the platform in memory waits once before it does anything,
//! so that a test can let two requests run into each other in any order.

use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};

/// Runs a future to its end.
pub fn finish<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Runs two futures: `first_goes(step)` says which of them goes on.
pub fn interleave<A, B>(
    one: impl Future<Output = A>,
    other: impl Future<Output = B>,
    first_goes: impl Fn(usize) -> bool,
) -> (A, B) {
    fn go<T>(future: Pin<&mut impl Future<Output = T>>, value: &mut Option<T>) {
        if value.is_none()
            && let Poll::Ready(ready) = future.poll(&mut Context::from_waker(Waker::noop()))
        {
            *value = Some(ready);
        }
    }
    let (mut one, mut other) = (pin!(one), pin!(other));
    let (mut a, mut b) = (None, None);
    for step in 0.. {
        if (first_goes(step) || b.is_some()) && a.is_none() {
            go(one.as_mut(), &mut a);
        } else {
            go(other.as_mut(), &mut b);
        }
        if a.is_some() && b.is_some() {
            break;
        }
    }
    (a.expect("done"), b.expect("done"))
}

/// A future that goes on one step at a time.
pub struct Steps<'f, T> {
    future: Pin<Box<dyn Future<Output = T> + 'f>>,
    value: Option<T>,
}

impl<'f, T> Steps<'f, T> {
    pub fn of(future: impl Future<Output = T> + 'f) -> Self {
        Self {
            future: Box::pin(future),
            value: None,
        }
    }

    /// Goes on by one call of the platform. `false` when it was at its end.
    pub fn go(&mut self) -> bool {
        if self.value.is_some() {
            return false;
        }
        let mut context = Context::from_waker(Waker::noop());
        if let Poll::Ready(value) = self.future.as_mut().poll(&mut context) {
            self.value = Some(value);
        }
        true
    }

    /// Goes on until something is the case.
    pub fn go_until(&mut self, is_there: impl Fn() -> bool) {
        while !is_there() {
            assert!(self.go(), "it came to its end before");
        }
    }

    /// Goes on to the end.
    pub fn finish(mut self) -> T {
        while self.go() {}
        self.value.expect("the end")
    }
}
