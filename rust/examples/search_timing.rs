//! Local search only: excludes drawing, indexing, icon loading and process startup.
use flickd_preview::workspace::Workspace;
use std::{hint::black_box, time::Instant};

fn main() {
    let queries = ["j", "js", "jsb", "jsq", "计算", "画图", "vsc", "Notepad", "zzzz", "system32"];
    for count in [1000, 5000] {
        let data = Workspace::demo(count);
        let mut samples = Vec::new();
        for (i, query) in queries.into_iter().cycle().take(220).enumerate() {
            let start = Instant::now();
            black_box(data.search(None, black_box(query)));
            if i >= 20 {
                samples.push(start.elapsed());
            }
        }
        samples.sort_unstable();
        println!("{count} items, {} searches: median={:?}, p95={:?}, max={:?}",
            samples.len(), samples[99], samples[189], samples[199]);
    }
}
