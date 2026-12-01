//! Conservative selection policy; native code must revalidate every selected process.
use std::collections::BTreeSet;

pub(super) const GRACE_MS: u64 = 120_000;
pub(super) const MAX_BATCH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Identity {
    pub pid: u32,
    pub created: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Candidate {
    pub identity: Identity,
    pub visible: bool,
    pub age_ms: u64,
}

pub(super) fn select(rows: &[Candidate], previous: &BTreeSet<Identity>) -> Vec<Identity> {
    if rows.len() < 3 || rows.iter().filter(|r| !r.visible).count() < 2 {
        return Vec::new();
    }
    // Retain the newest verified instance even when every window has disappeared.
    let newest = rows
        .iter()
        .map(|r| r.identity)
        .max_by_key(|id| (id.created, id.pid));
    let mut selected: Vec<_> = rows
        .iter()
        .filter(|r| {
            !r.visible
                && r.age_ms >= GRACE_MS
                && Some(r.identity) != newest
                && previous.contains(&r.identity)
        })
        .map(|r| r.identity)
        .collect();
    selected.sort_by_key(|id| (id.created, id.pid));
    selected.truncate(MAX_BATCH);
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(pid: u32, visible: bool, age_ms: u64) -> Candidate {
        Candidate {
            identity: Identity {
                pid,
                created: pid as u64,
            },
            visible,
            age_ms,
        }
    }
    fn seen(rows: &[Candidate]) -> BTreeSet<Identity> {
        rows.iter().map(|r| r.identity).collect()
    }
    #[test]
    fn taskmgr_guard_retains_all_visible_windows_and_one_instance() {
        let rows = vec![
            row(1, false, GRACE_MS),
            row(2, false, GRACE_MS),
            row(3, true, GRACE_MS),
            row(4, true, GRACE_MS),
            row(5, false, GRACE_MS),
        ];
        assert_eq!(
            select(&rows, &seen(&rows)),
            vec![rows[0].identity, rows[1].identity]
        );
        let hidden = vec![
            row(1, false, GRACE_MS),
            row(2, false, GRACE_MS),
            row(3, false, GRACE_MS),
        ];
        assert_eq!(select(&hidden, &seen(&hidden)).len(), 2);
    }
    #[test]
    fn taskmgr_guard_requires_repeated_observation_and_startup_grace() {
        let rows = vec![
            row(1, false, GRACE_MS - 1),
            row(2, false, GRACE_MS),
            row(3, false, GRACE_MS),
        ];
        assert!(select(&rows, &BTreeSet::new()).is_empty());
        let mut previous = seen(&rows);
        previous.remove(&rows[1].identity);
        assert!(select(&rows, &previous).is_empty());
        previous.insert(Identity {
            pid: 2,
            created: 999,
        });
        assert!(
            select(&rows, &previous).is_empty(),
            "a reused PID is not the same process"
        );
    }
    #[test]
    fn taskmgr_guard_does_not_touch_one_or_two_instances_and_bounds_a_sweep() {
        for n in 0..3 {
            let rows: Vec<_> = (1..=n).map(|p| row(p, false, GRACE_MS)).collect();
            assert!(select(&rows, &seen(&rows)).is_empty());
        }
        let rows: Vec<_> = (1..=63).map(|p| row(p, false, GRACE_MS)).collect();
        assert_eq!(select(&rows, &seen(&rows)).len(), MAX_BATCH);
    }
}
