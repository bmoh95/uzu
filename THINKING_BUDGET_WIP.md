# Experimental thinking budget port for Uzu 0.7.10

This branch ports the experimental work from [Maxim-Mazurok/uzu@023fe694](https://github.com/Maxim-Mazurok/uzu/commit/023fe694f71c270a22bfc0a33b39c69ce59f581b) onto the official 0.7.10 release commit `d024defc23c6d4b410b02c8eae889ef84409562a`.

This is not an upstream release or a verified production build. The original author tested an earlier revision against Qwen3.6-27B; those results do not verify this port.

## Changes relative to the original patch

- Adapt to the 0.7.10 renderer-provided grammar trigger and new XGrammar API.
- Preserve current API content errors and sampling/seed fields.
- Limit the experimental bridge to active `</think>` transitions; other model channel protocols are not supported by this port.
- Track actual matcher advances during forced transitions so speculative rollback does not rewind tokens that never entered the response matcher.
- Retain original unit tests and add a response-grammar/forced-transition rollback regression test.

## Example request

```json
{
  "model": "trymirai/Qwen4-35B-A3B-S",
  "messages": [{"role": "user", "content": "What is 17 * 19?"}],
  "reasoning_effort": "high",
  "thinking_budget": 8192,
  "max_tokens": 32768
}
```

The budget is separate from the total output limit. As in the original implementation, UTF-8 boundary handling and forced transition tokens may extend generation beyond the nominal reasoning budget. No budget is applied when the parameter is omitted.

## Verification status

- Source-level port only. Build, unit tests, bindings/code generation, formatting, and live model behavior are not verified.
- Before use: verify streaming and non-streaming, natural and forced closing, tool calls, response format, DFlash2/rollback, Vision, multi-turn prefix cache, and Qwen4 language mixing.
- Do not replace a working production installation without successful validation.

Original discussion: https://github.com/trymirai/uzu/issues/824
