//! Which core each worker is pinned to, and where the stepping thread is kept: one cache's group filled before the
//! next (ADR-0011).

use std::collections::BTreeMap;
use std::fs;
#[cfg(target_os = "linux")]
use std::mem;
use std::num::NonZeroUsize;
use std::thread;

/// One group of a [`crate::pool::BlockingCrew`]: how many threads it runs, and the logical CPUs each thread is kept
/// to, empty when left to the host's scheduler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BlockingGroup {
    pub(super) workers: usize,
    pub(super) cpus: Vec<usize>,
}

/// Where each group of a [`crate::pool::BlockingCrew`] runs: one entry per cache group.
pub(super) type BlockingLayout = Vec<BlockingGroup>;

/// The cores workers are pinned to, in the order they are handed out, and the group the stepping thread keeps to.
///
/// A step's memory stays warm in the cache of the core that uses it, so each
/// worker keeps to one core. A step's shares and its records pass between the
/// stepping thread and every worker it runs on, so the cores are taken from
/// one group sharing a last-level cache until it is full before any from the
/// next, and one hardware thread of each core before its sibling. The stepping
/// thread keeps to the group of the first core, where the first workers are,
/// and is not pinned to one core within it, so the host's scheduler can wake
/// it on any of the group's cores after it sleeps through the workers' run,
/// the cores the workers are pinned to among them; but not on the other
/// hardware thread of a worker's core, where it would share the core with a
/// worker spinning between steps. It always keeps the first core, which no
/// worker takes while there are cores enough, so it is never kept only to
/// cores where workers spin.
///
/// The groups the step's workers leave untouched are handed to a
/// [`crate::pool::BlockingCrew`] whole, by [`Self::blocking_layout`], so
/// blocking work never evicts a step's memory from its cache.
pub struct Cores {
    /// Logical CPU numbers, one per worker in turn, wrapping round when there are more workers.
    order: Vec<usize>,
    /// Logical CPU numbers sharing a last-level cache with the first core, both hardware threads of each.
    group: Vec<usize>,
    /// The core of each logical CPU, as the hardware threads it shares with.
    core_of: BTreeMap<usize, String>,
    /// The groups sharing a last-level cache, by the lowest logical CPU of each.
    groups: Vec<CacheGroup>,
}

/// The hardware threads sharing one last-level cache.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CacheGroup {
    /// The first hardware thread of each core, in the order the host numbers them.
    firsts: Vec<usize>,
    /// Every other hardware thread of each core: the SMT siblings of the firsts.
    seconds: Vec<usize>,
}

impl Cores {
    /// The cores of this host, read from Linux's description of its caches. None are known on another host, or
    /// when that description cannot be read, and then no thread is pinned.
    pub fn of_host() -> Self {
        let none = Self { order: Vec::new(), group: Vec::new(), core_of: BTreeMap::new(), groups: Vec::new() };
        let ids = core_affinity::get_core_ids().unwrap_or_default();
        // Each core's first hardware thread, then its others, by the cache they share.
        let mut by_cache: BTreeMap<String, CacheGroup> = BTreeMap::new();
        let mut core_of = BTreeMap::new();
        for id in ids.iter().map(|core| core.id) {
            let cpu = format!("/sys/devices/system/cpu/cpu{id}");
            #[allow(clippy::disallowed_methods, reason = "the native host reads its cores' layout from the kernel")]
            let (Ok(cache), Ok(siblings)) = (
                fs::read_to_string(format!("{cpu}/cache/index3/shared_cpu_list")),
                fs::read_to_string(format!("{cpu}/topology/thread_siblings_list")),
            ) else {
                return none;
            };
            let siblings = siblings.trim().to_owned();
            let is_sibling = core_of.values().any(|core| *core == siblings);
            let group = by_cache.entry(cache.trim().to_owned()).or_default();
            if is_sibling {
                group.seconds.push(id);
            } else {
                group.firsts.push(id);
            }
            core_of.insert(id, siblings);
        }

        Self::of_groups(by_cache.into_values().collect(), core_of)
    }

