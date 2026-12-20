// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/diff/src/com/intellij/util/diff/Diff.kt
// - platform/util/diff/src/com/intellij/util/diff/Reindexer.kt
// - platform/util/diff/src/com/intellij/util/diff/MyersLCS.kt
// - platform/util/diff/src/com/intellij/util/diff/PatienceIntLCS.kt
// - platform/util/diff/src/com/intellij/util/diff/UniqueLCS.kt
// - platform/util/diff/src/com/intellij/util/diff/BitSet.kt
// - platform/util/diff/src/com/intellij/util/diff/LCSBuilder.kt
// - platform/util/diff/src/com/intellij/util/diff/DiffConfig.kt
// - platform/util/diff/src/com/intellij/diff/util/Enumerator.kt

//! The longest common subsequence of two sequences (`com.intellij.util.diff.Diff`): their common
//! ends trimmed, the elements one side lacks discarded, then Myers' O(ND) algorithm with a
//! threshold, falling back to patience diff.

use std::collections::HashMap;
use std::hash::Hash;

/// `DiffConfig.USE_PATIENCE_ALG`.
const USE_PATIENCE_ALG: bool = false;
/// `DiffConfig.DELTA_THRESHOLD_SIZE`.
const DELTA_THRESHOLD_SIZE: usize = 20000;

/// `FilesTooBigForDiffException`: the sequences differ more than the algorithm takes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilesTooBig;

/// An edit of the script (`Diff.Change`): `deleted` elements from `line0` of the first sequence
/// replaced by `inserted` ones from `line1` of the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub line0: usize,
    pub line1: usize,
    pub deleted: usize,
    pub inserted: usize,
}

/// `BitSet` as the algorithms use it: a bit past its end reads false, and setting one grows it.
#[derive(Clone, Debug, Default)]
pub(crate) struct BitSet {
    bits: Vec<bool>,
}

impl BitSet {
    pub(crate) fn new(size: usize) -> Self {
        Self { bits: vec![false; size] }
    }

    pub(crate) fn get(&self, index: usize) -> bool {
        self.bits.get(index).copied().unwrap_or(false)
    }

    pub(crate) fn set(&mut self, index: usize, value: bool) {
        if index >= self.bits.len() {
            self.bits.resize(index + 1, false);
        }
        self.bits[index] = value;
    }

    /// Sets `[from, to)` to `value`; an empty range changes nothing.
    pub(crate) fn set_range(&mut self, from: usize, to: usize, value: bool) {
        if from >= to {
            return;
        }
        if to > self.bits.len() {
            self.bits.resize(to, false);
        }
        self.bits[from..to].fill(value);
    }
}

/// `LCSBuilder`.
trait LcsBuilder {
    fn add_equal(&mut self, length: usize);
    fn add_change(&mut self, first: usize, second: usize);
}

/// `Diff.ChangeBuilder`: the edits in order, from `start_shift` on.
struct ChangeBuilder {
    index1: usize,
    index2: usize,
    changes: Vec<Change>,
}

impl ChangeBuilder {
    fn new(start_shift: usize) -> Self {
        Self { index1: start_shift, index2: start_shift, changes: Vec::new() }
    }
}

impl LcsBuilder for ChangeBuilder {
    fn add_change(&mut self, first: usize, second: usize) {
        self.changes.push(Change { line0: self.index1, line1: self.index2, deleted: first, inserted: second });
        self.index1 += first;
        self.index2 += second;
    }

    fn add_equal(&mut self, length: usize) {
        self.index1 += length;
        self.index2 += length;
    }
}

