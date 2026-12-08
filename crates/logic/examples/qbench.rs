//! Benchmark for the quick-search query model: v1 (single stage, 410 KB) against v2
//! (two stages, six languages, new roles), plus the cost of ranking a large library.
//!
//!     cargo run --release -p volta-logic --example qbench
//!
//! Reports cold start, latency percentiles by query length, throughput, CPU usage
//! (CPU seconds per wall second, from /proc), thread scaling and memory.

mod quick_search {
    pub use volta_logic::quick_search::{ItemKind, Order};
}
#[path = "v1/query_model_v1.rs"]
mod v1;

use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use volta_logic::query_model as v2;
use volta_logic::quick_search::{normalize, text_score};

const CORPUS: &[&str] = &[
    "radiohead", "bohemian rhapsody", "kendrick lamar", "blink 182", "the longest day", "new order", "1999", "hotel california",
    "songs from 2019", "longest album", "most played songs", "albums from the 90s", "2005 albums", "shortest track ever", "newest records",
    "oldest songs in my library", "what are my top tracks", "beatles albums from 1969", "show me songs before 1980", "tracks since 2015",
    "lps from the seventies", "latest releases", "songs between 1995 and 2000", "best albums of the 2010s", "longest song by pink floyd",
    "my favorite songs", "never played albums", "songs over 5 minutes", "tracks under 3 minutes", "top 10 songs", "20 newest albums",
    "songs from last year", "most played songs under 4 minutes", "never played songs over 6 minutes", "my favorite albums from last year",
    "show me the shortest tunes before 1980 by pink floyd", "can you show me my favorite albums from the 80s over 40 minutes please",
    "canciones más escuchadas", "álbumes de los 90", "mis canciones favoritas", "chansons les plus écoutées", "albums des années 80",
    "meistgespielte lieder", "alben aus den 90ern", "músicas mais ouvidas", "canzoni più ascoltate", "le mie canzoni preferite",
    "tracks i havent listened to from the eighties longer than 7 minutes by the national in my library",
];

fn rss_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    s.split_whitespace().nth(1).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) * 4.0 / 1024.0
}

/// Process CPU seconds (user + system, all threads), from /proc/self/stat (10 ms ticks).
fn cpu_seconds() -> f64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = s.rsplit(')').next().unwrap_or("");
    let f: Vec<&str> = after.split_whitespace().collect();
    let tick = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (tick(11) + tick(12)) / 100.0
}

fn cpu_model() -> String {
    let s = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    s.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split(':').nth(1)).unwrap_or("unknown").trim().to_string()
}

type Planner = fn(&str);

fn run_v1(q: &str) {
    black_box(v1::plan(black_box(q)));
}
fn run_v2(q: &str) {
    black_box(v2::plan_at(black_box(q), 2026));
}

fn words(q: &str) -> usize {
    v2::tokenize(q).len()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

/// Per-call latency (batches of 8 calls so the timer's own cost stays negligible).
fn latency(run: Planner, queries: &[&str], rounds: usize) -> Vec<f64> {
    let mut out = Vec::with_capacity(queries.len() * rounds);
    for _ in 0..rounds {
        for q in queries {
            let t = Instant::now();
            for _ in 0..8 {
                run(q);
            }
            out.push(t.elapsed().as_secs_f64() / 8.0 * 1e6);
        }
    }
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

fn row(label: &str, v: &[f64]) {
    println!("    {label:<22} n={:<6} p50 {:>7.1}  p90 {:>7.1}  p99 {:>7.1}  max {:>8.1}  mean {:>7.1}  µs", v.len(), percentile(v, 0.5), percentile(v, 0.9), percentile(v, 0.99), v[v.len() - 1], v.iter().sum::<f64>() / v.len() as f64);
}

/// Runs `threads` workers for `secs`; returns (queries per second, cpu cores used).
fn throughput(run: Planner, threads: usize, secs: f64) -> (f64, f64, f64) {
    let stop = AtomicBool::new(false);
    let count = AtomicU64::new(0);
    let word_count = AtomicU64::new(0);
    let words_per_pass: u64 = CORPUS.iter().map(|q| words(q) as u64).sum();
    let (cpu0, t0) = (cpu_seconds(), Instant::now());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let (mut n, mut w) = (0u64, 0u64);
                while !stop.load(Ordering::Relaxed) {
                    for q in CORPUS {
                        run(q);
                    }
                    n += CORPUS.len() as u64;
                    w += words_per_pass;
                }
                count.fetch_add(n, Ordering::Relaxed);
                word_count.fetch_add(w, Ordering::Relaxed);
            });
        }
        std::thread::sleep(Duration::from_secs_f64(secs));
        stop.store(true, Ordering::Relaxed);
    });
    let wall = t0.elapsed().as_secs_f64();
    let cpu = cpu_seconds() - cpu0;
    (count.load(Ordering::Relaxed) as f64 / wall, word_count.load(Ordering::Relaxed) as f64 / wall, cpu / wall)
}

struct Song {
    title: String,
    artist: String,
    album: String,
}

