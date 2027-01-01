//! One active request and a bounded FIFO. Lock has its own admission slot.
use pm_store::StoreError;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const MAX_QUEUED: usize = 16;

#[derive(Default)]
pub(super) struct Admission {
    queue: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    active: bool,
    lock_pending: bool,
    waiting: VecDeque<Arc<()>>,
}

impl Admission {
    pub(super) fn enter(&self, locking: bool) -> Result<Permit<'_>, StoreError> {
        let mut queue = self.queue.lock().map_err(|_| StoreError::Locked)?;
        if queue.lock_pending {
            return Err(StoreError::Locked);
        }
        if locking {
            queue.lock_pending = true;
            queue.waiting.clear();
            self.changed.notify_all();
            #[cfg(test)]
            crate::admin::observe_request("queued");
            while queue.active {
                queue = self.changed.wait(queue).map_err(|_| StoreError::Locked)?;
            }
        } else {
            if queue.waiting.len() >= MAX_QUEUED {
                return Err(StoreError::Busy);
            }
            let turn = Arc::new(());
            queue.waiting.push_back(turn.clone());
            #[cfg(test)]
            crate::admin::observe_request("queued");
            loop {
                match queue.waiting.front() {
                    Some(first) if !queue.active && Arc::ptr_eq(first, &turn) => {
                        queue.waiting.pop_front();
                        break;
                    }
                    _ if !queue.waiting.iter().any(|entry| Arc::ptr_eq(entry, &turn)) => {
                        return Err(StoreError::Locked);
                    }
                    _ => queue = self.changed.wait(queue).map_err(|_| StoreError::Locked)?,
                }
            }
        }
        queue.active = true;
        Ok(Permit {
            admission: self,
            locking,
        })
    }
}

pub(super) struct Permit<'a> {
    admission: &'a Admission,
    locking: bool,
}

pub(super) struct CommitPermit<'a> {
    _queue: MutexGuard<'a, Queue>,
}

impl Permit<'_> {
    /// A mutation and a lock reservation compete for the same boundary.
    pub(super) fn authorize_commit(&self) -> Result<CommitPermit<'_>, StoreError> {
        let queue = self
            .admission
            .queue
            .lock()
            .map_err(|_| StoreError::Locked)?;
        if queue.lock_pending {
            return Err(StoreError::Locked);
        }
        Ok(CommitPermit { _queue: queue })
    }

    /// Starting delivery precedes lock if no lock has reserved the next turn.
    /// The permit remains active for the bounded socket write.
    pub(super) fn start_delivery(&self) -> bool {
        self.admission
            .queue
            .lock()
            .is_ok_and(|queue| self.locking || !queue.lock_pending)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if let Ok(mut queue) = self.admission.queue.lock() {
            queue.active = false;
            if self.locking {
                queue.lock_pending = false;
            }
            self.admission.changed.notify_all();
        }
    }
}
