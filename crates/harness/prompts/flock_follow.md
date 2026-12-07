[orchestrator phase: flock-follow]

Carry out this task by following the skill `{{skill}}` (version {{version}}), which is loaded for this run. Work only in your workspace. You will not get answers to questions; when a step of the skill does not fit this task, do what the task needs and report it as a deviation.

## Task

{{task}}

When you have finished, reply with only this JSON object:
```json
{
  "status": "done | failed",
  "summary": "what you did, in a few sentences",
  "answer": "when the task asks a question: the full answer, with what it asks for (values, sources); otherwise empty",
  "sources": [{"path": "relative/path the answer rests on", "quote": "the exact text the answer takes from that file, or empty"}],
  "deviations": [{"step": "which step of the skill", "what": "what you did instead", "why": "why"}],
  "files_touched": ["relative/path"]
}
```
