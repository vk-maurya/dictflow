//! Transcript cleanup (P0c): fillers, conversational repairs, destutter.
//!
//! Port of BetterWispr `TranscriptCleaner.swift` plus deviations:
//!
//! - the English gate is a V1 settings-only check (`language == "en"` or
//!   `"auto"`) with **no `whatlang` auto-detection** — that is a later task
//!   (P1d). Non-English input is returned `trim()`-only, untouched.
//! - the token IR keeps `word` + `trailing` (punctuation + whitespace) so
//!   re-joining a token list is lossless; punctuation is never dropped, only
//!   *carried* onto the previous surviving token.
//! - `clean.rs` is the single owner of conversational repairs. Word
//!   replacements (`X actually Y`, `X I mean Y` -> `Y`) need a non-pronoun,
//!   non-function-word X and a non-idiom Y; the ambiguous `actually` cue also
//!   requires X and Y to be the same kind of token (numbers, names, colours,
//!   object pronouns, or a determiner-led replacement), so the ordinary adverb
//!   after a noun (`engine actually works`) is left alone. Edit episodes (`no /
//!   sorry / wait / oops`, and comma-set-off `I mean`) need a repeated anchor
//!   (`last repeated word before the cue`) before anything is deleted, so the
//!   default is a no-op rather than a wrong deletion. Existing punctuation on
//!   the token before a deleted range (a sentence break, an opening bracket) is
//!   preserved, and sentence-start capitalisation is decided before the join
//!   rewrites that token's trailing text. `format::apply_backtrack` only drops
//!   whole `scratch that` / `never mind` clauses; `repair` (called by
//!   `engine::rules_preprocess`) and `clean` share `drop_repairs`.
//! - `destutter` protects number words / year pairs and protects emphasis
//!   chains like `more and more and more` (`X and X and …`), while still
//!   collapsing `and then and then we`.
//!
//! Pure functions: `&str -> String`, no I/O, no clocks, no locks, no `unwrap`
//! on user text, saturating counters.

use regex::Regex;

/// One word plus the exact punctuation/whitespace that follows it. A synthetic
/// token with an empty `word` carries any leading text before the first word so
/// that `word + trailing` for every token rebuilds the input byte-for-byte.
#[derive(Clone, Debug)]
struct Token {
    word: String,
    trailing: String,
}

/// Standalone filler words, matched case-insensitively on the whole word.
const FILLERS: &[&str] = &[
    "uh", "um", "umm", "uhm", "er", "erm", "hmm", "hmmm", "mm", "mmm", "ah", "eh", "huh",
];

/// Words whose immediate double is meaningful and must survive (`very very`).
const KEPT_DOUBLES: &[&str] = &["very", "really", "so", "no"];

/// Coordination words that can form an emphasis chain (`more and more and more`).
const CONJUNCTIONS: &[&str] = &["and", "or", "but"];

/// Pronoun guard shared by every repair: a pronoun restart needs a two-word
/// match, and a word replacement never rewrites next to a pronoun (`I actually
/// enjoyed it`, `It actually works`, `we I mean they`). Single copy: the
/// duplicate in `format.rs` was deleted along with its word-list rewrites.
pub(crate) const PRONOUNS: &[&str] = &["i", "we", "they", "he", "she", "it", "you"];

/// Words before the cue that make it an adverb/idiom rather than a word
/// replacement (`This is actually good`, `so I mean it`). Deliberately
/// without `have`/`had`/`we`: `I have red I mean blue` is a repair.
const CUE_PREV_KEEP: &[&str] = &[
    "am", "is", "are", "was", "were", "be", "been", "being", "has", "do", "does", "did",
    "can", "could", "will", "would", "shall", "should", "may", "might", "must", "not",
    "to", "of", "and", "or", "but", "if", "that", "which", "who", "what", "how", "where",
    "when", "why", "as", "than", "so", "very", "just", "also", "still", "always", "never",
    "often", "usually",
];

/// Replacement words that make the cue idiomatic (`so I mean it`,
/// `I mean that`) rather than a correction; a word-replacement repair leaves
/// these untouched instead of guessing. Copulas cover the common
/// `what I mean is ...` / `... I mean is ...` clause.
const CUE_NEXT_KEEP: &[&str] = &[
    "it", "its", "it's", "this", "that", "that's", "these", "those", "so", "yes", "no",
    "what", "which", "when", "where", "who", "why", "how", "really", "well", "like",
    "am", "is", "are", "was", "were", "be", "been", "being",
];

/// Colour words. A swap between two colours (`blue actually red`) is a
/// same-kind correction even though neither word is a number or capitalised.
const COLOR_WORDS: &[&str] = &[
    "red", "blue", "green", "yellow", "orange", "purple", "pink", "black", "white",
    "brown", "grey", "gray", "violet", "indigo", "cyan", "magenta", "silver", "gold",
    "beige", "maroon", "navy", "teal", "turquoise", "lavender", "coral", "olive",
];

