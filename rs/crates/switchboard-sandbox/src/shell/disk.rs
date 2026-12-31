//! How full the disk of a sandbox is.

/// With less than this free, the files of one more command may not fit.
pub(super) const LEAST_BYTES: u64 = 1024 * 1024;
pub(super) const LEAST_INODES: u64 = 16;

/// From this share in use, in percent, a disk is filling up.
const NEARLY_FULL: u8 = 80;
/// With more than this free a disk is not filling up, whatever share of it is in use: a sandbox without a disk of its
/// own sees the one of its host, which may be large and well used without the agent having any part in it.
const PLENTY_OF_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const PLENTY_OF_INODES: u64 = 250_000;

/// The disk Switchboard's files in a sandbox are on, which is the one the agent works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disk {
    pub bytes: u64,
    pub free_bytes: u64,
    /// Zero on a filesystem that counts none.
    pub inodes: u64,
    pub free_inodes: u64,
}

impl Disk {
    /// Reads what the scripts print: size, free bytes, inodes and free inodes. Nothing when they could not ask.
    pub(super) fn parse<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut number = || words.next()?.parse().ok();
        Some(Self {
            bytes: number()?,
            free_bytes: number()?,
            inodes: number()?,
            free_inodes: number()?,
        })
    }

    /// Whether a command cannot count on writing its files any more.
    pub fn is_full(&self) -> bool {
        self.free_bytes < LEAST_BYTES || (self.inodes > 0 && self.free_inodes < LEAST_INODES)
    }

    /// Whether it is time to make room: most of the space or of the inodes is in use, and not much is left.
    pub fn is_filling_up(&self) -> bool {
        let space = self.space_used() >= NEARLY_FULL && self.free_bytes <= PLENTY_OF_BYTES;
        let inodes = self.inodes_used() >= NEARLY_FULL && self.free_inodes <= PLENTY_OF_INODES;
        space || inodes
    }

    /// How much of the space is used, in percent, rounded down.
    pub fn space_used(&self) -> u8 {
        used(self.bytes, self.free_bytes)
    }

    /// How many of the inodes are used, in percent, rounded down: a disk is full, too, when no file can be created.
    pub fn inodes_used(&self) -> u8 {
        used(self.inodes, self.free_inodes)
    }
}

fn used(all: u64, free: u64) -> u8 {
    if all == 0 {
        return 0;
    }
    let used = u128::from(all.saturating_sub(free)) * 100 / u128::from(all);
    u8::try_from(used).unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn disk(free_bytes: u64, free_inodes: u64) -> Disk {
        Disk {
            bytes: 20 * GIB,
            free_bytes,
            inodes: 1_000_000,
            free_inodes,
        }
    }

    #[test]
    fn what_the_scripts_print_is_read() {
        assert_eq!(
            Disk::parse("100 40 10 5".split(' ')),
            Some(Disk {
                bytes: 100,
                free_bytes: 40,
                inodes: 10,
                free_inodes: 5
            })
        );
        for bad in ["", "100 40 10", "100 x 10 5", "-1 40 10 5"] {
            assert_eq!(Disk::parse(bad.split(' ')), None, "{bad}");
        }
    }

    #[test]
    fn a_disk_is_full_without_space_or_without_inodes() {
        assert!(!disk(GIB, 1_000).is_full());
        assert!(!disk(LEAST_BYTES, LEAST_INODES).is_full());
        assert!(disk(LEAST_BYTES - 1, 1_000).is_full());
        assert!(disk(GIB, LEAST_INODES - 1).is_full());
        let counts_none = Disk {
            inodes: 0,
            free_inodes: 0,
            ..disk(GIB, 0)
        };
        assert!(!counts_none.is_full());
        assert_eq!(counts_none.inodes_used(), 0);
    }

    #[test]
    fn a_disk_fills_up_when_most_of_it_is_in_use_and_little_is_left() {
        assert!(!disk(4 * GIB + 1, 1_000_000).is_filling_up());
        assert!(disk(4 * GIB, 1_000_000).is_filling_up());
        assert!(!disk(20 * GIB, 200_001).is_filling_up());
        assert!(disk(20 * GIB, 200_000).is_filling_up());
        assert!(disk(LEAST_BYTES - 1, 1_000_000).is_filling_up());
        // a large disk that is well used has room all the same
        let large = Disk {
            bytes: 2_000 * GIB,
            free_bytes: 200 * GIB,
            inodes: 100_000_000,
            free_inodes: 10_000_000,
        };
        assert_eq!((large.space_used(), large.inodes_used()), (90, 90));
        assert!(!large.is_filling_up());
        let nearly_out = Disk {
            free_bytes: PLENTY_OF_BYTES,
            ..large
        };
        assert!(nearly_out.is_filling_up());
        let counts_none = Disk {
            inodes: 0,
            free_inodes: 0,
            ..disk(10 * GIB, 0)
        };
        assert!(!counts_none.is_filling_up());
    }

    #[test]
    fn the_share_in_use_is_rounded_down() {
        assert_eq!(disk(20 * GIB, 1_000_000).space_used(), 0);
        assert_eq!(disk(4 * GIB + 1, 1_000_000).space_used(), 79);
        assert_eq!(disk(4 * GIB, 100_000).space_used(), 80);
        assert_eq!(disk(4 * GIB, 100_000).inodes_used(), 90);
        assert_eq!(disk(0, 0).space_used(), 100);
        // more free than there is: no filesystem says so, and nothing breaks if one does
        assert_eq!(disk(30 * GIB, 0).space_used(), 0);
    }
}