    /// The cores of `groups`, each hardware thread on the core `core_of` names.
    fn of_groups(mut groups: Vec<CacheGroup>, core_of: BTreeMap<usize, String>) -> Self {
        // By number, not by the text Linux lists a cache's CPUs in, where "12-15" reads before "4-7": the step's
        // workers and a blocking crew beside them must agree on which groups the step fills.
        groups.retain(|group| !group.firsts.is_empty());
        groups.sort_by_key(|group| group.firsts.first().copied());
        let group = groups.first().map(|first| first.firsts.iter().chain(&first.seconds).copied().collect());
        let mut order: Vec<usize> = groups.iter().flat_map(|group| group.firsts.iter().copied()).collect();
        order.extend(groups.iter().flat_map(|group| group.seconds.iter().copied()));

        Self { order, group: group.unwrap_or_default(), core_of, groups }
    }

    /// The logical CPU the worker numbered `worker` from one is pinned to, when any is known.
    fn of_worker(&self, worker: usize) -> Option<usize> {
        self.order.get(worker % self.order.len().max(1)).copied()
    }

    /// Pins the calling thread, the worker numbered `worker` from one, to its core. The first core is left to the
    /// stepping thread while there are cores enough.
    pub(super) fn pin(&self, worker: usize) {
        let Some(id) = self.of_worker(worker) else {
            return;
        };
        let _ = core_affinity::set_for_current(core_affinity::CoreId { id });
    }

    /// Keeps the calling thread, the stepping thread of a pool of `workers` workers, to the first core's group until
    /// the answer is dropped: to the first core, which [`Self::pin`] leaves to it, and to each of the group's hardware
    /// threads but those beside one another worker is pinned to, on the same core.
    pub(super) fn keep_stepping(&self, workers: usize) -> Kept {
        Kept::to(&self.stepping(workers))
    }

    /// The hardware threads [`Self::keep_stepping`] keeps the stepping thread of `workers` workers to.
    fn stepping(&self, workers: usize) -> Vec<usize> {
        let pinned: Vec<usize> = (1..workers).filter_map(|worker| self.of_worker(worker)).collect();
        let taken: Vec<&String> = pinned.iter().filter_map(|id| self.core_of.get(id)).collect();
        let own = self.order.first();
        self.group
            .iter()
            .copied()
            .filter(|id| own == Some(id) || pinned.contains(id) || !self.is_beside(*id, &taken))
            .collect()
    }

    /// Where a [`crate::pool::BlockingCrew`] beside a pool of `step_workers` workers runs, on this host of
    /// [`thread::available_parallelism`] hardware threads.
    pub(super) fn blocking_layout(&self, step_workers: usize) -> BlockingLayout {
        let parallelism = thread::available_parallelism().map_or(1, NonZeroUsize::get);

        self.blocking_layout_within(step_workers, parallelism)
    }

    /// Where a [`crate::pool::BlockingCrew`] beside a pool of `step_workers` workers runs, on a host of `parallelism`
    /// hardware threads.
    ///
    /// The step's workers fill the fewest groups sharing a last-level cache that hold one core for each. Every group
    /// past those is the crew's, one of its groups for each, on the first hardware thread of each core only, so a
    /// blocking thread never shares a core with another. With no group to spare, the crew takes the cores the step's
    /// workers leave in their last group, the first hardware thread of each, never the sibling of a step worker's
    /// core. With none of those, or no cores known, its threads are left to the host's scheduler: two at the most,
    /// beside a step that fills every core, so blocking work goes on without crowding it; and one for each hardware
    /// thread the step leaves, beside cores unknown.
    fn blocking_layout_within(&self, step_workers: usize, parallelism: usize) -> BlockingLayout {
        if self.groups.is_empty() {
            return vec![BlockingGroup { workers: parallelism.saturating_sub(step_workers).max(1), cpus: Vec::new() }];
        }

        let mut covered = 0;
        let step_groups = self
            .groups
            .iter()
            .take_while(|group| {
                let short = covered < step_workers;
                covered += group.firsts.len();
                short
            })
            .count()
            .max(1);
        let spare = &self.groups[step_groups..];
        if !spare.is_empty() {
            return spare
                .iter()
                .map(|group| BlockingGroup { workers: group.firsts.len(), cpus: group.firsts.clone() })
                .collect();
        }

        let left: Vec<usize> =
            self.groups.iter().flat_map(|group| group.firsts.iter().copied()).skip(step_workers).collect();
        if !left.is_empty() {
            return vec![BlockingGroup { workers: left.len(), cpus: left }];
        }

        vec![BlockingGroup { workers: 2.min(self.order.len().max(1)), cpus: Vec::new() }]
    }

