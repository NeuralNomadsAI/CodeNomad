use async_lock::{Semaphore, SemaphoreGuardArc};
use codenomad_client::Receiver;
use std::{
    collections::VecDeque,
    future::{Future, poll_fn},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
};

struct Waiter {
    granted: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

const MAX_VISIBLE_STREAK: usize = 4;

struct BudgetState {
    available: usize,
    next_id: u64,
    visible_streak: usize,
    visible: VecDeque<(u64, Arc<Waiter>)>,
    background: VecDeque<(u64, Arc<Waiter>)>,
}

/// Visible reads preempt queued background work within the platform's connection budget,
/// yielding after `MAX_VISIBLE_STREAK` consecutive preemptions to prevent starvation.
struct PriorityBudget {
    state: Mutex<BudgetState>,
}

impl PriorityBudget {
    fn new(permits: usize) -> Self {
        Self {
            state: Mutex::new(BudgetState {
                available: permits,
                next_id: 0,
                visible_streak: 0,
                visible: VecDeque::new(),
                background: VecDeque::new(),
            }),
        }
    }

    fn acquire(self: &Arc<Self>, priority: bool) -> AcquireFuture {
        AcquireFuture {
            budget: Arc::clone(self),
            priority,
            entry: None,
        }
    }

    fn release(&self) {
        let waker = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let next = if guard.visible_streak >= MAX_VISIBLE_STREAK && !guard.background.is_empty()
            {
                guard.visible_streak = 0;
                guard.background.pop_front()
            } else if let Some(entry) = guard.visible.pop_front() {
                if !guard.background.is_empty() {
                    guard.visible_streak += 1;
                } else {
                    guard.visible_streak = 0;
                }
                Some(entry)
            } else {
                guard.visible_streak = 0;
                guard.background.pop_front()
            };
            if let Some((_, waiter)) = next {
                waiter.granted.store(true, Ordering::Release);
                waiter
                    .waker
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
            } else {
                guard.available += 1;
                None
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

struct PriorityPermit {
    budget: Arc<PriorityBudget>,
}

impl Drop for PriorityPermit {
    fn drop(&mut self) {
        self.budget.release();
    }
}

struct AcquireFuture {
    budget: Arc<PriorityBudget>,
    priority: bool,
    entry: Option<(u64, Arc<Waiter>)>,
}

impl Future for AcquireFuture {
    type Output = PriorityPermit;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let mut guard = this.budget.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, waiter)) = &this.entry {
            if waiter.granted.load(Ordering::Acquire) {
                this.entry = None;
                return Poll::Ready(PriorityPermit {
                    budget: Arc::clone(&this.budget),
                });
            }
            *waiter.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if guard.available > 0 {
            guard.available -= 1;
            return Poll::Ready(PriorityPermit {
                budget: Arc::clone(&this.budget),
            });
        }
        let id = guard.next_id;
        guard.next_id += 1;
        let waiter = Arc::new(Waiter {
            granted: AtomicBool::new(false),
            waker: Mutex::new(Some(cx.waker().clone())),
        });
        if this.priority {
            guard.visible.push_back((id, Arc::clone(&waiter)));
        } else {
            guard.background.push_back((id, Arc::clone(&waiter)));
        }
        this.entry = Some((id, waiter));
        Poll::Pending
    }
}

impl Drop for AcquireFuture {
    fn drop(&mut self) {
        let Some((id, waiter)) = self.entry.take() else {
            return;
        };
        let already_granted = {
            let mut guard = self.budget.state.lock().unwrap_or_else(|e| e.into_inner());
            let queue = if self.priority {
                &mut guard.visible
            } else {
                &mut guard.background
            };
            queue.retain(|(entry_id, _)| *entry_id != id);
            waiter.granted.load(Ordering::Acquire)
        };
        if already_granted {
            self.budget.release();
        }
    }
}

pub struct ReadPermit {
    _kind: PermitKind,
}

#[allow(dead_code)]
enum PermitKind {
    Shared(PriorityPermit),
    Preview(SemaphoreGuardArc),
}

#[derive(Clone)]
pub struct Reads {
    shared: Arc<PriorityBudget>,
    preview: Arc<Semaphore>,
}
impl Default for Reads {
    fn default() -> Self {
        Self {
            #[cfg(target_arch = "wasm32")]
            shared: Arc::new(PriorityBudget::new(2)),
            #[cfg(not(target_arch = "wasm32"))]
            shared: Arc::new(PriorityBudget::new(8)),
            preview: Arc::new(Semaphore::new(1)),
        }
    }
}
impl Reads {
    #[cfg(test)]
    pub(crate) fn with_shared_limit(permits: usize) -> Self {
        Self {
            shared: Arc::new(PriorityBudget::new(permits)),
            ..Self::default()
        }
    }

