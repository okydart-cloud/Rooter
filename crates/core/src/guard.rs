//! The kernel is a port of a large program, and odd geometry may find a fault in it. That must cost the
//! command that found it and not the work of an afternoon.

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Runs something that may panic. Whatever it changed has to be thrown away on an error, which is why
/// commands only ever run on copies.
pub fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|p| {
        let why = p.downcast_ref::<String>().map(String::as_str).or_else(|| p.downcast_ref::<&str>().copied());
        Err(format!("this can't be done to this mesh: a fault inside the mesh kernel ({})", why.unwrap_or("no reason given")))
    })
}