    /// Whether the hardware thread `id` is on one of the cores `taken`.
    fn is_beside(&self, id: usize, taken: &[&String]) -> bool {
        self.core_of.get(&id).is_some_and(|core| taken.contains(&core))
    }
}

/// Keeps the calling thread to the logical CPUs `group`, or leaves it where it is when `group` is empty or the host
/// cannot set affinity.
pub(super) fn keep_to(group: &[usize]) {
    if group.is_empty() {
        return;
    }
    set_affinity(group);
}

/// Sets the calling thread's CPU affinity mask to `group` on Linux.
#[cfg(target_os = "linux")]
fn set_affinity(group: &[usize]) {
    let size = size_of::<libc::cpu_set_t>();
    // SAFETY: a `cpu_set_t` is a plain array of bits, for which all zeroes is the empty set.
    let mut kept: libc::cpu_set_t = unsafe { mem::zeroed() };
    for &cpu in group.iter().filter(|&&cpu| cpu < 8 * size) {
        // SAFETY: `cpu` is within the set, so the bit it sets is one of the set's own.
        unsafe { libc::CPU_SET(cpu, &mut kept) };
    }
    // SAFETY: the set is `size` bytes, and thread 0 is the calling thread.
    let _ = unsafe { libc::sched_setaffinity(0, size, &raw const kept) };
}

/// Leaves the calling thread where it is on a host without Linux CPU affinity sets.
#[cfg(not(target_os = "linux"))]
const fn set_affinity(_group: &[usize]) {}

/// `layout` cut to `most` workers, one at the least: dealt one from each group in turn, so every group keeps a worker
/// while there are as many as groups, each keeping its whole cache's CPUs, and a group left none is dropped.
pub(super) fn capped(layout: &[BlockingGroup], most: usize) -> BlockingLayout {
    let mut left = most.max(1);
    let mut kept: BlockingLayout =
        layout.iter().map(|group| BlockingGroup { workers: 0, cpus: group.cpus.clone() }).collect();
    let deepest = layout.iter().map(|group| group.workers).max().unwrap_or(0);
    for round in 0..deepest {
        for (group, kept) in layout.iter().zip(&mut kept) {
            if left == 0 {
                break;
            }
            if round < group.workers {
                kept.workers += 1;
                left -= 1;
            }
        }
    }
    kept.retain(|group| group.workers > 0);

    kept
}

/// `layout` sized to `count` workers in total, preserving each spare cache group's CPU affinity.
///
/// Deals one worker from each group in turn up to each group's natural core count first (matching [`capped`]), and
/// when `count` exceeds the natural total, deals the remaining workers round-robin across the groups so extra
/// threads still stay off the step workers' cache.
pub fn sized(layout: &[BlockingGroup], count: NonZeroUsize) -> BlockingLayout {
    if layout.is_empty() {
        return vec![BlockingGroup { workers: count.get(), cpus: Vec::new() }];
    }

    let mut left = count.get();
    let mut kept: BlockingLayout =
        layout.iter().map(|group| BlockingGroup { workers: 0, cpus: group.cpus.clone() }).collect();
    let deepest = layout.iter().map(|group| group.workers).max().unwrap_or(0);
    for round in 0..deepest {
        for (group, kept_group) in layout.iter().zip(&mut kept) {
            if left == 0 {
                break;
            }
            if round < group.workers {
                kept_group.workers += 1;
                left -= 1;
            }
        }
    }
    let group_count = kept.len();
    let mut index = 0;
    while left > 0 {
        kept[index].workers += 1;
        left -= 1;
        index = (index + 1) % group_count;
    }
    kept.retain(|group| group.workers > 0);

    kept
}

