//! Population uniqueness from a sample.
//!
//! A row that is unique in a file is not necessarily unique in the population
//! the file was drawn from. If the file is a 1% sample, most of its unique rows
//! have statistical twins who were simply not sampled. What an attacker needs
//! is population uniqueness, and that has to be estimated.
//!
//! Three established estimators, all computed from the same input: the
//! frequency-of-frequencies table of the sample and the sampling fraction.
//!
//! * **Pitman model** (Hoshino 2001): fit the two-parameter Pitman sampling
//!   formula to the class sizes by maximum likelihood, then take the expected
//!   number of singleton classes in a population of size N under the fit.
//! * **Zayatz** (1991): estimate P(population unique | sample unique) by Bayes'
//!   rule, using the sample's class-size distribution as a stand-in for the
//!   population's and the hypergeometric law for sampling.
//! * **Skinner and Elliot** (2002): the probability that a unique match between
//!   a sample-unique record and the population is correct. No model for the
//!   population is needed, only Bernoulli sampling.
//!
//! The choice between the first two follows the decision rule of Dankar et al.
//! (2012) as implemented in ARX, minus the SNB model: Pitman for sampling
//! fractions up to 10%, Zayatz above, Zayatz as the fallback when the Pitman
//! fit fails.

use crate::classes::ClassStats;
use crate::special::{digamma, ln_gamma};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PitmanFit {
    pub theta: f64,
    pub alpha: f64,
    /// Maximised log-likelihood, up to a constant.
    pub log_likelihood: f64,
    /// Both score equations are near zero at the fit.
    pub converged: bool,
    /// Expected number of population uniques under the fit (exact formula).
    pub population_uniques: f64,
    /// The large-N approximation `Gamma(theta+1)/Gamma(theta+alpha) * N^alpha`
    /// used by Hoshino and by ARX, for comparison.
    pub population_uniques_asymptotic: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    /// Sampling fraction 1: the file is the population.
    Census,
    Pitman,
    Zayatz,
}

#[derive(Debug, Clone, Serialize)]
pub struct PopulationEstimate {
    pub sampling_fraction: f64,
    pub population_size: f64,
    pub sample_size: u64,
    pub sample_uniques: u64,
    pub sample_unique_share: f64,
    pub pitman: Option<PitmanFit>,
    /// Zayatz estimate of the number of population uniques.
    pub zayatz_population_uniques: Option<f64>,
    /// Skinner-Elliot: P(a unique match of a sample-unique record is correct).
    pub skinner_elliot_theta: Option<f64>,
    /// Standard error of that estimate (Skinner and Elliot's linearisation).
    pub skinner_elliot_se: Option<f64>,
    pub model: Model,
    /// Estimated number of population uniques under the chosen model.
    pub population_uniques: f64,
    /// Estimated share of the population that is unique. Under simple random
    /// sampling this is also the expected share of the file's rows that are
    /// population unique.
    pub population_unique_share: f64,
    /// Estimated share of the file's unique rows that are population unique.
    pub share_of_sample_uniques_population_unique: f64,
}

/// Log-likelihood of Pitman's sampling formula, dropping terms free of the
/// parameters. `fof` is `(size, count)`.
fn pitman_ll(theta: f64, alpha: f64, fof: &[(u32, u64)], n: f64, u: f64) -> f64 {
    if !(alpha > 0.0 && alpha < 1.0 && theta > -alpha) {
        return f64::NEG_INFINITY;
    }
    // sum_{i=1}^{u-1} ln(theta + i alpha)
    let x = theta / alpha;
    let a = (u - 1.0) * alpha.ln() + ln_gamma(x + u) - ln_gamma(x + 1.0);
    // sum_{i=1}^{n-1} ln(theta + i)
    let b = ln_gamma(theta + n) - ln_gamma(theta + 1.0);
    // sum_j c_j sum_{i=1}^{j-1} ln(i - alpha)
    let base = ln_gamma(1.0 - alpha);
    let c: f64 = fof
        .iter()
        .filter(|&&(j, _)| j > 1)
        .map(|&(j, c)| c as f64 * (ln_gamma(f64::from(j) - alpha) - base))
        .sum();
    a - b + c
}