/// Object pronouns. They are deliberately not in `PRONOUNS` (the subject
/// pronoun guard), but `to me actually him` is a same-kind correction.
const OBJECT_PRONOUNS: &[&str] = &["me", "him", "her", "us", "them"];

/// Determiners that open a noun phrase; a replacement word introduced by one
/// (`I want the blue I mean the red`, `actually the red`) is a real correction.
const DETERMINERS: &[&str] = &[
    "the", "a", "an", "this", "that", "these", "those", "my", "your", "his", "her", "its",
    "our", "their", "some", "any", "every", "each", "no", "another", "one",
];

/// A lone `sorry` only restarts when the repair opens with a preposition.
const PREPOSITIONS: &[&str] = &["in", "at", "on", "from", "near", "into", "by", "with"];

/// Number words that protect a following `mm` (millimetres) and a repeated word
/// (`twenty twenty five` is a year pair, not a stutter).
const NUMBER_WORDS: &[&str] = &[
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen",
    "nineteen", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    "hundred", "thousand", "million", "billion", "trillion", "dozen", "lakh", "lakhs", "crore",
    "crores", "point",
];

/// How far before/after a cue an anchor may sit (tokens).
const WINDOW: usize = 4;

fn lower(s: &str) -> String {
    s.to_lowercase()
}

fn is_number_like(word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    if word.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    NUMBER_WORDS.contains(&lower(word).as_str())
}

pub(crate) fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// True when `trailing` closes a sentence (so the following word is
/// sentence-initial and should be capitalized after a filler drop).
fn ends_sentence(trailing: &str) -> bool {
    trailing
        .trim_end()
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '.' | '!' | '?' | '\n'))
}

/// Split on Unicode word characters, keeping every non-word byte as the
/// following/preceding token's `trailing`. Rebuilding = concat `word+trailing`.
fn tokenize(text: &str) -> Vec<Token> {
    let re = Regex::new(r"[\p{L}\p{M}\p{N}_'’-]+").expect("token pattern compiles");
    let mut toks: Vec<Token> = Vec::new();
    let mut last = 0usize;
    for m in re.find_iter(text) {
        if let Some(prev) = toks.last_mut() {
            prev.trailing = text[last..m.start()].to_owned();
        } else if m.start() > 0 {
            toks.push(Token {
                word: String::new(),
                trailing: text[..m.start()].to_owned(),
            });
        }
        toks.push(Token {
            word: text[m.start()..m.end()].to_owned(),
            trailing: String::new(),
        });
        last = m.end();
    }
    if let Some(prev) = toks.last_mut() {
        prev.trailing = text[last..].to_owned();
    } else if !text.is_empty() {
        toks.push(Token {
            word: String::new(),
            trailing: text.to_owned(),
        });
    }
    toks
}

/// Drop filler words, set-off `you know`, and fix up capitalization. A dropped
/// token's trailing punctuation is carried onto the previous surviving token.
fn drop_fillers(toks: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(toks.len());
    let mut capitalize_next = false;
    let mut i = 0;
    while i < toks.len() {
        let cur = lower(&toks[i].word);

        // "you know" is only an aside when comma-bounded on both sides.
        if cur == "you" && toks.get(i + 1).is_some_and(|t| lower(&t.word) == "know") {
            let prev_comma = out.last().is_some_and(|t| t.trailing.starts_with(','));
            if prev_comma && toks[i + 1].trailing.starts_with(',') {
                let trailing = toks[i + 1].trailing.clone();
                if let Some(last) = out.last_mut() {
                    last.trailing = trailing;
                }
                i += 2;
                continue;
            }
        }

        if FILLERS.contains(&cur.as_str()) {
            // `mm` after a number means millimetres: keep it.
            let keep_mm = cur == "mm"
                && out
                    .iter()
                    .rev()
                    .find(|t| !t.word.is_empty())
                    .is_some_and(|t| is_number_like(&t.word));
            if !keep_mm {
                let sentence_initial = match out.iter().rev().find(|t| !t.word.is_empty()) {
                    None => true,
                    Some(prev) => ends_sentence(&prev.trailing),
                };
                let trailing = toks[i].trailing.clone();
                if let Some(last) = out.last_mut() {
                    last.trailing = trailing;
                }
                if sentence_initial {
                    capitalize_next = true;
                }
                i += 1;
                continue;
            }
        }

        let mut tok = toks[i].clone();
        if capitalize_next && !tok.word.is_empty() {
            tok.word = capitalize_first(&tok.word);
            capitalize_next = false;
        }
        out.push(tok);
        i += 1;
    }
    out
}

