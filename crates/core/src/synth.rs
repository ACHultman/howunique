//! Synthetic data: a made-up population, a "patients" sample drawn from it,
//! and a "roll" that lists everyone with an identifier. No real person is
//! behind any row. The generator is deterministic in its seed, so the
//! benchmarks, the demo page and the linkage example are reproducible, and
//! population uniqueness can be checked against a population that is known.

use std::io::{self, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A sample of the population without names: the file one might release.
    Patients,
    /// Everyone, with an identifier: the file an attacker might hold.
    Roll,
    /// Noise-log style contribution records: coarse by design.
    Noise,
}

#[derive(Debug, Clone, Copy)]
pub struct SynthOptions {
    pub kind: Kind,
    /// Rows to write (for `Patients`: people sampled; for `Roll`: population).
    pub rows: u64,
    /// Size of the population the patients are drawn from.
    pub population: u64,
    pub seed: u64,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, n: u64) -> u64 {
        ((u128::from(self.next()) * u128::from(n)) >> 64) as u64
    }
}

const OCCUPATIONS: [&str; 32] = [
    "retail",
    "nursing",
    "teaching",
    "construction",
    "software",
    "driving",
    "cleaning",
    "accounting",
    "cooking",
    "administration",
    "sales",
    "warehouse",
    "electrician",
    "plumbing",
    "childcare",
    "security",
    "farming",
    "student",
    "retired",
    "unemployed",
    "law",
    "medicine",
    "dentistry",
    "pharmacy",
    "journalism",
    "design",
    "music",
    "fishing",
    "forestry",
    "mining",
    "aviation",
    "veterinary",
];

const DIAGNOSES: [&str; 24] = [
    "J06", "I10", "E11", "M54", "J45", "K21", "F41", "F32", "N39", "L20", "H10", "R51", "G43",
    "E78", "J20", "K59", "M17", "I25", "C50", "C61", "B20", "F20", "G35", "E10",
];

const AREAS: [&str; 22] = [
    "Arbutus Ridge",
    "Downtown",
    "Dunbar-Southlands",
    "Fairview",
    "Grandview-Woodland",
    "Hastings-Sunrise",
    "Kensington-Cedar Cottage",
    "Kerrisdale",
    "Killarney",
    "Kitsilano",
    "Marpole",
    "Mount Pleasant",
    "Oakridge",
    "Renfrew-Collingwood",
    "Riley Park",
    "Shaughnessy",
    "South Cambie",
    "Strathcona",
    "Sunset",
    "Victoria-Fraserview",
    "West End",
    "West Point Grey",
];

const CATEGORIES: [&str; 8] = [
    "construction",
    "music",
    "voices",
    "traffic",
    "dogs",
    "machinery",
    "alarms",
    "other",
];

const LETTERS: &[u8] = b"ABCEGHJKLMNPRSTVXY";

struct Person {
    postcode: String,
    birth: (i64, i64, i64),
    sex: &'static str,
    occupation: &'static str,
    income: u64,
    diagnosis: &'static str,
}

fn postcode(idx: u64) -> String {
    // 50 postcodes per three-character prefix, so truncation means something.
    let fsa = idx / 50;
    let ldu = idx % 50;
    let l = |n: u64| LETTERS[(n % LETTERS.len() as u64) as usize] as char;
    format!(
        "V{}{} {}{}{}",
        fsa / 18 % 10,
        l(fsa),
        ldu / 5 % 10,
        l(ldu * 7 + fsa),
        ldu % 5 + fsa % 5
    )
}

fn person(seed: u64, index: u64, population: u64) -> Person {
    let mut r = Rng(seed ^ index.wrapping_mul(0xd6e8_feb8_6659_fd93));
    r.next();
    let postcodes = (population / 60).max(50);
    let u = r.unit();
    let pc = ((u * u) * postcodes as f64) as u64;
    // Ages 0..=95, thinning out with age.
    let age = (95.0 * (1.0 - (1.0 - r.unit()).sqrt())) as i64;
    let year = 2025 - age;
    let month = 1 + r.below(12) as i64;
    let day = 1 + r.below(28) as i64;
    let s = r.unit();
    let sex = if s < 0.495 {
        "F"
    } else if s < 0.99 {
        "M"
    } else {
        "X"
    };
    let o = r.unit();
    let occupation = OCCUPATIONS[((o * o) * OCCUPATIONS.len() as f64) as usize];
    // Roughly log-normal income, rounded to the hundred.
    let z = (0..6).map(|_| r.unit()).sum::<f64>() - 3.0;
    let income = ((10.6 + 0.55 * z).exp() / 100.0).round() as u64 * 100;
    let d = r.unit();
    let diagnosis = DIAGNOSES[((d * d * d) * DIAGNOSES.len() as f64) as usize];
    Person {
        postcode: postcode(pc),
        birth: (year, month, day),
        sex,
        occupation,
        income,
        diagnosis,
    }
}