/// Where the stepping thread was put for as long as a pool lives.
///
/// It is let back onto the cores it could run on before when dropped, so a
/// second pool made on the same thread reads every core of the host, and the
/// thread runs where it did once the engine stops.
pub(super) enum Kept {
    /// Kept to a group of cores, from the cores it could run on before.
    #[cfg(target_os = "linux")]
    Moved { before: libc::cpu_set_t },
    /// Left where it was: no group is known, or the cores it could run on could not be read.
    Left,
}

impl Kept {
    /// Keeps the calling thread to `group`, or leaves it where it is when the group is empty.
    #[cfg(target_os = "linux")]
    fn to(group: &[usize]) -> Self {
        let size = size_of::<libc::cpu_set_t>();
        // SAFETY: a `cpu_set_t` is a plain array of bits, for which all zeroes is the empty set.
        let mut before: libc::cpu_set_t = unsafe { mem::zeroed() };
        // SAFETY: the set is `size` bytes, and thread 0 is the calling thread.
        let read = unsafe { libc::sched_getaffinity(0, size, &raw mut before) };
        let is_known = read == 0;
        if !is_known || group.is_empty() {
            return Self::Left;
        }

        set_affinity(group);

        Self::Moved { before }
    }

    /// Leaves the calling thread where it is, on a host with no group of cores to keep it to.
    #[cfg(not(target_os = "linux"))]
    const fn to(_group: &[usize]) -> Self {
        Self::Left
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Self::Moved { before } = self {
            // SAFETY: the set is as large as the size given, and thread 0 is the calling thread, the one kept.
            let _ = unsafe { libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), &raw const *before) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::num::NonZeroUsize;

    use super::{BlockingGroup, BlockingLayout, CacheGroup, Cores, capped, sized};

    /// A host of `caches` groups of `cores` cores each, of two hardware threads each, numbered as Linux numbers them:
    /// each core's first threads, group by group, then their seconds.
    fn caches(caches: usize, cores: usize) -> Cores {
        let total = caches * cores;
        let groups: Vec<CacheGroup> = (0..caches)
            .map(|cache| {
                let firsts: Vec<usize> = (cache * cores..(cache + 1) * cores).collect();
                let seconds = firsts.iter().map(|first| first + total).collect();
                CacheGroup { firsts, seconds }
            })
            .collect();
        let core_of = (0..2 * total).map(|id| (id, format!("{},{}", id % total, id % total + total))).collect();

        Cores::of_groups(groups, core_of)
    }

    /// A host of `cores` cores of two hardware threads each, sharing one cache.
    fn one_cache(cores: usize) -> Cores {
        caches(1, cores)
    }

    /// A host of one cache shared by 8 cores of two hardware threads each, numbered in pairs, and 16 of one.
    fn hybrid() -> Cores {
        let firsts: Vec<usize> = (0..16).step_by(2).chain(16..32).collect();
        let seconds: Vec<usize> = (1..16).step_by(2).collect();
        let core_of = (0..32)
            .map(|id| {
                let core = if id < 16 {
                    format!("{},{}", id & !1, id | 1)
                } else {
                    id.to_string()
                };
                (id, core)
            })
            .collect();

        Cores::of_groups(vec![CacheGroup { firsts, seconds }], core_of)
    }

    /// The logical CPUs each group of `layout` keeps its workers to.
    fn pinned(layout: &BlockingLayout) -> Vec<Vec<usize>> {
        layout.iter().map(|group| group.cpus.clone()).collect()
    }

    /// Asserts no CPU of `layout` is one a step worker of `workers` is pinned to, or on the same core as one.
    fn keeps_off_the_step(cores: &Cores, workers: usize, layout: &BlockingLayout) {
        let step: Vec<&String> =
            (0..workers).filter_map(|worker| cores.of_worker(worker)).filter_map(|id| cores.core_of.get(&id)).collect();
        for cpu in layout.iter().flat_map(|group| group.cpus.iter().copied()) {
            assert!(!cores.is_beside(cpu, &step), "blocking CPU {cpu} shares a core with a step worker of {workers}");
        }
    }

    #[test]
    fn the_stepping_thread_keeps_its_own_core_when_a_worker_takes_the_thread_beside_it() {
        let cores = one_cache(8);

        // Workers 1 to 15 take every thread but the first, its sibling among them.
        let kept = cores.stepping(16);

        assert!(kept.contains(&0), "kept {kept:?}");
    }

    #[test]
    fn the_stepping_thread_keeps_off_the_threads_beside_the_workers() {
        let cores = one_cache(8);

        // Workers 1 to 3 take threads 1 to 3, whose siblings are 9 to 11.
        let kept = cores.stepping(4);

        assert_eq!(kept, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 13, 14, 15]);
    }

