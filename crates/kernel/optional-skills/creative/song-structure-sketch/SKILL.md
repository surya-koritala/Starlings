---
name: song-structure-sketch
description: Sketch a song's structure, chord progression and lyric outline for a stated genre and mood.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Song structure sketch

Give a songwriter a starting map: sections, chords, tempo and a lyric outline they can play and rewrite.

## Procedure

1. Ask with `ask_user` for genre, mood, tempo range, key or vocal range, instrument the user plays, and the song's subject.
2. Choose a form suited to the genre, for example verse, chorus, verse, chorus, bridge, chorus, and give rough bar counts per section.
3. Pick a key that suits the vocal range, and a tempo in beats per minute.
4. Write a chord progression for each section in chord names and in roman numerals, so it can be transposed. Make the chorus progression lift compared with the verse, for example by starting on a different chord or moving higher.
5. Suggest a rhythm feel per section (strumming pattern, groove, or drum feel) in plain words.
6. Outline the lyrics: the hook line for the chorus, what each verse adds to the story, and the turn in the bridge.
7. Mark where dynamics change: quiet start, build into chorus, drop before the last chorus.
8. Present a one-page chart, and save it with `write_file` when asked.

## Pitfalls

- Chord progressions are shared ground, but melodies and lyrics of existing songs are protected — do not copy them.
- Check the key against the singer's range — a chorus out of range is the most common reason a song does not work.
- Keep the hook short and repeated — listeners remember what they hear several times.
- Give roman numerals with chord names — they let the user change key without redoing the chart.
