//! Per-caller round-robin fair scheduling helper for split CPU and 1-slot GPU lanes in
//! [`Environments`](crate::Environments) (ADR-0077 §7).

use crate::root::FairQueue;

/// Enqueues `run_id` behind `caller`'s FIFO queue inside `lane`, adding `caller` to the back of the round-robin ring
/// if newly active.
pub(crate) fn enqueue_fair(lane: &mut FairQueue, caller: u64, run_id: u64) {
    let queue = lane.caller_queues.entry(caller).or_default();
    let was_empty = queue.is_empty();
    queue.push_back(run_id);
    if was_empty {
        lane.caller_order.push_back(caller);
    }
}

/// Pops the next `(caller, run_id)` from `lane` in strict round-robin order across callers with queued runs.
///
/// If the selected caller still has additional queued runs, it rotates to the back of `lane.caller_order` so every
/// other waiting caller gets a turn before that caller runs again.
pub(crate) fn pop_next_fair(lane: &mut FairQueue) -> Option<(u64, u64)> {
    while let Some(caller) = lane.caller_order.pop_front() {
        let Some(queue) = lane.caller_queues.get_mut(&caller) else {
            continue;
        };
        let Some(run_id) = queue.pop_front() else {
            lane.caller_queues.remove(&caller);
            continue;
        };
        if queue.is_empty() {
            lane.caller_queues.remove(&caller);
        } else {
            lane.caller_order.push_back(caller);
        }

        return Some((caller, run_id));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunLane;
    use std::vec;
    use std::vec::Vec;

    #[test]
    fn round_robin_prevents_burst_caller_from_starving_second_caller() {
        // Catches FIFO starvation where caller A queuing a burst of runs blocks caller B behind all of A's items.
        let mut queue = FairQueue::default();
        let caller_a = 1;
        let caller_b = 2;

        enqueue_fair(&mut queue, caller_a, 10);
        enqueue_fair(&mut queue, caller_a, 11);
        enqueue_fair(&mut queue, caller_a, 12);
        enqueue_fair(&mut queue, caller_b, 20);
        enqueue_fair(&mut queue, caller_b, 21);

        let mut popped = Vec::new();
        while let Some(item) = pop_next_fair(&mut queue) {
            popped.push(item);
        }

        assert_eq!(popped, vec![(caller_a, 10), (caller_b, 20), (caller_a, 11), (caller_b, 21), (caller_a, 12)]);
        assert!(queue.caller_order.is_empty());
        assert!(queue.caller_queues.is_empty());
    }

    #[test]
    fn split_gpu_one_slot_and_cpu_lanes_dispatch_independently_in_round_robin() {
        // Catches GPU runs exceeding 1 concurrent slot, GPU runs blocking concurrent CPU-only runs, or unfair GPU
        // caller ordering under a burst from caller A.
        let mut cpu_queue = FairQueue::default();
        let mut gpu_queue = FairQueue::default();
        let max_cpu = 2u32;
        let max_gpu = 1u32;
        let mut cpu_in_flight = 0u32;
        let mut gpu_in_flight = 0u32;

        // Caller 1 queues 2 GPU runs, caller 2 queues 2 GPU runs, caller 3 queues 2 CPU runs.
        enqueue_fair(&mut gpu_queue, 1, 101);
        enqueue_fair(&mut gpu_queue, 1, 102);
        enqueue_fair(&mut gpu_queue, 2, 201);
        enqueue_fair(&mut gpu_queue, 2, 202);
        enqueue_fair(&mut cpu_queue, 3, 301);
        enqueue_fair(&mut cpu_queue, 3, 302);

        let mut dispatched: Vec<(RunLane, u64, u64)> = Vec::new();
        while gpu_in_flight < max_gpu {
            let Some((caller, run_id)) = pop_next_fair(&mut gpu_queue) else {
                break;
            };
            gpu_in_flight += 1;
            dispatched.push((RunLane::Gpu, caller, run_id));
        }
        while cpu_in_flight < max_cpu {
            let Some((caller, run_id)) = pop_next_fair(&mut cpu_queue) else {
                break;
            };
            cpu_in_flight += 1;
            dispatched.push((RunLane::Cpu, caller, run_id));
        }

        // Exactly 1 GPU run started, while BOTH CPU runs dispatched concurrently!
        assert_eq!(gpu_in_flight, 1);
        assert_eq!(cpu_in_flight, 2);
        assert_eq!(dispatched, vec![(RunLane::Gpu, 1, 101), (RunLane::Cpu, 3, 301), (RunLane::Cpu, 3, 302)]);

        // Completing each GPU run drains remaining GPU runs strictly round-robin across callers 2 -> 1 -> 2.
        let mut gpu_order = vec![(1, 101)];
        while let Some((caller, run_id)) = {
            gpu_in_flight -= 1;
            let next = pop_next_fair(&mut gpu_queue);
            if next.is_some() {
                gpu_in_flight += 1;
            }
            next
        } {
            assert_eq!(gpu_in_flight, 1);
            gpu_order.push((caller, run_id));
        }
        assert_eq!(gpu_order, vec![(1, 101), (2, 201), (1, 102), (2, 202)]);
    }
}