/// The two score equations (derivatives of the log-likelihood).
fn pitman_score(theta: f64, alpha: f64, fof: &[(u32, u64)], n: f64, u: f64) -> (f64, f64) {
    let x = theta / alpha;
    let d = digamma(x + u) - digamma(x + 1.0);
    let d_theta = d / alpha - (digamma(theta + n) - digamma(theta + 1.0));
    let base = digamma(1.0 - alpha);
    let s: f64 = fof
        .iter()
        .filter(|&&(j, _)| j > 1)
        .map(|&(j, c)| c as f64 * (digamma(f64::from(j) - alpha) - base))
        .sum();
    let d_alpha = ((u - 1.0) - x * d) / alpha - s;
    (d_theta, d_alpha)
}

/// Nelder-Mead in two dimensions, maximising `f`.
fn nelder_mead(f: impl Fn(f64, f64) -> f64, start: (f64, f64), step: f64) -> ((f64, f64), f64) {
    let mut pts = [
        (start, f(start.0, start.1)),
        ((start.0 + step, start.1), f(start.0 + step, start.1)),
        ((start.0, start.1 + step), f(start.0, start.1 + step)),
    ];
    for _ in 0..600 {
        pts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (best, mid, worst) = (pts[0], pts[1], pts[2]);
        let spread = (best.0 .0 - worst.0 .0).abs() + (best.0 .1 - worst.0 .1).abs();
        if spread < 1e-11
            || (best.1 - worst.1).abs() < 1e-13 * (1.0 + best.1.abs()) && spread < 1e-7
        {
            break;
        }
        let cx = f64::midpoint(best.0 .0, mid.0 .0);
        let cy = f64::midpoint(best.0 .1, mid.0 .1);
        let at = |t: f64| {
            let p = (cx + t * (cx - worst.0 .0), cy + t * (cy - worst.0 .1));
            (p, f(p.0, p.1))
        };
        let refl = at(1.0);
        if refl.1 > best.1 {
            let exp = at(2.0);
            pts[2] = if exp.1 > refl.1 { exp } else { refl };
        } else if refl.1 > mid.1 {
            pts[2] = refl;
        } else {
            let con = if refl.1 > worst.1 { at(0.5) } else { at(-0.5) };
            if con.1 > worst.1.max(refl.1.min(worst.1)) {
                pts[2] = con;
            } else {
                for i in 1..3 {
                    let p = (
                        f64::midpoint(pts[i].0 .0, best.0 .0),
                        f64::midpoint(pts[i].0 .1, best.0 .1),
                    );
                    pts[i] = (p, f(p.0, p.1));
                }
            }
        }
    }
    pts.sort_by(|a, b| b.1.total_cmp(&a.1));
    (pts[0].0, pts[0].1)
}

/// Expected number of singleton classes among `pop` items under the
/// two-parameter model: `N * Gamma(theta+alpha+N-1) Gamma(theta+1) /
/// (Gamma(theta+alpha) Gamma(theta+N))`.
pub fn pitman_expected_uniques(theta: f64, alpha: f64, pop: f64) -> f64 {
    if pop <= 1.0 {
        return pop.max(0.0);
    }
    let ln = pop.ln() + ln_gamma(theta + alpha + pop - 1.0) - ln_gamma(theta + alpha)
        + ln_gamma(theta + 1.0)
        - ln_gamma(theta + pop);
    ln.exp().clamp(0.0, pop)
}

