use super::*;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
use unicode_casefold::UnicodeCaseFold;

// Every 40-word match has a 21-word seed aligned to a local stride of 20.
const STRIDE: usize = 20;
const SEED: usize = RUN - STRIDE + 1;
const UNKNOWN: u32 = u32::MAX;

static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)SPDX-License-Identifier\s*:|(?:copyright|\(c\)|©)\s+(?:\(c\)\s+)?\d{4}",
        r"|permission\s+is hereby granted|all rights\s+reserved|^[\s#/*-]*licensed under the",
        r"|(?:adapted|ported|copied|borrowed|modified) from\b"
    ))
    .expect("static attribution pattern")
});
static WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\pL\pN_]+").expect("static word pattern"));

fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars()
            .flat_map(char::to_lowercase)
            .case_fold()
            .collect()
    }
}
fn words(text: &str) -> impl Iterator<Item = &str> {
    WORDS.find_iter(text).map(|m| m.as_str())
}

struct Document {
    name: String,
    tokens: Vec<u32>,
}

#[derive(Default)]
pub(super) struct Index {
    // Keep an exact dictionary. Words absent from the local sources cannot
    // participate in any match, so upstream vocabulary never grows this map.
    ids: HashMap<String, u32>,
    dictionary: Vec<String>,
    seeds: HashMap<[u32; SEED], Vec<(usize, usize)>>,
    documents: Vec<Document>,
}

impl Index {
    pub(super) fn len(&self) -> usize {
        self.documents.len()
    }

    pub(super) fn add(&mut self, name: &str, text: &str) -> Result<()> {
        let text = fold(text);
        let mut tokens = Vec::new();
        for word in words(&text) {
            let id = if let Some(id) = self.ids.get(word) {
                *id
            } else {
                let id = u32::try_from(self.ids.len())?;
                ensure!(id != UNKNOWN, "Too many input words");
                self.ids.insert(word.into(), id);
                self.dictionary.push(word.into());
                id
            };
            tokens.push(id);
        }
        for (offset, seed) in tokens.windows(SEED).enumerate().step_by(STRIDE) {
            self.seeds
                .entry(seed.try_into()?)
                .or_default()
                .push((self.documents.len(), offset));
        }
        self.documents.push(Document {
            name: name.to_owned(),
            tokens,
        });
        Ok(())
    }

    fn reviewed(
        &self,
        document: &Document,
        peer: &str,
        remote: &[u32],
        mut a: usize,
        mut b: usize,
    ) -> bool {
        if document.name != "site/package-lock.json" {
            return false;
        }
        let accepted = metadata::accepted(peer);
        if accepted.is_empty() {
            return false;
        }
        let local = &document.tokens;
        while a > 0 && b > 0 && local[a - 1] == remote[b - 1] {
            a -= 1;
            b -= 1;
        }
        let length = local[a..]
            .iter()
            .zip(&remote[b..])
            .take_while(|(x, y)| x == y)
            .count();
        let phrase = local[a..a + length]
            .iter()
            .map(|id| self.dictionary[*id as usize].as_str())
            .collect::<Vec<_>>()
            .join(" ");
        accepted.contains(&sha(phrase.as_bytes()).as_str())
    }

    pub(super) fn matches(&self, text: &str, peer: &str) -> Vec<(&str, usize, usize)> {
        let text = fold(text);
        let tokens = words(&text)
            .map(|w| self.ids.get(w).copied().unwrap_or(UNKNOWN))
            .collect::<Vec<_>>();
        let mut found = HashSet::new();
        let mut result = Vec::new();
        for (pos, seed) in tokens.windows(SEED).enumerate() {
            if seed.contains(&UNKNOWN) {
                continue;
            }
            let Some(candidates) = self.seeds.get(seed) else {
                continue;
            };
            for &(id, start) in candidates {
                if found.contains(&id) {
                    continue;
                }
                let doc = &self.documents[id];
                let original = &doc.tokens;
                let mut before = 0;
                while before < start.min(pos).min(STRIDE - 1)
                    && original[start - before - 1] == tokens[pos - before - 1]
                {
                    before += 1;
                }
                let (a, b) = (start - before, pos - before);
                // Check both sides of the seed including a partial stride at EOF.
                if a + RUN <= original.len()
                    && b + RUN <= tokens.len()
                    && original[a..a + RUN] == tokens[b..b + RUN]
                    && !self.reviewed(doc, peer, &tokens, start, pos)
                {
                    found.insert(id);
                    result.push((doc.name.as_str(), a, b));
                }
            }
        }
        result
    }
}

pub(super) fn project(
    root: &Path,
    files: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> Result<(Index, BTreeMap<String, String>)> {
    let mut index = Index::default();
    let mut checked = BTreeMap::new();
    for (name, data) in files {
        let safe = privacy::safe_name(root, &name);
        ensure!(safe != "<redacted>", "Review restricted source filename");
        ensure!(
            checked.insert(name.clone(), sha(&data)).is_none(),
            "Duplicate input"
        );
        ensure!(
            data.len() <= LIMIT && !data.contains(&0),
            "Review large or binary input {safe}"
        );
        if matches!(
            name.as_str(),
            "LICENSE"
                | "sdk/unity/LICENSE.md"
                | "addons/keldryon/LICENSE"
                | "THIRD_PARTY_LICENSES.txt"
        ) {
            continue; // These inputs have independent license checks.
        }
        let text = std::str::from_utf8(&data)?;
        for (number, line) in text.lines().enumerate() {
            ensure!(
                !MARKER.is_match(line),
                "Review attribution in {safe} line {}",
                number + 1
            );
        }
        index.add(&name, text)?;
    }
    ensure!(!index.seeds.is_empty(), "No source text to compare");
    Ok((index, checked))
}
