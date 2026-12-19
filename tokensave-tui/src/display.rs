/// Formats a token count as a compact string (e.g. "1.2M", "45.3k").
pub fn format_token_count(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Formats a number with comma separators (e.g. 243302 -> "243,302").
pub fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(ch);
    }
    result.chars().rev().collect()
}

/// Format a nano-AIU checkpoint rounded to the nearest whole AIU.
pub fn format_aiu(nano_aiu: u64) -> String {
    const NANO_AIU_PER_AIU: u64 = 1_000_000_000;
    let whole = nano_aiu / NANO_AIU_PER_AIU;
    let fraction = nano_aiu % NANO_AIU_PER_AIU;
    format_token_count(whole + u64::from(fraction >= NANO_AIU_PER_AIU / 2))
}
