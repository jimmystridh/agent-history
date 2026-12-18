# Session cost estimates

The desktop app shows an estimated Session total in the footer and a cost after
each assistant response when usage records have a known model and price. An
unknown model or price appears as a red `Unknown model & cost` or `Unknown
cost` label on that response. Generic bundled defaults use GitHub Copilot's
per-token rates, in USD per million tokens, and display estimates in euros.
Long-context prices are selected per recorded response when the transcript
includes its prompt size.
Codex side chats inherit the parent's cumulative token counter. For forked
rollouts, agent-history derives and removes that inherited baseline, then
prices only the side chat's responses. If the baseline cannot be recovered,
the footer total is omitted to avoid charging the parent's usage again.
The bundled `codex-auto-review` model is priced at zero because the estimate
assumes the user is signed in with a ChatGPT account; this rate can be overridden
like any other model.

The defaults were read from [GitHub Copilot models and pricing](https://docs.github.com/en/copilot/reference/copilot-billing/models-and-pricing)
on 18 December 2026. They are estimates of token charges; plan allowances,
credits, discounts, image generation and other non-token charges are not
included.

The bundled `pricing.json` converts USD prices to EUR using `0.9336` EUR per
USD. This is the inverse of the European Central Bank reference rate on 17
December 2026 (EUR 1 = USD 1.0711). It is a fixed estimate, not a live exchange
rate.

## Price files and precedence

The desktop app layers files in this order:

1. The bundled generic `pricing.json` (with the embedded table as fallback).
2. The bundled `pricing.<harness>.json`, if present.
3. The user's `~/.config/agent-history/pricing.json` (or `$XDG_CONFIG_HOME/agent-history/pricing.json`).
4. The user's `pricing.<harness>.json` in that same config directory.

The app loads the user files at startup and watches them for changes while
running. A later layer replaces rates for matching models; models it omits
keep the earlier layer's rates. Unknown model names can be added. Current
Harness suffixes are `claude`, `codex`, `droid`, `opencode` and `antigravity`.
For example, `~/.config/agent-history/pricing.codex.json` overrides Codex
Sessions only.
The generic bundled rates come from Copilot; filenames use this repo's
Harness names. Copilot is a pricing source, not a Harness recognized in
session metadata.

Bundled Harness-specific files live beside the generic file at
`crates/agent-history-lib/src/pricing.<harness>.json`; `bundle.sh` copies them
into the app's Resources directory. The repo currently supplies only the
generic Copilot table.

Model rates in every pricing file are in USD per million tokens. Only the
generic `pricing.json` can set `currency_conversion`; the app applies it once
to the final estimate for every Harness. The user's generic file can override
that shared conversion. Harness-specific files should contain only model
entries. To change one default rate, copy its complete model entry from the bundled
[`pricing.json`](../crates/agent-history-lib/src/pricing.json) and edit the
value. Overrides that omit `aliases` or `long_context` retain those values from
an earlier layer. A conversion override must specify a USD `from` currency, a
display `to` currency, and a positive `rate`.

```json
{
  "currency_conversion": {
    "from": "USD",
    "to": "EUR",
    "rate": 0.9336
  },
  "models": {
    "Claude Sonnet 4.6": {
      "input_per_million": 3.0,
      "cached_input_per_million": 0.3,
      "cache_write_per_million": 3.75,
      "output_per_million": 15.0
    }
  }
}
```

`long_context` can also be supplied with a `threshold_input_tokens` and the
same four rate fields. Update the shared conversion only in generic
`pricing.json`, not in a Harness-specific file.

The displayed estimate is hidden if any usage record has no model or no
matching rate. It is also hidden for a long-context-priced model when the
transcript doesn't preserve each response's prompt size. This avoids showing a
partial or mis-tiered total as if it covered the whole Session.
