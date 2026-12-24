//! Checks against numbers published in the literature and in the ARX test
//! suite. Sources are cited per test; `docs/validation.md` has the table.

use howunique_core::classes::{ClassStats, KeyKind};
use howunique_core::estimate::{
    estimate, fit_pitman, pitman_expected_uniques, skinner_elliot, skinner_elliot_variance, zayatz,
    Model,
};

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs()
}

/// Hoshino (2001), J. Official Statistics 17(4), Tables 3 to 6: fitted
/// (alpha, theta) and the expected number of population uniques E(S1) for a
/// sample of 27,230 from about 35.85 million.
#[test]
fn hoshino_2001_tables() {
    let cases = [
        (0.917_448, 16_389.753_923, 19_000_174.4),
        (0.520_587, 21_297.598_824, 1_017_904.0),
        (0.140_768, 19_948.932_049, 57_260.1),
        (0.501_239, 2_585.173_765, 308_054.4),
        (0.505_272, 523.377_001, 145_294.2),
        (0.504_301, 525.742_679, 144_053.2),
        (0.443_278, 524.588_977, 72_949.3),
    ];
    for (alpha, theta, published) in cases {
        let got = pitman_expected_uniques(theta, alpha, 35_850_000.0);
        // N is "about 35.85 million" in the paper, hence the loose tolerance.
        assert!(
            rel(got, published) < 1e-5,
            "{alpha} {theta}: {got} vs {published}"
        );
    }
}

fn zayatz_sample() -> Vec<(u32, u64)> {
    vec![
        (1, 5563),
        (2, 591),
        (3, 171),
        (4, 97),
        (5, 54),
        (6, 44),
        (7, 29),
        (8, 23),
        (9, 10),
        (10, 10),
        (11, 10),
        (12, 12),
        (13, 5),
        (14, 5),
        (15, 3),
        (16, 1),
        (17, 3),
        (18, 1),
        (19, 1),
        (22, 1),
        (66, 1),
    ]
}

/// Zayatz (1991), US Census Bureau SRD RR-91/08, section III.C: N = 56,372,
/// n = 9,383. The report prints P(population unique | sample unique) = 0.732;
/// exact arithmetic on its Table 3 gives 0.73328. The true population had
/// 22,026 uniques (its Table 2).
#[test]
fn zayatz_1991_worked_example() {
    let fof = zayatz_sample();
    let n: u64 = fof.iter().map(|&(j, c)| u64::from(j) * c).sum();
    assert_eq!(n, 9383);
    let est = zayatz(&fof, 56_372.0).unwrap();
    let pi = 9383.0 / 56_372.0;
    let p = est * pi / 5563.0;
    assert!((p - 0.732).abs() < 0.002, "P = {p}");
    assert!((p - 0.733_280_459).abs() < 1e-6, "P = {p}");
    assert!(rel(est, 24_507.606_5) < 1e-6, "{est}");
    // Against the truth: Zayatz overshoots by about 11%, Pitman by about 4%.
    let truth = 22_026.0;
    assert!(rel(est, truth) < 0.12);
    let fit = fit_pitman(&fof, 56_372.0).unwrap();
    assert!(fit.converged);
    assert!((fit.alpha - 0.779_565).abs() < 1e-4, "{fit:?}");
    assert!(rel(fit.theta, 968.909) < 1e-3, "{fit:?}");
    assert!(rel(fit.population_uniques, truth) < 0.05, "{fit:?}");
}

fn arx_adult() -> ClassStats {
    let fof: Vec<(u32, u64)> = vec![
        (1, 15512),
        (2, 2098),
        (3, 754),
        (4, 375),
        (5, 189),
        (6, 155),
        (7, 97),
        (8, 73),
        (9, 39),
        (10, 37),
        (11, 29),
        (12, 18),
        (13, 23),
        (14, 14),
        (15, 15),
        (16, 9),
        (17, 11),
        (18, 10),
        (19, 10),
        (20, 5),
        (21, 3),
        (22, 4),
        (23, 3),
        (24, 2),
        (25, 1),
        (26, 3),
        (27, 5),
        (29, 1),
        (30, 2),
        (32, 1),
        (34, 1),
        (35, 1),
        (36, 1),
        (45, 1),
    ];
    let sizes = fof
        .iter()
        .flat_map(|&(j, c)| std::iter::repeat_n(j, c as usize));
    ClassStats::from_sizes(sizes, KeyKind::Exact)
}

/// Constants asserted by ARX's own unit tests (TestRiskMetrics.java) on its
/// copy of the Adult data, 30,162 rows, nine quasi-identifiers. ARX uses the
/// large-N form of the Pitman expectation, so that field is compared tightly
/// and the exact form loosely.
#[test]
fn arx_adult_constants() {
    let s = arx_adult();
    assert_eq!(s.rows, 30_162);
    assert_eq!(s.classes, 19_502);
    assert!((s.mean_row_risk() - 0.646_575_160_798_355_5).abs() < 1e-12);
    assert!((s.unique_share() - 0.514_289_503_348_584_4).abs() < 1e-12);

    let e = estimate(&s, 0.01);
    assert_eq!(e.model, Model::Pitman);
    let fit = e.pitman.unwrap();
    assert!(rel(fit.theta, 3_176.233_517_9) < 1e-4, "{fit:?}");
    assert!((fit.alpha - 0.717_948_948_2).abs() < 1e-6, "{fit:?}");
    let arx = fit.population_uniques_asymptotic / e.population_size;
    assert!((arx - 0.144_608_353_116_738_4).abs() < 2e-6, "{arx}");
    assert!((e.population_unique_share - 0.144_608_353).abs() < 2e-4);

    let e = estimate(&s, 0.1);
    assert_eq!(e.model, Model::Pitman);
    let arx = e.pitman.unwrap().population_uniques_asymptotic / e.population_size;
    assert!((arx - 0.276_849_938_836_535_97).abs() < 2e-6, "{arx}");
    let z = e.zayatz_population_uniques.unwrap() / e.population_size;
    assert!((z - 0.320_740_239_346_618_9).abs() < 1e-9, "{z}");

    let e = estimate(&s, 0.2);
    assert_eq!(e.model, Model::Zayatz);
    assert!((e.population_unique_share - 0.357_709_923_482_912_5).abs() < 1e-9);

    let e = estimate(&s, 1.0);
    assert_eq!(e.model, Model::Census);
    assert!((e.population_unique_share - 0.514_289_503_348_584_4).abs() < 1e-12);
}

/// Skinner and Elliot (2002), JRSS B 64(4): the estimator and its variance,
/// evaluated in closed form on the ARX Adult counts at pi = 0.1.
#[test]
fn skinner_elliot_closed_form() {
    let s = arx_adult();
    let theta = skinner_elliot(&s.fof, 0.1).unwrap();
    assert!((theta - 0.291_163_000_2).abs() < 1e-9, "{theta}");
    let v = skinner_elliot_variance(&s.fof, 0.1).unwrap();
    assert!(rel(v, 3.237_594e-5) < 1e-6, "{v}");
    let z = zayatz_sample();
    let theta = skinner_elliot(&z, 9383.0 / 56_372.0).unwrap();
    assert!((theta - 0.484_483_888_958).abs() < 1e-9, "{theta}");
}
