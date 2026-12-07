[orchestrator phase: step {{step_id}}]

{{who}}

{{access}}

{{ask}} Do not guess at something that would change your result.

{{brief}}

{{done}}

## Your step: {{step_id}} — {{title}}

{{detail}}

## Findings from earlier steps

{{findings}}
{{narrowing}}
When you have finished, reply with only this JSON object:
```json
{
  "status": "done | failed | blocked",
  "summary": "what you did or found, in a few sentences",
  "findings": [{"summary": "", "evidence": ["path:line or what you observed"]}],
  "files_touched": [""],
  "open_questions": [""]
}
```
