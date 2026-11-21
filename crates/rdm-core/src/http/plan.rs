//! The segment plan of a download: which byte ranges exist, how far each got, and which to start or
//! split next. Pure bookkeeping with no I/O, so the splitting rules are unit-tested on their own.
//!
//! In XDM this logic lives inside `HttpDownloader` next to the threads, files and locks. Here the
//! coordinator ([`super::engine`]) owns one `SegmentPlan` behind a mutex and asks it what to do.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::progress::SegmentProgress;

/// A segment with no more than this left is not split: a new connection would cost more than it saves.
pub const MIN_SPLIT_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentState {
    /// Not running; may be started.
    Idle,
    /// A worker owns it.
    Running,
    /// Failed; may start again after the instant.
    Backoff(Instant),
    Finished,
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub id: u64,
    pub offset: u64,
    /// None while the size of the file is unknown: the segment runs to the end of the stream.
    pub length: Option<u64>,
    /// Bytes written to the part file.
    pub downloaded: u64,
    /// Bytes the worker has taken from the stream: `downloaded` plus what it holds in its buffer.
    /// Splitting is based on this, so a split never cuts into bytes a worker is about to write.
    pub claimed: u64,
    pub state: SegmentState,
    /// Failures since the segment last made progress.
    pub failures: u32,
}

impl Segment {
    pub fn end(&self) -> Option<u64> {
        self.length.map(|l| self.offset + l)
    }

    pub fn remaining(&self) -> Option<u64> {
        self.length.map(|l| l.saturating_sub(self.claimed))
    }

    pub fn is_done(&self) -> bool {
        self.state == SegmentState::Finished || self.length.is_some_and(|l| self.downloaded >= l)
    }
}

/// The persisted form of a segment.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedSegment {
    pub offset: u64,
    pub length: Option<u64>,
    pub downloaded: u64,
}

#[derive(Debug, Clone)]
pub struct SegmentPlan {
    segments: Vec<Segment>,
    next_id: u64,
    /// Whether ranges may be requested: false means one stream from the start, no splitting.
    pub resumable: bool,
    pub total: Option<u64>,
}

impl SegmentPlan {
    /// A new download: one segment covering the whole file.
    pub fn new(total: Option<u64>, resumable: bool) -> Self {
        let mut plan = Self {
            segments: Vec::new(),
            next_id: 0,
            resumable,
            total,
        };
        plan.push(0, total, 0);
        plan
    }

    /// A resumed download.
    pub fn restore(saved: &[SavedSegment], total: Option<u64>, resumable: bool) -> Self {
        let mut plan = Self {
            segments: Vec::new(),
            next_id: 0,
            resumable,
            total,
        };
        for s in saved {
            plan.push(
                s.offset,
                s.length,
                s.downloaded.min(s.length.unwrap_or(u64::MAX)),
            );
        }
        plan.segments.sort_by_key(|s| s.offset);
        plan
    }

