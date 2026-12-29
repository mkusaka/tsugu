use super::{gguf::File, Result};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

pub(crate) struct Tokenizer {
    pub(crate) pieces: Vec<Vec<u8>>,
    pub(crate) eos: usize,
    pub(crate) bos: Option<usize>,
    pub(crate) fim: Option<[usize; 3]>,
    bytes: [usize; 256],
    qwen: bool,
    merges: HashMap<(usize, usize), (usize, usize)>,
}

pub(crate) fn byte_alphabet() -> Vec<char> {
    let mut extra = 255;
    (0..=255)
        .map(|i| {
            let code = match i {
                33..=126 | 161..=172 | 174..=255 => i,
                _ => {
                    extra += 1;
                    extra
                }
            };
            char::from_u32(code).unwrap()
        })
        .collect()
}

impl Tokenizer {
    pub(crate) fn new(file: &mut File) -> Result<Self> {
        if file.strings.get("tokenizer.ggml.model").map(String::as_str) != Some("gpt2") {
            return Err("expected GGUF GPT2 byte tokenizer".into());
        }
        let tokens = file
            .lists
            .remove("tokenizer.ggml.tokens")
            .ok_or("missing vocabulary")?;
        if tokens.len() > 262144 {
            return Err("vocabulary too large".into());
        }
        let ids: HashMap<_, _> = tokens
            .iter()
            .enumerate()
            .map(|(i, t)| (t.as_str(), i))
            .collect();
        let alphabet = byte_alphabet();
        let mut bytes = [0; 256];
        let mut reverse = HashMap::new();
        for (i, c) in alphabet.iter().enumerate() {
            bytes[i] = *ids
                .get(c.to_string().as_str())
                .or_else(|| ids.get("[UNK]"))
                .ok_or("missing byte token")?;
            reverse.insert(*c, i as u8);
        }
        let pieces = tokens
            .iter()
            .map(|t| {
                // Never offer control tokens as source text. Qwen2-Instruct
                // advertises im_end as EOS but also emits endoftext in FIM.
                if (t.starts_with("<|") && t.ends_with("|>"))
                    || matches!(
                        t.as_str(),
                        "[PAD]" | "[UNK]" | "<s>" | "</s>" | "<tool_call>" | "</tool_call>"
                    )
                {
                    return Vec::new();
                }
                t.chars()
                    .map(|c| reverse.get(&c).copied())
                    .collect::<Option<Vec<_>>>()
                    .unwrap_or_default()
            })
            .collect();
        let mut merges = HashMap::new();
        for (rank, m) in file
            .lists
            .remove("tokenizer.ggml.merges")
            .ok_or("missing BPE merges")?
            .iter()
            .enumerate()
        {
            if let Some((a, b)) = m.split_once(' ') {
                if let (Some(&l), Some(&r), Some(&out)) =
                    (ids.get(a), ids.get(b), ids.get(format!("{a}{b}").as_str()))
                {
                    merges.insert((l, r), (rank, out));
                }
            }
        }
        let id = |name: &str| {
            file.numbers
                .get(name)
                .copied()
                .filter(|&n| n < tokens.len() as u64)
                .map(|n| n as usize)
        };
        let eos = id("tokenizer.ggml.eos_token_id").ok_or("invalid EOS")?;
        let bos = id("tokenizer.ggml.bos_token_id");
        // zenz-v1/v2 GGUF labels [PAD] and <s> as BOS and EOS. The
        // trained sequence actually terminates on </s>. Only adjust
        // this exact vocabulary signature, never arbitrary GPT-2 models.
        let (bos, eos) = if ids.get("[PAD]") == bos.as_ref() && ids.get("<s>") == Some(&eos) {
            (Some(eos), ids.get("</s>").copied().unwrap_or(eos))
        } else {
            (bos, eos)
        };
        let markers = |names: [&str; 3]| {
            Some([
                *ids.get(names[0])?,
                *ids.get(names[1])?,
                *ids.get(names[2])?,
            ])
        };
        let fim = markers(["<|fim_prefix|>", "<|fim_suffix|>", "<|fim_middle|>"])
            .or_else(|| markers(["<fim_prefix>", "<fim_suffix>", "<fim_middle>"]))
            .or_else(|| {
                Some([
                    id("tokenizer.ggml.fim_pre_token_id")?,
                    id("tokenizer.ggml.fim_suf_token_id")?,
                    id("tokenizer.ggml.fim_mid_token_id")?,
                ])
            });
        Ok(Self {
            pieces,
            qwen: file
                .strings
                .get("tokenizer.ggml.pre")
                .is_some_and(|s| s == "qwen2"),
            eos,
            bos,
            fim,
            bytes,
            merges,
        })
    }