/// Maximum-likelihood fit of Pitman's sampling formula to class sizes.
/// `None` when the data cannot identify the parameters (no repeated classes
/// or a single class).
pub fn fit_pitman(fof: &[(u32, u64)], pop: f64) -> Option<PitmanFit> {
    let n: f64 = fof.iter().map(|&(j, c)| f64::from(j) * c as f64).sum();
    let u: f64 = fof.iter().map(|&(_, c)| c as f64).sum();
    if u < 2.0 || n <= u {
        // All rows unique (alpha -> 1) or one class: the likelihood has no
        // interior maximum.
        return None;
    }
    // Unconstrained parametrisation: alpha = logistic(a), theta = e^b - alpha.
    let to_params = |a: f64, b: f64| {
        let alpha = (1.0 / (1.0 + (-a).exp())).clamp(1e-9, 1.0 - 1e-9);
        (b.exp() - alpha, alpha)
    };
    let obj = |a: f64, b: f64| {
        if !(-40.0..=40.0).contains(&a) || !(-40.0..=60.0).contains(&b) {
            return f64::NEG_INFINITY;
        }
        let (theta, alpha) = to_params(a, b);
        let v = pitman_ll(theta, alpha, fof, n, u);
        if v.is_nan() {
            f64::NEG_INFINITY
        } else {
            v
        }
    };
    let c1 = fof
        .iter()
        .find(|&&(j, _)| j == 1)
        .map_or(0.0, |&(_, c)| c as f64);
    let c2 = fof
        .iter()
        .find(|&&(j, _)| j == 2)
        .map_or(1.0, |&(_, c)| c as f64)
        .max(1.0);
    // Starting values from Hoshino 2001 (as used in ARX), then fixed restarts.
    let mut starts: Vec<(f64, f64)> = Vec::new();
    let c = c1 * (c1 - 1.0) / c2;
    let t0 = (n * u * c - c1 * (n - 1.0) * (2.0 * u + c)) / (2.0 * c1 * u + c1 * c - n * c);
    let a0 = (t0 * (c1 - n) + (n - 1.0) * c1) / (n * u);
    if a0 > 0.0 && a0 < 1.0 && t0 > -a0 && t0.is_finite() {
        starts.push(((a0 / (1.0 - a0)).ln(), (t0 + a0).ln()));
    }
    for &(al, th) in &[
        (0.5, 1.0),
        (0.1, 10.0),
        (0.9, 1.0),
        (0.5, 1000.0),
        (0.01, 100.0),
    ] {
        let al: f64 = al;
        starts.push(((al / (1.0 - al)).ln(), (th + al).ln()));
    }
    let mut best: Option<((f64, f64), f64)> = None;
    for s in starts {
        let mut r = nelder_mead(obj, s, 0.5);
        // Restart once from the optimum with a small simplex.
        r = nelder_mead(obj, r.0, 0.05);
        if r.1.is_finite() && best.is_none_or(|b| r.1 > b.1) {
            best = Some(r);
        }
    }
    let ((a, b), ll) = best?;
    let (theta, alpha) = to_params(a, b);
    let (s_theta, s_alpha) = pitman_score(theta, alpha, fof, n, u);
    // Scale-free convergence check: a step of 1% in each parameter changes
    // the log-likelihood by a negligible amount.
    let converged = (s_theta * (theta + alpha) * 0.01).abs() < 1e-3
        && (s_alpha * alpha.min(1.0 - alpha) * 0.01).abs() < 1e-3
        && alpha > 1e-8
        && alpha < 1.0 - 1e-8;
    let asym = (ln_gamma(theta + 1.0) - ln_gamma(theta + alpha) + alpha * pop.ln()).exp();
    Some(PitmanFit {
        theta,
        alpha,
        log_likelihood: ll,
        converged,
        population_uniques: pitman_expected_uniques(theta, alpha, pop),
        population_uniques_asymptotic: asym,
    })
}

/// `ln C(n, k)`.
fn ln_choose(n: f64, k: f64) -> f64 {
    if k < 0.0 || k > n {
        return f64::NEG_INFINITY;
    }
    ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
}

