//! Dependency DAG algorithms for multi-wave batch startup and reverse-topological cascade stop/restart (ADR-0075).

use crate::DaemonId;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// Partitions `nodes` (each paired with its dependency [`DaemonId`]s) into topological startup waves using Kahn's
/// algorithm.
///
/// Dependencies not present in `nodes` are ignored here (callers validate external dependencies upfront). Returns
/// `Err(cycle_nodes)` listing every node trapped in or downstream of a cycle when no topological ordering exists.
pub(crate) fn plan_startup_waves(nodes: &[(DaemonId, Vec<DaemonId>)]) -> Result<Vec<Vec<usize>>, Vec<DaemonId>> {
    let index_by_id: BTreeMap<&DaemonId, usize> =
        nodes.iter().enumerate().map(|(index, (id, _))| (id, index)).collect();

    let count = nodes.len();
    let mut in_degree = alloc::vec![0usize; count];
    let mut dependents: Vec<Vec<usize>> = alloc::vec![Vec::new(); count];

    for (index, (_, deps)) in nodes.iter().enumerate() {
        let mut seen = BTreeSet::new();
        for dep in deps {
            if let Some(&dep_index) = index_by_id.get(dep) {
                if seen.insert(dep_index) {
                    in_degree[index] += 1;
                    dependents[dep_index].push(index);
                }
            }
        }
    }

    let mut waves = Vec::new();
    let mut visited = 0usize;
    let mut frontier: Vec<usize> = (0..count).filter(|&index| in_degree[index] == 0).collect();

    while !frontier.is_empty() {
        let wave = core::mem::take(&mut frontier);
        visited += wave.len();
        let mut next = Vec::new();
        for &node in &wave {
            for &dependent in &dependents[node] {
                in_degree[dependent] -= 1;
                if in_degree[dependent] == 0 {
                    next.push(dependent);
                }
            }
        }
        next.sort_unstable();
        waves.push(wave);
        frontier = next;
    }

    if visited != count {
        let stuck = (0..count).filter(|&index| in_degree[index] > 0).map(|index| nodes[index].0.clone()).collect();
        return Err(stuck);
    }

    Ok(waves)
}

/// Computes the reverse-topological stop levels (leaves first, `target` last) for all daemons in `edges` that
/// transitively depend on `target`, including `target` when `include_target` is true.
pub(crate) fn reverse_cascade_levels(
    target: &DaemonId,
    edges: &[(DaemonId, Vec<DaemonId>)],
    include_target: bool,
) -> Vec<Vec<DaemonId>> {
    // Build reverse adjacency: dep -> direct dependents.
    let mut reverse: BTreeMap<&DaemonId, Vec<&DaemonId>> = BTreeMap::new();
    for (node, deps) in edges {
        for dep in deps {
            reverse.entry(dep).or_default().push(node);
        }
    }

    // BFS from target along reverse edges to find the dependent closure.
    let mut closure: BTreeSet<DaemonId> = BTreeSet::new();
    let mut stack = alloc::vec![target];
    while let Some(current) = stack.pop() {
        if let Some(children) = reverse.get(current) {
            for &child in children {
                if closure.insert(child.clone()) {
                    stack.push(child);
                }
            }
        }
    }
    if include_target {
        closure.insert(target.clone());
    }
    if closure.is_empty() {
        return Vec::new();
    }

    // Order the closure in forward topological waves (dependencies first), then reverse so leaves stop first.
    let sub_nodes: Vec<(DaemonId, Vec<DaemonId>)> =
        edges.iter().filter(|(id, _)| closure.contains(id)).map(|(id, deps)| (id.clone(), deps.clone())).collect();

    match plan_startup_waves(&sub_nodes) {
        Ok(mut forward_waves) => {
            forward_waves.reverse();
            forward_waves
                .into_iter()
                .map(|wave| wave.into_iter().map(|index| sub_nodes[index].0.clone()).collect())
                .collect()
        }
        Err(_) => {
            // Fallback if external cyclic metadata ever existed: stop non-targets first, then target.
            let mut levels = Vec::new();
            let others: Vec<DaemonId> = closure.into_iter().filter(|id| id != target).collect();
            if !others.is_empty() {
                levels.push(others);
            }
            if include_target {
                levels.push(alloc::vec![target.clone()]);
            }
            levels
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::KindName;

    fn id(name: &'static str) -> DaemonId {
        DaemonId::singleton(KindName::new(name))
    }

    #[test]
    fn startup_waves_order_diamond_dag_and_ignore_external_deps() {
        // Catches incorrect wave assignment for diamond dependencies or treating already-live external deps as
        // unfulfilled in-batch edges.
        let a = id("aether.test.a");
        let b = id("aether.test.b");
        let c = id("aether.test.c");
        let d = id("aether.test.d");
        let ext = id("aether.test.ext");

        let nodes = alloc::vec![
            (d.clone(), alloc::vec![b.clone(), c.clone()]),
            (b.clone(), alloc::vec![a.clone()]),
            (c.clone(), alloc::vec![a.clone(), ext]),
            (a.clone(), alloc::vec![]),
        ];

        let waves = plan_startup_waves(&nodes).expect("acyclic diamond resolves into three waves");
        assert_eq!(waves, alloc::vec![alloc::vec![3], alloc::vec![1, 2], alloc::vec![0]]);
    }

    #[test]
    fn startup_waves_reject_cycles_with_trapped_nodes() {
        // Catches cycles slipping through Kahn's algorithm or returning an empty cycle report.
        let a = id("aether.test.a");
        let b = id("aether.test.b");
        let c = id("aether.test.c");

        let nodes = alloc::vec![
            (a.clone(), alloc::vec![b.clone()]),
            (b.clone(), alloc::vec![a.clone()]),
            (c.clone(), alloc::vec![]),
        ];

        let cycle = plan_startup_waves(&nodes).expect_err("mutual dependency must fail as cycle");
        assert_eq!(cycle, alloc::vec![a, b]);
    }

    #[test]
    fn reverse_cascade_orders_leaves_before_target() {
        // Catches cascade shutdown stopping a dependency before its dependents have ended.
        let a = id("aether.test.a");
        let b = id("aether.test.b");
        let c = id("aether.test.c");
        let unrelated = id("aether.test.u");

        let edges = alloc::vec![
            (a.clone(), alloc::vec![]),
            (b.clone(), alloc::vec![a.clone()]),
            (c.clone(), alloc::vec![b.clone()]),
            (unrelated, alloc::vec![]),
        ];

        let with_target = reverse_cascade_levels(&a, &edges, true);
        assert_eq!(with_target, alloc::vec![alloc::vec![c.clone()], alloc::vec![b.clone()], alloc::vec![a.clone()]]);

        let without_target = reverse_cascade_levels(&a, &edges, false);
        assert_eq!(without_target, alloc::vec![alloc::vec![c], alloc::vec![b]]);
    }
}
