//! Differentially private release of integer counts.
//!
//! Noise is discrete Laplace (the two-sided geometric distribution of Ghosh,
//! Roughgarden and Sundararajan 2009), sampled exactly with the integer-only
//! algorithms of Canonne, Kamath and Steinke 2020 (Algorithms 1 and 2). No
//! floating-point number takes part in sampling, so the attack of Mironov 2012
//! on the low bits of floating-point Laplace noise has nothing to work with.
//! Randomness comes from the operating system's CSPRNG.
//!
//! What this does not do: run in constant time. The number of random draws
//! depends on the sampled value, so an observer who can time a single release
//! precisely learns something about the noise (Jin et al. 2022). This is a
//! local batch tool; do not put it behind an interactive query interface.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DpError {
    Entropy(String),
    BadParameter(String),
    BudgetExceeded {
        requested: String,
        remaining: String,
    },
}

impl fmt::Display for DpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DpError::Entropy(e) => write!(f, "could not read system randomness: {e}"),
            DpError::BadParameter(e) => write!(f, "{e}"),
            DpError::BudgetExceeded {
                requested,
                remaining,
            } => write!(
                f,
                "privacy budget exceeded: this release needs epsilon {requested}, {remaining} remains"
            ),
        }
    }
}

impl std::error::Error for DpError {}

/// A source of uniformly random bits.
pub trait Entropy {
    fn next_u64(&mut self) -> Result<u64, DpError>;
}

/// The operating system CSPRNG, read in blocks.
pub struct OsEntropy {
    buf: [u8; 1024],
    pos: usize,
}

impl Default for OsEntropy {
    fn default() -> Self {
        OsEntropy {
            buf: [0; 1024],
            pos: 1024,
        }
    }
}

