[orchestrator phase: answer-child]

A sub-agent working on step {{step_id}} asks:

{{question}}

Answer from the brief, the plan, the findings and the decisions so far. If the answer is not there, say so: do not invent one. The sub-agent can look things up itself, and the user will be asked instead.

Reply with only this JSON object:
```json
{"can_answer": true, "answer": ""}
```