/// `Diff.buildChanges(Array<T>, Array<T>)`: the elements enumerated (`Enumerator`, equal ones the
/// same number, from 1), then compared as numbers.
pub(crate) fn build_changes<'a, T: Eq + Hash>(objects1: &'a [T], objects2: &'a [T]) -> Result<Vec<Change>, FilesTooBig> {
    let start_shift = start_shift(objects1, objects2);
    let end_cut = end_cut(objects1, objects2, start_shift);
    if let Some(changes) = build_changes_fast(objects1.len(), objects2.len(), start_shift, end_cut) {
        return Ok(changes);
    }
    let mut numbers: HashMap<&'a T, i32> = HashMap::new();
    let mut enumerate = |objects: &'a [T]| -> Vec<i32> {
        let mut ints = Vec::with_capacity(objects.len() - start_shift - end_cut);
        for object in &objects[start_shift..objects.len() - end_cut] {
            let next = numbers.len() as i32 + 1;
            ints.push(*numbers.entry(object).or_insert(next));
        }
        ints
    };
    let ints1 = enumerate(objects1);
    let ints2 = enumerate(objects2);
    do_build_changes(&ints1, &ints2, ChangeBuilder::new(start_shift))
}

/// `Diff.buildChanges(IntArray, IntArray)`.
pub(crate) fn build_changes_ints(array1: &[i32], array2: &[i32]) -> Result<Vec<Change>, FilesTooBig> {
    let start_shift = start_shift(array1, array2);
    let end_cut = end_cut(array1, array2, start_shift);
    if let Some(changes) = build_changes_fast(array1.len(), array2.len(), start_shift, end_cut) {
        return Ok(changes);
    }
    let ints1 = &array1[start_shift..array1.len() - end_cut];
    let ints2 = &array2[start_shift..array2.len() - end_cut];
    do_build_changes(ints1, ints2, ChangeBuilder::new(start_shift))
}

/// `doBuildChangesFast`: when one trimmed side is empty, the other is the one change.
fn build_changes_fast(length1: usize, length2: usize, start_shift: usize, end_cut: usize) -> Option<Vec<Change>> {
    let trimmed1 = length1 - start_shift - end_cut;
    let trimmed2 = length2 - start_shift - end_cut;
    if trimmed1 != 0 && trimmed2 != 0 {
        return None;
    }
    Some(if trimmed1 != 0 || trimmed2 != 0 {
        vec![Change { line0: start_shift, line1: start_shift, deleted: trimmed1, inserted: trimmed2 }]
    } else {
        Vec::new()
    })
}

fn do_build_changes(ints1: &[i32], ints2: &[i32], mut builder: ChangeBuilder) -> Result<Vec<Change>, FilesTooBig> {
    // Discard unique elements, that have no chance to be matched.
    let mut reindexer = Reindexer::default();
    let [discarded1, discarded2] = reindexer.discard_unique(ints1, ints2);
    if discarded1.is_empty() && discarded2.is_empty() {
        builder.add_change(ints1.len(), ints2.len());
        return Ok(builder.changes);
    }
    let changes = if USE_PATIENCE_ALG {
        let mut patience = PatienceIntLcs::new(&discarded1, &discarded2);
        patience.execute(false)?;
        patience.changes()
    } else {
        let mut myers = MyersLcs::new(&discarded1, &discarded2, 0, discarded1.len(), 0, discarded2.len(), None);
        match myers.execute_with_threshold() {
            Ok(()) => myers.changes(),
            Err(FilesTooBig) => {
                let mut patience = PatienceIntLcs::new(&discarded1, &discarded2);
                patience.execute(true)?;
                patience.changes()
            }
        }
    };
    reindexer.reindex(&changes, &mut builder);
    Ok(builder.changes)
}

fn start_shift<T: PartialEq>(o1: &[T], o2: &[T]) -> usize {
    o1.iter().zip(o2).take_while(|(a, b)| a == b).count()
}

fn end_cut<T: PartialEq>(o1: &[T], o2: &[T], start_shift: usize) -> usize {
    let size = o1.len().min(o2.len()) - start_shift;
    (0..size).take_while(|&i| o1[o1.len() - i - 1] == o2[o2.len() - i - 1]).count()
}

