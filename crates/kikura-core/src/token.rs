//! Rough token estimation (no tokenizer dependency): ~4 chars per English token.
//! Used only for budget safety so we stay inside SubQ Savant's 4M context window.

pub fn estimate_tokens(text: &str) -> usize {
    // Count 4 chars per token, round up. Non-ASCII counts as 2 chars.
    let mut units = 0usize;
    for ch in text.chars() {
        units += if ch.is_ascii() { 1 } else { 2 };
    }
    (units + 3) / 4
}

pub fn fits_budget(text: &str, budget_tokens: usize) -> bool {
    estimate_tokens(text) <= budget_tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_reasonably() {
        let t = "the quick brown fox jumps over the lazy dog";
        assert!(estimate_tokens(t) >= 9 && estimate_tokens(t) <= 14);
        assert!(estimate_tokens(&"一".repeat(10)) >= 5);
    }
}