    #[test]
    fn caches_are_ordered_by_their_lowest_cpu_not_by_how_linux_lists_them() {
        // Catches the groups left in the order of their cache's text, "12-15" before "4-7", so the step's second group
        // of workers lands on the cache a blocking crew was handed as spare.
        let group = |first: usize| CacheGroup { firsts: (first..first + 4).collect(), seconds: Vec::new() };
        let cores = Cores::of_groups(vec![group(0), group(12), group(4), group(8)], BTreeMap::new());

        let workers: Vec<Option<usize>> = (0..8).map(|worker| cores.of_worker(worker)).collect();

        assert_eq!(workers, (0..8).map(Some).collect::<Vec<_>>());
        assert_eq!(pinned(&cores.blocking_layout_within(8, 16)), [vec![8, 9, 10, 11], vec![12, 13, 14, 15]]);
    }

    #[test]
    fn a_blocking_crew_takes_every_cache_the_step_leaves_whole_on_four_groups_of_four() {
        // Catches the crew handed a cache a step worker shares, a sibling hardware thread, or a spare cache left out.
        let cores = caches(4, 4);
        let all = [vec![4, 5, 6, 7], vec![8, 9, 10, 11], vec![12, 13, 14, 15]];

        for (workers, expected) in [(1, &all[..]), (4, &all[..]), (8, &all[1..])] {
            let layout = cores.blocking_layout_within(workers, 32);
            assert_eq!(pinned(&layout), expected, "beside {workers} step workers");
            keeps_off_the_step(&cores, workers, &layout);
        }
    }

    #[test]
    fn a_blocking_crew_beside_a_step_on_every_core_is_two_threads_left_to_the_scheduler() {
        // Catches a crew pinned onto the sibling of a step worker's core when the step fills every core.
        let layout = caches(4, 4).blocking_layout_within(16, 32);

        assert_eq!(layout, [BlockingGroup { workers: 2, cpus: Vec::new() }]);
    }

    #[test]
    fn a_blocking_crew_takes_the_second_cache_of_two() {
        let cores = caches(2, 8);

        let layout = cores.blocking_layout_within(4, 32);

        assert_eq!(pinned(&layout), [(8..16).collect::<Vec<_>>()]);
        keeps_off_the_step(&cores, 4, &layout);
    }

    #[test]
    fn a_blocking_crew_takes_the_cores_left_in_the_last_cache_when_none_is_spare() {
        // Catches the cores a step leaves in its last cache left idle, or the crew put on their siblings.
        let cores = caches(2, 8);

        let layout = cores.blocking_layout_within(12, 32);

        assert_eq!(pinned(&layout), [vec![12, 13, 14, 15]]);
        keeps_off_the_step(&cores, 12, &layout);
    }

