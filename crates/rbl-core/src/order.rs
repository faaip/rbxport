//! The hash a list's entries are checked by (docs/plans/music-app-live-link.md
//! §9.9): rekordbox playlists in master.db, the index's view of them, and
//! Music playlists all use this one function, so a key made from one read
//! is refused by any other read that differs.

/// FNV-1a 64 over each track id's little-endian bytes, in order, as sixteen
/// upper-case hex digits.
pub fn order_hash(tracks: impl IntoIterator<Item = u64>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for track in tracks {
        for byte in track.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016X}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_follows_the_order_and_every_track() {
        assert_eq!(order_hash([]), "CBF29CE484222325");
        assert_ne!(order_hash([1, 2]), order_hash([2, 1]));
        assert_ne!(order_hash([1, 2]), order_hash([1, 2, 2]));
        assert_eq!(order_hash([7, 7]), order_hash([7, 7]));
    }
}
