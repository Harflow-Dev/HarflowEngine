#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Crate-internal lifecycle qualification of injected cases (E2-C S2).
mod ack_loss;
mod agents;
mod burst_cases;
mod busy_io_run;
mod caller_policy;
mod caller_source;
mod cancel_owner_cases;
mod cancel_owner_failure_cases;
mod cancel_subprocess;
mod cleanup;
mod control_busy;
mod ctx;
mod driver;
mod empty_root_run;
mod failure_map;
mod flush;
mod harness;
mod held;
mod io_lock_opens;
mod observer;
mod open_race;
mod open_stage;
mod open_wait;
mod owner_case;
mod owner_cases;
mod owner_process_cases;
mod probe;
mod refused_roots;
mod retained_cause_cases;
mod root_checks;
mod stall_policy;
pub(super) mod thread_writer;
mod writer_cases;
mod writer_config;
mod writer_owner_loss;

pub(in crate::task_runtime) use crate::test_lock::serial_case;