/// `Reindexer`: drops the elements the other side lacks, and maps the changes found on what
/// remains back to the whole sequences.
#[derive(Default)]
struct Reindexer {
    old_indices: [Vec<usize>; 2],
    original_lengths: [usize; 2],
    discarded_lengths: [usize; 2],
}

impl Reindexer {
    fn discard_unique(&mut self, ints1: &[i32], ints2: &[i32]) -> [Vec<i32>; 2] {
        let discarded1 = self.discard(ints2, ints1, 0);
        let discarded2 = self.discard(&discarded1, ints2, 1);
        [discarded1, discarded2]
    }

    fn discard(&mut self, needed: &[i32], to_discard: &[i32], array_index: usize) -> Vec<i32> {
        self.original_lengths[array_index] = to_discard.len();
        let mut sorted = needed.to_vec();
        sorted.sort_unstable();
        let mut discarded = Vec::with_capacity(to_discard.len());
        let mut old_indices = Vec::with_capacity(to_discard.len());
        for (i, &index) in to_discard.iter().enumerate() {
            if sorted.binary_search(&index).is_ok() {
                discarded.push(index);
                old_indices.push(i);
            }
        }
        self.old_indices[array_index] = old_indices;
        self.discarded_lengths[array_index] = discarded.len();
        discarded
    }

    fn reindex(&self, discarded_changes: &[BitSet; 2], builder: &mut impl LcsBuilder) {
        let [length1, length2] = self.original_lengths;
        let (changes1, changes2) = if self.discarded_lengths == self.original_lengths {
            (discarded_changes[0].clone(), discarded_changes[1].clone())
        } else {
            let mut changes1 = BitSet::new(length1);
            let mut changes2 = BitSet::new(length2);
            let (mut x, mut y) = (0, 0);
            let [discarded1, discarded2] = self.discarded_lengths;
            let [old1, old2] = [&self.old_indices[0], &self.old_indices[1]];
            while x < discarded1 || y < discarded2 {
                if (x < discarded1 && y < discarded2) && !discarded_changes[0].get(x) && !discarded_changes[1].get(y) {
                    x = increment(old1, x, &mut changes1, length1);
                    y = increment(old2, y, &mut changes2, length2);
                } else if discarded_changes[0].get(x) {
                    changes1.set(old1[x], true);
                    x = increment(old1, x, &mut changes1, length1);
                } else if discarded_changes[1].get(y) {
                    changes2.set(old2[y], true);
                    y = increment(old2, y, &mut changes2, length2);
                }
            }
            if discarded1 == 0 {
                changes1.set_range(0, length1, true);
            } else {
                changes1.set_range(0, old1[0], true);
            }
            if discarded2 == 0 {
                changes2.set_range(0, length2, true);
            } else {
                changes2.set_range(0, old2[0], true);
            }
            (changes1, changes2)
        };

        let (mut x, mut y) = (0, 0);
        while x < length1 && y < length2 {
            let start_x = x;
            while x < length1 && y < length2 && !changes1.get(x) && !changes2.get(y) {
                x += 1;
                y += 1;
            }
            if x > start_x {
                builder.add_equal(x - start_x);
            }
            let (mut dx, mut dy) = (0, 0);
            while x < length1 && changes1.get(x) {
                dx += 1;
                x += 1;
            }
            while y < length2 && changes2.get(y) {
                dy += 1;
                y += 1;
            }
            if dx != 0 || dy != 0 {
                builder.add_change(dx, dy);
            }
        }
        if x != length1 || y != length2 {
            builder.add_change(length1 - x, length2 - y);
        }
    }
}

/// `Reindexer.increment`: the elements discarded between this kept one and the next are changes.
fn increment(indexes: &[usize], i: usize, set: &mut BitSet, length: usize) -> usize {
    if i + 1 < indexes.len() {
        set.set_range(indexes[i] + 1, indexes[i + 1], true);
    } else {
        set.set_range(indexes[i] + 1, length, true);
    }
    i + 1
}

