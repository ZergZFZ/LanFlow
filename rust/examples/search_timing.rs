//! Repeatable warm, in-memory search and ranking on a synthetic workspace.
//! Excludes workspace construction, file I/O, drawing, input latency and icons.
use flickd_preview::workspace::Workspace;
use serde_json::json;
use std::{hint::black_box, path::Path, time::Instant};

const WARMUP: usize = 20;
const SAMPLES: usize = 200;

fn synthetic(count: usize) -> Workspace {
    let groups: Vec<_> = (0..10).map(|group| {
        let items: Vec<_> = (group..count).step_by(10).map(|id| {
            let (name, path, alias) = match id % 4 {
                0 => ("计算器", "C:/Apps/Tools", "Calculator"),
                1 => ("项目报告", "C:/Work/Reports", "Project Report"),
                2 => ("代码编辑器", "D:/Dev/Editors", "Editor"),
                _ => ("配置归档", "D:/Backups", "Case Archive"),
            };
            json!({
                "name": format!("{name} {id:05}"),
                "path": format!("{path}/{id:05}.exe"),
                "aliases": alias,
                "useCount": (id * 17) % 251,
            })
        }).collect();
        json!({"name": format!("Synthetic group {group}"), "items": items})
    }).collect();
    let bytes = serde_json::to_vec(&json!({"groups": groups})).unwrap();
    // An absolute source directory prevents fallback to the current directory.
    // These fixture paths are never dereferenced by parsing or searching.
    Workspace::from_bytes(&bytes, Path::new(if cfg!(windows) { "C:/synthetic" } else { "/synthetic" })).unwrap()
}

fn measure(data: &Workspace, kind: &str, queries: &[&str]) {
    let mut samples = Vec::with_capacity(SAMPLES);
    let mut min_hits = usize::MAX;
    let mut max_hits = 0;
    for (i, &query) in queries.iter().cycle().take(WARMUP + SAMPLES).enumerate() {
        let start = Instant::now();
        let hits = black_box(data.search(None, black_box(query)));
        let elapsed = start.elapsed();
        if i >= WARMUP {
            samples.push(elapsed);
            min_hits = min_hits.min(hits.len());
            max_hits = max_hits.max(hits.len());
        }
    }
    samples.sort_unstable();
    let middle = samples.len() / 2;
    let median = samples[middle - 1] + (samples[middle] - samples[middle - 1]) / 2;
    let p95 = samples[(samples.len() * 95).div_ceil(100) - 1];
    println!("{} items | {kind:9} | n={} hits={min_hits}..={max_hits} median={median:?} p95={p95:?} max={:?}",
        data.items.len(), samples.len(), samples.last().unwrap());
}

fn main() {
    let cases: [(&str, &[&str]); 3] = [
        ("path", &[r"C:\a", "D:/Dev/Editors/", r"C:\Work\Reports\00001.exe", r"Z:\missing\"]),
        ("pinyin", &["j", "js", "jsq", "xmbg", "zzzz"]),
        ("mixed", &["计算器 00000", "Editor", "报告", "代码编", "jsq", r"C:\Work", "zzzz", "00009"]),
    ];
    println!("Synthetic warm search only; {WARMUP} warmups and {SAMPLES} samples per case.");
    for count in [1_000, 5_000, 20_000] {
        let data = synthetic(count);
        for (kind, queries) in cases {
            measure(&data, kind, queries);
        }
    }
}
