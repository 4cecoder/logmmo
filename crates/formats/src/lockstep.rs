//! Lockstep input synchronisation for co-op. Pure logic, no engine or network code.
//!
//! Each frame, every player's button bits must be known before the world steps. Inputs are
//! delayed by `INPUT_DELAY` frames so a remote player's input has time to arrive. Every client
//! hashes its state each frame; a mismatch with another client means a desync, and the first
//! mismatching frame is reported.

use std::collections::VecDeque;

/// Frames of input delay between a button press and its effect on the world.
pub const INPUT_DELAY: u32 = 2;

/// The largest player count the lockstep buffer supports (the original's party limit).
pub const MAX_PLAYERS: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LockstepError {
    /// The player index is outside `0..player_count`.
    UnknownPlayer { player: usize },
    /// The player count is zero or above [`MAX_PLAYERS`].
    BadPlayerCount { count: usize },
}

/// Collects each player's button bits per frame and releases a frame only once every player's
/// input for it has arrived.
#[derive(Clone, Debug)]
pub struct LockstepBuffer {
    player_count: usize,
    /// `queues[player]` holds that player's inputs for consecutive frames, starting at `next`.
    queues: Vec<VecDeque<Option<u16>>>,
    /// The next frame to release.
    next: u32,
}

impl LockstepBuffer {
    pub fn new(player_count: usize) -> Result<Self, LockstepError> {
        if player_count == 0 || player_count > MAX_PLAYERS {
            return Err(LockstepError::BadPlayerCount {
                count: player_count,
            });
        }
        Ok(Self {
            player_count,
            queues: vec![VecDeque::new(); player_count],
            next: 0,
        })
    }

    /// The frame that will be released next.
    pub fn next_frame(&self) -> u32 {
        self.next
    }

    /// Records one player's input for `frame`. Frames before `next_frame` are ignored, since
    /// they were already released.
    pub fn submit(&mut self, player: usize, frame: u32, bits: u16) -> Result<(), LockstepError> {
        let queue = self
            .queues
            .get_mut(player)
            .ok_or(LockstepError::UnknownPlayer { player })?;
        if frame < self.next {
            return Ok(());
        }
        let offset = (frame - self.next) as usize;
        if queue.len() <= offset {
            queue.resize(offset + 1, None);
        }
        queue[offset] = Some(bits);
        Ok(())
    }

    /// Releases the next frame if every player has submitted it. Returns the bits per player,
    /// indexed by player, and advances `next_frame`.
    pub fn release(&mut self) -> Option<Vec<u16>> {
        let ready = self
            .queues
            .iter()
            .all(|queue| matches!(queue.front(), Some(Some(_))));
        if !ready {
            return None;
        }
        let mut inputs = Vec::with_capacity(self.player_count);
        for queue in &mut self.queues {
            let bits = queue.pop_front().flatten()?;
            inputs.push(bits);
        }
        self.next = self.next.wrapping_add(1);
        Some(inputs)
    }

    /// Whether `frame` (an absolute frame number) can run now, given what has been released.
    pub fn is_ready(&self, frame: u32) -> bool {
        if frame < self.next {
            return true;
        }
        let offset = (frame - self.next) as usize;
        self.queues
            .iter()
            .all(|queue| matches!(queue.get(offset), Some(Some(_))))
    }
}

/// FNV-1a over a state snapshot. Clients compare these per frame to detect desync. FNV is fast and
/// deterministic across platforms, and it is not a security hash (nothing here needs one).
pub fn state_hash(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes.iter().fold(OFFSET, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(PRIME)
    })
}

/// The first frame where a remote client's hash disagrees with the local one, if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Desync {
    pub frame: u32,
    pub local: u64,
    pub remote: u64,
}