/// Trailing text carried across a deleted repair range. A comma right after
/// the cue (`5 actually, 3`) is cue punctuation, not sentence punctuation, so
/// it is dropped; everything else (spaces, sentence stops) is preserved.
fn carried_trailing(trailing: &str) -> String {
    let trimmed = trailing.trim_start_matches([',', ';', ':']);
    if trimmed.is_empty() {
        " ".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// True when `trailing` holds more than a bare word separator (punctuation,
/// a newline, or the synthetic token's leading text such as `"("`). Such text
/// must survive a repair that deletes the tokens after it.
fn has_punctuation(trailing: &str) -> bool {
    trailing.chars().any(|c| !c.is_whitespace())
}

/// Drop self-corrections (edit episodes). Deletes a contiguous range by
/// carrying the range's final trailing onto the token that precedes it.
/// A range that starts at token 0 has no predecessor; if the replaced word was
/// capitalized (sentence start), the replacement keeps that capitalization.
/// A cue preceded by a sentence break (`at 5. Actually, 3.`) opens a new
/// sentence rather than replacing a word of the previous one.
///
/// When the token before the range already carries punctuation (a sentence
/// stop like `"5. "`, or an opening bracket/quote stored on the synthetic
/// leading token for `"(blue actually red)"`), that punctuation is part of the
/// surviving text and is kept alongside the range's trailing text; otherwise
/// the join would lose `". "` and skip sentence-start capitalisation.
fn drop_repairs(mut toks: Vec<Token>) -> Vec<Token> {
    let mut i = 0;
    while i < toks.len() {
        let Some(rep) = repair_at(&toks, i) else {
            i += 1;
            continue;
        };
        let (a, b) = (rep.a, rep.b);
        if b < toks.len() && a <= b {
            let range_trailing = carried_trailing(&toks[b].trailing);
            // Token 0 is the synthetic leading token when the text opens with
            // non-word characters (`(`, `"`, `--`); it is never a repair token,
            // so a repair starting at index 1 (`(blue actually red)`) joins
            // after that leading text instead of overwriting it.
            let synthetic_lead = a == 1 && toks.first().is_some_and(|t| t.word.is_empty());
            let lead_upper = (a == 0 || synthetic_lead)
                && toks[a]
                    .word
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_uppercase());
            // Sentence start is decided from the *original* punctuation of the
            // preceding token, before the join rewrites it.
            let prev_trailing = a.checked_sub(1).map(|p| toks[p].trailing.as_str());
            let sentence_start = prev_trailing.is_some_and(ends_sentence) || lead_upper;

            let merged = match prev_trailing {
                // Keep existing punctuation on the surviving token rather than
                // replacing it with the deleted range's trailing text:
                // - a sentence stop (`at 5. Tuesday actually Wednesday.`) must
                //   survive so the next word is capitalised;
                // - a word replacement's leading comma/bracket is prior text;
                // - the synthetic leading token is the document's opening text.
                // For edit episodes (`the, no sorry, the park`) the comma after
                // the anchor is part of the deleted episode, so only a sentence
                // stop or synthetic leading text is kept.
                Some(t)
                    if has_punctuation(t)
                        && (ends_sentence(t) || rep.word_replacement || synthetic_lead) =>
                {
                    let mut base = t.trim_end().to_owned();
                    // An opening bracket/quote (e.g. the synthetic leading token
                    // for `"(blue actually red)"`) joins the replacement with no
                    // space; a closing quote after punctuation (`." `) does not.
                    let opens = !ends_sentence(&base)
                        && base
                            .chars()
                            .last()
                            .is_some_and(|c| matches!(c, '(' | '[' | '{' | '"' | '\'' | '“' | '‘'));
                    let rt = range_trailing.trim_start();
                    if !opens {
                        base.push(' ');
                    }
                    base.push_str(rt);
                    base
                }
                _ => range_trailing,
            };
            if a > 0 {
                toks[a - 1].trailing = merged;
            }
            toks.drain(a..=b);
            if sentence_start {
                if let Some(tok) = toks.get_mut(a) {
                    if !tok.word.is_empty() {
                        tok.word = capitalize_first(&tok.word);
                    }
                }
            }
            // A deletion can expose a new cue earlier in the sentence
            // (`blue I mean red I mean green`); rescan from the join point.
            i = a.saturating_sub(1);
            continue;
        }
        i += 1;
    }
    toks
}

/// An inclusive token range to delete, plus how the join should treat the
/// punctuation on the token before the range.
#[derive(Clone, Copy, Debug)]
struct RepairRange {
    a: usize,
    b: usize,
    /// True for word replacements (`X actually Y`, `X I mean Y`); false for
    /// edit episodes (`no / sorry / wait / oops`, anchored `I mean,`).
    word_replacement: bool,
}

fn is_capitalised(toks: &[Token], idx: usize) -> bool {
    toks[idx]
        .word
        .chars()
        .next()
        .is_some_and(|c| c.is_uppercase())
}

/// A word that can stand on either side of a word-replacement cue: non-empty
/// content, not a pronoun/guard word and not a cue word itself.
fn is_repair_candidate(toks: &[Token], idx: usize) -> bool {
    let w = lower(&toks[idx].word);
    !w.is_empty()
        && !PRONOUNS.contains(&w.as_str())
        && !CUE_PREV_KEEP.contains(&w.as_str())
        && !CUE_NEXT_KEEP.contains(&w.as_str())
        && !matches!(
            w.as_str(),
            "actually" | "mean" | "sorry" | "wait" | "oops" | "no"
        )
}

/// True when `Y` opens a fresh noun/number phrase: a number or determiner
/// itself (`I want the blue I mean the red`, `at 5 actually 3`), or a word
/// preceded by a determiner/number (`actually the red`, `actually 3 chips`).
/// A bare lowercase verb after a noun (`engine actually works`) does not.
fn starts_content_phrase(toks: &[Token], y: usize) -> bool {
    let w = lower(&toks[y].word);
    if is_number_like(&w) || DETERMINERS.contains(&w.as_str()) {
        return true;
    }
    if y > 0 {
        let before = lower(&toks[y - 1].word);
        if DETERMINERS.contains(&before.as_str()) || is_number_like(&before) {
            return true;
        }
    }
    false
}

/// Same-kind guard for word replacements: `X` and `Y` must be the same kind of
/// content word (numbers, capitalised names, colours, object pronouns), or `Y`
/// must open a fresh determiner/number phrase. This keeps the ordinary adverb
/// reading after a noun (`the new engine actually works`, `the plan actually
/// helps`) from deleting a content word, while still pruning real corrections
/// (`at 5 actually 3`, `blue actually red`, `me actually him`,
/// `Sam actually Sarah`, `the 3 actually 5 chips`).
fn operands_compatible(toks: &[Token], x: usize, y: usize) -> bool {
    if !is_repair_candidate(toks, x) || !is_repair_candidate(toks, y) {
        return false;
    }
    let wx = lower(&toks[x].word);
    let wy = lower(&toks[y].word);
    let x_cap = is_capitalised(toks, x);
    let y_cap = is_capitalised(toks, y);
    if (is_number_like(&wx) || x_cap) && (is_number_like(&wy) || y_cap) {
        return true;
    }
    if COLOR_WORDS.contains(&wx.as_str()) && COLOR_WORDS.contains(&wy.as_str()) {
        return true;
    }
    let x_obj = OBJECT_PRONOUNS.contains(&wx.as_str());
    let y_obj = OBJECT_PRONOUNS.contains(&wy.as_str());
    if (x_obj && y_obj) || (x_obj && y_cap) || (x_cap && y_obj) {
        return true;
    }
    starts_content_phrase(toks, y)
}

/// If the word after the cue is a preposition followed by a number, name or
/// colour (`actually at 3`, `actually in Delhi`), the replacement phrase starts
/// at that head word and the preposition is deleted with the cue.
fn preposition_tail(toks: &[Token], cue_end: usize) -> Option<usize> {
    let w = lower(&toks[cue_end].word);
    if !PREPOSITIONS.contains(&w.as_str()) {
        return None;
    }
    let head = cue_end + 1;
    let hw = lower(&toks.get(head)?.word);
    if is_number_like(&hw) || is_capitalised(toks, head) || COLOR_WORDS.contains(&hw.as_str()) {
        Some(head)
    } else {
        None
    }
}

/// Word replacement `X <cue> Y` -> `Y`. Returns `None` when the cue is an
/// adverb/idiom (`so I mean it`, `This is actually good`, `It actually works`,
/// `what I mean is`, `you know what I mean though`) or at the start of the
/// sentence (`Actually I think ...`, `I mean it`). Pronoun and function-word
/// guards apply to both cues, so `we I mean they should go` is left alone.
///
/// `same_kind` is set for `actually`, which is ambiguous between a repair
/// (`5 actually 3`) and the ordinary adverb after a noun (`engine actually
/// works`): there `X` and `Y` must be the same kind of token. `I mean` is
/// unambiguously a repair cue, so it keeps the broader word-replacement rule.
fn word_replacement(
    toks: &[Token],
    i: usize,
    cue_end: usize,
    same_kind: bool,
) -> Option<RepairRange> {
    if i == 0 || cue_end >= toks.len() || ends_sentence(&toks[i - 1].trailing) {
        return None;
    }
    let x = i - 1;
    let prev = lower(&toks[x].word);
    let next = lower(&toks[cue_end].word);
    if PRONOUNS.contains(&prev.as_str())
        || PRONOUNS.contains(&next.as_str())
        || CUE_PREV_KEEP.contains(&prev.as_str())
        || CUE_NEXT_KEEP.contains(&next.as_str())
    {
        return None;
    }
    // `X actually at Y` replaces X with the phrase headed at Y (the preposition
    // goes too); otherwise the replacement is the single word at `cue_end`.
    let (y, last_deleted) = match preposition_tail(toks, cue_end) {
        Some(head) => (head, cue_end),
        None => (cue_end, cue_end - 1),
    };
    if same_kind && !operands_compatible(toks, x, y) {
        return None;
    }
    // Delete the replaced word plus the cue tokens; the replacement word
    // survives with its own trailing punctuation.
    Some(RepairRange {
        a: x,
        b: last_deleted,
        word_replacement: true,
    })
}

/// Decide whether a repair/edit episode starts at `i`; returns the inclusive
/// token range to delete, or `None` to leave everything untouched.
fn repair_at(toks: &[Token], i: usize) -> Option<RepairRange> {
    let w = lower(&toks[i].word);
    if w.is_empty() {
        return None;
    }
    let cue_len =
        if w == "i" && toks.get(i + 1).is_some_and(|t| lower(&t.word) == "mean") {
            2
        } else {
            1
        };
    let cue_end = i + cue_len;
    match w.as_str() {
        // `X actually Y` -> `Y` (unless X is a pronoun/function word or Y is an
        // idiom tail). This is the floor from the old `format.rs`.
        "actually" => word_replacement(toks, i, cue_end, true),
        // `no` only acts when comma-set-off and anchored by a repeat.
        "no" => {
            if !toks[i].trailing.starts_with(',') {
                return None;
            }
            anchor_repair(toks, i, cue_end).map(episode)
        }
        // `i mean`: comma-set-off + repeated anchor first (an edit episode);
        // otherwise the word replacement `X I mean Y` -> `Y`.
        "i" => {
            if cue_len != 2 {
                return None;
            }
            if toks[i + 1].trailing.starts_with(',') {
                if let Some(r) = anchor_repair(toks, i, cue_end) {
                    return Some(episode(r));
                }
            }
            word_replacement(toks, i, cue_end, false)
        }
        "sorry" | "wait" | "oops" => {
            if let Some(r) = anchor_repair(toks, i, cue_end) {
                return Some(episode(r));
            }
            // A lone `sorry` may restart only when the repair opens with a
            // preposition; otherwise prefer the no-op.
            if w == "sorry"
                && toks
                    .get(cue_end)
                    .is_some_and(|t| PREPOSITIONS.contains(&lower(&t.word).as_str()))
            {
                return Some(RepairRange {
                    a: i,
                    b: cue_end - 1,
                    word_replacement: false,
                });
            }
            None
        }
        _ => None,
    }
}

/// Wrap an anchor repair as an edit episode (its range may keep the anchor's
/// trailing comma, which belongs to the deleted episode, unless a sentence
/// stop precedes it).
fn episode((a, b): (usize, usize)) -> RepairRange {
    RepairRange {
        a,
        b,
        word_replacement: false,
    }
}

/// Anchor = the last repeated word before the cue. Requires the text after the
/// cue to repeat that word; a pronoun anchor additionally needs a two-word
/// match. Returns the inclusive range `[anchor+1, repeat]` to delete.
fn anchor_repair(toks: &[Token], cue: usize, cue_end: usize) -> Option<(usize, usize)> {
    if cue == 0 {
        return None;
    }
    let start = cue.saturating_sub(WINDOW);
    let limit = cue_end.saturating_add(WINDOW).min(toks.len());
    for j in (start..cue).rev() {
        let jw = lower(&toks[j].word);
        if jw.is_empty() {
            continue;
        }
        let Some(m) = (cue_end..limit).find(|&m| lower(&toks[m].word) == jw) else {
            continue;
        };
        if PRONOUNS.contains(&jw.as_str()) {
            let two_word = j >= 1 && m >= 1 && lower(&toks[j - 1].word) == lower(&toks[m - 1].word);
            if !two_word {
                return None;
            }
        }
        return Some((j + 1, m));
    }
    None
}

/// Collapse immediate unpunctuated repeats of 1/2/3-grams.
fn destutter(mut toks: Vec<Token>) -> Vec<Token> {
    let mut changed = true;
    while changed {
        changed = false;
        'scan: for n in [3usize, 2, 1] {
            if toks.len() < 2 * n {
                continue;
            }
            for p in 0..=toks.len() - 2 * n {
                let q = p + n;
                if !unpunctuated(&toks, p, q + n - 1) {
                    continue;
                }
                if !words_equal(&toks, p, q, n) {
                    continue;
                }
                if protect_repeat(&toks, p, n) {
                    continue;
                }
                toks[q - 1].trailing = toks[q + n - 1].trailing.clone();
                toks.drain(q..q + n);
                changed = true;
                break 'scan;
            }
        }
    }
    toks
}