impl Entropy for OsEntropy {
    fn next_u64(&mut self) -> Result<u64, DpError> {
        if self.pos + 8 > self.buf.len() {
            getrandom::fill(&mut self.buf).map_err(|e| DpError::Entropy(e.to_string()))?;
            self.pos = 0;
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.buf[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(u64::from_le_bytes(b))
    }
}

/// A non-negative rational, kept exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rational {
    pub num: u64,
    pub den: u64,
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Rational {
    pub fn new(num: u64, den: u64) -> Result<Self, DpError> {
        if den == 0 {
            return Err(DpError::BadParameter("denominator is zero".into()));
        }
        let g = gcd(num, den).max(1);
        Ok(Rational {
            num: num / g,
            den: den / g,
        })
    }

    /// Parse `"0.5"`, `"2"` or `"1/3"` exactly.
    pub fn parse(s: &str) -> Result<Self, DpError> {
        let bad = || DpError::BadParameter(format!("not a positive decimal or fraction: {s:?}"));
        let s = s.trim();
        if let Some((a, b)) = s.split_once('/') {
            let num: u64 = a.trim().parse().map_err(|_| bad())?;
            let den: u64 = b.trim().parse().map_err(|_| bad())?;
            return Rational::new(num, den);
        }
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        if int.is_empty() && frac.is_empty() {
            return Err(bad());
        }
        if !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        if frac.len() > 9 {
            return Err(DpError::BadParameter(
                "at most 9 decimal places are supported".into(),
            ));
        }
        let den = 10u64.pow(frac.len() as u32);
        let int: u64 = if int.is_empty() {
            0
        } else {
            int.parse().map_err(|_| bad())?
        };
        let frac: u64 = if frac.is_empty() {
            0
        } else {
            frac.parse().map_err(|_| bad())?
        };
        let num = int
            .checked_mul(den)
            .and_then(|x| x.checked_add(frac))
            .ok_or_else(bad)?;
        Rational::new(num, den)
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    pub fn is_zero(self) -> bool {
        self.num == 0
    }

    /// Exact sum, if it fits.
    pub fn checked_add(self, other: Rational) -> Option<Rational> {
        let g = gcd(self.den, other.den).max(1);
        let den = (self.den / g).checked_mul(other.den)?;
        let a = self.num.checked_mul(other.den / g)?;
        let b = other.num.checked_mul(self.den / g)?;
        Rational::new(a.checked_add(b)?, den).ok()
    }

    /// `self <= other`, exactly.
    pub fn le(self, other: Rational) -> bool {
        u128::from(self.num) * u128::from(other.den) <= u128::from(other.num) * u128::from(self.den)
    }

    /// `self - other` if non-negative and it fits.
    pub fn checked_sub(self, other: Rational) -> Option<Rational> {
        if !other.le(self) {
            return None;
        }
        let g = gcd(self.den, other.den).max(1);
        let den = (self.den / g).checked_mul(other.den)?;
        let a = self.num.checked_mul(other.den / g)?;
        let b = other.num.checked_mul(self.den / g)?;
        Rational::new(a - b, den).ok()
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

/// Uniform integer in `[0, n)` by rejection: no modulo bias.
pub fn uniform_below<E: Entropy>(rng: &mut E, n: u128) -> Result<u128, DpError> {
    debug_assert!(n > 0);
    if n <= 1 {
        return Ok(0);
    }
    let bits = 128 - (n - 1).leading_zeros();
    loop {
        let x = if bits <= 64 {
            let mask = if bits == 64 {
                u64::MAX
            } else {
                (1u64 << bits) - 1
            };
            u128::from(rng.next_u64()? & mask)
        } else {
            let hi_bits = bits - 64;
            let mask = if hi_bits == 64 {
                u64::MAX
            } else {
                (1u64 << hi_bits) - 1
            };
            (u128::from(rng.next_u64()? & mask) << 64) | u128::from(rng.next_u64()?)
        };
        if x < n {
            return Ok(x);
        }
    }
}

/// Bernoulli(num/den), exactly. Requires `num <= den`, `den > 0`.
fn bernoulli<E: Entropy>(rng: &mut E, num: u128, den: u128) -> Result<bool, DpError> {
    Ok(uniform_below(rng, den)? < num)
}

/// Bernoulli(exp(-num/den)) for `0 <= num/den <= 1`. CKS20 Algorithm 1.
fn bernoulli_exp_unit<E: Entropy>(rng: &mut E, num: u128, den: u128) -> Result<bool, DpError> {
    let mut k: u128 = 1;
    loop {
        let d = den
            .checked_mul(k)
            .ok_or_else(|| DpError::BadParameter("parameters too large".into()))?;
        if !bernoulli(rng, num, d)? {
            break;
        }
        k += 1;
    }
    Ok(k % 2 == 1)
}

/// Bernoulli(exp(-num/den)) for any non-negative rational. CKS20 Algorithm 1.
pub fn bernoulli_exp<E: Entropy>(rng: &mut E, num: u128, den: u128) -> Result<bool, DpError> {
    let whole = num / den;
    for _ in 0..whole {
        if !bernoulli_exp_unit(rng, 1, 1)? {
            return Ok(false);
        }
    }
    bernoulli_exp_unit(rng, num % den, den)
}

/// One draw from the discrete Laplace distribution with scale `t/s`:
/// `P(x) = (1 - a) / (1 + a) * a^|x|` with `a = exp(-s/t)`. CKS20 Algorithm 2.
pub fn discrete_laplace<E: Entropy>(rng: &mut E, s: u64, t: u64) -> Result<i64, DpError> {
    if s == 0 || t == 0 {
        return Err(DpError::BadParameter(
            "the noise scale must be positive and finite".into(),
        ));
    }
    let (s, t) = (u128::from(s), u128::from(t));
    loop {
        let u = uniform_below(rng, t)?;
        if !bernoulli_exp_unit(rng, u, t)? {
            continue;
        }
        let mut v: u128 = 0;
        while bernoulli_exp_unit(rng, 1, 1)? {
            v += 1;
        }
        let x = u + t * v;
        let y = x / s;
        let negative = bernoulli(rng, 1, 2)?;
        if negative && y == 0 {
            continue;
        }
        let y = i64::try_from(y)
            .map_err(|_| DpError::BadParameter("noise magnitude overflow".into()))?;
        return Ok(if negative { -y } else { y });
    }
}

/// Which cells exist is itself information. The caller has to say which
/// situation applies.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode")]
pub enum Domain {
    /// The list of cells is public and was fixed without looking at the data
    /// (zero cells included). Pure epsilon-DP.
    Public,
    /// The cells are the non-empty groups of the data. Noisy counts below a
    /// threshold are withheld, which gives (epsilon, delta)-DP.
    Thresholded { delta: f64 },
}

#[derive(Debug, Clone, Copy)]
pub struct ReleaseSpec {
    pub epsilon: Rational,
    /// Most rows any one person contributes across all cells. This is the L1
    /// sensitivity of the histogram when one person is added or removed.
    pub max_contribution: u64,
    pub domain: Domain,
    /// Replace negative noisy counts with zero. Post-processing; costs nothing.
    pub clamp_negative: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Released {
    /// `None` where the cell was withheld by the threshold.
    pub noisy: Vec<Option<i64>>,
    pub epsilon: String,
    pub delta: f64,
    pub sensitivity: u64,
    /// `exp(-epsilon / sensitivity)`, the ratio of the noise distribution.
    pub alpha: f64,
    pub noise_std_dev: f64,
    /// Half-width w such that the noise is within +-w with probability >= 0.95.
    pub noise_95: u64,
    pub threshold: Option<i64>,
    pub withheld: u64,
}

/// Smallest threshold tau such that a person who appears in up to `m` new
/// cells causes any of them to be released with probability at most `delta`.
///
/// For discrete Laplace noise X with ratio a, `P(X >= x) = a^x / (1 + a)` for
/// x >= 1. A new cell holds at most m rows, and there are at most m new cells,
/// so it is enough that `m * P(X >= tau - m) <= delta`.
pub fn threshold(alpha: f64, m: u64, delta: f64) -> Result<i64, DpError> {
    if !(delta > 0.0 && delta < 1.0) {
        return Err(DpError::BadParameter(
            "delta must be strictly between 0 and 1".into(),
        ));
    }
    if !(alpha > 0.0 && alpha < 1.0) {
        return Err(DpError::BadParameter("epsilon out of range".into()));
    }
    let m_f = m as f64;
    let x = ((delta * (1.0 + alpha) / m_f).ln() / alpha.ln()).ceil();
    // One extra step absorbs floating-point rounding in the line above. The
    // threshold is a public constant; rounding it up only withholds more.
    let x = x.max(1.0) + 1.0;
    if !x.is_finite() || x > 1e15 {
        return Err(DpError::BadParameter("threshold out of range".into()));
    }
    Ok(m as i64 + x as i64)
}

pub fn release_counts<E: Entropy>(
    counts: &[u64],
    spec: &ReleaseSpec,
    rng: &mut E,
) -> Result<Released, DpError> {
    if spec.epsilon.is_zero() {
        return Err(DpError::BadParameter("epsilon must be positive".into()));
    }
    if spec.max_contribution == 0 {
        return Err(DpError::BadParameter(
            "max contribution must be at least 1".into(),
        ));
    }
    // Scale = sensitivity / epsilon = (den * m) / num.
    let s = spec.epsilon.num;
    let t = spec
        .epsilon
        .den
        .checked_mul(spec.max_contribution)
        .ok_or_else(|| DpError::BadParameter("sensitivity too large".into()))?;
    let alpha = (-(s as f64) / (t as f64)).exp();
    let (delta, tau) = match spec.domain {
        Domain::Public => (0.0, None),
        Domain::Thresholded { delta } => {
            (delta, Some(threshold(alpha, spec.max_contribution, delta)?))
        }
    };
    let mut noisy = Vec::with_capacity(counts.len());
    let mut withheld = 0u64;
    for &c in counts {
        let c = i64::try_from(c).map_err(|_| DpError::BadParameter("count too large".into()))?;
        let mut v = c
            .checked_add(discrete_laplace(rng, s, t)?)
            .ok_or_else(|| DpError::BadParameter("count overflow".into()))?;
        if let Some(tau) = tau {
            if v < tau {
                withheld += 1;
                noisy.push(None);
                continue;
            }
        }
        if spec.clamp_negative && v < 0 {
            v = 0;
        }
        noisy.push(Some(v));
    }
    // P(|X| > w) = 2 a^(w+1) / (1 + a).
    let mut w = 0u64;
    while 2.0 * alpha.powf((w + 1) as f64) / (1.0 + alpha) > 0.05 && w < 1 << 40 {
        w += 1;
    }
    Ok(Released {
        noisy,
        epsilon: spec.epsilon.to_string(),
        delta,
        sensitivity: spec.max_contribution,
        alpha,
        noise_std_dev: (2.0 * alpha).sqrt() / (1.0 - alpha),
        noise_95: w,
        threshold: tau,
        withheld,
    })
}

/// One recorded release.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LedgerEntry {
    pub label: String,
    /// Exact epsilon as `num/den`.
    pub epsilon: String,
    pub delta: f64,
    pub cells: u64,
    pub unix_time: u64,
}

/// A running account of what has been released about one dataset.
///
/// Totals use basic sequential composition: epsilons add, deltas add (Dwork
/// and Roth 2014, Theorem 3.16). That is a valid bound for any sequence of
/// releases over the same people and never the tightest one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Ledger {
    pub version: u32,
    /// Total epsilon allowed, as `num/den`.
    pub budget_epsilon: String,
    pub entries: Vec<LedgerEntry>,
}

impl Ledger {
    pub fn new(budget: Rational) -> Self {
        Ledger {
            version: 1,
            budget_epsilon: budget.to_string(),
            entries: Vec::new(),
        }
    }

    pub fn budget(&self) -> Result<Rational, DpError> {
        Rational::parse(&self.budget_epsilon)
    }

    pub fn spent(&self) -> Result<Rational, DpError> {
        let mut total = Rational::new(0, 1)?;
        for e in &self.entries {
            total = total
                .checked_add(Rational::parse(&e.epsilon)?)
                .ok_or_else(|| DpError::BadParameter("ledger total overflow".into()))?;
        }
        Ok(total)
    }

    pub fn spent_delta(&self) -> f64 {
        self.entries.iter().map(|e| e.delta).sum()
    }

    pub fn remaining(&self) -> Result<Rational, DpError> {
        let budget = self.budget()?;
        let spent = self.spent()?;
        Ok(budget
            .checked_sub(spent)
            .unwrap_or(Rational { num: 0, den: 1 }))
    }

    /// Record a release, or refuse if it would exceed the budget. Call this
    /// before sampling any noise.
    pub fn charge(&mut self, entry: LedgerEntry) -> Result<(), DpError> {
        let eps = Rational::parse(&entry.epsilon)?;
        let after = self
            .spent()?
            .checked_add(eps)
            .ok_or_else(|| DpError::BadParameter("ledger total overflow".into()))?;
        if !after.le(self.budget()?) {
            return Err(DpError::BudgetExceeded {
                requested: eps.to_string(),
                remaining: self.remaining()?.to_string(),
            });
        }
        self.entries.push(entry);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::{DpError, Entropy};

    /// xoshiro256** for reproducible statistical tests. Not for release noise.
    pub struct TestRng([u64; 4]);

    impl TestRng {
        pub fn new(seed: u64) -> Self {
            let mut z = seed;
            let mut next = || {
                z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut x = z;
                x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                x ^ (x >> 31)
            };
            TestRng([next(), next(), next(), next()])
        }
    }

    impl Entropy for TestRng {
        fn next_u64(&mut self) -> Result<u64, DpError> {
            let s = &mut self.0;
            let r = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
            let t = s[1] << 17;
            s[2] ^= s[0];
            s[3] ^= s[1];
            s[1] ^= s[2];
            s[0] ^= s[3];
            s[2] ^= t;
            s[3] = s[3].rotate_left(45);
            Ok(r)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::TestRng;
    use super::*;
    use std::collections::HashMap;

    /// Upper 99.99% quantile of chi-square, Wilson-Hilferty approximation.
    fn chi2_crit(df: usize) -> f64 {
        let k = df as f64;
        let z = 3.719; // one-sided 1e-4
        k * (1.0 - 2.0 / (9.0 * k) + z * (2.0 / (9.0 * k)).sqrt()).powi(3)
    }

    fn pmf(alpha: f64, x: i64) -> f64 {
        (1.0 - alpha) / (1.0 + alpha) * alpha.powf(x.unsigned_abs() as f64)
    }

    /// Chi-square goodness of fit of the sampler against the exact pmf.
    fn gof(s: u64, t: u64, seed: u64, draws: usize) -> (f64, usize, f64, f64) {
        let alpha = (-(s as f64) / t as f64).exp();
        let mut rng = TestRng::new(seed);
        let mut hist: HashMap<i64, u64> = HashMap::new();
        let (mut sum, mut sumsq) = (0f64, 0f64);
        for _ in 0..draws {
            let x = discrete_laplace(&mut rng, s, t).unwrap();
            *hist.entry(x).or_insert(0) += 1;
            sum += x as f64;
            sumsq += (x as f64) * (x as f64);
        }
        // Bins: each integer whose expected count is >= 20, plus two tails.
        let mut edge = 0i64;
        while pmf(alpha, edge + 1) * draws as f64 >= 20.0 {
            edge += 1;
        }
        let mut chi2 = 0.0;
        let mut bins = 0usize;
        for x in -edge..=edge {
            let e = pmf(alpha, x) * draws as f64;
            let o = *hist.get(&x).unwrap_or(&0) as f64;
            chi2 += (o - e) * (o - e) / e;
            bins += 1;
        }
        let tail_p = alpha.powf((edge + 1) as f64) / (1.0 + alpha);
        for sign in [-1i64, 1] {
            let o: u64 = hist
                .iter()
                .filter(|(&x, _)| x * sign > edge)
                .map(|(_, &c)| c)
                .sum();
            let e = tail_p * draws as f64;
            if e >= 5.0 {
                chi2 += (o as f64 - e) * (o as f64 - e) / e;
                bins += 1;
            }
        }
        let mean = sum / draws as f64;
        let var = sumsq / draws as f64 - mean * mean;
        (chi2, bins - 1, mean, var)
    }

    #[test]
    fn sampler_matches_pmf() {
        // (s, t): scale t/s, i.e. epsilon/sensitivity = s/t.
        for (i, &(s, t)) in [
            (1u64, 1u64),
            (1, 10),
            (1, 2),
            (3, 1),
            (7, 13),
            (1, 100),
            (5, 2),
        ]
        .iter()
        .enumerate()
        {
            let draws = 400_000;
            let (chi2, df, mean, var) = gof(s, t, 1000 + i as u64, draws);
            assert!(
                chi2 < chi2_crit(df),
                "s={s} t={t}: chi2 {chi2:.1} over df {df}"
            );
            let alpha = (-(s as f64) / t as f64).exp();
            let true_var = 2.0 * alpha / ((1.0 - alpha) * (1.0 - alpha));
            let se_mean = (true_var / draws as f64).sqrt();
            assert!(
                mean.abs() < 5.0 * se_mean + 1e-9,
                "s={s} t={t}: mean {mean}"
            );
            assert!(
                (var - true_var).abs() < 0.03 * true_var + 1e-3,
                "s={s} t={t}: var {var} vs {true_var}"
            );
        }
    }

    /// The defining inequality, checked on the empirical output distributions
    /// of two neighbouring counts: P[M(c) = y] <= e^eps * P[M(c+1) = y].
    #[test]
    fn neighbouring_counts_respect_epsilon() {
        let (s, t) = (1u64, 2u64); // epsilon = 0.5, sensitivity 1
        let eps = 0.5f64;
        let draws = 1_000_000usize;
        let mut rng = TestRng::new(7);
        let mut a: HashMap<i64, f64> = HashMap::new();
        let mut b: HashMap<i64, f64> = HashMap::new();
        for _ in 0..draws {
            *a.entry(10 + discrete_laplace(&mut rng, s, t).unwrap())
                .or_insert(0.0) += 1.0;
            *b.entry(11 + discrete_laplace(&mut rng, s, t).unwrap())
                .or_insert(0.0) += 1.0;
        }
        let mut worst = 0f64;
        for (y, &ca) in &a {
            let cb = *b.get(y).unwrap_or(&0.0);
            if ca >= 2000.0 && cb >= 2000.0 {
                worst = worst.max((ca / cb).ln().abs());
            }
        }
        // Sampling error on a ratio of two counts >= 2000 is about 3%.
        assert!(worst <= eps + 0.12, "empirical loss {worst} exceeds {eps}");
        assert!(
            worst >= eps - 0.12,
            "loss {worst} suspiciously far below {eps}"
        );
    }

    #[test]
    fn bernoulli_exp_frequencies() {
        let mut rng = TestRng::new(3);
        for &(num, den) in &[(0u128, 1u128), (1, 3), (1, 1), (5, 2), (17, 4)] {
            let n = 200_000;
            let mut hits = 0u32;
            for _ in 0..n {
                if bernoulli_exp(&mut rng, num, den).unwrap() {
                    hits += 1;
                }
            }
            let p = (-(num as f64) / den as f64).exp();
            let se = (p * (1.0 - p) / f64::from(n)).sqrt();
            let got = f64::from(hits) / f64::from(n);
            assert!(
                (got - p).abs() <= 5.0 * se + 1e-12,
                "{num}/{den}: {got} vs {p}"
            );
        }
    }

    #[test]
    fn uniform_below_is_uniform_and_in_range() {
        let mut rng = TestRng::new(11);
        let n = 7u128;
        let mut hist = [0u32; 7];
        for _ in 0..70_000 {
            let x = uniform_below(&mut rng, n).unwrap();
            assert!(x < n);
            hist[x as usize] += 1;
        }
        let chi2: f64 = hist
            .iter()
            .map(|&o| (f64::from(o) - 10_000.0).powi(2) / 10_000.0)
            .sum();
        assert!(chi2 < chi2_crit(6));
        let big = (1u128 << 100) + 12345;
        for _ in 0..1000 {
            assert!(uniform_below(&mut rng, big).unwrap() < big);
        }
        assert_eq!(uniform_below(&mut rng, 1).unwrap(), 0);
    }

    #[test]
    fn rational_parsing_is_exact() {
        assert_eq!(Rational::parse("0.5").unwrap(), Rational { num: 1, den: 2 });
        assert_eq!(Rational::parse("2").unwrap(), Rational { num: 2, den: 1 });
        assert_eq!(Rational::parse("1/3").unwrap(), Rational { num: 1, den: 3 });
        assert_eq!(
            Rational::parse("0.1").unwrap(),
            Rational { num: 1, den: 10 }
        );
        assert_eq!(Rational::parse(".25").unwrap(), Rational { num: 1, den: 4 });
        assert!(Rational::parse("-1").is_err());
        assert!(Rational::parse("1e-3").is_err());
        assert!(Rational::parse("").is_err());
        assert!(Rational::parse("1/0").is_err());
        assert!(Rational::parse("abc").is_err());
    }

    #[test]
    fn threshold_bound_holds() {
        for &(eps, m, delta) in &[(1.0f64, 1u64, 1e-6f64), (0.1, 1, 1e-9), (2.0, 5, 1e-5)] {
            let alpha = (-eps / m as f64).exp();
            let tau = threshold(alpha, m, delta).unwrap();
            let x = (tau - m as i64) as f64;
            let p_any = m as f64 * alpha.powf(x) / (1.0 + alpha);
            assert!(p_any <= delta, "eps={eps} m={m}: {p_any} > {delta}");
            // And it is not absurdly conservative: two steps lower breaks it.
            let p_lower = m as f64 * alpha.powf(x - 2.0) / (1.0 + alpha);
            assert!(p_lower > delta);
        }
        assert!(threshold(0.5, 1, 0.0).is_err());
        assert!(threshold(0.5, 1, 1.0).is_err());
    }

    #[test]
    fn release_shapes_and_threshold() {
        let mut rng = TestRng::new(5);
        let spec = ReleaseSpec {
            epsilon: Rational::parse("1").unwrap(),
            max_contribution: 1,
            domain: Domain::Thresholded { delta: 1e-6 },
            clamp_negative: true,
        };
        let counts = vec![0, 1, 2, 1000, 5000];
        let r = release_counts(&counts, &spec, &mut rng).unwrap();
        assert_eq!(r.noisy.len(), 5);
        let tau = r.threshold.unwrap();
        assert!(tau > 10);
        assert!(r.noisy[0].is_none() && r.noisy[1].is_none() && r.noisy[2].is_none());
        assert!(r.noisy[3].is_some_and(|v| (v - 1000).abs() < 40));
        assert_eq!(r.withheld, 3);
        let public = ReleaseSpec {
            domain: Domain::Public,
            ..spec
        };
        let r = release_counts(&[0; 500], &public, &mut rng).unwrap();
        assert!(r.noisy.iter().all(|v| v.is_some_and(|x| x >= 0)));
        assert_eq!(r.delta, 0.0);
        assert!(release_counts(
            &[1],
            &ReleaseSpec {
                epsilon: Rational { num: 0, den: 1 },
                ..spec
            },
            &mut rng
        )
        .is_err());
    }

    #[test]
    fn ledger_composes_and_refuses() {
        let mut l = Ledger::new(Rational::parse("1").unwrap());
        let e = |eps: &str| LedgerEntry {
            label: "t".into(),
            epsilon: eps.into(),
            delta: 1e-6,
            cells: 3,
            unix_time: 0,
        };
        l.charge(e("0.5")).unwrap();
        l.charge(e("1/4")).unwrap();
        assert_eq!(l.spent().unwrap(), Rational { num: 3, den: 4 });
        assert_eq!(l.remaining().unwrap(), Rational { num: 1, den: 4 });
        let err = l.charge(e("0.3")).unwrap_err();
        assert!(matches!(err, DpError::BudgetExceeded { .. }));
        assert_eq!(l.entries.len(), 2);
        l.charge(e("0.25")).unwrap();
        assert!(l.remaining().unwrap().is_zero());
        assert!((l.spent_delta() - 3e-6).abs() < 1e-12);
    }

    #[test]
    fn os_entropy_works() {
        let mut e = OsEntropy::default();
        let a = e.next_u64().unwrap();
        let b = e.next_u64().unwrap();
        // 2^-64 chance of a false failure.
        assert_ne!(a, b);
        let x = discrete_laplace(&mut e, 1, 1).unwrap();
        assert!(x.abs() < 100);
    }
}
