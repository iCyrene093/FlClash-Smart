// SPDX-License-Identifier: GPL-3.0-or-later
// Compile the same Rust model implementation used by prepare_concord.sh.
#[allow(dead_code)]
#[path = "../../concord/smart/model.rs"]
mod model;
use std::{env, fs, hint::black_box, time::Instant};
fn main() {
    let path = env::var("PARITY_MODEL").unwrap();
    let start = Instant::now();
    let bytes = fs::read(path).unwrap();
    let m = model::Model::parse(&bytes).unwrap();
    println!("Rust read+parse {:?}", start.elapsed());
    let raw = fs::read("inputs.bin").unwrap();
    let rows: Vec<model::Features> = raw
        .chunks_exact(256)
        .map(|chunk| {
            std::array::from_fn(|i| f64::from_le_bytes(chunk[i * 8..i * 8 + 8].try_into().unwrap()))
        })
        .collect();
    assert_eq!(rows.len(), 10000);
    for i in 0..6 {
        let start = Instant::now();
        let sum: f64 = rows.iter().map(|v| m.raw_predict(black_box(*v))).sum();
        println!("Rust run {i} total {:?} sum {sum:.9}", start.elapsed());
    }
}