/// True when no token in `[from, to)` carries punctuation (a punctuation break
/// ends a possible repeat).
fn unpunctuated(toks: &[Token], from: usize, to: usize) -> bool {
    toks[from..to].iter().all(|t| t.trailing.trim().is_empty())
}

fn words_equal(toks: &[Token], p: usize, q: usize, n: usize) -> bool {
    (0..n).all(|k| lower(&toks[p + k].word) == lower(&toks[q + k].word))
}

/// Protect number words / year pairs, kept doubles, and emphasis chains.
fn protect_repeat(toks: &[Token], p: usize, n: usize) -> bool {
    let unit: Vec<String> = toks[p..p + n].iter().map(|t| lower(&t.word)).collect();
    if n == 1 && (KEPT_DOUBLES.contains(&unit[0].as_str()) || is_number_like(&toks[p].word)) {
        return true;
    }
    if unit.iter().any(|w| CONJUNCTIONS.contains(&w.as_str())) {
        let next_in = toks
            .get(p + 2 * n)
            .is_some_and(|t| unit.contains(&lower(&t.word)));
        let prev_in = p > 0 && unit.contains(&lower(&toks[p - 1].word));
        if next_in || prev_in {
            return true;
        }
    }
    false
}

/// V1 English gate: settings only, no `whatlang` (P1d). `spoken` is reserved for
/// the detector so the signature does not change later.
fn is_english(spoken: &str, language: &str) -> bool {
    let _ = spoken;
    let lang = language.trim().to_ascii_lowercase();
    lang == "en" || lang == "auto"
}