/// `MyersLCS`: E. W. Myers' O(ND) algorithm, in O(N) memory, over `first[start1..start1 +
/// count1]` and `second[start2..start2 + count2]`, marking the unmatched elements.
struct MyersLcs<'a> {
    first: &'a [i32],
    second: &'a [i32],
    start1: usize,
    count1: usize,
    start2: usize,
    count2: usize,
    changes: [BitSet; 2],
    forward: Vec<isize>,
    backward: Vec<isize>,
}

impl<'a> MyersLcs<'a> {
    fn new(
        first: &'a [i32],
        second: &'a [i32],
        start1: usize,
        count1: usize,
        start2: usize,
        count2: usize,
        changes: Option<[BitSet; 2]>,
    ) -> Self {
        let mut changes = changes.unwrap_or_else(|| [BitSet::new(first.len()), BitSet::new(second.len())]);
        changes[0].set_range(start1, start1 + count1, true);
        changes[1].set_range(start2, start2 + count2, true);
        let total = count1 + count2;
        Self { first, second, start1, count1, start2, count2, changes, forward: vec![0; total + 1], backward: vec![0; total + 1] }
    }

    /// `executeLinear`: D bound by `20000 + 10 * sqrt(N)`, never failing.
    fn execute_linear(&mut self) {
        let threshold = 20000 + 10 * ((self.count1 + self.count2) as f64).sqrt() as usize;
        let _ = self.execute_bounded(threshold, false);
    }

    /// `executeWithThreshold`: fails past the threshold.
    fn execute_with_threshold(&mut self) -> Result<(), FilesTooBig> {
        let threshold = (20000 + 10 * ((self.count1 + self.count2) as f64).sqrt() as usize).max(DELTA_THRESHOLD_SIZE);
        self.execute_bounded(threshold, true)
    }

    fn execute_bounded(&mut self, threshold: usize, throw: bool) -> Result<(), FilesTooBig> {
        if self.count1 == 0 || self.count2 == 0 {
            return Ok(());
        }
        let estimate = threshold.min(self.count1 + self.count2);
        self.execute(0, self.count1 as isize, 0, self.count2 as isize, estimate as isize, throw)
    }

    /// LCS(old[old_start, old_end), new[new_start, new_end)).
    fn execute(
        &mut self,
        old_start: isize,
        old_end: isize,
        new_start: isize,
        new_end: isize,
        difference_estimate: isize,
        throw: bool,
    ) -> Result<(), FilesTooBig> {
        assert!(old_start <= old_end && new_start <= new_end);
        if !(old_start < old_end && new_start < new_end) {
            return Ok(());
        }
        let old_length = old_end - old_start;
        let new_length = new_end - new_start;
        self.forward[(new_length + 1) as usize] = 0;
        self.backward[(new_length + 1) as usize] = 0;
        let half_d = (difference_estimate + 1) / 2;
        let (mut xx, mut kk, mut td): (isize, isize, isize) = (-1, -1, -1);

        'search: for d in 0..=half_d {
            let l = new_length + (-d).max(-new_length + ((d ^ new_length) & 1));
            let r = new_length + d.min(old_length - ((d ^ old_length) & 1));
            let mut k = l;
            while k <= r {
                let v = &self.forward;
                let mut x = if k == l || (k != r && v[(k - 1) as usize] < v[(k + 1) as usize]) {
                    v[(k + 1) as usize]
                } else {
                    v[(k - 1) as usize] + 1
                };
                let y = x - k + new_length;
                x += self.common_forward(old_start + x, new_start + y, (old_end - old_start - x).min(new_end - new_start - y));
                self.forward[k as usize] = x;
                k += 2;
            }

            if (old_length - new_length) % 2 != 0 {
                let mut k = l;
                while k <= r {
                    if old_length - (d - 1) <= k
                        && k <= old_length + (d - 1)
                        && self.forward[k as usize] + self.backward[(new_length + old_length - k) as usize] >= old_length
                    {
                        xx = self.forward[k as usize];
                        kk = k;
                        td = 2 * d - 1;
                        break 'search;
                    }
                    k += 2;
                }
            }

            let mut k = l;
            while k <= r {
                let v = &self.backward;
                let mut x = if k == l || (k != r && v[(k - 1) as usize] < v[(k + 1) as usize]) {
                    v[(k + 1) as usize]
                } else {
                    v[(k - 1) as usize] + 1
                };
                let y = x - k + new_length;
                x += self.common_backward(old_end - 1 - x, new_end - 1 - y, (old_end - old_start - x).min(new_end - new_start - y));
                self.backward[k as usize] = x;
                k += 2;
            }

            if (old_length - new_length) % 2 == 0 {
                let mut k = l;
                while k <= r {
                    if old_length - d <= k
                        && k <= old_length + d
                        && self.forward[(old_length + new_length - k) as usize] + self.backward[k as usize] >= old_length
                    {
                        xx = old_length - self.backward[k as usize];
                        kk = old_length + new_length - k;
                        td = 2 * d;
                        break 'search;
                    }
                    k += 2;
                }
            }
        }