    pub(crate) fn encode(&self, s: &str) -> Vec<usize> {
        if !self.qwen {
            return self.bpe(s);
        }
        let mut ids = Vec::with_capacity(s.len() / 2);
        // The same identifier often occurs many times in an editor window.
        // Reuse only whole Qwen parts inside this call. Ranges survive output
        // reallocation and no source bytes remain cached across requests.
        let mut seen: HashMap<&str, std::ops::Range<usize>> = HashMap::new();
        for part in split_qwen(s) {
            match part.as_bytes() {
                [a] => ids.push(self.bytes[*a as usize]),
                [a, b] => {
                    let pair = (self.bytes[*a as usize], self.bytes[*b as usize]);
                    if let Some(&(_, id)) = self.merges.get(&pair) {
                        ids.push(id);
                    } else {
                        ids.extend([pair.0, pair.1]);
                    }
                }
                _ if s.len() < 256 => ids.extend(self.bpe(part)),
                _ => {
                    if let Some(range) = seen.get(part) {
                        ids.extend_from_within(range.clone());
                    } else {
                        let start = ids.len();
                        ids.extend(self.bpe(part));
                        seen.insert(part, start..ids.len());
                    }
                }
            }
        }
        ids
    }

    // Store a linked list in flat arrays. Heap entries from previous merges
    // become stale and must be revalidated before either neighbor is consumed.
    fn bpe(&self, s: &str) -> Vec<usize> {
        let n = s.len();
        let mut tokens: Vec<_> = s.bytes().map(|b| self.bytes[b as usize]).collect();
        let mut next: Vec<_> = (1..=n).collect();
        let mut prev: Vec<_> = (0..n).map(|i| i.checked_sub(1).unwrap_or(n)).collect();
        let mut queue = BinaryHeap::new();
        let schedule = |q: &mut BinaryHeap<_>, i: usize, t: &[usize], links: &[usize]| {
            if i < n && links[i] < n {
                let j = links[i];
                if let Some(&(rank, out)) = self.merges.get(&(t[i], t[j])) {
                    q.push(Reverse((rank, i, j, t[i], t[j], out)));
                }
            }
        };
        for i in 0..n {
            schedule(&mut queue, i, &tokens, &next);
        }
        while let Some(Reverse((_, i, j, a, b, out))) = queue.pop() {
            if next[i] != j || tokens[i] != a || tokens[j] != b {
                continue;
            }
            tokens[i] = out;
            tokens[j] = usize::MAX;
            next[i] = next[j];
            if next[i] < n {
                prev[next[i]] = i;
            }
            schedule(&mut queue, prev[i], &tokens, &next);
            schedule(&mut queue, i, &tokens, &next);
        }
        tokens.retain(|&i| i != usize::MAX);
        tokens
    }
}

// Fixed Qwen2 boundaries. Never evaluate regex supplied by the checkpoint.
// For whitespace followed by text, retain the final space for the next
// token. This emulates the tokenizer's negative lookahead in linear time.
fn split_qwen(mut input: &str) -> impl Iterator<Item = &str> {
    static RULES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?:(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+)").unwrap()
    });
    std::iter::from_fn(move || {
        let matched = RULES.find(input)?.as_str();
        let mut n = matched.len();
        if n < input.len()
            && !matched.ends_with(['\n', '\r'])
            && matched.chars().all(char::is_whitespace)
        {
            if let Some((i, _)) = matched.char_indices().next_back().filter(|(i, _)| *i > 0) {
                n = i;
            }
        }
        let (part, rest) = input.split_at(n);
        input = rest;
        Some(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qwen_boundaries_preserve_indent_and_split_numbers() {
        let text = "let x = 123;\n    日本語 can't";
        let parts: Vec<_> = split_qwen(text).collect();
        assert_eq!(
            parts,
            [
                "let",
                " x",
                " =",
                " ",
                "1",
                "2",
                "3",
                ";\n",
                "   ",
                " 日本語",
                " can",
                "'t"
            ]
        );
        assert_eq!(parts.concat(), text);
    }
    fn overlapping_tokenizer() -> Tokenizer {
        let mut file = File::default();
        file.strings
            .insert("tokenizer.ggml.model".into(), "gpt2".into());
        file.numbers.insert("tokenizer.ggml.eos_token_id".into(), 0);
        let mut tokens: Vec<_> = byte_alphabet().iter().map(char::to_string).collect();
        tokens.extend(["aa".into(), "aaa".into()]);
        file.lists.insert("tokenizer.ggml.tokens".into(), tokens);
        file.lists.insert(
            "tokenizer.ggml.merges".into(),
            vec!["a a".into(), "aa a".into()],
        );
        Tokenizer::new(&mut file).unwrap()
    }

    #[test]
    fn qwen_short_and_repeated_parts_match_independent_bpe() {
        let mut t = overlapping_tokenizer();
        t.qwen = true;
        for text in [
            String::new(),
            "aa ab 12 é π あ 👩🏽‍💻\n".into(),
            "aaaaa aa aaaaa aa a\n".repeat(40),
            "fn main() { let x = 123; } // 日本語 can't\r\n".repeat(32),
            "a".repeat(300),
        ] {
            let expected: Vec<_> = split_qwen(&text).flat_map(|part| t.bpe(part)).collect();
            assert_eq!(t.encode(&text), expected);
        }
    }

    #[test]
    fn overlapping_merges_keep_leftmost_match() {
        let t = overlapping_tokenizer();
        assert_eq!(t.encode("aaaaa"), vec![256, 257]);
        let text = "aaこんにちは😀\n";
        assert_eq!(
            t.encode(text)
                .iter()
                .flat_map(|&i| t.pieces[i].clone())
                .collect::<Vec<_>>(),
            text.as_bytes()
        );
    }
}