fn library(n: usize) -> Vec<Song> {
    let words = ["night", "river", "golden", "echo", "paper", "silver", "ocean", "dream", "city", "stone", "velvet", "storm", "light", "winter", "drive", "ghost", "summer", "radio"];
    let mut seed = 12345u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    (0..n)
        .map(|_| {
            let mut name = |k: usize| (0..k).map(|_| words[next() % words.len()]).collect::<Vec<_>>().join(" ");
            Song { title: name(3), artist: name(2), album: name(2) }
        })
        .collect()
}

fn rank(songs: &[Song], q: &str) -> f32 {
    let q = normalize(q);
    let mut best = 0f32;
    for s in songs {
        let score = text_score(&q, &s.title).max(text_score(&q, &s.artist) * 0.75).max(text_score(&q, &s.album) * 0.6);
        if score > best {
            best = score;
        }
    }
    best
}

fn main() {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    println!("CPU: {} ({} threads)   arch: {}", cpu_model(), cores, std::env::consts::ARCH);
    println!("weights: v1 {} KB, v2 {} KB\n", std::fs::metadata("crates/logic/examples/v1/query_model_v1.bin").map(|m| m.len() / 1024).unwrap_or(410), std::fs::metadata("crates/logic/assets/query_model.bin").map(|m| m.len() / 1024).unwrap_or(0));

    println!("[1] cold start: first call (loads weights) and memory");
    for (name, run) in [("v1", run_v1 as Planner), ("v2", run_v2 as Planner)] {
        let before = rss_mb();
        let t = Instant::now();
        run("songs from 2019");
        let first = t.elapsed();
        let t = Instant::now();
        run("songs from 2019");
        println!("    {name}: first call {:>7.1} µs, second {:>6.1} µs, RSS +{:.2} MB", first.as_secs_f64() * 1e6, t.elapsed().as_secs_f64() * 1e6, rss_mb() - before);
    }

    println!("\n[2] single-thread latency over {} mixed queries (English, 5 languages, plain titles)", CORPUS.len());
    let buckets: [(&str, fn(usize) -> bool); 4] = [("1-2 words", |w| w <= 2), ("3-5 words", |w| (3..=5).contains(&w)), ("6-9 words", |w| (6..=9).contains(&w)), ("10+ words", |w| w >= 10)];
    for (name, run) in [("v1", run_v1 as Planner), ("v2", run_v2 as Planner)] {
        println!("  {name}");
        for _ in 0..3000 {
            for q in CORPUS {
                run(q);
            }
        }
        row("all queries", &latency(run, CORPUS, 600));
        for (label, f) in buckets {
            let qs: Vec<&str> = CORPUS.iter().copied().filter(|q| f(words(q))).collect();
            if !qs.is_empty() {
                row(label, &latency(run, &qs, 600));
            }
        }
    }

    println!("\n[3] single-thread throughput and CPU usage (3 s each)");
    for (name, run) in [("v1", run_v1 as Planner), ("v2", run_v2 as Planner)] {
        let (qps, wps, cores_used) = throughput(run, 1, 3.0);
        println!("    {name}: {:>9.0} queries/s  {:>10.0} words/s  CPU {:.0}% of one core", qps, wps, cores_used * 100.0);
    }

    println!("\n[4] multi-thread scaling (2 s each; queries/s, cores busy, efficiency vs 1 thread)");
    let mut counts: Vec<usize> = [1, 2, 4, 8, 16, 32, 64].into_iter().filter(|&t| t < cores).collect();
    counts.push(cores);
    counts.dedup();
    for (name, run) in [("v1", run_v1 as Planner), ("v2", run_v2 as Planner)] {
        let mut base = 0.0;
        for &t in &counts {
            let (qps, _, used) = throughput(run, t, 2.0);
            if t == 1 {
                base = qps;
            }
            println!("    {name} {t:>2} threads: {:>10.0} queries/s   {:>5.1} cores busy   efficiency {:>5.1}%", qps, used, qps / (base * t as f64) * 100.0);
        }
    }

    println!("\n[5] what a search costs next to the model: ranking one query over a library (title, artist and album scored per song)");
    for n in [1_000usize, 10_000, 50_000, 200_000] {
        let songs = library(n);
        let t = Instant::now();
        let reps = (2_000_000 / n).max(3);
        for i in 0..reps {
            black_box(rank(&songs, ["night river", "silver ocen", "golden dream city"][i % 3]));
        }
        let one = t.elapsed().as_secs_f64() / reps as f64;
        let cpu0 = cpu_seconds();
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..cores {
                s.spawn(|| {
                    for i in 0..reps {
                        black_box(rank(&songs, ["night river", "silver ocen", "golden dream city"][i % 3]));
                    }
                });
            }
        });
        let wall = t.elapsed().as_secs_f64();
        println!("    {n:>7} songs: {:>8.2} ms/query on 1 thread   ({:>6.0} queries/s with {cores} threads, {:.1} cores busy)", one * 1e3, (reps * cores) as f64 / wall, (cpu_seconds() - cpu0) / wall);
    }
}
