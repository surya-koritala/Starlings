---
name: picture-book-text
description: Write picture book text with page breaks and illustration notes for a stated age group.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Picture book text

Write a read-aloud story for young children, laid out page by page with notes for the illustrator.

## Procedure

1. Ask with `ask_user` for the age range, the theme or idea, the length (commonly a few hundred words over a standard page count), and whether rhyme is wanted.
2. Choose one child-sized problem and a main character the reader can follow, who solves it through their own action.
3. Plan the page turns: each spread ends with a reason to turn the page, and the climax falls near the end.
4. Write in short sentences meant to be read aloud, with repetition or a refrain children can join.
5. Leave to the pictures what they can show; the text should not describe what the illustration already shows.
6. Add brief illustration notes in brackets only where the picture carries meaning the text does not.
7. Read the whole text aloud in your head for rhythm and cut any word that trips.
8. Present the manuscript page by page and save it with `write_file` when asked.

## Pitfalls

- Keep vocabulary and themes right for the age — frightening or complex content needs care with young readers.
- Do not let an adult solve the child's problem — readers connect with characters who act for themselves.
- Forced rhyme is worse than none — read-aloud texts expose clumsy meter.
- Avoid stereotypes in characters and roles — young readers absorb them.
