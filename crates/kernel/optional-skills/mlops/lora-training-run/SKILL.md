---
name: lora-training-run
description: Plan, launch and check a low-rank adapter (LoRA) fine-tuning run on a pretrained model.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command, write_file]
---

# LoRA training run

Fine-tune a pretrained model with low-rank adapters, with a baseline measured first and every setting recorded, so the adapter's effect is known.

## Procedure

1. Confirm with `ask_user` the goal, the base model and its licence, the prepared training and validation files, the hardware, and the spending limit for compute.
2. Evaluate the base model on the validation set and the task's evaluation suite first, so gains can be measured.
3. Write a configuration with `create_file`: rank, alpha, dropout, target modules, learning rate and schedule, warm-up, epochs or steps, batch size and accumulation, maximum sequence length, precision and seed.
4. Start from common defaults for the model family, then change one setting at a time.
5. Check that the chat template and loss masking match the data: loss on answer tokens only for instruction data.
6. Run a short smoke test through `run_command` on a few hundred examples: loss must fall, memory must fit, and a saved adapter must reload and generate.
7. Launch the full run with logging of training and validation loss, learning rate and gradient norm at fixed intervals.
8. Watch for divergence or overfitting: validation loss rising while training loss falls means stop or reduce epochs.
9. Evaluate the best checkpoint with the same suite as the baseline, and also check a general-ability sample for forgetting.
10. Save the adapter with its configuration, data version, base model identifier and scores, and write a short run summary with `write_file`.

## Pitfalls

- Load the exact base model revision used in training — an adapter on another revision gives wrong outputs.
- Do not judge by training loss — only held-out evaluation shows whether the task improved.
- Merging the adapter into a quantized base can lose quality — evaluate the merged model, not just the adapter.
- Stop idle paid GPU instances after the run — ask the user before stopping or deleting any instance.
- Respect the base model's licence terms for derivatives — check before distributing the adapter.
