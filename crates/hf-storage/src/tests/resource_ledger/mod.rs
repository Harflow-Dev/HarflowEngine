#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod actor;
mod fixture;
mod persistence;
mod phase_cuts;
mod validation;

use fixture::{Fixture, binding, deadline, id, names};
