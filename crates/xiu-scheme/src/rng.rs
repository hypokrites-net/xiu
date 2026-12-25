//! The randomness every scheme draws from: splitmix64 (Steele, Lea and Flood, 2014), a small,
//! well-mixed generator that gives the same numbers on every platform. So one seed always gives the
//! same picture.

/// A splitmix64 generator: its state is one number, set by the seed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number from 0 to 1, 1 excluded (53 bits of the next number).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A number from `lo` to `hi`, `hi` excluded.
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    /// 1 or -1, as the next number's lowest bit says.
    pub fn sign(&mut self) -> f64 {
        if self.next_u64() & 1 == 0 { 1.0 } else { -1.0 }
    }

    /// A generator of its own, seeded by this one's next number: a part of a scheme draws from it
    /// without changing what the rest draws.
    pub fn fork(&mut self) -> Rng {
        Rng(self.next_u64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gives_splitmix64s_published_numbers() {
        // the reference sequence for seed 0 (Vigna's splitmix64.c)
        let mut r = Rng::new(0);
        assert_eq!(r.next_u64(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(r.next_u64(), 0x6E78_9E6A_A1B9_65F4);
        assert_eq!(r.next_u64(), 0x06C4_5D18_8009_454F);
    }

    #[test]
    fn the_same_seed_gives_the_same_numbers_and_another_seed_others() {
        let take = |seed: u64| {
            let mut r = Rng::new(seed);
            (0..64).map(|_| r.next_u64()).collect::<Vec<_>>()
        };
        assert_eq!(take(7), take(7));
        assert_ne!(take(7), take(8));
        // a clone goes on as the original does
        let mut a = Rng::new(42);
        a.next_u64();
        let mut b = a.clone();
        assert_eq!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn unit_and_range_stay_within_their_bounds() {
        let mut r = Rng::new(0x5849_5500_2026_1202);
        let mut low = false;
        let mut high = false;
        for _ in 0..100_000 {
            let u = r.unit();
            assert!((0.0..1.0).contains(&u));
            low |= u < 0.01;
            high |= u > 0.99;
            let x = r.range(-2.5, 4.0);
            assert!((-2.5..4.0).contains(&x));
        }
        assert!(low && high, "the whole interval is reached");
    }

    #[test]
    fn signs_come_both_ways_and_a_fork_is_its_own_stream() {
        let mut r = Rng::new(3);
        let signs: Vec<f64> = (0..100).map(|_| r.sign()).collect();
        assert!(signs.contains(&1.0) && signs.contains(&-1.0));
        assert!(signs.iter().all(|s| s.abs() == 1.0));
        let mut parent = Rng::new(9);
        let mut child = parent.fork();
        let mut again = Rng::new(9);
        assert_eq!(child, again.fork());
        assert_ne!(child.next_u64(), parent.next_u64());
    }
}
