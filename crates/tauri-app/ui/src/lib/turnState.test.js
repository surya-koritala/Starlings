import test from 'node:test';
import assert from 'node:assert/strict';

import { answerFor, applyItem, createTurn, offersSessionRule, reportText } from './turnState.js';

const run = (items, turn = createTurn('t1', 'direct', 'hi')) => items.reduce(applyItem, turn);

const toolApproval = (extra = {}) => ({
  request_id: 'req-1',
  thread_id: 'agent-1',
  turn_id: 't1',
  body: {
    kind: 'tool_approval',
    call_id: 'call-1',
    tool: 'run_command',
    arguments_summary: '{"command":"git status"}',
    arguments_digest: 'd',
    policy: 'user',
    session_rule: { kind: 'command_prefix', suggested: ['git', 'status'] },
    ...extra,
  },
});

const report = {
  plan_version: 2,
  found: 'one file',
  proposal: 'write it',
  findings: [{ summary: 'notes.txt is missing' }],
  steps: [
    { id: 's1', title: 'look', kind: 'read_only' },
    { id: 's2', title: 'write the note', kind: 'changing' },
  ],
  will_change: ['notes.txt'],
  will_not_do: [],
  open_risks: [],
  problems: [],
};

test('deltas stream until a tool call or the full message replaces them', () => {
  const turn = run([
    { item: 'turn_started', mode: 'direct' },
    { item: 'agent_message_delta', delta: 'look' },
    { item: 'agent_message_delta', delta: 'ing' },
    { item: 'tool_call_started', call_id: 'c1', name: 'read_file', arguments: '{}' },
    { item: 'tool_call_completed', call_id: 'c1', name: 'read_file', decision: 'allowed', duration_ms: 3, result_preview: 'ok' },
    { item: 'agent_message_delta', delta: 'done' },
    { item: 'agent_message', content: 'done.' },
    { item: 'turn_completed', stop_reason: 'completed', content: 'done.', usage: { tool_calls: 1, total_tokens: 9 }, receipt_id: 'r1' },
  ]);
  assert.deepEqual(turn.entries.map(entry => entry.kind), ['agent', 'tool', 'agent']);
  assert.equal(turn.entries[0].text, 'looking');
  assert.equal(turn.entries[1].status, 'done');
  assert.equal(turn.entries[1].detail, '3 ms · ok');
  assert.equal(turn.entries[2].text, 'done.');
  assert.equal(turn.running, false);
  assert.equal(turn.stopReason, 'completed');
  assert.equal(turn.receiptId, 'r1');
});

test('a refused or failed call is shown as refused with the reason', () => {
  const turn = run([
    { item: 'tool_call_started', call_id: 'c1', name: 'delete_file', arguments: '{}' },
    { item: 'tool_call_completed', call_id: 'c1', name: 'delete_file', decision: 'denied', reason: 'the user denied this call', duration_ms: 0, result_preview: '' },
    { item: 'tool_call_started', call_id: 'c2', name: 'read_file', arguments: '{}' },
    { item: 'tool_call_completed', call_id: 'c2', name: 'read_file', decision: 'allowed', error: 'no such file', duration_ms: 1, result_preview: '' },
  ]);
  assert.deepEqual(turn.entries.map(entry => [entry.status, entry.detail]), [
    ['refused', 'denied: the user denied this call'],
    ['refused', 'failed: no such file'],
  ]);
});

test('a server request is pending until it resolves', () => {
  const request = toolApproval();
  let turn = run([{ item: 'server_request', request }]);
  assert.equal(turn.pending, request);
  assert.equal(turn.entries.at(-1).resolution, null);
  turn = applyItem(turn, { item: 'server_request_resolved', request_id: 'req-1', resolution: 'approved' });
  assert.equal(turn.pending, null);
  assert.equal(turn.entries.at(-1).resolution, 'approved');
});

test('orchestrator items show sub-agents, the report and the final answer', () => {
  const turn = run([
    { item: 'turn_started', mode: 'orchestrate' },
    { item: 'subagent_started', step_id: 's1', role: 'explorer', agent_id: 'a2', read_only: true },
    { item: 'subagent_finished', step_id: 's1', role: 'explorer', status: 'completed', summary: 'found it', tool_calls: 2, tokens: 10 },
    { item: 'report', report },
    { item: 'turn_completed', stop_reason: 'completed', content: '== Final report ==', usage: { tool_calls: 2, total_tokens: 10 } },
  ], createTurn('t2', 'orchestrate', 'add a note'));
  const subagent = turn.entries.find(entry => entry.kind === 'subagent');
  assert.deepEqual([subagent.role, subagent.status, subagent.summary], ['explorer', 'completed', 'found it']);
  assert.ok(turn.entries.some(entry => entry.kind === 'report'));
  assert.equal(turn.entries.at(-1).text, '== Final report ==');
});

test('answers match the request kind', () => {
  const tool = toolApproval();
  assert.deepEqual(answerFor(tool, 'approve'), { decision: 'approve' });
  assert.deepEqual(answerFor(tool, 'deny'), { decision: 'deny', reason: null });
  assert.deepEqual(answerFor(tool, 'approve_session'), {
    decision: 'approve_session',
    rule: { command_prefix: ['git', 'status'] },
  });
  assert.ok(offersSessionRule(tool));
  assert.ok(!offersSessionRule(toolApproval({ origin: { agent_id: 'a2', step_id: 's2', role: 'writer' } })));
  assert.ok(!offersSessionRule(toolApproval({ session_rule: undefined })));
  assert.deepEqual(
    answerFor(toolApproval({ session_rule: { kind: 'path_prefix', suggested: ['src/'] } }), 'approve_session'),
    { decision: 'approve_session', rule: { path_prefix: 'src/' } },
  );

  const plan = { request_id: 'req-2', thread_id: 'agent-1', body: { kind: 'plan_approval', report, plan_version: 2, digest: 'x', prompt: 'Approve?' } };
  assert.deepEqual(answerFor(plan, 'approve'), { decision: 'approve' });
  assert.deepEqual(answerFor(plan, 'request_changes', 'smaller'), { decision: 'request_changes', feedback: 'smaller' });
  assert.deepEqual(answerFor(plan, 'reject'), { decision: 'reject' });

  const question = { request_id: 'req-3', thread_id: 'agent-1', body: { kind: 'user_question', question: 'Which?', choices: ['a'] } };
  assert.deepEqual(answerFor(question, 'answer', 'a'), { decision: 'answer', text: 'a' });
});

test('a report reads as text', () => {
  const text = reportText(report);
  assert.match(text, /Plan version 2/);
  assert.match(text, /s2 write the note \(changes state\)/);
  assert.match(text, /notes\.txt is missing/);
  assert.match(text, /Will change:\n  • notes\.txt/);
});
