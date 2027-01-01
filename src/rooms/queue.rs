use super::*;
use std::collections::VecDeque;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

pub(super) const PEER_BYTES: usize = 16 * 1024;
pub(super) const ROOM_BYTES: usize = 96 * 1024;
pub(super) type Budget = Arc<Semaphore>;

// One charge per destination. The writer owns both permits through flush,
// including when the socket or the enclosing connection task is cancelled.
pub struct Delivery {
    pub message: Message,
    _charge: Option<crate::metrics::Charge>,
    _peer: OwnedSemaphorePermit,
    _room: Option<OwnedSemaphorePermit>,
}

#[derive(Default)]
struct Shared {
    messages: Mutex<VecDeque<Delivery>>,
    ready: Notify,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, VecDeque<Delivery>> {
        self.messages.lock().unwrap_or_else(|p| p.into_inner())
    }
}

pub struct Inbox(Arc<Shared>);

impl Inbox {
    pub async fn recv(&self) -> Delivery {
        loop {
            if let Some(item) = self.0.queue().pop_front() {
                return item;
            }
            self.0.ready.notified().await;
        }
    }

    #[cfg(test)]
    pub fn try_recv(&self) -> Option<Delivery> {
        self.0.queue().pop_front()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.queue().is_empty()
    }
}

pub(super) struct Outbox {
    shared: Arc<Shared>,
    budget: Budget,
    closed: Option<oneshot::Sender<()>>,
}

impl Outbox {
    pub(super) fn pair() -> (Self, Inbox, oneshot::Receiver<()>) {
        let (tx, rx) = oneshot::channel();
        let shared = Arc::new(Shared::default());
        let outbox = Self {
            shared: shared.clone(),
            budget: Arc::new(Semaphore::new(PEER_BYTES)),
            closed: Some(tx),
        };
        (outbox, Inbox(shared), rx)
    }

    pub(super) fn owns(&self, inbox: &Inbox) -> bool {
        Arc::ptr_eq(&self.shared, &inbox.0)
    }

    pub(super) fn fits(&self, bytes: usize) -> bool {
        self.budget.available_permits() >= bytes && self.shared.queue().len() < QUEUE
    }

    pub(super) fn backlog(&self) -> usize {
        self.shared
            .queue()
            .iter()
            .map(|item| item.message.len())
            .sum()
    }

    pub(super) fn push(&self, message: Message, room: Option<&Budget>) -> Result<(), Error> {
        let bytes = u32::try_from(message.len()).map_err(|_| "unavailable")?;
        let charge = |budget: &Budget| {
            budget
                .clone()
                .try_acquire_many_owned(bytes)
                .map_err(|_| "unavailable")
        };
        let mut item = Delivery {
            _charge: None,
            _peer: charge(&self.budget)?,
            _room: room.map(charge).transpose()?,
            message,
        };
        let mut queue = self.shared.queue();
        if queue.len() >= QUEUE {
            return Err("unavailable");
        }
        item._charge = crate::metrics::Charge::start(bytes);
        queue.push_back(item);
        self.shared.ready.notify_one();
        Ok(())
    }

    pub(super) fn overflow(&mut self) {
        if let Some(tx) = self.closed.take() {
            // The reader may already have gone away.
            let _ = tx.send(());
        }
    }
}

impl Drop for Outbox {
    fn drop(&mut self) {
        // Return queued credit immediately, before the socket task next runs.
        self.shared.queue().clear();
    }
}