    fn push(&mut self, offset: u64, length: Option<u64>, downloaded: u64) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let state = if length.is_some_and(|l| downloaded >= l) {
            SegmentState::Finished
        } else {
            SegmentState::Idle
        };
        self.segments.push(Segment {
            id,
            offset,
            length,
            downloaded,
            claimed: downloaded,
            state,
            failures: 0,
        });
        id
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn get(&self, id: u64) -> Option<&Segment> {
        self.segments.iter().find(|s| s.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Segment> {
        self.segments.iter_mut().find(|s| s.id == id)
    }

    pub fn downloaded(&self) -> u64 {
        self.segments.iter().map(|s| s.downloaded).sum()
    }

    pub fn running(&self) -> usize {
        self.segments
            .iter()
            .filter(|s| s.state == SegmentState::Running)
            .count()
    }

    pub fn is_complete(&self) -> bool {
        self.segments.iter().all(|s| s.is_done())
    }

    /// Marks a worker as starting on `id`: it resumes from what was written, dropping any claim on
    /// bytes it never wrote.
    pub fn begin(&mut self, id: u64) -> Option<(u64, Option<u64>)> {
        let seg = self.get_mut(id)?;
        seg.claimed = seg.downloaded;
        seg.state = SegmentState::Running;
        Some((seg.offset + seg.downloaded, seg.end()))
    }

    /// Where the worker of `id` continues from and where the segment ends.
    pub fn range(&self, id: u64) -> Option<(u64, Option<u64>)> {
        self.get(id).map(|s| (s.offset + s.downloaded, s.end()))
    }

    /// Takes up to `available` bytes of the stream for `id`. Returns how many may be written: fewer
    /// than offered when the segment ends (or was shortened by a split) inside this chunk.
    pub fn claim(&mut self, id: u64, available: u64) -> u64 {
        let Some(seg) = self.get_mut(id) else {
            return 0;
        };
        let take = match seg.remaining() {
            Some(r) => r.min(available),
            None => available,
        };
        seg.claimed += take;
        take
    }

    /// `bytes` of `id` reached the part file.
    pub fn commit(&mut self, id: u64, bytes: u64) {
        if let Some(seg) = self.get_mut(id) {
            seg.downloaded += bytes;
            seg.failures = 0;
        }
    }

    /// Whether `id` has nothing left to claim.
    pub fn fully_claimed(&self, id: u64) -> bool {
        self.get(id).is_some_and(|s| s.remaining() == Some(0))
    }

    /// The worker of `id` reached the end of its range (or of the stream, for an unknown size).
    pub fn finish(&mut self, id: u64) {
        let total_known = self.total.is_some();
        if let Some(seg) = self.get_mut(id) {
            if !total_known {
                seg.length = Some(seg.downloaded);
            }
            seg.state = SegmentState::Finished;
        }
        if !total_known && self.segments.len() == 1 {
            self.total = Some(self.segments[0].downloaded);
        }
    }

    /// The worker of `id` failed; it may start again after `delay`. Returns its failure count.
    pub fn fail(&mut self, id: u64, delay: Duration) -> u32 {
        let Some(seg) = self.get_mut(id) else {
            return 0;
        };
        seg.claimed = seg.downloaded;
        seg.failures += 1;
        seg.state = SegmentState::Backoff(Instant::now() + delay);
        seg.failures
    }

    /// The worker of `id` stopped because the download is pausing.
    pub fn stop(&mut self, id: u64) {
        if let Some(seg) = self.get_mut(id) {
            seg.claimed = seg.downloaded;
            if seg.state == SegmentState::Running {
                seg.state = SegmentState::Idle;
            }
        }
    }

    /// The server refused a range request for `id`: hand its range to the segment before it, which
    /// downloads it on its own connection, and stop splitting.
    pub fn merge_into_previous(&mut self, id: u64) -> bool {
        self.resumable = false;
        let Some(idx) = self.segments.iter().position(|s| s.id == id) else {
            return false;
        };
        let seg = self.segments[idx].clone();
        if seg.downloaded > 0 {
            return false;
        }
        let Some(prev) = self
            .segments
            .iter_mut()
            .find(|p| p.end() == Some(seg.offset))
        else {
            return false;
        };
        if let (Some(pl), Some(sl)) = (prev.length, seg.length) {
            prev.length = Some(pl + sl);
            if prev.state == SegmentState::Finished {
                prev.state = SegmentState::Idle;
            }
        }
        self.segments.remove(idx);
        true
    }

    /// Unfinished segments that may start now, in file order.
    pub fn startable(&self, now: Instant) -> Vec<u64> {
        self.segments
            .iter()
            .filter(|s| match s.state {
                SegmentState::Idle => !s.is_done(),
                SegmentState::Backoff(until) => until <= now,
                _ => false,
            })
            .map(|s| s.id)
            .collect()
    }

    /// Splits the segment with the most left in two and returns the new (idle) segment, if one is
    /// large enough. Only running segments are split: an idle one is simply started instead.
    pub fn split_largest(&mut self) -> Option<u64> {
        if !self.resumable || self.total.is_none() {
            return None;
        }
        let (idx, rem) = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state == SegmentState::Running)
            .filter_map(|(i, s)| s.remaining().map(|r| (i, r)))
            .max_by_key(|&(_, r)| r)?;
        if rem <= MIN_SPLIT_BYTES * 2 {
            return None;
        }
        let half = rem / 2;
        let seg = &mut self.segments[idx];
        let len = seg.length.unwrap();
        seg.length = Some(len - half);
        let new_offset = seg.offset + len - half;
        let id = self.push(new_offset, Some(half), 0);
        self.segments.sort_by_key(|s| s.offset);
        Some(id)
    }

    pub fn save(&self) -> Vec<SavedSegment> {
        self.segments
            .iter()
            .map(|s| SavedSegment {
                offset: s.offset,
                length: s.length,
                downloaded: s.downloaded,
            })
            .collect()
    }

    pub fn progress(&self) -> Vec<SegmentProgress> {
        self.segments
            .iter()
            .map(|s| SegmentProgress {
                offset: s.offset,
                length: s.length,
                downloaded: s.downloaded,
                active: s.state == SegmentState::Running,
            })
            .collect()
    }

    /// Checks that the segments tile `[0, total)` with no gap or overlap.
    pub fn covers_file(&self) -> bool {
        let Some(total) = self.total else {
            return self.segments.len() == 1;
        };
        let mut pos = 0;
        for s in &self.segments {
            if s.offset != pos {
                return false;
            }
            match s.length {
                Some(l) => pos += l,
                None => return false,
            }
        }
        pos == total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn start_all(plan: &mut SegmentPlan) {
        for id in plan.startable(Instant::now()) {
            plan.begin(id);
        }
    }

    #[test]
    fn splits_largest_in_half_and_keeps_tiling() {
        let mut plan = SegmentPlan::new(Some(10 * MB), true);
        start_all(&mut plan);
        let a = plan.split_largest().unwrap();
        assert_eq!(plan.get(a).unwrap().offset, 5 * MB);
        plan.begin(a);
        let b = plan.split_largest().unwrap();
        plan.begin(b);
        assert_eq!(plan.segments().len(), 3);
        assert!(plan.covers_file());
        let mut lens: Vec<_> = plan.segments().iter().map(|s| s.length.unwrap()).collect();
        lens.sort();
        assert_eq!(lens, vec![5 * MB / 2, 5 * MB / 2, 5 * MB]);
    }

    #[test]
    fn split_never_cuts_claimed_bytes() {
        let mut plan = SegmentPlan::new(Some(4 * MB), true);
        start_all(&mut plan);
        assert_eq!(plan.claim(0, 3 * MB), 3 * MB);
        let new = plan.split_largest().unwrap();
        let first = plan.get(0).unwrap();
        assert!(first.length.unwrap() >= first.claimed);
        assert_eq!(plan.get(new).unwrap().offset, first.end().unwrap());
        assert!(plan.covers_file());
    }

    #[test]
    fn claim_stops_at_shortened_end() {
        let mut plan = SegmentPlan::new(Some(2 * MB), true);
        start_all(&mut plan);
        plan.split_largest().unwrap();
        // The first segment is now 1 MB long: a 1.5 MB chunk only fills it.
        assert_eq!(plan.claim(0, 3 * MB / 2), MB);
        assert!(plan.fully_claimed(0));
    }

    #[test]
    fn small_segments_are_not_split() {
        let mut plan = SegmentPlan::new(Some(MIN_SPLIT_BYTES * 2), true);
        start_all(&mut plan);
        assert!(plan.split_largest().is_none());
        let mut plan = SegmentPlan::new(Some(100 * MB), false);
        start_all(&mut plan);
        assert!(
            plan.split_largest().is_none(),
            "no splitting without range support"
        );
    }

    #[test]
    fn failure_backs_off_and_releases_claim() {
        let mut plan = SegmentPlan::new(Some(10 * MB), true);
        start_all(&mut plan);
        plan.claim(0, MB);
        plan.commit(0, MB / 2);
        assert_eq!(plan.fail(0, Duration::from_secs(60)), 1);
        assert_eq!(plan.get(0).unwrap().claimed, MB / 2);
        assert!(plan.startable(Instant::now()).is_empty());
        assert_eq!(
            plan.startable(Instant::now() + Duration::from_secs(61)),
            vec![0]
        );
    }

    #[test]
    fn refused_range_merges_back() {
        let mut plan = SegmentPlan::new(Some(10 * MB), true);
        start_all(&mut plan);
        let new = plan.split_largest().unwrap();
        assert!(plan.merge_into_previous(new));
        assert_eq!(plan.segments().len(), 1);
        assert_eq!(plan.get(0).unwrap().length, Some(10 * MB));
        assert!(!plan.resumable);
    }

    #[test]
    fn unknown_size_finishes_at_eof() {
        let mut plan = SegmentPlan::new(None, false);
        start_all(&mut plan);
        assert_eq!(plan.claim(0, 1000), 1000);
        plan.commit(0, 1000);
        plan.finish(0);
        assert_eq!(plan.total, Some(1000));
        assert!(plan.is_complete());
    }

    #[test]
    fn restore_round_trip() {
        let mut plan = SegmentPlan::new(Some(10 * MB), true);
        start_all(&mut plan);
        let id = plan.split_largest().unwrap();
        plan.claim(id, MB);
        plan.commit(id, MB);
        let saved = plan.save();
        let restored = SegmentPlan::restore(&saved, Some(10 * MB), true);
        assert!(restored.covers_file());
        assert_eq!(restored.downloaded(), MB);
        assert_eq!(restored.startable(Instant::now()).len(), 2);
    }
}
