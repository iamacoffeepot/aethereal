//! Per-caller round-robin fair scheduling helper used by [`Environments`](crate::Environments) (ADR-0077).

use std::collections::{BTreeMap, VecDeque};

/// Enqueues `run_id` behind `caller`'s FIFO queue, adding `caller` to the back of the round-robin ring if newly active.
pub fn enqueue_fair(
    caller_order: &mut VecDeque<u64>,
    caller_queues: &mut BTreeMap<u64, VecDeque<u64>>,
    caller: u64,
    run_id: u64,
) {
    let queue = caller_queues.entry(caller).or_default();
    let was_empty = queue.is_empty();
    queue.push_back(run_id);
    if was_empty {
        caller_order.push_back(caller);
    }
}

/// Pops the next `(caller, run_id)` in strict round-robin order across callers with queued runs.
///
/// If the selected caller still has additional queued runs, it rotates to the back of `caller_order` so every other
/// waiting caller gets a turn before that caller runs again.
pub fn pop_next_fair(
    caller_order: &mut VecDeque<u64>,
    caller_queues: &mut BTreeMap<u64, VecDeque<u64>>,
) -> Option<(u64, u64)> {
    while let Some(caller) = caller_order.pop_front() {
        let Some(queue) = caller_queues.get_mut(&caller) else {
            continue;
        };
        let Some(run_id) = queue.pop_front() else {
            caller_queues.remove(&caller);
            continue;
        };
        if queue.is_empty() {
            caller_queues.remove(&caller);
        } else {
            caller_order.push_back(caller);
        }

        return Some((caller, run_id));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    #[test]
    fn round_robin_prevents_burst_caller_from_starving_second_caller() {
        // Catches FIFO starvation where caller A queuing a burst of runs blocks caller B behind all of A's items.
        let mut order = VecDeque::new();
        let mut queues = BTreeMap::new();
        let caller_a = 1;
        let caller_b = 2;

        enqueue_fair(&mut order, &mut queues, caller_a, 10);
        enqueue_fair(&mut order, &mut queues, caller_a, 11);
        enqueue_fair(&mut order, &mut queues, caller_a, 12);
        enqueue_fair(&mut order, &mut queues, caller_b, 20);
        enqueue_fair(&mut order, &mut queues, caller_b, 21);

        let mut popped = Vec::new();
        while let Some(item) = pop_next_fair(&mut order, &mut queues) {
            popped.push(item);
        }

        assert_eq!(popped, vec![(caller_a, 10), (caller_b, 20), (caller_a, 11), (caller_b, 21), (caller_a, 12),]);
        assert!(order.is_empty());
        assert!(queues.is_empty());
    }
}
