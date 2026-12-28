//! Composition of the workflow definition catalog for the public ctl paths: the definition
//! ports over the store's rows, the production codec, backend table and clock, and the
//! read and write transactions the paths run in. Authority for mutations and the writable
//! root open live with the task runtime, whose private checks they reuse. The read side
//! (list, get, validate) builds on macOS arm64 and Linux; the write side (save, delete)
//! needs the task runtime and builds on macOS arm64 only.
mod backends;
mod codec;
mod documents;
mod failure;
mod ops;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod ops_write;
mod store;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod store_write;

pub use backends::HostBackends;
pub use codec::HostCodec;
pub(crate) use documents::parse_reason;
pub use ops::{get, list, validate};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use ops_write::{delete, save};

/// Test seam: replaces the random source of workflow ids for the installing thread.
#[cfg(test)]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod seam {
    use hf_platform::ctl::workflow_ids::DrawnWorkflowId;
    use std::{cell::RefCell, rc::Rc};

    type Source = dyn Fn() -> Option<DrawnWorkflowId>;
    thread_local! {
        static SOURCE: RefCell<Option<Rc<Source>>> = const { RefCell::new(None) };
    }

    pub(crate) struct Installed;

    impl Drop for Installed {
        fn drop(&mut self) {
            SOURCE.with(|cell| *cell.borrow_mut() = None);
        }
    }

    pub(crate) fn install_id_source(source: Rc<Source>) -> Installed {
        SOURCE.with(|cell| *cell.borrow_mut() = Some(source));
        Installed
    }

    pub(super) fn hooked() -> Option<Option<DrawnWorkflowId>> {
        let source = SOURCE.with(|cell| cell.borrow().clone());
        source.map(|source| source())
    }
}
