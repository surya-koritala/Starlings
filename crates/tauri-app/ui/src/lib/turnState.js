// One conversation turn as the desktop shows it, built from the turn items
// the `start_turn` command forwards (kernel `TurnItem`, tagged by `item`).

export const TURN_MODES = [
  { value: 'direct', label: 'Direct' },
  { value: 'auto', label: 'Auto (triage decides)' },
  { value: 'orchestrate', label: 'Plan first' },
];

export function createTurn(turnId, mode, input) {
  return {
    turnId,
    mode,
    input,
    entries: [],
    streaming: '',
    pending: null,
    running: true,
    stopReason: null,
    usage: null,
    receiptId: null,
  };
}

const flush = turn =>
  turn.streaming ? { ...turn, streaming: '', entries: [...turn.entries, { kind: 'agent', text: turn.streaming }] } : turn;

const push = (turn, entry) => ({ ...turn, entries: [...turn.entries, entry] });

const note = (turn, text) => push(turn, { kind: 'note', text });

function update(turn, match, change) {
  const entries = [...turn.entries];
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    if (match(entries[index])) {
      entries[index] = { ...entries[index], ...change(entries[index]) };
      return { ...turn, entries };
    }
  }
  return turn;
}

export function applyItem(turn, item) {
  switch (item.item) {
    case 'turn_started':
      return { ...turn, mode: item.mode };
    case 'agent_message_delta':
      return { ...turn, streaming: turn.streaming + item.delta };
    case 'agent_message':
      return push({ ...turn, streaming: '' }, { kind: 'agent', text: item.content });
    case 'reasoning':
      return note(turn, `reasoning: ${item.text}`);
    case 'tool_call_started':
      if (turn.entries.some(entry => entry.kind === 'tool' && entry.callId === item.call_id)) return turn;
      return push(flush(turn), {
        kind: 'tool',
        callId: item.call_id,
        name: item.name,
        arguments: item.arguments,
        status: 'running',
        detail: '',
      });
    case 'tool_call_completed': {
      const refused = item.decision !== 'allowed' || item.error;
      const detail = item.decision !== 'allowed'
        ? `${item.decision}${item.reason ? `: ${item.reason}` : ''}`
        : item.error ? `failed: ${item.error}` : `${item.duration_ms} ms · ${item.result_preview}`;
      return update(
        turn,
        entry => entry.kind === 'tool' && entry.callId === item.call_id,
        () => ({ status: refused ? 'refused' : 'done', detail }),
      );
    }
    case 'context_pressure':
      return note(turn, `context ${item.active_tokens}/${item.budget_tokens} tokens, ${item.evicted_messages} message(s) paged out`);
    case 'context_compacted':
      return note(turn, `context compacted (${item.outcome}, ${item.messages} message(s))`);
    case 'steering_applied':
      return note(turn, `steering applied: ${item.message}`);
    case 'server_request':
      return push({ ...flush(turn), pending: item.request }, { kind: 'request', request: item.request, resolution: null });
    case 'server_request_resolved': {
      const resolved = update(
        turn,
        entry => entry.kind === 'request' && entry.request.request_id === item.request_id,
        () => ({ resolution: item.resolution }),
      );
      return turn.pending?.request_id === item.request_id ? { ...resolved, pending: null } : resolved;
    }
    case 'mode_chosen':
      return note(turn, `mode: ${item.mode} (${item.reason})`);
    case 'phase_changed':
      return note(turn, `phase: ${item.to}`);
    case 'brief_updated':
    case 'file_updated':
      return note(turn, `${item.file} updated (version ${item.version})`);
    case 'plan_updated':
      return note(turn, `plan.md updated (version ${item.version})`);
    case 'subagent_started':
      return push(turn, {
        kind: 'subagent',
        stepId: item.step_id,
        role: item.role,
        agentId: item.agent_id,
        readOnly: item.read_only,
        status: null,
        summary: '',
      });
    case 'subagent_finished':
      return update(
        turn,
        entry => entry.kind === 'subagent' && entry.stepId === item.step_id && entry.status === null,
        () => ({ status: item.status, summary: item.summary, toolCalls: item.tool_calls }),
      );
    case 'tool_denied':
      return note(turn, `${item.tool} refused by the kernel: ${item.reason}`);
    case 'report':
      return push(turn, { kind: 'report', report: item.report });
    case 'plan_approved':
      return note(turn, `plan version ${item.plan_version} approved${item.automatic ? ' by configuration' : ''}`);
    case 'waiting':
      return note(turn, `waiting until ${item.until}: ${item.reason}`);
    case 'verifier_started':
      return note(turn, 'independent verifier started');
    case 'verified':
      return note(turn, `verification: ${item.verdict}`);
    case 'repair_started':
      return note(turn, `repair round ${item.round}`);
    case 'verification':
      return note(turn, `result: ${item.result}`);
    case 'error':
      return push(turn, { kind: 'error', text: item.message });
    case 'turn_completed': {
      let done = flush(turn);
      const said = done.entries.filter(entry => entry.kind === 'agent').at(-1)?.text;
      if (item.content && item.content.trim() !== said?.trim()) {
        done = push(done, { kind: 'agent', text: item.content });
      }
      return {
        ...done,
        running: false,
        pending: null,
        stopReason: item.stop_reason,
        usage: item.usage,
        receiptId: item.receipt_id ?? null,
      };
    }
    default:
      return turn;
  }
}

// The `ServerRequestAnswer` for a choice on a pending request.
export function answerFor(request, choice, text = '') {
  const body = request.body;
  if (body.kind === 'user_question') return { decision: 'answer', text };
  if (choice === 'approve') return { decision: 'approve' };
  if (body.kind === 'tool_approval') {
    if (choice === 'approve_session') {
      const offer = body.session_rule;
      const rule = {};
      if (offer?.kind === 'command_prefix') rule.command_prefix = offer.suggested;
      if (offer?.kind === 'path_prefix' && offer.suggested.length) rule.path_prefix = offer.suggested[0];
      return { decision: 'approve_session', rule };
    }
    return { decision: 'deny', reason: text || null };
  }
  if (choice === 'request_changes') return { decision: 'request_changes', feedback: text };
  return { decision: 'reject' };
}

// Whether "allow for this session" may be offered (see the kernel's
// `ServerRequestAnswer::applies_to`).
export const offersSessionRule = request =>
  request.body.kind === 'tool_approval' && !request.body.origin && Boolean(request.body.session_rule);

// A `harness::Report` as plain text.
export function reportText(report) {
  if (!report || typeof report !== 'object') return String(report ?? '');
  const section = (title, items) => (items?.length ? [`${title}:`, ...items.map(item => `  • ${item}`)] : []);
  return [
    `Plan version ${report.plan_version}`,
    ...(report.found ? [`Found: ${report.found}`] : []),
    ...(report.proposal ? [`Proposal: ${report.proposal}`] : []),
    ...section('Steps', (report.steps ?? []).map(step =>
      `${step.id} ${step.title}${step.kind === 'changing' ? ' (changes state)' : ''}`)),
    ...section('Findings', (report.findings ?? []).map(finding => finding.summary)),
    ...section('Will change', report.will_change),
    ...section('Will not do', report.will_not_do),
    ...section('Open risks', report.open_risks),
    ...section('Problems', report.problems),
  ].join('\n');
}
