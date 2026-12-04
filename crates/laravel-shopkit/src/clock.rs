//! Laravel's clock, so `app.travel(..)` in tests moves token expiry too.

use shopkit_core::clock::Clock;

/// The current time from Laravel's clock, in Unix seconds.
pub fn unix_now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// A [`Clock`] backed by `laravel::now()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaravelClock;

impl Clock for LaravelClock {
    fn now(&self) -> i64 {
        unix_now()
    }
}
