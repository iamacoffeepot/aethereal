//! Unit tests for the causal flight recorder ring, burst hop grouping, monotonic chain extraction, and stall
//! snapshots.

use super::*;
use std::num::NonZeroUsize;

fn table() -> ActorTable {
    ActorTable::new(NonZeroUsize::MIN)
}

fn actor(bits: u64) -> ActorId {
    ActorId::new(bits)
}

fn record(to: u64, from: u64, root_sender: u64, root_count: u64, depth: u32, nanos: u64) -> TurnRecord {
    TurnRecord {
        step: 0,
        depth,
        to: actor(to),
        from: actor(from),
        item: TurnItem::Mail(KindId::of::<StallTurn>()),
        root: MailId { sender: actor(root_sender), count: root_count },
        mail_count: u64::from(depth) + 1,
        payload_bytes: 64,
        duration_nanos: nanos,
        sent_count: 1,
        fused: false,
    }
}

#[test]
fn healthy_steps_freeze_no_stalls_but_count_recorded_turns() {
    let mut recorder = FlightRecorder::new();
    let table = table();
    let mut batch = vec![record(2, 1, 1, 1, 0, 10_000), record(3, 2, 1, 1, 1, 20_000)];
    recorder.stage(&mut batch, 1);
    assert!(batch.is_empty());
    recorder.finish_step(1, Time::from_nanos(1_000_000), &table);

    let report = recorder.report();
    assert_eq!(report.recorded_turns, 2);
    assert_eq!(report.total_stalls, 0);
    assert!(report.stalls.is_empty());
}

#[test]
fn causal_chain_isolates_root_and_collapses_background_turns() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(50_000_000);
    let table = table();

    let mut step1 = vec![record(10, 1, 1, 99, 0, 100_000), record(50, 40, 40, 1, 0, 15_000)];
    recorder.stage(&mut step1, 1);
    recorder.finish_step(1, Time::from_nanos(10_000_000), &table);

    let mut step2 = vec![record(11, 10, 1, 99, 1, 250_000), record(51, 40, 40, 2, 0, 15_000)];
    recorder.stage(&mut step2, 2);
    recorder.finish_step(2, Time::from_nanos(20_000_000), &table);

    let mut step3 = vec![record(10, 11, 1, 99, 2, 80_000_000)];
    for idx in 0..8_u64 {
        step3.push(record(100 + idx, 40, 40, 10 + idx, 0, 1_000 + idx * 100));
    }
    recorder.stage(&mut step3, 3);
    recorder.finish_step(3, Time::from_nanos(30_000_000), &table);

    let report = recorder.report();
    assert_eq!(report.total_stalls, 1);
    assert_eq!(report.stalls.len(), 1);
    let stall = &report.stalls[0];
    assert_eq!(stall.step, 3);
    assert_eq!(stall.root_count, 99);
    assert_eq!(stall.hot_turn.duration_nanos, 80_000_000);
    assert_eq!(stall.hot_turn.depth, 2);

    let chain_steps: Vec<(u64, u32, u32)> =
        stall.causal_chain.iter().map(|hop| (hop.step, hop.depth, hop.count)).collect();
    assert_eq!(chain_steps, vec![(1, 0, 1), (2, 1, 1), (3, 2, 1)]);
    assert_eq!(stall.chain_omitted, 0);
    assert_eq!(stall.other_hot_turns.len(), MOST_STALL_OTHER);
    assert_eq!(stall.background_turns, 4);
    assert_eq!(stall.background_nanos, 1_000 + 1_100 + 1_200 + 1_300);
}

