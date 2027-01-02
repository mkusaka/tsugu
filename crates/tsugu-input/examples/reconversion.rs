//! Measure explicit reconversion with a local compiled dictionary.
//! Only fixed inputs, timings and aggregate counts are printed.
use std::time::Instant;
use tsugu_input::{Dictionary, Engine, Session};

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .expect("compiled dictionary required");
    let start = Instant::now();
    let mut session = Session::new(Engine::Standard, Dictionary::open(path)?);
    println!("open {} us", start.elapsed().as_micros());
    let option = std::env::args_os().nth(2);
    match option.as_ref().map(|v| v.to_string_lossy()).as_deref() {
        Some("--check-fallback") => return check_fallback(&mut session),
        Some("--pairs") => return compare_pairs(&mut session),
        Some("--long") => {
            long_reconversion(&mut session);
            return Ok(());
        }
        None => (),
        _ => return Err(std::io::Error::other("unrecognized reconversion option")),
    }
    for selection in [
        "APIの変更",
        "この問題を確認します",
        "cargoで日本語を入力",
        "今日",
        "今日は日本語です",
        "東京大学のcargo🦀謎",
        "本日の打ち合わせは午後です",
    ] {
        session.reconvert(selection);
        session.flush();
        let mut samples = [0; 31];
        for sample in &mut samples {
            let t = Instant::now();
            let out = session.reconvert(selection);
            *sample = t.elapsed().as_micros();
            assert!(out.handled);
            session.flush();
        }
        samples.sort_unstable();
        println!("{selection} p50={} us p95={} us", samples[15], samples[29]);
    }
    Ok(())
}

// Public dictionary consistency probe. The exact reading is a regression
// reference for segmentation, not a judgement of lexical correctness.
fn check_fallback(session: &mut Session) -> std::io::Result<()> {
    let mut passed = true;
    for (label, words, expected) in [
        (
            "marks",
            "山﨑 川﨑 岩﨑 島﨑 赤﨑 時々 日々 人々 我々 少々 \
            色々 次々 度々 木々 続々 様々 各々 野々村 佐々木 久々 \
            堂々",
            21,
        ),
        (
            "prefixes",
            "お茶 お金 お腹 お土産 お寿司 ご飯 ご利用 お父さん お母さん お兄さん \
            お姉さん お手洗い お菓子 お客様 お店 お寺 お話 お水 お酒 お米 \
            お前 お早う お疲れ様 お世話 お休み お見舞い お祭り お昼 お湯 お風呂 \
            お弁当 お帰り お盆 お城 お布団 お嬢さん お医者さん お買い物 お正月 お仕事 \
            ご希望 ご家族 ご存知 ご近所 ありがとう御座います お名前 お子様 ご注文 お出かけ お元気 \
            わが国 この間 ひと月 たまに行く ひと目 お代わり お洒落 お裾分け あの人 あの日 \
            お祖父さん お祖母さん ご馳走 ご主人 お辞儀 お大事に お天気 お礼",
            55,
        ),
    ] {
        let mut known = 0;
        let mut matched = 0;
        for word in words.split_whitespace() {
            if let Some(reading) = session.dictionary().reading_for(word) {
                known += 1;
                session.reconvert(&format!("{word}です"));
                matched += usize::from(session.reading() == format!("{reading}です"));
                session.flush();
            }
        }
        println!("{label} known={known} matched={matched}");
        passed &= known == expected && matched == expected;
    }
    if !passed {
        return Err(std::io::Error::other(
            "public dictionary fallback regression",
        ));
    }
    Ok(())
}

