//! The reorder planner (`docs/plans/reorder-in-music.md` §3): which range
//! moves put a playlist in a new order. Pure: nothing here reads or sends.
//!
//! Music 1.5.6 moves entries only to the end of their playlist, and moves a
//! contiguous run of them in one event, keeping its order (reorder spikes
//! R10, R12). A plan is a list of such moves.

use std::collections::{HashMap, VecDeque};

/// One `move (tracks first+1 thru last+1 of P) to end of P`: 0-based and
/// inclusive, in the sequence as it is when this move is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeMove {
    pub first: usize,
    pub last: usize,
}

/// Applies one move to a sequence: the run `first..=last` goes to the end.
pub fn apply<T>(seq: &mut Vec<T>, m: RangeMove) {
    let moved: Vec<T> = seq.drain(m.first..=m.last).collect();
    seq.extend(moved);
}

/// The target's blocks: maximal runs that are already contiguous and in order
/// now, as (current start, length), in target order.
fn blocks(perm: &[usize]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &from in perm {
        match out.last_mut() {
            Some((start, len)) if *start + *len == from => *len += 1,
            _ => out.push((from, 1)),
        }
    }
    out
}

/// How many blocks, from the first, start at increasing places now: they
/// stay where they are.
fn in_order_prefix(blocks: &[(usize, usize)]) -> usize {
    blocks.windows(2).take_while(|w| w[0].0 < w[1].0).count() + usize::from(!blocks.is_empty())
}

/// The number of blocks (m) and of blocks in the in-order prefix (t): the plan
/// sends at most m − t moves.
#[must_use]
pub fn shape(perm: &[usize]) -> (usize, usize) {
    let blocks = blocks(perm);
    (blocks.len(), in_order_prefix(&blocks))
}

/// Whether `perm` is a permutation of `0..n`.
#[must_use]
pub fn is_permutation(perm: &[usize]) -> bool {
    let mut seen = vec![false; perm.len()];
    perm.iter().all(|&i| i < seen.len() && !std::mem::replace(&mut seen[i], true))
}

/// The moves that take the current order to the target, where target place
/// k takes current item `perm[k]`; None when `perm` is not a permutation of
/// `0..n`.
///
/// The blocks after the in-order prefix go to the end one after another,
/// each from where the moves before it left it; blocks that sit side by side
/// at that moment go in one move, and planning stops once the order is the
/// target. Every block not yet moved is still one run, so every move is a
/// valid range, and what stays reads as the prefix's blocks in order.
#[must_use]
pub fn plan(perm: &[usize]) -> Option<Vec<RangeMove>> {
    if !is_permutation(perm) {
        return None;
    }
    let blocks = blocks(perm);
    // The sequence of current items as the moves so far left it.
    let mut seq: Vec<usize> = (0..perm.len()).collect();
    let mut moves = Vec::new();
    let mut next = in_order_prefix(&blocks);
    while next < blocks.len() && seq != perm {
        let (start, len) = blocks[next];
        // Every item is in `seq`: perm is a permutation.
        let first = seq.iter().position(|&i| i == start)?;
        let mut last = first + len - 1;
        next += 1;
        // The blocks to move next, when they follow this one right now.
        while let Some(&(start, len)) = blocks.get(next) {
            if seq.get(last + 1) != Some(&start) {
                break;
            }
            last += len;
            next += 1;
        }
        let m = RangeMove { first, last };
        apply(&mut seq, m);
        moves.push(m);
    }
    Some(moves)
}

/// The permutation that takes `current` to `target`, matching copies of a
/// track in order (the k-th copy in the target is the k-th now), or None when
/// the two do not hold the same tracks.
#[must_use]
pub fn permutation(current: &[u64], target: &[u64]) -> Option<Vec<usize>> {
    if current.len() != target.len() {
        return None;
    }
    let mut at: HashMap<u64, VecDeque<usize>> = HashMap::new();
    for (i, track) in current.iter().enumerate() {
        at.entry(*track).or_default().push_back(i);
    }
    target.iter().map(|track| at.get_mut(track)?.pop_front()).collect()
}

