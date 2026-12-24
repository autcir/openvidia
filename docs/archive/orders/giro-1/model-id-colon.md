---
modello: auto
tipo: file
file:
  - rust/crates/ov-probe/src/validation.rs
---
GOAL: accept provider model IDs containing `:` (for example `on-exp/gpt-6-luna:free`) in local validation.

1. In `rust/crates/ov-probe/src/validation.rs`, update the doc comment above `is_valid_model_id` to exactly:
`/// `config.is_valid_model_id`: `^[A-Za-z0-9][A-Za-z0-9._/:-]{0,127}$` (provider prefixes may add `:`).`
2. In `is_valid_model_id`, add `':'` to the allowed matches: `matches!(c, '.' | '_' | '/' | '-' | ':')`. Change nothing else in the function.
3. At the end of the existing `#[cfg(test)] mod tests` block, add this test:

```rust
    #[test]
    fn colon_is_valid_for_provider_model_ids() {
        assert!(is_valid_model_id("on-exp/gpt-6-luna:free"));
        assert!(is_valid_model_id("on-opr/nvidia/nemotron-3.5-super-vl:free"));
        assert!(is_valid_model_id("on-tkr/deepseek/deepseek-v4.1-flash-1214-free"));
        assert!(!is_valid_model_id(":leading"));
        assert!(!is_valid_model_id("vendor/bad: id"));
    }
```

CHECK:
- only `rust/crates/ov-probe/src/validation.rs` changed
- existing tests are unchanged and the new test is present