/// P(exactly one of a class of `size` population members lands in a simple
/// random sample of `n` from `pop`): the hypergeometric pmf at 1.
pub fn hypergeometric_one(pop: f64, size: f64, n: f64) -> f64 {
    if size > pop || n > pop {
        return 0.0;
    }
    (size.ln() + ln_choose(pop - size, n - 1.0) - ln_choose(pop, n)).exp()
}

/// Zayatz 1991: estimated number of population uniques.
pub fn zayatz(fof: &[(u32, u64)], pop: f64) -> Option<f64> {
    let n: f64 = fof.iter().map(|&(j, c)| f64::from(j) * c as f64).sum();
    let u: f64 = fof.iter().map(|&(_, c)| c as f64).sum();
    let c1 = fof
        .iter()
        .find(|&&(j, _)| j == 1)
        .map_or(0.0, |&(_, c)| c as f64);
    if n <= 0.0 || pop < n {
        return None;
    }
    if c1 == 0.0 {
        return Some(0.0);
    }
    let pop = pop.round();
    let denom: f64 = fof
        .iter()
        .map(|&(j, c)| (c as f64 / u) * hypergeometric_one(pop, f64::from(j), n))
        .sum();
    if denom <= 0.0 {
        return None;
    }
    let conditional = (c1 / u) * hypergeometric_one(pop, 1.0, n) / denom;
    Some((c1 * conditional / (n / pop)).clamp(0.0, pop))
}

/// Skinner and Elliot 2002: `pi n1 / (pi n1 + 2 (1 - pi) n2)` with n1 sample
/// uniques and n2 sample classes of size two.
pub fn skinner_elliot(fof: &[(u32, u64)], pi: f64) -> Option<f64> {
    let c = |size: u32| {
        fof.iter()
            .find(|&&(j, _)| j == size)
            .map_or(0.0, |&(_, c)| c as f64)
    };
    let (n1, n2) = (c(1), c(2));
    let denom = pi * n1 + 2.0 * (1.0 - pi) * n2;
    (denom > 0.0).then_some(pi * n1 / denom)
}

/// Variance estimator for [`skinner_elliot`]:
/// `theta^2 * 2(1-pi) [3(1-pi) n3 + (2-pi) n2] / [pi n1 + 2(1-pi) n2]^2`.
pub fn skinner_elliot_variance(fof: &[(u32, u64)], pi: f64) -> Option<f64> {
    let c = |size: u32| {
        fof.iter()
            .find(|&&(j, _)| j == size)
            .map_or(0.0, |&(_, c)| c as f64)
    };
    let (n1, n2, n3) = (c(1), c(2), c(3));
    let theta = skinner_elliot(fof, pi)?;
    let denom = pi * n1 + 2.0 * (1.0 - pi) * n2;
    Some(
        theta * theta * 2.0 * (1.0 - pi) * (3.0 * (1.0 - pi) * n3 + (2.0 - pi) * n2)
            / (denom * denom),
    )
}