/// [`permutation`] with the last `places.len()` entries of `current` (those
/// appended) put at `places` in `target`, ascending, one each, and the rest
/// matched in order: an Undo of a Remove puts each copy of a track back where
/// that copy was, not where the k-th copy was.
#[must_use]
pub fn permutation_placing(current: &[u64], target: &[u64], places: &[u32]) -> Option<Vec<usize>> {
    let kept = current.len().checked_sub(places.len())?;
    if current.len() != target.len() {
        return None;
    }
    let mut perm: Vec<Option<usize>> = vec![None; target.len()];
    for (i, &place) in places.iter().enumerate() {
        let slot = perm.get_mut(place as usize)?;
        if slot.is_some() || target[place as usize] != current[kept + i] {
            return None;
        }
        *slot = Some(kept + i);
    }
    let rest: Vec<usize> = (0..target.len()).filter(|&k| perm[k].is_none()).collect();
    let rest_tracks: Vec<u64> = rest.iter().map(|&k| target[k]).collect();
    for (k, i) in rest.into_iter().zip(permutation(&current[..kept], &rest_tracks)?) {
        perm[k] = Some(i);
    }
    perm.into_iter().collect()
}

/// Whether `perm` is one lift-and-insert: some entries lifted out and put
/// down together as one run, in their old order, the rest keeping theirs.
/// Every drag in a list shown in Music's order is one; a list sorted by a
/// column generally is not, so a sorted view is never written as a re-sort.
#[must_use]
pub fn lift_and_insert(perm: &[usize]) -> bool {
    let n = perm.len();
    if n == 0 {
        return true;
    }
    let up = |i: usize| perm[i] < perm[i + 1];
    // perm[..a] is increasing exactly when a <= prefix_up, and perm[b..]
    // exactly when b >= suffix_from.
    let prefix_up = (0..n).take_while(|&i| i == 0 || up(i - 1)).count();
    let suffix_from = n - 1 - (1..n).rev().take_while(|&i| up(i - 1)).count();
    // The end of the increasing run that starts at each place (n at n).
    let mut run_end = vec![n; n + 1];
    for i in (0..n - 1).rev() {
        run_end[i] = if up(i) { run_end[i + 1] } else { i + 1 };
    }
    // The lifted run is perm[a..b], increasing itself, the rest increasing
    // around it. The rest's join, perm[a - 1] < perm[b], is likeliest at the
    // longest run, as perm[b..] increases with b.
    (0..=prefix_up).any(|a| {
        let b = run_end[a];
        b >= a.max(suffix_from) && (a == 0 || b == n || perm[a - 1] < perm[b])
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::cast_possible_truncation)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The repo's small deterministic generator (as in `music_firewall.rs`).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn shuffle<T>(&mut self, v: &mut [T]) {
            for i in (1..v.len()).rev() {
                v.swap(i, self.below(i + 1));
            }
        }
    }

    /// Runs the plan on `0..n` and checks every move is a valid range and
    /// the result is the target. Answers the number of moves.
    fn check(perm: &[usize]) -> usize {
        let moves = plan(perm).unwrap();
        let mut seq: Vec<usize> = (0..perm.len()).collect();
        for m in &moves {
            assert!(m.first <= m.last && m.last < perm.len(), "{m:?} out of 0..{}", perm.len());
            assert!(m.last != perm.len() - 1, "{m:?} is at the end already: it changes nothing");
            apply(&mut seq, *m);
        }
        assert_eq!(seq, perm, "{moves:?}");
        let (m, t) = shape(perm);
        assert!(moves.len() <= m - t, "{} moves for m {m}, t {t}", moves.len());
        moves.len()
    }

    /// A drag: the items at `lifted` (sorted) put down together before the
    /// stayer at `at` of the rest (or at the end).
    fn drag(n: usize, lifted: &[usize], at: usize) -> Vec<usize> {
        let set: HashSet<usize> = lifted.iter().copied().collect();
        let mut rest: Vec<usize> = (0..n).filter(|i| !set.contains(i)).collect();
        let at = at.min(rest.len());
        rest.splice(at..at, lifted.iter().copied());
        rest
    }

    fn inverse(perm: &[usize]) -> Vec<usize> {
        let mut inv = vec![0; perm.len()];
        for (k, &i) in perm.iter().enumerate() {
            inv[i] = k;
        }
        inv
    }

    /// The runs of `lifted` (sorted): how many separate blocks were picked.
    fn runs(lifted: &[usize]) -> usize {
        lifted.windows(2).filter(|w| w[1] != w[0] + 1).count() + usize::from(!lifted.is_empty())
    }

    #[test]
    fn random_permutations_are_planned_exactly_within_their_bound() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for n in (0..=40).chain([905, 905, 905]) {
            for _ in 0..if n > 40 { 1 } else { 200 } {
                let mut perm: Vec<usize> = (0..n).collect();
                rng.shuffle(&mut perm);
                check(&perm);
            }
        }
    }

    #[test]
    fn one_block_dragged_anywhere_takes_at_most_two_moves_and_so_does_its_undo() {
        for n in 1..=30 {
            for first in 0..n {
                for len in 1..=(n - first).min(4) {
                    let lifted: Vec<usize> = (first..first + len).collect();
                    for at in 0..=(n - len) {
                        let perm = drag(n, &lifted, at);
                        assert!(check(&perm) <= 2, "{perm:?}");
                        assert!(check(&inverse(&perm)) <= 2, "undo of {perm:?}");
                        assert!(lift_and_insert(&perm), "{perm:?}");
                    }
                }
            }
        }
        // To the very bottom is one move; the identity is none.
        assert_eq!(check(&drag(9, &[2], 8)), 1);
        assert_eq!(check(&(0..9).collect::<Vec<_>>()), 0);
        assert_eq!(plan(&[]), Some(vec![]));
        // Not a permutation: no plan.
        assert_eq!(plan(&[0, 0]), None);
        assert_eq!(plan(&[1, 2]), None);
        // HOUSE-sized: a song to the top and one to the bottom.
        let n = 905;
        assert_eq!(check(&drag(n, &[500], 0)), 2);
        assert_eq!(check(&drag(n, &[500], n)), 1);
    }

    #[test]
    fn a_drag_of_k_runs_takes_at_most_k_plus_one_moves_from_one_side_and_2k_plus_one_from_both() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        for _ in 0..20_000 {
            let n = 2 + rng.below(40);
            let mut lifted: Vec<usize> = (0..n).filter(|_| rng.below(4) == 0).collect();
            if lifted.is_empty() || lifted.len() == n {
                continue;
            }
            lifted.sort_unstable();
            let rest = n - lifted.len();
            let at = rng.below(rest + 1);
            let perm = drag(n, &lifted, at);
            let k = runs(&lifted);
            // The drop point among the rest, as a place in the current order.
            let stayers: Vec<usize> = (0..n).filter(|i| !lifted.contains(i)).collect();
            let place = stayers.get(at).copied().unwrap_or(n);
            let one_side = lifted.iter().all(|&i| i < place) || lifted.iter().all(|&i| i >= place);
            let moves = check(&perm);
            let bound = if one_side { k + 1 } else { 2 * k + 1 };
            assert!(moves <= bound, "{moves} moves for {k} runs ({}) {perm:?}", if one_side { "one side" } else { "both sides" });
            assert!(lift_and_insert(&perm), "{perm:?}");
        }
    }

    #[test]
    fn copies_are_matched_in_order_and_the_r12_spike_is_planned_exactly() {
        let mut rng = Rng(0xA076_1D64_78BD_642F);
        for _ in 0..5_000 {
            let n = rng.below(30);
            let current: Vec<u64> = (0..n).map(|_| rng.below(3) as u64).collect();
            let mut target = current.clone();
            rng.shuffle(&mut target);
            let perm = permutation(&current, &target).unwrap();
            let mut seq = current.clone();
            for m in plan(&perm).unwrap() {
                apply(&mut seq, m);
            }
            assert_eq!(seq, target);
        }
        assert_eq!(permutation(&[1, 2, 2], &[2, 1, 1]), None);
        assert_eq!(permutation(&[1, 2], &[1, 2, 2]), None);
        // Copies keep their order: the first 2 now is the first 2 after.
        assert_eq!(permutation(&[2, 1, 2], &[1, 2, 2]), Some(vec![1, 0, 2]));
        // R12: x5 of x1…x7 to the top was `1 thru 4`, then `2 thru 3`.
        let x5_top = drag(7, &[4], 0);
        assert_eq!(plan(&x5_top).unwrap(), [RangeMove { first: 0, last: 3 }, RangeMove { first: 1, last: 2 }]);
    }

    /// Every range move of `seq` to the end.
    fn neighbours(seq: &[usize]) -> impl Iterator<Item = Vec<usize>> + '_ {
        let n = seq.len();
        (0..n).flat_map(move |first| {
            (first..n).map(move |last| {
                let mut next = seq.to_vec();
                apply(&mut next, RangeMove { first, last });
                next
            })
        })
    }

    /// The fewest range moves from `0..n` to every order, by breadth-first search.
    fn optimum(n: usize) -> HashMap<Vec<usize>, usize> {
        let start: Vec<usize> = (0..n).collect();
        let mut seen = HashMap::from([(start.clone(), 0)]);
        let mut queue = VecDeque::from([start]);
        while let Some(seq) = queue.pop_front() {
            let d = seen[&seq];
            for next in neighbours(&seq) {
                if !seen.contains_key(&next) {
                    seen.insert(next.clone(), d + 1);
                    queue.push_back(next);
                }
            }
        }
        seen
    }

    #[test]
    fn against_every_order_of_up_to_seven_one_block_drags_are_optimal() {
        for n in 0..=7 {
            let best = optimum(n);
            assert_eq!(best.len(), (1..=n).product::<usize>(), "every order is reachable");
            // Never more than twice the fewest (a check that it doesn't regress).
            for (perm, fewest) in &best {
                assert!(check(perm) <= 2 * fewest, "{perm:?}: {} moves, {fewest} at best", check(perm));
            }
            for first in 0..n {
                for len in 1..=(n - first) {
                    let lifted: Vec<usize> = (first..first + len).collect();
                    for at in 0..=(n - len) {
                        let perm = drag(n, &lifted, at);
                        assert_eq!(plan(&perm).unwrap().len(), best[&perm], "{perm:?}");
                    }
                }
            }
        }
    }

    /// The definition, tried every way: some run perm[a..b] increasing, the
    /// rest increasing.
    fn lift_and_insert_slowly(perm: &[usize]) -> bool {
        let up = |s: &[usize]| s.windows(2).all(|w| w[0] < w[1]);
        let n = perm.len();
        (0..=n).any(|a| {
            (a..=n).any(|b| {
                let rest: Vec<usize> = perm[..a].iter().chain(&perm[b..]).copied().collect();
                up(&perm[a..b]) && up(&rest)
            })
        })
    }

    fn all_orders(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![vec![]];
        }
        all_orders(n - 1)
            .into_iter()
            .flat_map(|p| (0..n).map(move |at| {
                let mut q = p.clone();
                q.insert(at, n - 1);
                q
            }))
            .collect()
    }

    #[test]
    fn lift_and_insert_is_exactly_its_definition_and_refuses_a_sort() {
        for n in 0..=7 {
            for perm in all_orders(n) {
                assert_eq!(lift_and_insert(&perm), lift_and_insert_slowly(&perm), "{perm:?}");
            }
        }
        // A list sorted by a column: reversed, or interleaved.
        assert!(!lift_and_insert(&[2, 1, 0]));
        assert!(lift_and_insert(&[1, 0, 3, 2]), "rows 0 and 3 put down between 1 and 2");
        assert!(!lift_and_insert(&[1, 0, 3, 2, 5, 4]));
        assert!(!lift_and_insert(&(0..905).rev().collect::<Vec<_>>()));
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        let mut shuffled: Vec<usize> = (0..50).collect();
        rng.shuffle(&mut shuffled);
        assert!(!lift_and_insert(&shuffled));
    }

    #[test]
    fn placing_puts_each_appended_copy_at_its_place_and_matches_the_rest_in_order() {
        // [x, T, y, z, T] with the first T removed: [x, y, z, T] plus T.
        let current = [1, 3, 4, 2, 2];
        let target = [1, 2, 3, 4, 2];
        assert_eq!(permutation_placing(&current, &target, &[1]), Some(vec![0, 4, 1, 2, 3]));
        assert_eq!(permutation(&current, &target), Some(vec![0, 3, 1, 2, 4]), "copies in order would swap them");
        assert_eq!(permutation_placing(&current, &target, &[]), permutation(&current, &target));
        // A place that holds another track, twice the same place, or out of range.
        assert_eq!(permutation_placing(&current, &target, &[0]), None);
        assert_eq!(permutation_placing(&[1, 2, 2], &[2, 1, 2], &[0, 0]), None);
        assert_eq!(permutation_placing(&current, &target, &[9]), None);
        let perm = permutation_placing(&current, &target, &[1]).unwrap();
        assert!(is_permutation(&perm));
        let mut seq = current.to_vec();
        for m in plan(&perm).unwrap() {
            apply(&mut seq, m);
        }
        assert_eq!(seq, target);
    }
}
