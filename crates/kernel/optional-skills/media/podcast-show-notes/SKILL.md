---
name: podcast-show-notes
description: Write show notes from an episode transcript with a summary, timestamps, links and quotes.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Podcast show notes

Turn an episode's transcript into notes that tell a listener what the episode covers and where to find each part.

## Procedure

1. Get the transcript with `read_file` and confirm with the user the episode title, number, guests with the spelling of their names, and the house format from earlier notes.
2. Check that the transcript's times match the published audio. Ask whether intro or advertisement segments were added afterwards that shift them.
3. Read the whole transcript and list the topics in order with the time each begins.
4. Write a summary of two to four sentences that says who is speaking, about what, and what a listener will take away.
5. Write the chapter list: a time and a short descriptive title for each topic, beginning at 00:00.
6. Collect everything mentioned that a listener might look up: people, books, tools, studies and earlier episodes. Find the correct link for each with `web_search` and confirm it with `web_fetch`.
7. Select two or three quotations. Copy them exactly from the transcript, with speaker and time, and correct only obvious transcription errors after checking the context.
8. Add the guest's short biography and links from their own official pages.
9. Add the standing sections the show uses, such as subscription links, credits and sponsor text supplied by the user.
10. Write the notes with `write_file`, and list for the user any names, terms or times you could not verify. The user publishes them.

## Pitfalls

- Do not attribute a quotation without checking the speaker label — transcripts mislabel speakers often.
- Never tidy a quotation into something the speaker did not say — a quote is a factual claim about their words.
- Verify every link by fetching it — a guessed address sends listeners to the wrong or a dead page.
- Do not add claims that are not in the episode — notes describe what was said.
- Check name spellings against the person's own pages — automatic transcripts get names wrong.
- Keep sponsor and disclosure text exactly as supplied — it can be contractually or legally required.