/// Estimate population uniqueness for a sample with the given class sizes,
/// drawn with sampling fraction `pi` (0 < pi <= 1).
pub fn estimate(stats: &ClassStats, pi: f64) -> PopulationEstimate {
    let n = stats.rows;
    let pi = if pi.is_finite() {
        pi.clamp(1e-12, 1.0)
    } else {
        1.0
    };
    let pop = (n as f64 / pi).max(n as f64);
    let c1 = stats.uniques();
    let mut out = PopulationEstimate {
        sampling_fraction: pi,
        population_size: pop,
        sample_size: n,
        sample_uniques: c1,
        sample_unique_share: stats.unique_share(),
        pitman: None,
        zayatz_population_uniques: None,
        skinner_elliot_theta: None,
        skinner_elliot_se: None,
        model: Model::Census,
        population_uniques: c1 as f64,
        population_unique_share: stats.unique_share(),
        share_of_sample_uniques_population_unique: if c1 > 0 { 1.0 } else { 0.0 },
    };
    if pi >= 1.0 || n == 0 {
        return out;
    }
    out.skinner_elliot_theta = skinner_elliot(&stats.fof, pi);
    out.skinner_elliot_se = skinner_elliot_variance(&stats.fof, pi).map(f64::sqrt);
    if c1 == 0 {
        out.model = Model::Zayatz;
        out.zayatz_population_uniques = Some(0.0);
        out.population_uniques = 0.0;
        out.population_unique_share = 0.0;
        return out;
    }
    out.pitman = fit_pitman(&stats.fof, pop);
    out.zayatz_population_uniques = zayatz(&stats.fof, pop);
    let pitman_ok = out
        .pitman
        .filter(|p| p.converged && p.population_uniques.is_finite());
    let (model, uniques) = match (pi <= 0.1, pitman_ok, out.zayatz_population_uniques) {
        (true, Some(p), _) => (Model::Pitman, p.population_uniques),
        (_, _, Some(z)) => (Model::Zayatz, z),
        (_, Some(p), None) => (Model::Pitman, p.population_uniques),
        // Nothing usable: fall back to the worst case, every sample unique
        // being population unique.
        (_, None, None) => (Model::Census, c1 as f64 / pi),
    };
    // A population unique that was sampled is a sample unique, so the
    // population cannot hold more uniques than c1 / pi in expectation.
    let uniques = uniques.clamp(0.0, c1 as f64 / pi);
    out.model = model;
    out.population_uniques = uniques;
    out.population_unique_share = uniques / pop;
    out.share_of_sample_uniques_population_unique = (uniques * pi / c1 as f64).clamp(0.0, 1.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::KeyKind;
    use crate::dp::testutil::TestRng;
    use crate::dp::Entropy;

    fn unif(rng: &mut TestRng) -> f64 {
        (rng.next_u64().unwrap() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Class sizes of `n` items from the two-parameter Chinese restaurant
    /// process, which is the model behind Pitman's sampling formula.
    fn crp(theta: f64, alpha: f64, n: usize, rng: &mut TestRng) -> Vec<u32> {
        let mut sizes: Vec<u32> = Vec::new();
        // Assign by picking a uniformly random earlier item (join its class)
        // with the size-biased correction for alpha.
        let mut owner: Vec<u32> = Vec::with_capacity(n);
        for i in 0..n {
            let k = sizes.len() as f64;
            let p_new = (theta + alpha * k) / (theta + i as f64);
            if i == 0 || unif(rng) < p_new {
                owner.push(sizes.len() as u32);
                sizes.push(1);
                continue;
            }
            // Existing class c with probability (size_c - alpha) / (i - alpha k):
            // rejection from the size-proportional pick.
            loop {
                let j = (unif(rng) * i as f64) as usize;
                let c = owner[j.min(i - 1)] as usize;
                let s = f64::from(sizes[c]);
                if unif(rng) < (s - alpha) / s {
                    sizes[c] += 1;
                    owner.push(c as u32);
                    break;
                }
            }
        }
        sizes
    }

    /// Bernoulli sample of a population given as class sizes.
    fn subsample(sizes: &[u32], pi: f64, rng: &mut TestRng) -> Vec<u32> {
        sizes
            .iter()
            .map(|&s| (0..s).filter(|_| unif(rng) < pi).count() as u32)
            .collect()
    }

    #[test]
    fn expected_uniques_small_cases() {
        // N = 2: both unique with probability (theta + alpha) / (theta + 1).
        let (t, a) = (1.3, 0.4);
        assert!((pitman_expected_uniques(t, a, 2.0) - 2.0 * (t + a) / (t + 1.0)).abs() < 1e-10);
        assert!((pitman_expected_uniques(t, a, 1.0) - 1.0).abs() < 1e-12);
        // N = 3 by enumeration of the CRP: E[S1] = 3 (t+a)(t+2a) / ((t+1)(t+2))
        //   + 2 * ... simplified to N * prod form.
        let want = 3.0 * (t + a) * (t + a + 1.0) / ((t + 1.0) * (t + 2.0));
        assert!((pitman_expected_uniques(t, a, 3.0) - want).abs() < 1e-10);
    }

    #[test]
    fn expected_uniques_matches_simulation() {
        let mut rng = TestRng::new(21);
        let (theta, alpha, n) = (5.0, 0.6, 3000usize);
        let reps = 300;
        let mut total = 0.0;
        for _ in 0..reps {
            total += crp(theta, alpha, n, &mut rng)
                .iter()
                .filter(|&&s| s == 1)
                .count() as f64;
        }
        let mean = total / f64::from(reps);
        let want = pitman_expected_uniques(theta, alpha, n as f64);
        assert!((mean - want).abs() / want < 0.03, "{mean} vs {want}");
    }

    #[test]
    fn mle_recovers_parameters() {
        let mut rng = TestRng::new(4);
        for &(theta, alpha) in &[(10.0, 0.5), (100.0, 0.2), (2.0, 0.8)] {
            let sizes = crp(theta, alpha, 60_000, &mut rng);
            let s = ClassStats::from_sizes(sizes, KeyKind::Exact);
            let fit = fit_pitman(&s.fof, 1e6).unwrap();
            assert!(fit.converged, "{theta} {alpha}: {fit:?}");
            assert!((fit.alpha - alpha).abs() < 0.04, "{theta} {alpha}: {fit:?}");
            // Theta is weakly identified, so do not compare it to the truth.
            // The fit must be at least as likely as the true parameters.
            let (n, u) = (s.rows as f64, s.classes as f64);
            assert!(
                fit.log_likelihood >= pitman_ll(theta, alpha, &s.fof, n, u),
                "{fit:?}"
            );
            let (st, sa) = pitman_score(
                fit.theta,
                fit.alpha,
                &s.fof,
                s.rows as f64,
                s.classes as f64,
            );
            assert!(st.abs() < 1e-2 && sa.abs() < 1.0, "score {st} {sa}");
        }
    }

    #[test]
    fn score_is_gradient_of_likelihood() {
        let fof = vec![(1u32, 400u64), (2, 120), (3, 40), (7, 9), (30, 2)];
        let n: f64 = fof.iter().map(|&(j, c)| f64::from(j) * c as f64).sum();
        let u: f64 = fof.iter().map(|&(_, c)| c as f64).sum();
        let (t, a) = (12.0, 0.35);
        let h = 1e-5;
        let (st, sa) = pitman_score(t, a, &fof, n, u);
        let nt = (pitman_ll(t + h, a, &fof, n, u) - pitman_ll(t - h, a, &fof, n, u)) / (2.0 * h);
        let na = (pitman_ll(t, a + h, &fof, n, u) - pitman_ll(t, a - h, &fof, n, u)) / (2.0 * h);
        assert!((st - nt).abs() < 1e-5, "{st} vs {nt}");
        assert!((sa - na).abs() < 1e-4, "{sa} vs {na}");
        // And the closed form equals the plain sums.
        let mut direct = 0.0;
        for i in 1..(u as u64) {
            direct += (t + i as f64 * a).ln();
        }
        for i in 1..(n as u64) {
            direct -= (t + i as f64).ln();
        }
        for &(j, c) in &fof {
            for i in 1..j {
                direct += c as f64 * (f64::from(i) - a).ln();
            }
        }
        assert!((direct - pitman_ll(t, a, &fof, n, u)).abs() < 1e-7);
    }

    /// End to end with known truth: build a population, sample it, estimate.
    #[test]
    fn pitman_estimate_tracks_truth_on_pitman_population() {
        let mut rng = TestRng::new(99);
        let pop_sizes = crp(50.0, 0.5, 400_000, &mut rng);
        let truth = pop_sizes.iter().filter(|&&s| s == 1).count() as f64;
        for &pi in &[0.01, 0.05, 0.08] {
            let sample = subsample(&pop_sizes, pi, &mut rng);
            let s = ClassStats::from_sizes(sample, KeyKind::Exact);
            let est = estimate(&s, s.rows as f64 / 400_000.0);
            assert_eq!(est.model, Model::Pitman, "{est:?}");
            let rel = (est.population_uniques - truth).abs() / truth;
            assert!(rel < 0.25, "pi={pi}: {} vs {truth}", est.population_uniques);
        }
    }

    #[test]
    fn hypergeometric_matches_direct() {
        // N = 10, class of 3, sample 4: 3 * C(7,3) / C(10,4) = 105 / 210.
        assert!((hypergeometric_one(10.0, 3.0, 4.0) - 0.5).abs() < 1e-12);
        assert!((hypergeometric_one(10.0, 1.0, 4.0) - 0.4).abs() < 1e-12);
        assert_eq!(hypergeometric_one(10.0, 8.0, 4.0), 0.0);
    }

    #[test]
    fn zayatz_hand_computed() {
        // N = 10, n = 4, sample classes: two singletons and one pair.
        let fof = vec![(1u32, 2u64), (2, 1)];
        let h1 = hypergeometric_one(10.0, 1.0, 4.0);
        let h2 = hypergeometric_one(10.0, 2.0, 4.0);
        let cond = (2.0 / 3.0 * h1) / (2.0 / 3.0 * h1 + 1.0 / 3.0 * h2);
        let want = 2.0 * cond / 0.4;
        assert!((zayatz(&fof, 10.0).unwrap() - want).abs() < 1e-12);
    }

    #[test]
    fn skinner_elliot_formula_and_simulation() {
        let fof = vec![(1u32, 100u64), (2, 50)];
        let th = skinner_elliot(&fof, 0.1).unwrap();
        assert!((th - 10.0 / (10.0 + 90.0)).abs() < 1e-12);
        // Simulation: theta is (sample uniques) / (population size of the
        // classes those sample uniques belong to).
        let mut rng = TestRng::new(8);
        let pop: Vec<u32> = (0..200_000)
            .map(|i| 1 + (i % 7) as u32 % 4 + u32::from(i % 11 == 0) * 3)
            .collect();
        let pi = 0.2;
        let sample = subsample(&pop, pi, &mut rng);
        let num = sample.iter().filter(|&&f| f == 1).count() as f64;
        let den: f64 = pop
            .iter()
            .zip(&sample)
            .filter(|(_, &f)| f == 1)
            .map(|(&big, _)| f64::from(big))
            .sum();
        let truth = num / den;
        let s = ClassStats::from_sizes(sample, KeyKind::Exact);
        let est = skinner_elliot(&s.fof, pi).unwrap();
        assert!((est - truth).abs() < 0.02, "{est} vs {truth}");
    }

    #[test]
    fn census_and_degenerate_inputs() {
        let s = ClassStats::from_sizes([1, 1, 2, 5], KeyKind::Exact);
        let e = estimate(&s, 1.0);
        assert_eq!(e.model, Model::Census);
        assert_eq!(e.population_uniques, 2.0);
        let none = ClassStats::from_sizes([2, 3], KeyKind::Exact);
        let e = estimate(&none, 0.1);
        assert_eq!(e.population_uniques, 0.0);
        let all_unique = ClassStats::from_sizes(vec![1u32; 50], KeyKind::Exact);
        let e = estimate(&all_unique, 0.1);
        assert!(e.pitman.is_none());
        assert!(e.population_unique_share <= 1.0 && e.population_unique_share > 0.0);
        let empty = ClassStats::from_sizes(Vec::<u32>::new(), KeyKind::Exact);
        assert_eq!(estimate(&empty, 0.5).population_uniques, 0.0);
        assert_eq!(estimate(&s, f64::NAN).model, Model::Census);
    }
}