    #[test]
    fn a_blocking_crew_takes_the_cores_one_cache_leaves_on_their_first_threads() {
        let cores = one_cache(8);

        let layout = cores.blocking_layout_within(4, 16);

        assert_eq!(pinned(&layout), [vec![4, 5, 6, 7]]);
        keeps_off_the_step(&cores, 4, &layout);
    }

    #[test]
    fn a_blocking_crew_on_a_hybrid_host_takes_the_performance_cores_the_step_leaves_and_every_efficiency_core() {
        // Catches the crew put on a performance core's second thread, beside a step worker or another blocking thread.
        let cores = hybrid();

        let layout = cores.blocking_layout_within(4, 24);

        let expected: Vec<usize> = [8, 10, 12, 14].into_iter().chain(16..32).collect();
        assert_eq!(pinned(&layout), [expected]);
        keeps_off_the_step(&cores, 4, &layout);
    }

    #[test]
    fn a_blocking_crew_beside_unknown_cores_takes_the_threads_the_step_leaves_one_at_the_least() {
        let cores = Cores::of_groups(Vec::new(), BTreeMap::new());

        let lengths: Vec<Vec<usize>> = [(4, 16), (8, 4)]
            .into_iter()
            .map(|(workers, parallelism)| {
                cores.blocking_layout_within(workers, parallelism).iter().map(|group| group.workers).collect()
            })
            .collect();

        assert_eq!(lengths, [vec![12], vec![1]]);
        assert!(cores.blocking_layout_within(4, 16).iter().all(|group| group.cpus.is_empty()));
    }

    #[test]
    fn a_capped_layout_keeps_a_worker_in_each_group_before_a_second_in_any() {
        // Catches a cap that fills the first group and drops the rest, losing their caches, or trims a group's CPUs.
        let layout: BlockingLayout = vec![
            BlockingGroup { workers: 3, cpus: vec![4, 5, 6] },
            BlockingGroup { workers: 3, cpus: vec![8, 9, 10] },
            BlockingGroup { workers: 1, cpus: vec![12] },
        ];

        let cuts: Vec<Vec<(usize, Vec<usize>)>> = [2, 4, 0]
            .into_iter()
            .map(|most| capped(&layout, most).into_iter().map(|group| (group.workers, group.cpus)).collect())
            .collect();

        assert_eq!(
            cuts,
            [
                vec![(1, vec![4, 5, 6]), (1, vec![8, 9, 10])],
                vec![(2, vec![4, 5, 6]), (1, vec![8, 9, 10]), (1, vec![12])],
                vec![(1, vec![4, 5, 6])],
            ]
        );
    }

    #[test]
    fn a_sized_layout_scales_down_and_up_while_keeping_every_group_off_the_step() {
        // Catches an explicit blocking-worker count that truncates to physical cores when asked for more, or drops
        // spare cache groups when scaling down, or spills onto step workers' cores.
        let cores = caches(4, 4);
        let natural = cores.blocking_layout_within(4, 32);

        let smaller = sized(&natural, NonZeroUsize::new(6).expect("6 is non-zero"));
        let exact = sized(&natural, NonZeroUsize::new(12).expect("12 is non-zero"));
        let larger = sized(&natural, NonZeroUsize::new(18).expect("18 is non-zero"));

        assert_eq!(smaller.iter().map(|group| group.workers).collect::<Vec<_>>(), [2, 2, 2]);
        assert_eq!(exact.iter().map(|group| group.workers).collect::<Vec<_>>(), [4, 4, 4]);
        assert_eq!(larger.iter().map(|group| group.workers).collect::<Vec<_>>(), [6, 6, 6]);
        keeps_off_the_step(&cores, 4, &smaller);
        keeps_off_the_step(&cores, 4, &exact);
        keeps_off_the_step(&cores, 4, &larger);
    }
}
