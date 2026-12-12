//! Composition of the workflow definition catalog for the public ctl paths: the definition
//! ports over the store's rows, the production codec, backend table and clock, and the
//! read and write transactions the paths run in. Authority for mutations and the writable
//! root open live with the task runtime, whose private checks they reuse.
mod backends;
mod codec;
mod documents;
mod failure;
mod ops;
mod store;

pub use backends::HostBackends;
pub use codec::HostCodec;
pub use ops::{delete, get, list, save, validate};

/// Test seam: replaces the random source of workflow ids for the installing thread.
#[cfg(test)]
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