/// Compares local and remote per-frame hashes and reports the earliest mismatch. Frames present
/// on only one side are not compared, so a slow peer is not a desync.
pub fn first_desync(local: &[(u32, u64)], remote: &[(u32, u64)]) -> Option<Desync> {
    let remote_by_frame: std::collections::HashMap<u32, u64> = remote.iter().copied().collect();
    let mut sorted: Vec<(u32, u64)> = local.to_vec();
    sorted.sort_by_key(|(frame, _)| *frame);
    sorted.into_iter().find_map(|(frame, hash)| {
        let other = *remote_by_frame.get(&frame)?;
        (other != hash).then_some(Desync {
            frame,
            local: hash,
            remote: other,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_releases_only_when_every_player_has_submitted_it() {
        let mut buffer = LockstepBuffer::new(2).expect("two players");
        buffer.submit(0, 0, 0b01).expect("player 0");
        assert_eq!(buffer.release(), None);
        buffer.submit(1, 0, 0b10).expect("player 1");
        assert_eq!(buffer.release(), Some(vec![0b01, 0b10]));
        assert_eq!(buffer.next_frame(), 1);
    }

    #[test]
    fn frames_release_in_order_even_if_submitted_out_of_order() {
        let mut buffer = LockstepBuffer::new(1).expect("one player");
        buffer.submit(0, 1, 7).expect("frame 1 first");
        assert_eq!(buffer.release(), None);
        buffer.submit(0, 0, 3).expect("frame 0 second");
        assert_eq!(buffer.release(), Some(vec![3]));
        assert_eq!(buffer.release(), Some(vec![7]));
    }

    #[test]
    fn a_late_submit_for_a_released_frame_is_ignored() {
        let mut buffer = LockstepBuffer::new(1).expect("one player");
        buffer.submit(0, 0, 1).expect("frame 0");
        assert_eq!(buffer.release(), Some(vec![1]));
        buffer
            .submit(0, 0, 9)
            .expect("late frame 0 is accepted and dropped");
        assert_eq!(buffer.next_frame(), 1);
        assert!(buffer.is_ready(0), "released frames stay ready");
    }

    #[test]
    fn bad_player_counts_and_unknown_players_are_errors() {
        assert_eq!(
            LockstepBuffer::new(0).err(),
            Some(LockstepError::BadPlayerCount { count: 0 })
        );
        assert_eq!(
            LockstepBuffer::new(MAX_PLAYERS + 1).err(),
            Some(LockstepError::BadPlayerCount {
                count: MAX_PLAYERS + 1
            })
        );
        let mut buffer = LockstepBuffer::new(2).expect("two players");
        assert_eq!(
            buffer.submit(2, 0, 0).err(),
            Some(LockstepError::UnknownPlayer { player: 2 })
        );
    }

    #[test]
    fn is_ready_reports_the_frame_window_without_releasing_it() {
        let mut buffer = LockstepBuffer::new(2).expect("two players");
        for frame in 0..=INPUT_DELAY {
            buffer.submit(0, frame, 0).expect("player 0");
            buffer.submit(1, frame, 0).expect("player 1");
        }
        assert!(buffer.is_ready(INPUT_DELAY));
        assert!(!buffer.is_ready(INPUT_DELAY + 1));
        assert_eq!(buffer.next_frame(), 0, "is_ready does not release");
    }

    #[test]
    fn state_hash_is_fnv1a_and_sensitive_to_one_byte() {
        assert_eq!(state_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(state_hash(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(state_hash(b"state"), state_hash(b"statf"));
    }

    #[test]
    fn first_desync_reports_the_earliest_mismatching_shared_frame() {
        let local = [(0, 10), (1, 11), (2, 12)];
        let remote = [(0, 10), (1, 99), (2, 98)];
        assert_eq!(
            first_desync(&local, &remote),
            Some(Desync {
                frame: 1,
                local: 11,
                remote: 99
            })
        );
    }

    #[test]
    fn frames_present_on_one_side_only_are_not_a_desync() {
        let local = [(0, 10), (1, 11)];
        let remote = [(1, 11), (2, 99)];
        assert_eq!(first_desync(&local, &remote), None);
    }
}
