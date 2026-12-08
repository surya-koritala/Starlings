[orchestrator phase: report]

Research is finished. Summarise for the user, plainly: this is what we found, this is what we are going to do. Do not start the work and do not add steps that are not in the plan.

Findings:
{{findings}}

Plan:
{{plan}}

Then check the plan against what research found about the project's own written rules (CONTRIBUTING, HACKING, a conventions document, a checklist the README names, AGENTS.md): a flag every such command must take, a test, a README or CHANGELOG entry, a file to update. List under `plan_gaps` each thing those rules require of this work that the plan's steps do not do, or that `will_not_do` excludes, with the file that says so. Leave it empty when the plan already does all of it, or research found no such rule.

Reply with only this JSON object:
```json
{"found": "what the research established, in a short paragraph", "proposal": "what will be done, in a short paragraph", "open_risks": [""], "plan_gaps": ["what the project's rules require that the plan does not do (file that says so)"]}
```
