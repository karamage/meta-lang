//! Seeded value generation and shrinking for `forall` properties.
//!
//! Everything is deterministic: the same seed always produces the same inputs,
//! so a failing property reproduces exactly on every machine.

use crate::ir::{Charset, Generator};

/// SplitMix64: tiny, fast and statistically solid for test-input generation.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform integer in `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi as i128 - lo as i128 + 1) as u128;
        let r = (self.next_u64() as u128) % span;
        (lo as i128 + r as i128) as i64
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }
}

const UNICODE_SAMPLES: &[&str] = &[
    "é", "ß", "Ω", "ж", "日", "本", "語", "한", "😀", "🚀", "\u{200b}", "\u{0301}", "ﬁ", "€", "¥",
];

fn charset_pick(rng: &mut Rng, cs: Charset) -> String {
    const ALPHA: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const DIGIT: &[u8] = b"0123456789";
    const HEX: &[u8] = b"0123456789abcdef";
    let pick = |rng: &mut Rng, set: &[u8]| (set[rng.below(set.len())] as char).to_string();
    match cs {
        Charset::Alpha => pick(rng, ALPHA),
        Charset::Alnum => pick(rng, ALNUM),
        Charset::Digit => pick(rng, DIGIT),
        Charset::Hex => pick(rng, HEX),
        Charset::Ascii => ((0x20 + rng.below(0x5f) as u8) as char).to_string(),
        Charset::Unicode => {
            if rng.below(3) == 0 {
                UNICODE_SAMPLES[rng.below(UNICODE_SAMPLES.len())].to_string()
            } else {
                ((0x20 + rng.below(0x5f) as u8) as char).to_string()
            }
        }
    }
}

/// Generate a value. The first iterations hit boundary values, which is where
/// most bugs live.
pub fn generate(g: &Generator, rng: &mut Rng, iteration: u32) -> String {
    match g {
        Generator::Int { lo, hi } => {
            let v = match iteration {
                0 => *lo,
                1 => *hi,
                2 if *lo <= 0 && 0 <= *hi => 0,
                _ => rng.range(*lo, *hi),
            };
            v.to_string()
        }
        Generator::Str { min, max, charset } => {
            let len = match iteration {
                0 => *min,
                1 => *max,
                _ => rng.range(*min as i64, *max as i64) as usize,
            };
            let mut s = String::new();
            let mut count = 0;
            while count < len {
                s.push_str(&charset_pick(rng, *charset));
                count += 1;
            }
            s
        }
        Generator::OneOf { values } => {
            let i = iteration as usize;
            if i < values.len() {
                values[i].clone()
            } else {
                values[rng.below(values.len())].clone()
            }
        }
        Generator::Bool => match iteration {
            0 => "false".into(),
            1 => "true".into(),
            _ => if rng.below(2) == 0 { "false" } else { "true" }.into(),
        },
    }
}

/// Candidate simplifications of `value`, most aggressive first.
pub fn shrink(g: &Generator, value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    match g {
        Generator::Int { lo, hi } => {
            let Ok(v) = value.parse::<i64>() else {
                return out;
            };
            let target = 0i64.clamp(*lo, *hi);
            if v == target {
                return out;
            }
            out.push(target.to_string());
            let mut delta = (v as i128 - target as i128) / 2;
            while delta != 0 {
                out.push(((v as i128) - delta).to_string());
                delta /= 2;
            }
            let step = if v > target { v - 1 } else { v + 1 };
            out.push(step.to_string());
        }
        Generator::Str { min, .. } => {
            let chars: Vec<char> = value.chars().collect();
            let n = chars.len();
            if n > *min {
                out.push(chars[..*min].iter().collect());
                if n / 2 >= *min {
                    out.push(chars[..n / 2].iter().collect());
                    out.push(chars[n - n / 2..].iter().collect());
                }
                for i in 0..n.min(32) {
                    let mut c = chars.clone();
                    c.remove(i);
                    out.push(c.into_iter().collect());
                }
            }
            for i in 0..n.min(32) {
                if chars[i] != 'a' {
                    let mut c = chars.clone();
                    c[i] = 'a';
                    out.push(c.into_iter().collect());
                }
            }
        }
        Generator::OneOf { values } => {
            if let Some(idx) = values.iter().position(|v| v == value) {
                out.extend(values[..idx].iter().cloned());
            }
        }
        Generator::Bool => {
            if value == "true" {
                out.push("false".into());
            }
        }
    }
    out.retain(|c| c != value);
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| seen.insert(c.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic() {
        let g = Generator::Str {
            min: 0,
            max: 10,
            charset: Charset::Unicode,
        };
        let a: Vec<String> = {
            let mut r = Rng::new(7);
            (0..20).map(|i| generate(&g, &mut r, i)).collect()
        };
        let b: Vec<String> = {
            let mut r = Rng::new(7);
            (0..20).map(|i| generate(&g, &mut r, i)).collect()
        };
        assert_eq!(a, b);
    }

    #[test]
    fn boundaries_first() {
        let g = Generator::Int { lo: -5, hi: 50 };
        let mut r = Rng::new(1);
        let v: Vec<String> = (0..3).map(|i| generate(&g, &mut r, i)).collect();
        assert_eq!(v, vec!["-5", "50", "0"]);
        for i in 3..200 {
            let n: i64 = generate(&g, &mut r, i).parse().unwrap();
            assert!((-5..=50).contains(&n));
        }
    }

    #[test]
    fn one_of_covers_values_then_samples() {
        let g = Generator::OneOf {
            values: vec!["a".into(), "b".into()],
        };
        let mut r = Rng::new(3);
        assert_eq!(generate(&g, &mut r, 0), "a");
        assert_eq!(generate(&g, &mut r, 1), "b");
        assert!(["a", "b"].contains(&generate(&g, &mut r, 5).as_str()));
    }

    #[test]
    fn int_shrinks_toward_zero() {
        let g = Generator::Int { lo: -100, hi: 100 };
        let s = shrink(&g, "80");
        assert_eq!(s[0], "0");
        assert!(s.contains(&"79".to_string()));
        let g = Generator::Int { lo: 10, hi: 100 };
        assert_eq!(shrink(&g, "80")[0], "10");
    }

    #[test]
    fn string_shrinks_shorter() {
        let g = Generator::Str {
            min: 1,
            max: 10,
            charset: Charset::Ascii,
        };
        let s = shrink(&g, "xyz");
        assert_eq!(s[0], "x");
        assert!(s.iter().all(|c| !c.is_empty()));
    }
}