fn rebuild(toks: Vec<Token>, capacity: usize) -> String {
    let mut out = String::with_capacity(capacity);
    for tok in toks {
        out.push_str(&tok.word);
        out.push_str(&tok.trailing);
    }
    out.trim().to_owned()
}

/// Single owner of conversational repairs (`X actually Y`, `X I mean Y`,
/// `no / sorry / wait / oops` edit episodes). Runs on every dictation right
/// after `format::apply_offline_format` via `engine::rules_preprocess`, and
/// again inside `clean` (idempotent). `format.rs` no longer rewrites these
/// cues; only its clause-level `scratch that` / `never mind` discard remains.
pub fn repair(text: &str, language: &str) -> String {
    if !is_english(text, language) {
        return text.trim().to_owned();
    }
    let toks = drop_repairs(tokenize(text));
    rebuild(toks, text.len())
}

/// Full cleanup pass: gate → tokenize → fillers → repairs → destutter → rebuild.
pub fn clean(text: &str, language: &str) -> String {
    if !is_english(text, language) {
        return text.trim().to_owned();
    }
    let toks = tokenize(text);
    let toks = drop_fillers(toks);
    let toks = drop_repairs(toks);
    let toks = destutter(toks);
    rebuild(toks, text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaner_table() {
        let cases: &[(&str, &str, &str)] = &[
            ("Um, let's go", "en", "Let's go"),
            ("well uh yeah", "en", "well yeah"),
            ("the hum of uh-huh", "en", "the hum of uh-huh"),
            ("hello, um, world", "en", "hello, world"),
            ("twelve mm", "en", "twelve mm"),
            ("It was, you know, fine", "en", "It was, fine"),
            ("you know what I mean", "en", "you know what I mean"),
            (
                "Should we go, no, we should stay",
                "en",
                "Should we go, no, we should stay",
            ),
            ("Drinking more and more and more", "en", "Drinking more and more and more"),
            ("and then and then we shipped it", "en", "and then we shipped it"),
            ("twenty twenty five", "en", "twenty twenty five"),
            (
                "I live in Delhi no sorry I live in Ahmedabad",
                "en",
                "I live in Ahmedabad",
            ),
            ("Um, hello world", "de", "Um, hello world"),
            ("hello world", "auto", "hello world"),
        ];
        for (input, lang, expected) in cases {
            assert_eq!(clean(input, lang), *expected, "clean({input:?}, {lang:?})");
        }
    }

    #[test]
    fn actually_floor_from_format_rs() {
        assert_eq!(clean("the meeting is at 5 actually 3", "en"), "the meeting is at 3");
        assert_eq!(clean("I actually enjoyed it", "en"), "I actually enjoyed it");
    }

    /// MUST-HAVE review fix: a repair that starts a new sentence must keep the
    /// sentence break on the preceding token, and an opening bracket/quote on
    /// the synthetic leading token must survive.
    #[test]
    fn repair_preserves_punctuation_before_deleted_range() {
        assert_eq!(
            clean("the meeting is at 5. Tuesday actually Wednesday.", "en"),
            "the meeting is at 5. Wednesday."
        );
        assert_eq!(clean("(blue actually red)", "en"), "(red)");
        // The word replacement at the start of a new sentence keeps the break
        // and capitalises the replacement.
        assert_eq!(
            clean("the meeting is at 5. Tuesday I mean Wednesday.", "en"),
            "the meeting is at 5. Wednesday."
        );
        // Same protection for the "I mean" cue and for a leading quote.
        assert_eq!(
            clean("(Blue I mean red)", "en"),
            "(Red)"
        );
        assert_eq!(clean("\"blue I mean red\"", "en"), "\"red\"");
        assert_eq!(clean("(blue I mean red)", "en"), "(red)");
        assert_eq!(
            clean("He said: \"blue actually red\"", "en"),
            "He said: \"red\""
        );
        // Chained repairs keep the opening bracket and the sentence break.
        assert_eq!(
            clean("(blue I mean red I mean green)", "en"),
            "(green)"
        );
        assert_eq!(
            clean("the meeting is at 5. Tuesday actually Wednesday actually Thursday.", "en"),
            "the meeting is at 5. Thursday."
        );
        assert_eq!(
            clean("the meeting is at 5. Tuesday actually Wednesday works.", "en"),
            "the meeting is at 5. Wednesday works."
        );
        // A new sentence after an edit episode that starts at the anchor.
        assert_eq!(
            clean("we went to the park. Tuesday I mean Wednesday.", "en"),
            "we went to the park. Wednesday."
        );
    }

    /// SHOULD-HAVE review fix: wh-words before the cue and copulas after it are
    /// ordinary clauses, not word replacements.
    #[test]
    fn cue_guards_keep_wh_clauses_and_copulas() {
        assert_eq!(
            clean("So what I mean is we should wait", "en"),
            "So what I mean is we should wait"
        );
        assert_eq!(
            clean("you know what I mean though", "en"),
            "you know what I mean though"
        );
        // `what actually ...` and `actually is ...` are not replacements either.
        assert_eq!(
            clean("what actually happened here", "en"),
            "what actually happened here"
        );
        assert_eq!(
            clean("the plan actually is fine", "en"),
            "the plan actually is fine"
        );
        assert_eq!(clean("how I mean why it works", "en"), "how I mean why it works");
    }

    /// SHOULD-HAVE review fix: the `actually` rule must not delete a verb after
    /// a noun (`engine actually works`, `plan actually works`, `medicine
    /// actually helped`). Real same-kind corrections still apply.
    #[test]
    fn actually_rule_keeps_adverb_after_noun() {
        assert_eq!(
            clean("the new engine actually works", "en"),
            "the new engine actually works"
        );
        assert_eq!(clean("the plan actually works", "en"), "the plan actually works");
        assert_eq!(
            clean("the medicine actually helped", "en"),
            "the medicine actually helped"
        );
        // Numbers, names, colours, object pronouns and determiner-led
        // replacements are still word replacements.
        assert_eq!(clean("the meeting is at 5 actually 3", "en"), "the meeting is at 3");
        assert_eq!(clean("send it to Sam actually Sarah", "en"), "send it to Sarah");
        assert_eq!(clean("the shirt is blue actually red", "en"), "the shirt is red");
        assert_eq!(
            clean("can you send it to me actually him", "en"),
            "can you send it to him"
        );
        assert_eq!(
            clean("I want the blue actually the red", "en"),
            "I want the red"
        );
        assert_eq!(
            clean("the meeting is at 5 actually at 3", "en"),
            "the meeting is at 3"
        );
        // `I mean` is not ambiguous with an adverb, so plain word swaps keep
        // working (`the engine I mean the motor works`); `what I mean` stays.
        assert_eq!(
            clean("the engine I mean the motor works", "en"),
            "the motor works"
        );
        assert_eq!(
            clean("you know what I mean though", "en"),
            "you know what I mean though"
        );
    }

    /// Golden cases for conversational repairs. Pinned here because
    /// `clean.rs` is the single owner of repairs; `format.rs` no longer
    /// rewrites "actually" / "I mean" before cleanup runs. Expected output is
    /// the behaviour judged best while comparing the two old implementations.
    #[test]
    fn repair_golden_cases() {
        let cases: &[(&str, &str)] = &[
            // --- "X actually Y" word replacement ---
            ("the meeting is at 5 actually 3", "the meeting is at 3"),
            ("the meeting is at 5 actually 3.", "the meeting is at 3."),
            ("the meeting is at 5, actually 3", "the meeting is at 3"),
            ("the meeting is at 5 actually, 3", "the meeting is at 3"),
            ("blue actually red", "red"),
            ("Blue actually red", "Red"),
            ("The color is blue actually red.", "The color is red."),
            ("the meeting is at 5 actually at 3", "the meeting is at 3"),
            // Pronoun guard: a pronoun next to "actually" is the adverb reading.
            ("I actually enjoyed it", "I actually enjoyed it"),
            ("I actually think it is fine", "I actually think it is fine"),
            ("we actually shipped it", "we actually shipped it"),
            ("It actually works", "It actually works"),
            // Object pronouns ("me"/"him") are not in the pronoun guard.
            ("can you send it to me actually him", "can you send it to him"),
            // Copula / auxiliary before the cue is the adverb reading too.
            ("This is actually good", "This is actually good"),
            // Cue at the start of a sentence is left alone.
            ("Actually I think it works", "Actually I think it works"),
            ("the meeting is at 5. Actually, 3.", "the meeting is at 5. Actually, 3."),
            // --- "X I mean Y" word replacement ---
            ("blue I mean red", "red"),
            ("blue I mean red.", "red."),
            ("Blue I mean red", "Red"),
            ("Blue I mean Red", "Red"),
            ("the color is blue I mean red", "the color is red"),
            ("the color is blue, I mean red", "the color is red"),
            ("the color is blue I mean, red", "the color is red"),
            ("send it to Sam I mean Sarah", "send it to Sarah"),
            ("send it to Sam I mean, Sarah", "send it to Sarah"),
            ("send it to Sam, I mean Sarah", "send it to Sarah"),
            ("send it to Sam, actually, Sarah", "send it to Sarah"),
            ("I want the blue I mean the red", "I want the red"),
            // Pronoun guard applies to "I mean" too.
            ("we I mean they should go", "we I mean they should go"),
            // Stutter collapse applies to the doubled "I"; no repair happens.
            ("I I mean we should go", "I mean we should go"),
            // Chained repairs resolve left to right.
            ("blue I mean red I mean green", "green"),
            ("I said red I mean green I mean blue", "I said blue"),
            // Idiomatic "I mean" is not a repair.
            ("I mean it", "I mean it"),
            ("so I mean it", "so I mean it"),
            ("I mean, it is fine", "I mean, it is fine"),
            ("I mean what I say", "I mean what I say"),
            // --- edit episodes: "no / sorry / wait / oops" + anchor ---
            (
                "I live in Delhi no sorry I live in Ahmedabad",
                "I live in Ahmedabad",
            ),
            (
                "I live in Delhi, sorry, I live in Ahmedabad",
                "I live in Ahmedabad",
            ),
            (
                "we went to the, no sorry, we went to the park",
                "we went to the park",
            ),
            ("no sorry I live in", "no sorry I live in"),
            ("no sorry I live in Pune", "no sorry I live in Pune"),
            ("Should we go, no, we should stay", "Should we go, no, we should stay"),
        ];
        for (input, expected) in cases {
            assert_eq!(clean(input, "en"), *expected, "clean({input:?})");
        }
    }

    /// `repair` (the pipeline pass) and `clean` agree, and cleanup is idempotent.
    #[test]
    fn repair_pass_matches_clean_and_is_idempotent() {
        for input in [
            "the meeting is at 5 actually 3",
            "blue I mean red",
            "send it to Sam I mean Sarah",
            "I actually enjoyed it",
            "I mean it",
            "I live in Delhi no sorry I live in Ahmedabad",
            "the meeting is at 5. Actually, 3.",
            "blue I mean red I mean green",
            "the meeting is at 5. Tuesday actually Wednesday.",
            "(blue actually red)",
            "So what I mean is we should wait",
            "the new engine actually works",
        ] {
            let once = repair(input, "en");
            assert_eq!(once, clean(input, "en"), "repair vs clean for {input:?}");
            assert_eq!(repair(&once, "en"), once, "repair idempotent: {input:?}");
            assert_eq!(clean(&once, "en"), once, "clean idempotent: {input:?}");
        }
        // Non-English is gate-protected, like `clean`.
        assert_eq!(repair("blue I mean red", "de"), "blue I mean red");
    }

    /// "scratch that" / "never mind" stay a format.rs concern (they are
    /// clause-level discards, not word repairs); clean.rs leaves them alone.
    #[test]
    fn repairs_leave_discard_clauses_to_format() {
        assert_eq!(
            clean("hello world scratch that goodbye", "en"),
            "hello world scratch that goodbye"
        );
        assert_eq!(
            clean("Keep this. Wrong take scratch that Right take", "en"),
            "Keep this. Wrong take scratch that Right take"
        );
    }

    #[test]
    fn tokenize_rebuild_is_lossless() {
        for text in [
            "Um, let's go",
            "  leading & trailing!! ",
            "no words here",
            "",
            "a\tb\nc  d",
        ] {
            let rebuilt: String = tokenize(text)
                .iter()
                .map(|t| format!("{}{}", t.word, t.trailing))
                .collect();
            assert_eq!(rebuilt, text);
        }
    }

    #[test]
    fn never_panics_on_junk() {
        for text in [
            "",
            "   ",
            "!!!",
            "…—–",
            "🙂🙂🙂",
            "a\u{0301}\u{0301}",
            "''''",
            "'—'",
            "I I I I I",
            "you know you know you know",
            "no no no sorry sorry",
            "um uh er erm hmm",
            "\n\n\n",
            "🤖 twelve mm 🤖",
        ] {
            for lang in ["en", "auto", "de", "zz"] {
                // Must return, never panic, on any input.
                let _ = clean(text, lang);
            }
            // Non-English input is untouched apart from trimming.
            assert_eq!(clean(text, "de"), text.trim());
        }
    }
}
