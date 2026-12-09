---
name: poem-to-brief
description: Write a short poem or song lyric to a brief covering occasion, form, tone and length.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Poem or lyric to a brief

Write a short poem or lyric that fits a stated occasion and form, and offer it as a draft the user can shape.

## Procedure

1. Establish the brief with `ask_user` when missing: occasion or purpose, audience, form (free verse, rhymed quatrains, haiku, verse and chorus), tone, length, and names or details to include.
2. For a lyric, ask about the melody or a reference rhythm so the syllable count can fit, and whether there is a chorus.
3. Choose one central image or idea from the user's details; concrete images beat abstract words.
4. Draft in the chosen form. For rhymed forms keep a steady meter; read each line aloud in your head and count the stressed syllables.
5. For a lyric, make the chorus short, singable and repeated unchanged; let the verses carry the details.
6. Revise: replace forced rhymes with slant rhymes or reworded lines, cut filler words, and keep the final line strongest.
7. Check the names, dates and facts the user gave are spelled exactly as given.
8. Present the poem with its form named and one alternative for any line you were unsure about. Save it with `write_file` only when asked.

## Pitfalls

- Do not twist word order just to reach a rhyme — it reads as forced and draws attention away from meaning.
- Do not reuse lines from existing songs or poems — lyrics are protected and quotation needs permission.
- Keep personal details for occasions such as weddings or memorials exactly as given — an error is painful in public.
- Match the tone to the occasion — humour at a memorial or gloom at a birthday hurts the user.
