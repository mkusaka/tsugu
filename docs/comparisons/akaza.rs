//! Standalone libakaza adapter for kana-only TSV input.
use libakaza::{
    config::EngineConfig,
    engine::{base::HenkanEngine, bigram_word_viterbi_engine::BigramWordViterbiEngineBuilder},
};
use std::{env, fs};
fn main() {
    let mut args = env::args().skip(1);
    let model = args.next().expect("expected model directory");
    let input = fs::read_to_string(args.next().expect("expected fixture")).unwrap();
    let engine = BigramWordViterbiEngineBuilder::new(EngineConfig {
        model,
        convert_k: 10,
        dict_cache: false,
        ..Default::default()
    })
    .build()
    .unwrap();
    for row in input
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        let paths = engine.convert_k_best(fields[2], None, 10).unwrap();
        let result: String = paths
            .first()
            .into_iter()
            .flat_map(|p| &p.segments)
            .filter_map(|s| s.first())
            .map(|c| c.surface_with_dynamic())
            .collect();
        println!("{}\t{}", fields[0], result);
    }
}
