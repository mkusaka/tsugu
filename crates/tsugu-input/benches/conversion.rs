use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;
use tsugu_input::{romanize, ConversionCache, Dictionary};

fn benchmark(c: &mut Criterion) {
    let mut d = Dictionary::default();
    d.compact();
    let text = "きょうはにほんごにゅうりょくのへんかんてすと";
    let mut group = c.benchmark_group("input");
    group.bench_function("romanization", |b| {
        b.iter(|| romanize(black_box("kyouhanihongonyuuryokunohenkantesuto")))
    });
    group.bench_function("exact", |b| b.iter(|| d.exact(black_box("にほんご"))));
    group.bench_function("top16", |b| b.iter(|| d.convert(black_box(text), 16)));
    group.bench_function("all_prefixes", |b| {
        b.iter(|| {
            for (i, ch) in text.char_indices() {
                black_box(d.convert(&text[..i + ch.len_utf8()], 16));
            }
        })
    });
    group.bench_function("incremental_prefixes", |b| {
        b.iter(|| {
            let mut cache = ConversionCache::default();
            for (i, ch) in text.char_indices() {
                black_box(d.convert_cached(&text[..i + ch.len_utf8()], 16, &mut cache));
            }
        })
    });
    group.finish()
}
criterion_group!(benches, benchmark);
criterion_main!(benches);