    pub async fn background(&self, cancelled: &Receiver<()>) -> Option<ReadPermit> {
        cancellable(cancelled, self.shared.acquire(false))
            .await
            .map(|permit| ReadPermit {
                _kind: PermitKind::Shared(permit),
            })
    }
    /// Interactive reads for the currently visible panel (e.g. Files › Changes / Commits),
    /// sharing the platform budget with background scans while jumping ahead of queued
    /// background reads.
    pub async fn visible(&self, cancelled: &Receiver<()>) -> Option<ReadPermit> {
        cancellable(cancelled, self.shared.acquire(true))
            .await
            .map(|permit| ReadPermit {
                _kind: PermitKind::Shared(permit),
            })
    }
    pub async fn preview(&self, cancelled: &Receiver<()>) -> Option<ReadPermit> {
        cancellable(cancelled, self.preview.acquire_arc())
            .await
            .map(|permit| ReadPermit {
                _kind: PermitKind::Preview(permit),
            })
    }
}
pub async fn cancellable<T>(cancelled: &Receiver<()>, task: impl Future<Output = T>) -> Option<T> {
    let mut task = std::pin::pin!(task);
    let mut cancellation = std::pin::pin!(cancelled.recv());
    poll_fn(|cx| {
        if cancellation.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        task.as_mut().poll(cx).map(Some)
    })
    .await
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use codenomad_client::bounded;

    #[test]
    fn preview_is_independent_bounded_and_cancellable() {
        crate::platform::block_on(async {
            let reads = Reads::default();
            let clone = reads.clone();
            let (_cancel, alive) = bounded(1);
            let _first = reads.background(&alive).await.unwrap();
            let _second = clone.background(&alive).await.unwrap();
            let preview = reads.preview(&alive).await.unwrap();
            let (cancel, cancelled) = bounded(1);
            let mut waiting = std::pin::pin!(clone.preview(&cancelled));
            poll_fn(|cx| {
                assert!(waiting.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            cancel.close();
            assert!(waiting.await.is_none());
            drop(preview);
            assert!(clone.preview(&alive).await.is_some());
        });
    }

    #[test]
    fn visible_reads_share_platform_budget_and_preempt_queued_background_reads() {
        crate::platform::block_on(async {
            let reads = Reads::default();
            let (_cancel, alive) = bounded(1);
            let bg1 = reads.background(&alive).await.unwrap();
            let bg2 = reads.background(&alive).await.unwrap();
            let mut other = Vec::new();
            for _ in 0..6 {
                other.push(reads.background(&alive).await.unwrap());
            }

            // Queue a background scan first, then an interactive visible-panel read.
            let mut queued_bg = std::pin::pin!(reads.background(&alive));
            let mut queued_visible = std::pin::pin!(reads.visible(&alive));
            poll_fn(|cx| {
                assert!(
                    queued_bg.as_mut().poll(cx).is_pending(),
                    "ninth read must stay within the desktop budget"
                );
                assert!(
                    queued_visible.as_mut().poll(cx).is_pending(),
                    "visible read must also stay within the shared desktop budget"
                );
                Poll::Ready(())
            })
            .await;

            // Releasing one permit must hand it to the visible-panel read ahead of queued_bg.
            drop(bg1);
            let visible_permit = poll_fn(|cx| {
                assert!(
                    queued_bg.as_mut().poll(cx).is_pending(),
                    "queued background read must wait behind visible-panel read"
                );
                let Poll::Ready(Some(permit)) = queued_visible.as_mut().poll(cx) else {
                    panic!("visible-panel read must preempt queued background scans");
                };
                Poll::Ready(permit)
            })
            .await;

            // Cancelling a granted waiter before polling must return its permit cleanly.
            let (cancel_granted, cancelled_granted) = bounded(1);
            let mut granted_then_cancelled = std::pin::pin!(reads.visible(&cancelled_granted));
            poll_fn(|cx| {
                assert!(granted_then_cancelled.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            drop(bg2);
            cancel_granted.close();
            assert!(granted_then_cancelled.await.is_none());
            // The returned permit now wakes queued_bg.
            let _bg3 = queued_bg.await.unwrap();
            drop(visible_permit);
        });
    }
}