        if td > 1 {
            let yy = xx - kk + new_length;
            let old_diff = (td + 1) / 2;
            if 0 < xx && 0 < yy {
                self.execute(old_start, old_start + xx, new_start, new_start + yy, old_diff, throw)?;
            }
            if old_start + xx < old_end && new_start + yy < new_end {
                self.execute(old_start + xx, old_end, new_start + yy, new_end, td - old_diff, throw)?;
            }
        } else if td >= 0 {
            let (mut x, mut y) = (old_start, new_start);
            while x < old_end && y < new_end {
                let common = self.common_forward(x, y, (old_end - x).min(new_end - y));
                if common > 0 {
                    self.add_unchanged(x, y, common);
                    x += common;
                    y += common;
                } else if old_end - old_start > new_end - new_start {
                    x += 1;
                } else {
                    y += 1;
                }
            }
        } else if throw {
            // The difference is more than the given estimate.
            return Err(FilesTooBig);
        }
        Ok(())
    }

    fn add_unchanged(&mut self, start1: isize, start2: isize, count: isize) {
        let (s1, s2, count) = (self.start1 + start1 as usize, self.start2 + start2 as usize, count as usize);
        self.changes[0].set_range(s1, s1 + count, false);
        self.changes[1].set_range(s2, s2 + count, false);
    }

    fn common_forward(&self, old_index: isize, new_index: isize, max_length: isize) -> isize {
        let max_length = max_length.min((self.count1 as isize - old_index).min(self.count2 as isize - new_index));
        let (mut x, mut y) = (old_index, new_index);
        while x - old_index < max_length && self.first[self.start1 + x as usize] == self.second[self.start2 + y as usize] {
            x += 1;
            y += 1;
        }
        x - old_index
    }

    fn common_backward(&self, old_index: isize, new_index: isize, max_length: isize) -> isize {
        let max_length = max_length.min(old_index.min(new_index) + 1);
        let (mut x, mut y) = (old_index, new_index);
        while old_index - x < max_length && self.first[self.start1 + x as usize] == self.second[self.start2 + y as usize] {
            x -= 1;
            y -= 1;
        }
        old_index - x
    }

    fn changes(self) -> [BitSet; 2] {
        self.changes
    }
}

/// `PatienceIntLCS`: matches the elements unique on both sides first (`UniqueLCS`), then
/// compares between them, Myers' algorithm where none are unique.
struct PatienceIntLcs<'a> {
    first: &'a [i32],
    second: &'a [i32],
    count1: usize,
    count2: usize,
    changes: Option<[BitSet; 2]>,
}

impl<'a> PatienceIntLcs<'a> {
    fn new(first: &'a [i32], second: &'a [i32]) -> Self {
        Self {
            first,
            second,
            count1: first.len(),
            count2: second.len(),
            changes: Some([BitSet::new(first.len()), BitSet::new(second.len())]),
        }
    }

