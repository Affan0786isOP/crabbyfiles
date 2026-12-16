//! Synthetic 100k-folder proof: sort + virtualized window math +
//! thumbnail-cache churn. VM/synthetic only — no real-hardware or
//! painting claim. Run: cargo run --release -p crabby-core \
//!   --example large_folder_bench
use crabby_core::entry::{sort_entries, Entry, Kind, SortKey};
use crabby_core::thumb_cache::{ThumbCache, ThumbKey};
use crabby_core::viewport::Viewport;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let n = 100_000usize;
    let mut entries: Vec<Entry> = (0..n)
        .map(|i| Entry {
            name: format!("photo-{:06}.jpg", (i * 7919) % n),
            path: PathBuf::from(format!("/synthetic/photo-{i:06}.jpg")),
            is_dir: false,
            is_symlink: false,
            is_hidden: false,
            size: (i as u64 * 37) % 5_000_000,
            modified_unix: 1_700_000_000 + i as i64,
            kind: Kind::Image,
            extension: "jpg".into(),
        })
        .collect();
    let t = Instant::now();
    sort_entries(&mut entries, SortKey::Name, true);
    println!(
        "sort 100k by name: {:.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    for cols in [1usize, 6] {
        let v = Viewport::new(n, cols, 28.0, 840.0);
        let frames = 20_000u32;
        let t = Instant::now();
        let (mut checksum, mut max_painted) = (0usize, 0usize);
        for f in 0..frames {
            let scroll = v.max_scroll() * (f as f32 / frames as f32);
            let w = v.visible_window(scroll);
            checksum = checksum.wrapping_add(w.items.start + w.items.end);
            max_painted = max_painted.max(w.items.len());
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / frames as f64;
        println!(
            "viewport cols={cols}: {frames} windows, {us:.3} us/window, \
             max painted {max_painted} of {n} (bound {}), checksum {checksum}",
            v.max_painted_items()
        );
        assert!(max_painted <= v.max_painted_items());
    }

    let mut cache: ThumbCache<u32> = ThumbCache::with_defaults();
    let t = Instant::now();
    for i in 0..n as u64 {
        let k = ThumbKey::new(
            PathBuf::from(format!("/synthetic/{i}.jpg")),
            i,
            42,
            180,
            140,
        );
        cache.insert(k.clone(), i as u32, 180 * 140 * 4);
        let _ = cache.get(&k);
    }
    println!(
        "thumb cache 100k insert+get: {:.2} ms, retained {} entries / {} bytes (budget {}), evictions {}",
        t.elapsed().as_secs_f64() * 1e3,
        cache.len(),
        cache.bytes(),
        cache.budget_bytes(),
        cache.stats().evictions
    );
    assert!(cache.bytes() <= cache.budget_bytes());
}