/// Write synthetic CSV to `out`.
pub fn write_csv<W: Write>(out: &mut W, opts: &SynthOptions) -> io::Result<()> {
    let pop = opts.population.max(1);
    match opts.kind {
        Kind::Roll => {
            writeln!(out, "person_id,postcode,birth_date,sex")?;
            for i in 0..opts.rows.min(pop) {
                let p = person(opts.seed, i, pop);
                writeln!(
                    out,
                    "P{:09},{},{:04}-{:02}-{:02},{}",
                    i, p.postcode, p.birth.0, p.birth.1, p.birth.2, p.sex
                )?;
            }
        }
        Kind::Patients => {
            writeln!(
                out,
                "record_id,age,sex,postcode,birth_date,occupation,income,diagnosis,admitted_at"
            )?;
            let mut pick = Rng(opts.seed ^ 0x5a17);
            // Selection sampling: exactly `rows` distinct people, in order.
            let rows = opts.rows.min(pop);
            let mut need = rows;
            let mut written = 0u64;
            for i in 0..pop {
                if need == 0 {
                    break;
                }
                if pick.below(pop - i) < need {
                    need -= 1;
                    let p = person(opts.seed, i, pop);
                    let mut r = Rng(opts.seed ^ i.wrapping_mul(0x2545_f491_4f6c_dd1d));
                    let sec = r.below(365 * 86_400);
                    let (doy, rem) = (sec / 86_400, sec % 86_400);
                    let (y, m, d) = crate::infer::civil_from_days(20_089 + doy as i64);
                    writeln!(
                        out,
                        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x},{},{},{},{:04}-{:02}-{:02},{},{},{},{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                        r.next() >> 32,
                        r.next() >> 48,
                        r.next() >> 52,
                        r.next() >> 52,
                        r.next() >> 16,
                        2025 - p.birth.0,
                        p.sex,
                        p.postcode,
                        p.birth.0,
                        p.birth.1,
                        p.birth.2,
                        p.occupation,
                        p.income,
                        p.diagnosis,
                        y,
                        m,
                        d,
                        rem / 3600,
                        rem % 3600 / 60,
                        rem % 60
                    )?;
                    written += 1;
                }
            }
            debug_assert_eq!(written, rows);
        }
        Kind::Noise => {
            writeln!(
                out,
                "date,hour,weekday,area,category,duration,measured,aboveDb,deviceClass"
            )?;
            const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
            const DURATIONS: [&str; 6] = ["<1m", "1-5m", "5-15m", "15-60m", "1-4h", ">4h"];
            const DEVICES: [&str; 5] = [
                "Safari/iOS",
                "Chrome/Android",
                "Chrome/macOS",
                "Firefox/Windows",
                "Chrome/Windows",
            ];
            let mut r = Rng(opts.seed ^ 0x0153);
            for _ in 0..opts.rows {
                let day = 20_089 + r.below(120) as i64;
                let (y, m, d) = crate::infer::civil_from_days(day);
                // Evenings and nights dominate.
                let h = ((r.unit() * r.unit()) * 12.0) as u64;
                let hour = (19 + h) % 24;
                let a = r.unit();
                let area = AREAS[((a * a) * AREAS.len() as f64) as usize];
                let c = r.unit();
                let cat = CATEGORIES[((c * c) * CATEGORIES.len() as f64) as usize];
                writeln!(
                    out,
                    "{:04}-{:02}-{:02},{},{},{},{},{},{},{},{}",
                    y,
                    m,
                    d,
                    hour,
                    DAYS[day.rem_euclid(7) as usize],
                    area,
                    cat,
                    DURATIONS[r.below(6) as usize],
                    if r.unit() < 0.7 { "true" } else { "false" },
                    3 + r.below(30),
                    DEVICES[((r.unit() * r.unit()) * 5.0) as usize]
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{read_csv, CsvOptions};

    fn gen(kind: Kind, rows: u64, population: u64) -> Vec<u8> {
        let mut v = Vec::new();
        write_csv(
            &mut v,
            &SynthOptions {
                kind,
                rows,
                population,
                seed: 7,
            },
        )
        .unwrap();
        v
    }

    #[test]
    fn deterministic_and_well_formed() {
        let a = gen(Kind::Patients, 500, 20_000);
        assert_eq!(a, gen(Kind::Patients, 500, 20_000));
        let t = read_csv(&a[..], &CsvOptions::default()).unwrap();
        assert_eq!(t.rows, 500);
        assert_eq!(t.columns.len(), 9);
        assert_eq!(t.ragged_rows, 0);
        let roll = read_csv(&gen(Kind::Roll, 20_000, 20_000)[..], &CsvOptions::default()).unwrap();
        assert_eq!(roll.rows, 20_000);
        let noise = read_csv(&gen(Kind::Noise, 300, 1)[..], &CsvOptions::default()).unwrap();
        assert_eq!(noise.rows, 300);
        assert_eq!(noise.columns.len(), 9);
    }

    /// Every patient is a member of the roll with the same attributes.
    #[test]
    fn patients_are_drawn_from_the_roll() {
        use crate::linkage::linkage;
        let p = read_csv(&gen(Kind::Patients, 400, 5000)[..], &CsvOptions::default()).unwrap();
        let roll = read_csv(&gen(Kind::Roll, 5000, 5000)[..], &CsvOptions::default()).unwrap();
        let on = [
            (
                p.column_index("postcode").unwrap(),
                roll.column_index("postcode").unwrap(),
            ),
            (
                p.column_index("birth_date").unwrap(),
                roll.column_index("birth_date").unwrap(),
            ),
            (
                p.column_index("sex").unwrap(),
                roll.column_index("sex").unwrap(),
            ),
        ];
        let r = linkage(&p, &roll, &on);
        assert_eq!(r.matched_rows, 400);
    }
}