    /// `execute(failOnSmallReduction)`.
    fn execute(&mut self, fail_on_small_reduction: bool) -> Result<(), FilesTooBig> {
        let counter = if fail_on_small_reduction { 2 } else { -1 };
        self.execute_range(0, self.count1, 0, self.count2, counter)
    }

    fn execute_range(&mut self, start1: usize, count1: usize, start2: usize, count2: usize, counter: i32) -> Result<(), FilesTooBig> {
        let (mut start1, mut count1, mut start2, mut count2, mut counter) = (start1, count1, start2, count2, counter);
        if count1 == 0 && count2 == 0 {
            return Ok(());
        }
        if count1 == 0 || count2 == 0 {
            self.add_change(start1, count1, start2, count2);
            return Ok(());
        }
        let start_offset = self.match_forward(start1, count1, start2, count2);
        start1 += start_offset;
        start2 += start_offset;
        count1 -= start_offset;
        count2 -= start_offset;
        let end_offset = self.match_backward(start1, count1, start2, count2);
        count1 -= end_offset;
        count2 -= end_offset;

        if count1 == 0 || count2 == 0 {
            self.add_change(start1, count1, start2, count2);
            return Ok(());
        }
        if counter == 0 {
            self.check_reduction(count1, count2)?;
        }
        counter = (counter - 1).max(-1);

        let matching = unique_lcs(self.first, self.second, start1, count1, start2, count2);
        let Some([matching1, matching2]) = matching else {
            if counter >= 0 {
                self.check_reduction(count1, count2)?;
            }
            let changes = self.changes.take().unwrap();
            let mut myers = MyersLcs::new(self.first, self.second, start1, count1, start2, count2, Some(changes));
            myers.execute_linear();
            self.changes = Some(myers.changes());
            return Ok(());
        };
        let matched = matching1.len();
        assert!(matched > 0);

        let (c1, c2) = (matching1[0], matching2[0]);
        self.execute_range(start1, c1, start2, c2, counter)?;
        for i in 1..matched {
            let s1 = matching1[i - 1] + 1;
            let s2 = matching2[i - 1] + 1;
            let c1 = matching1[i] - s1;
            let c2 = matching2[i] - s2;
            if c1 > 0 || c2 > 0 {
                self.execute_range(start1 + s1, c1, start2 + s2, c2, counter)?;
            }
        }
        let (s1, c1) = if matching1[matched - 1] == count1 - 1 {
            (count1 - 1, 0)
        } else {
            let s1 = matching1[matched - 1] + 1;
            (s1, count1 - s1)
        };
        let (s2, c2) = if matching2[matched - 1] == count2 - 1 {
            (count2 - 1, 0)
        } else {
            let s2 = matching2[matched - 1] + 1;
            (s2, count2 - s2)
        };
        self.execute_range(start1 + s1, c1, start2 + s2, c2, counter)
    }

    fn match_forward(&self, start1: usize, count1: usize, start2: usize, count2: usize) -> usize {
        (0..count1.min(count2)).take_while(|&i| self.first[start1 + i] == self.second[start2 + i]).count()
    }

    fn match_backward(&self, start1: usize, count1: usize, start2: usize, count2: usize) -> usize {
        (1..=count1.min(count2)).take_while(|&i| self.first[start1 + count1 - i] == self.second[start2 + count2 - i]).count()
    }

    fn add_change(&mut self, start1: usize, count1: usize, start2: usize, count2: usize) {
        let changes = self.changes.as_mut().unwrap();
        changes[0].set_range(start1, start1 + count1, true);
        changes[1].set_range(start2, start2 + count2, true);
    }

    fn check_reduction(&self, count1: usize, count2: usize) -> Result<(), FilesTooBig> {
        if count1 * 2 < self.count1 || count2 * 2 < self.count2 {
            return Ok(());
        }
        Err(FilesTooBig)
    }

    fn changes(self) -> [BitSet; 2] {
        self.changes.unwrap()
    }
}

