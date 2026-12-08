//! Reading a provider's "prompt too long" rejection: whether it is one, and
//! the numbers it states. Providers word it differently, so this is a list of
//! phrases plus structured fields (`llama.cpp`'s JSON `n_ctx` /
//! `n_prompt_tokens`), and a number it gives replaces construct's own estimate.

use serde_json::Value;

/// Whether an error from the endpoint says the prompt was too long.
pub fn is_overflow(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "context_length_exceeded",
        "exceed_context_size_error",
        "maximum context length",
        "context window",
        "prompt is too long",
        "too many tokens",
        "exceeds the context",
        "exceeds the available context size",
        "input is too long",
        "reduce the length",
    ]
    .iter()
    .any(|p| e.contains(p))
}

/// The prompt size a provider reported in an overflow error ("resulted in
/// 40123 tokens", llama.cpp's "request (40123 tokens)" or JSON
/// `n_prompt_tokens`), when it says.
pub fn overflow_tokens(err: &str) -> Option<u64> {
    number_after(err, "resulted in ")
        .or_else(|| number_after(err, "request ("))
        .or_else(|| json_u64(err, "n_prompt_tokens"))
}

/// The window a provider stated in an overflow error ("maximum context
/// length is 32768 tokens", llama.cpp's "context size (32768 tokens)" or JSON
/// `n_ctx`), when it says.
pub fn overflow_limit(err: &str) -> Option<u64> {
    number_after(err, "context length is ")
        .or_else(|| number_after(err, "context size ("))
        .or_else(|| json_u64(err, "n_ctx"))
}

fn number_after(s: &str, prefix: &str) -> Option<u64> {
    let (_, rest) = s.split_once(prefix)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|&n| n > 0)
}

/// Read a positive integer field from a JSON error body embedded in `err`
/// (client errors prefix the response body with `"model endpoint returned 400: "`).
fn json_u64(err: &str, field: &str) -> Option<u64> {
    let start = err.find('{')?;
    let body = err.get(start..)?;
    let v: Value = serde_json::from_str(body).ok()?;
    let target = v.get("error").unwrap_or(&v);
    target.get(field).and_then(Value::as_u64).filter(|&n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_and_vllm_overflow_phrases_and_numbers() {
        let err = "model endpoint returned 400: This model's maximum context length is 32768 tokens. However, your messages resulted in 40123 tokens.";
        assert!(is_overflow(err));
        assert_eq!(overflow_tokens(err), Some(40_123));
        assert_eq!(overflow_limit(err), Some(32_768));
    }

    #[test]
    fn llama_cpp_text_and_json_overflow_are_recognized() {
        let json_err = r#"model endpoint returned 400: {"error":{"code":400,"message":"request (12345 tokens) exceeds the available context size (8192 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":12345,"n_ctx":8192}}"#;
        assert!(is_overflow(json_err));
        assert_eq!(overflow_tokens(json_err), Some(12_345));
        assert_eq!(overflow_limit(json_err), Some(8_192));

        // Structured JSON without the prose parenthetical still reports n_ctx.
        let structured_only = r#"model endpoint returned 400: {"error":{"type":"exceed_context_size_error","message":"too large","n_prompt_tokens":9001,"n_ctx":4096}}"#;
        assert!(is_overflow(structured_only));
        assert_eq!(overflow_tokens(structured_only), Some(9_001));
        assert_eq!(overflow_limit(structured_only), Some(4_096));
    }

    #[test]
    fn non_overflow_errors_are_ignored() {
        let err = r#"model endpoint returned 400: {"error":{"message":"invalid temperature"}}"#;
        assert!(!is_overflow(err));
        assert_eq!(overflow_tokens(err), None);
        assert_eq!(overflow_limit(err), None);
    }
}
