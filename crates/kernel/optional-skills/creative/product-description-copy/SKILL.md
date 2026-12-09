---
name: product-description-copy
description: Write accurate product description copy from specifications for a stated sales channel.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Product description copy

Turn product specifications into clear, truthful copy for a shop page, marketplace listing or catalogue.

## Procedure

1. Ask with `ask_user` for the product facts (specifications, materials, sizes, what is included), the sales channel and its limits, the target buyer, and the brand voice.
2. Read any spec sheet or earlier listing with `read_file` and list every factual claim with its source.
3. Name the buyer's main problem and how the product solves it; write the opening line around that benefit.
4. Turn features into benefits: each feature followed by what it means for the buyer.
5. Add a short scannable list of key specifications (dimensions, materials, compatibility, care).
6. Include what buyers ask before buying: sizing, what is in the box, delivery or warranty facts the user supplied.
7. Fit the channel: title length, keyword placement, and character limits.
8. Present the copy and save it with `write_file` when asked.

## Pitfalls

- Only claim what the specifications support — false product claims break consumer protection law; legal review is the user's decision with a qualified professional.
- Do not use health, safety or environmental claims unless the user has evidence — these claims are regulated in many places.
- Do not copy competitors' descriptions — duplicate text is a rights problem and hurts search ranking.
- Keep units and sizes exact — wrong sizes cause returns.
