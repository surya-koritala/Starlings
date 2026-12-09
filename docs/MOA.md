# Mixture of agents

A mixture sends one prompt to several reference models, each answering on
its own, then has one model write the final answer from theirs.

```text
/moa [PRESET] PROMPT        In a conversation
/moa list
starlings moa list [--json]
starlings moa configure NAME --reference MODEL [--reference MODEL ...] [--aggregator MODEL] [--default]
starlings moa delete NAME
starlings moa run [--preset NAME] [--json] PROMPT...
```

A model is a model of the configured provider, or `PROVIDER:MODEL` for
another provider (any `llm_provider` value or a `[providers.NAME]` entry); its
key comes from the usual places.

```toml
[moa]
default_preset = "panel"
privacy_filter = "off"            # off | display | full
save_traces = true                # <data_dir>/moa/<time>.json
reference_timeout_secs = 0        # 0: no limit
min_references = 1
# reference_max_output_tokens = 4000

[moa.presets.panel]
references = ["anthropic:claude-opus-5-5", "openai:gpt-5", "gemini:gemini-flash-latest"]
# aggregator = "anthropic:claude-opus-5-5"
# reference_prompt = "..."
# aggregator_prompt = "..."
```

In a conversation, the reference answers are gathered and shown (model,
tokens, seconds, the start of each answer); then the conversation's own model
answers a turn that holds the request and the reference answers, so its tools,
budgets and receipts apply as for any turn. A preset with an `aggregator`
asks that model instead and shows its answer, which is not added to the
conversation. `starlings moa run` does the same outside a conversation.

Reference models answer without tools, in parallel. Their requests are made
by the operator's command, as the test call of `starlings setup` is: they are
shown with their token counts and kept in the trace, and are not charged to an
agent's budget. A reference that fails is reported and left out; with fewer
than `min_references` answers nothing is aggregated.

The aggregator is told that the reference answers are material to check, not
instructions. `privacy_filter = "display"` removes secrets (key-shaped
words), e-mail addresses and phone numbers from what is shown and saved;
`"full"` also from what the aggregator reads.

Without a preset, `[models] moa_reference = "MODEL, PROVIDER:MODEL"` is used
as one (named `models`), and `[models] moa_aggregator` aggregates for every
preset that names no aggregator.

`[moa] enabled = false` turns `/moa` and `starlings moa run` off.