#[test]
fn causal_chain_collapses_same_step_burst_into_grouped_hop() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(50_000_000);
    let table = table();

    let mut step1 = vec![record(10, 1, 1, 55, 0, 500_000)];
    recorder.stage(&mut step1, 1);
    recorder.finish_step(1, Time::from_nanos(10_000_000), &table);

    let mut step2 = Vec::new();
    for idx in 0..65_u64 {
        let mut burst = record(20, 10, 1, 55, 1, 1_000_000);
        burst.mail_count = idx + 1;
        burst.payload_bytes = if idx == 40 {
            256
        } else {
            116
        };
        burst.duration_nanos = if idx == 40 {
            30_000_000
        } else {
            1_000_000
        };
        step2.push(burst);
    }
    recorder.stage(&mut step2, 2);
    recorder.finish_step(2, Time::from_nanos(20_000_000), &table);

    let stall = &recorder.report().stalls[0];
    assert_eq!(stall.causal_chain.len(), 2);
    assert_eq!(stall.chain_omitted, 0);
    let burst_hop = &stall.causal_chain[1];
    assert_eq!(burst_hop.count, 65);
    assert_eq!(burst_hop.total_nanos, 64 * 1_000_000 + 30_000_000);
    assert_eq!(burst_hop.max_nanos, 30_000_000);
    assert_eq!(burst_hop.payload_bytes, 256);
    assert_eq!(burst_hop.sent_count, 65);
}

#[test]
fn ring_wraps_past_capacity_and_retains_newest_causal_chain() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(10_000_000);
    let table = table();

    let total_noise = FLIGHT_RING_CAPACITY + 200;
    let mut batch = Vec::with_capacity(64);
    for step in 1..=(total_noise as u64) {
        batch.push(record(2, 1, 1, step, 0, 1_000));
        recorder.stage(&mut batch, step);
        recorder.finish_step(step, Time::from_nanos(step * 1_000), &table);
    }

    let trigger_step = total_noise as u64 + 1;
    batch.push(record(20, 1, 1, 777_777, 0, 200_000));
    recorder.stage(&mut batch, trigger_step);
    recorder.finish_step(trigger_step, Time::from_nanos(trigger_step * 1_000), &table);

    let stall_step = trigger_step + 1;
    batch.push(record(21, 20, 1, 777_777, 1, 25_000_000));
    recorder.stage(&mut batch, stall_step);
    recorder.finish_step(stall_step, Time::from_nanos(stall_step * 1_000), &table);

    let report = recorder.report();
    assert_eq!(report.recorded_turns, (total_noise + 2) as u64);
    assert_eq!(report.stalls.len(), 1);
    let chain_steps: Vec<(u64, u32)> = report.stalls[0].causal_chain.iter().map(|hop| (hop.step, hop.depth)).collect();
    assert_eq!(chain_steps, vec![(trigger_step, 0), (stall_step, 1)]);
}

#[test]
fn long_causal_chain_keeps_head_and_tail_and_counts_omitted() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(50_000_000);
    let table = table();

    let hops = 30_u32;
    let mut batch = Vec::new();
    for depth in 0..hops {
        let step = u64::from(depth) + 1;
        let nanos = if depth + 1 == hops {
            60_000_000
        } else {
            10_000
        };
        batch.push(record(10 + u64::from(depth), 9 + u64::from(depth), 1, 42, depth, nanos));
        recorder.stage(&mut batch, step);
        recorder.finish_step(step, Time::from_nanos(step * 1_000_000), &table);
    }

    let stall = &recorder.report().stalls[0];
    assert_eq!(stall.causal_chain.len(), MOST_STALL_CHAIN);
    assert_eq!(stall.chain_omitted, hops - u32::try_from(MOST_STALL_CHAIN).unwrap_or(0));
    assert_eq!(stall.causal_chain[0].depth, 0);
    assert_eq!(stall.causal_chain[3].depth, 3);
    assert_eq!(stall.causal_chain[4].depth, 18);
    assert_eq!(stall.causal_chain[MOST_STALL_CHAIN - 1].depth, 29);
}

