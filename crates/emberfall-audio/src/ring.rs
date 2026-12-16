//! Lock-protected interleaved stereo PCM ring buffer shared between the game
//! thread (`push`) and the cpal callback (`pop_frame`).
//!
//! The callback only dequeues; on underflow it emits silence and counts the
//! event. This type has no device dependency and is unit-tested directly.

use std::collections::VecDeque;
use std::sync::Mutex;

/// Counters reported by [`PcmRing::stats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RingStats {
    /// Frames accepted from the game thread.
    pub pushed_frames: u64,
    /// Frames actually handed to the audio callback.
    pub popped_frames: u64,
    /// Frames emitted as silence because the queue was empty.
    pub underflow_frames: u64,
    /// Frames discarded because the queue exceeded its capacity.
    pub dropped_frames: u64,
}

#[derive(Debug, Default)]
struct Inner {
    queue: VecDeque<i16>,
    stats: RingStats,
}

/// Bounded interleaved stereo `i16` ring buffer.
#[derive(Debug)]
pub struct PcmRing {
    inner: Mutex<Inner>,
    capacity_frames: usize,
}

impl PcmRing {
    /// Creates a ring holding at most `capacity_frames` stereo frames.
    pub fn new(capacity_frames: usize) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            capacity_frames: capacity_frames.max(1),
        }
    }

    /// Pushes interleaved stereo samples from the game thread. A trailing odd
    /// sample is ignored; when the queue is full the oldest frames are dropped.
    pub fn push(&self, samples: &[i16]) {
        let frames = samples.len() / 2;
        if frames == 0 {
            return;
        }
        let mut inner = self.inner.lock().expect("pcm ring poisoned");
        inner.queue.extend(samples.iter().take(frames * 2).copied());
        let limit = self.capacity_frames * 2;
        while inner.queue.len() > limit {
            inner.queue.pop_front();
            inner.stats.dropped_frames += 1;
        }
        inner.stats.pushed_frames += frames as u64;
    }

    /// Pops one stereo frame. Returns `false` (and fills silence) when fewer
    /// than two samples are queued, counting one underflow frame.
    pub fn pop_frame(&self, frame: &mut [i16; 2]) -> bool {
        let mut inner = self.inner.lock().expect("pcm ring poisoned");
        if inner.queue.len() >= 2 {
            frame[0] = inner.queue.pop_front().expect("len checked");
            frame[1] = inner.queue.pop_front().expect("len checked");
            inner.stats.popped_frames += 1;
            true
        } else {
            // A stray unpaired sample cannot form a frame; discard it.
            inner.queue.clear();
            frame[0] = 0;
            frame[1] = 0;
            inner.stats.underflow_frames += 1;
            false
        }
    }

    pub fn stats(&self) -> RingStats {
        self.inner.lock().expect("pcm ring poisoned").stats
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().expect("pcm ring poisoned").queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_pop_in_push_order() {
        let ring = PcmRing::new(8);
        ring.push(&[1, 2, 3, 4, 5, 6]);
        let mut frame = [0i16; 2];
        assert!(ring.pop_frame(&mut frame));
        assert_eq!(frame, [1, 2]);
        assert!(ring.pop_frame(&mut frame));
        assert_eq!(frame, [3, 4]);
        assert!(ring.pop_frame(&mut frame));
        assert_eq!(frame, [5, 6]);
        let stats = ring.stats();
        assert_eq!(stats.pushed_frames, 3);
        assert_eq!(stats.popped_frames, 3);
        assert_eq!(stats.underflow_frames, 0);
    }

    #[test]
    fn underflow_emits_silence_and_is_counted() {
        let ring = PcmRing::new(4);
        let mut frame = [7i16; 2];
        assert!(!ring.pop_frame(&mut frame));
        assert_eq!(frame, [0, 0]);
        assert_eq!(ring.stats().underflow_frames, 1);
        ring.push(&[9, 8]);
        assert!(ring.pop_frame(&mut frame));
        assert_eq!(frame, [9, 8]);
        assert!(!ring.pop_frame(&mut frame));
        assert_eq!(frame, [0, 0]);
        assert_eq!(ring.stats().underflow_frames, 2);
        assert_eq!(ring.stats().popped_frames, 1);
    }

    #[test]
    fn odd_sample_and_overflow_are_handled() {
        let ring = PcmRing::new(2);
        ring.push(&[1, 2, 3, 4, 5, 6, 7]);
        // Capacity 2 frames keeps the newest frames (3,4 and 5,6); 7 is
        // dropped as an unpaired sample at push time.
        assert_eq!(ring.stats().pushed_frames, 3);
        assert_eq!(ring.stats().dropped_frames, 2);
        let mut frame = [0i16; 2];
        assert!(ring.pop_frame(&mut frame));
        assert_eq!(frame, [3, 4]);
        assert!(ring.pop_frame(&mut frame));
        assert_eq!(frame, [5, 6]);
    }

    #[test]
    fn partial_frame_is_discarded() {
        let ring = PcmRing::new(8);
        ring.push(&[42]);
        assert_eq!(ring.stats().pushed_frames, 0);
        let mut frame = [0i16; 2];
        assert!(!ring.pop_frame(&mut frame));
        assert!(ring.is_empty());
        assert_eq!(ring.stats().underflow_frames, 1);
    }
}