fn compare_pairs(session: &mut Session) -> std::io::Result<()> {
    let (mut total, mut readings, mut first) = (0usize, 0usize, 0usize);
    for line in std::io::stdin().lines() {
        let line = line?;
        let Some((reading, surface)) = line
            .split_once('\t')
            .filter(|(r, s)| !r.is_empty() && !s.is_empty() && !s.contains('\t'))
        else {
            return Err(std::io::Error::other(
                "expected reading and surface separated by a tab",
            ));
        };
        let result = session.reconvert(surface);
        total += 1;
        readings += usize::from(session.reading() == reading);
        first += usize::from(result.preedit == surface);
        session.flush();
    }
    if total == 0 {
        return Err(std::io::Error::other("no reading pairs supplied"));
    }
    println!("pairs={total} readings={readings} first={first}");
    Ok(())
}

// Measure only the fixed prose here. Reuse a warm dictionary, never a
// previous composition. Check navigation and the resulting partial commit.
fn long_reconversion(session: &mut Session) {
    use std::hint::black_box;
    use tsugu_input::{utf16_to_byte, Key};

    const TEXTS: [&str; 3] = [
        concat!(
            "今日は雨が降りそうです。駅まで歩く予定を変更して、朝の",
            "会議が終わったら先に荷物を送り、昼休みに電話をかけます",
            "。明日の予定については仕事が終わった後に、もう一度確認",
            "してから返事をします。",
        ),
        concat!(
            "来週の会議で使う資料をまとめました。変更した内容を確認",
            "して、間違いがあれば今日の夕方までに教えてください。明",
            "日の朝は少し早く出発するので、午後にこちらから改めて連",
            "絡します。",
        ),
        concat!(
            "入力画面の設定を変更すると、候補を選んだ後に表示する文",
            "字が変わります。一度保存して画面を開き直し、前の状態に",
            "戻せるか確認してください。明日の朝に動作を検証して結果",
            "を共有します。",
        ),
    ];
    let mut samples: [Vec<u128>; 8] = Default::default();
    for round in 0..=40 {
        for t in TEXTS {
            let mut record = |n: usize, start: Instant| {
                if round != 0 {
                    samples[n].push(start.elapsed().as_nanos());
                }
            };
            let start = Instant::now();
            let panel = session.reconvert(t);
            record(0, start);
            let reading = session.reading();
            let mut pos = 0;
            for step in 0..11 {
                let start = Instant::now();
                let focus = session.handle(Key::Right);
                record(if step == 0 { 1 } else { 2 }, start);
                assert_eq!(focus.preedit, panel.preedit);
                assert!(focus.commit.is_empty());
                let start = Instant::now();
                let part = session.reading();
                record(3, start);
                assert!(!part.is_empty() && reading[pos..].starts_with(&part));
                pos = (pos + part.len()) % reading.len();
            }
            let original = session.reading();
            for _ in 0..5 {
                for key in [Key::Right, Key::Left] {
                    let start = Instant::now();
                    let focus = session.handle(key);
                    record(7, start);
                    assert_eq!(focus.preedit, panel.preedit);
                    assert!(focus.commit.is_empty());
                }
                assert_eq!(session.reading(), original);
            }
            let start = Instant::now();
            let resized = session.handle(Key::Extend);
            record(4, start);
            let cut = utf16_to_byte(&resized.preedit, resized.cursor_utf16).unwrap();
            let partial = session.handle(Key::CommitSegment);
            assert_eq!(partial.commit, &resized.preedit[..cut]);
            assert!(reading.ends_with(&partial.preedit));
            assert_eq!(session.flush(), partial.preedit);
            let start = Instant::now();
            black_box(session.dictionary().convert(&reading, 16));
            record(5, start);
            let start = Instant::now();
            black_box(session.dictionary().segments(&reading));
            record(6, start);
        }
    }
    for (label, mut values) in [
        "reconvert",
        "first_right",
        "next_right",
        "reading",
        "extend",
        "convert16",
        "segments",
        "alternating",
    ]
    .into_iter()
    .zip(samples)
    {
        values.sort_unstable();
        println!(
            "{label} n={} p50_ns={} p95_ns={}",
            values.len(),
            values[values.len().div_ceil(2) - 1],
            values[(values.len() * 95).div_ceil(100) - 1]
        );
    }
}