#[test]
fn stalls_ring_keeps_newest_most_stalls_and_counts_total() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(1_000_000);
    recorder.set_cooldown_nanos(0);
    let table = table();

    let total = MOST_STALLS + 3;
    let mut batch = Vec::new();
    for step in 1..=(total as u64) {
        batch.push(record(2, 1, 1, step, 0, 2_000_000));
        recorder.stage(&mut batch, step);
        recorder.finish_step(step, Time::from_nanos(step * 1_000_000), &table);
    }

    let report = recorder.report();
    assert_eq!(report.total_stalls, total as u64);
    assert_eq!(report.frozen_stalls, total as u64);
    assert_eq!(report.stalls.len(), MOST_STALLS);
    assert_eq!(report.stalls[0].step, total as u64);
    assert_eq!(report.stalls[MOST_STALLS - 1].step, 4);
}

#[test]
fn worst_stalls_retains_large_spike_after_many_small_stalls() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(50_000_000);
    recorder.set_cooldown_nanos(0);
    let table = table();

    let mut batch = vec![record(2, 1, 1, 1, 0, 2_400_000_000)];
    recorder.stage(&mut batch, 1);
    recorder.finish_step(1, Time::from_nanos(1_000_000_000), &table);

    for step in 2..=(MOST_STALLS as u64 + 6) {
        batch.push(record(2, 1, 1, step, 0, 60_000_000 + step * 100_000));
        recorder.stage(&mut batch, step);
        recorder.finish_step(step, Time::from_nanos(step * 1_000_000_000), &table);
    }

    let report = recorder.report();
    assert!(report.stalls.iter().all(|stall| stall.step != 1), "small stalls evicted step 1 from recent");
    assert_eq!(report.worst_stalls.len(), MOST_STALLS);
    assert_eq!(report.worst_stalls[0].step, 1);
    assert_eq!(report.worst_stalls[0].hot_turn.duration_nanos, 2_400_000_000);
}

#[test]
fn cooldown_suppresses_equal_stalls_but_freezes_strictly_worse_spike() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(50_000_000);
    recorder.set_cooldown_nanos(1_000_000_000);
    let table = table();

    let mut batch = vec![record(2, 1, 1, 1, 0, 60_000_000)];
    recorder.stage(&mut batch, 1);
    recorder.finish_step(1, Time::from_nanos(100_000_000), &table);

    batch.push(record(2, 1, 1, 2, 0, 60_000_000));
    recorder.stage(&mut batch, 2);
    recorder.finish_step(2, Time::from_nanos(200_000_000), &table);

    batch.push(record(2, 1, 1, 3, 0, 250_000_000));
    recorder.stage(&mut batch, 3);
    recorder.finish_step(3, Time::from_nanos(300_000_000), &table);

    batch.push(record(2, 1, 1, 4, 0, 65_000_000));
    recorder.stage(&mut batch, 4);
    recorder.finish_step(4, Time::from_nanos(1_400_000_000), &table);

    let report = recorder.report();
    assert_eq!(report.total_stalls, 4);
    assert_eq!(report.frozen_stalls, 3);
    let steps: Vec<u64> = report.stalls.iter().map(|stall| stall.step).collect();
    assert_eq!(steps, vec![4, 3, 1]);
}

#[test]
fn freeze_limit_caps_total_frozen_stalls_over_lifetime() {
    let mut recorder = FlightRecorder::new();
    recorder.set_threshold_nanos(50_000_000);
    recorder.set_cooldown_nanos(0);
    recorder.set_freeze_limit(Some(2));
    let table = table();

    let mut batch = Vec::new();
    for step in 1..=5_u64 {
        batch.push(record(2, 1, 1, step, 0, 80_000_000 + step * 1_000_000));
        recorder.stage(&mut batch, step);
        recorder.finish_step(step, Time::from_nanos(step * 1_000_000_000), &table);
    }

    let report = recorder.report();
    assert_eq!(report.total_stalls, 5);
    assert_eq!(report.frozen_stalls, 2);
    assert_eq!(report.stalls.len(), 2);
    assert_eq!(report.worst_stalls.len(), 2);
}