/// `UniqueLCS.execute`: the longest increasing subsequence of the elements that occur once on
/// each side, as offsets in each range; none when no element does.
fn unique_lcs(first: &[i32], second: &[i32], start1: usize, count1: usize, start2: usize, count2: usize) -> Option<[Vec<usize>; 2]> {
    // map: key -> (offset1 + 1), -1 for a repeated key; match: offset1 -> (offset2 + 1)
    let mut map: HashMap<i32, i64> = HashMap::with_capacity(count1 + count2);
    let mut matches = vec![0usize; count1];
    for i in 0..count1 {
        let key = first[start1 + i];
        let value = map.get(&key).copied().unwrap_or(0);
        if value == -1 {
            continue;
        }
        map.insert(key, if value == 0 { i as i64 + 1 } else { -1 });
    }
    let mut count: i64 = 0;
    for i in 0..count2 {
        let key = second[start2 + i];
        let value = map.get(&key).copied().unwrap_or(0);
        if value == 0 || value == -1 {
            continue;
        }
        let at = (value - 1) as usize;
        if matches[at] == 0 {
            matches[at] = i + 1;
            count += 1;
        } else {
            matches[at] = 0;
            map.insert(key, -1);
            count -= 1;
        }
    }
    if count == 0 {
        return None;
    }

    // Largest increasing subsequence on unique elements.
    let count = count as usize;
    let mut sequence = vec![0usize; count];
    let mut last_element = vec![0usize; count];
    let mut predecessor = vec![-1isize; count1];
    let mut length = 0;
    for i in 0..count1 {
        if matches[i] == 0 {
            continue;
        }
        // find max j: sequence[j] < value; j + 1
        let j = match sequence[..length].binary_search(&matches[i]) {
            Ok(_) => panic!("unique matches can't repeat"),
            Err(j) => j,
        };
        if j == length || matches[i] < sequence[j] {
            sequence[j] = matches[i];
            last_element[j] = i;
            predecessor[i] = if j > 0 { last_element[j - 1] as isize } else { -1 };
            if j == length {
                length += 1;
            }
        }
    }

    let mut result = [vec![0usize; length], vec![0usize; length]];
    let mut i = length as isize - 1;
    let mut current = last_element[length - 1] as isize;
    while current != -1 {
        result[0][i as usize] = current as usize;
        result[1][i as usize] = matches[current as usize] - 1;
        i -= 1;
        current = predecessor[current as usize];
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(changes: &[Change], a: &[i32], b: &[i32]) -> Vec<i32> {
        // Rebuild `b` from `a` and the script, checking the script covers both sides in order.
        let mut out = Vec::new();
        let mut i = 0;
        for change in changes {
            out.extend_from_slice(&a[i..change.line0]);
            out.extend_from_slice(&b[change.line1..change.line1 + change.inserted]);
            i = change.line0 + change.deleted;
        }
        out.extend_from_slice(&a[i..]);
        out
    }

    #[test]
    fn scripts_turn_one_side_into_the_other() {
        let cases: [(&[i32], &[i32]); 5] = [
            (&[1, 2, 3, 4, 5], &[1, 3, 4, 6, 5]),
            (&[1, 1, 1, 2], &[2, 1, 1]),
            (&[], &[1, 2]),
            (&[7, 8, 9], &[7, 8, 9]),
            (&[1, 2, 3, 1, 2, 3, 4], &[3, 2, 1, 4, 2, 3, 1]),
        ];
        for (a, b) in cases {
            let changes = build_changes_ints(a, b).unwrap();
            assert_eq!(apply(&changes, a, b), b, "{a:?} -> {b:?}: {changes:?}");
        }
    }

    #[test]
    fn finds_the_shortest_script() {
        let changes = build_changes(&["a", "b", "c", "d"], &["a", "x", "c", "d"]).unwrap();
        assert_eq!(changes, vec![Change { line0: 1, line1: 1, deleted: 1, inserted: 1 }]);
    }
}
