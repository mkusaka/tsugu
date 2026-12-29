//! Non-recursive SKK number substitutions. Preserve the user's exact reading.
use crate::Dictionary;

const WIDE: [char; 10] = ['０', '１', '２', '３', '４', '５', '６', '７', '８', '９'];
const DIGIT: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
const FORMAL: [char; 10] = ['零', '壱', '弐', '参', '四', '伍', '六', '七', '八', '九'];

fn positional(raw: &str, formal: bool) -> Option<String> {
    let digits = raw.trim_start_matches('0');
    if digits.is_empty() {
        return Some(if formal { "零" } else { "〇" }.into());
    }
    let (alphabet, small, large) = if formal {
        (FORMAL, ["", "拾", "百", "阡"], ["", "萬", "億", "兆", "京"])
    } else {
        (DIGIT, ["", "十", "百", "千"], ["", "万", "億", "兆", "京"])
    };
    if digits.len() > large.len() * 4 {
        return None;
    }
    let mut out = String::new();
    let mut nonzero = false;
    for (i, b) in digits.bytes().enumerate() {
        let pos = digits.len() - i - 1;
        let place = pos % 4;
        if b != b'0' {
            nonzero = true;
            if formal || b != b'1' || place == 0 {
                out.push(alphabet[(b - b'0') as usize]);
            }
            out.push_str(small[place]);
        }
        if place == 0 && nonzero {
            out.push_str(large[pos / 4]);
            nonzero = false;
        }
    }
    Some(out)
}

fn expand(d: &Dictionary, template: &str, numbers: &[&str]) -> Option<String> {
    let mut parts = template.split('#');
    let mut out = parts.next()?.to_owned();
    for n in numbers {
        let mut part = parts.next()?.chars();
        match part.next()? {
            '0' => out.push_str(n),
            kind @ ('1' | '2') => {
                let alphabet = if kind == '1' { WIDE } else { DIGIT };
                out.extend(n.bytes().map(|b| alphabet[(b - b'0') as usize]));
            }
            kind @ ('3' | '5') => out.push_str(&positional(n, kind == '5')?),
            // One direct lookup only. Never expand the returned surface.
            '4' => out.push_str(&d.exact(n).first()?.surface),
            '8' => {
                for (i, c) in n.chars().enumerate() {
                    if i != 0 && (n.len() - i).is_multiple_of(3) {
                        out.push(',');
                    }
                    out.push(c);
                }
            }
            '9' if n.len() == 2 => {
                out.push(WIDE[(n.as_bytes()[0] - b'0') as usize]);
                out.push(DIGIT[(n.as_bytes()[1] - b'0') as usize]);
            }
            _ => return None,
        }
        out.push_str(part.as_str());
    }
    parts.next().is_none().then_some(out)
}

pub(super) fn append(d: &Dictionary, reading: &str, suffix: &str, options: &mut Vec<String>) {
    if !reading.bytes().any(|b| b.is_ascii_digit()) {
        return;
    }
    let mut key = String::new();
    let mut numbers = Vec::new();
    let mut rest = reading;
    while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
        key.push_str(&rest[..i]);
        key.push('#');
        rest = &rest[i..];
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        numbers.push(&rest[..len]);
        rest = &rest[len..];
    }
    key.push_str(rest);
    let mut add = |template: &str| {
        if let Some(value) = expand(d, template, &numbers) {
            if !options.contains(&value) {
                options.push(value);
            }
        }
    };
    for template in d.skk_candidates(&key, suffix) {
        add(&template);
    }
    if key == "#" {
        add("#1");
        add("#2");
    }
}
