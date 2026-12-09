<script>
  import { invoke } from '@tauri-apps/api/core';
  import { createEventDispatcher } from 'svelte';
  import { t } from './i18n.js';

  export let state;

  const dispatch = createEventDispatcher();
  let serviceBusy = null;
  let serviceError = '';
  let serviceStatus = '';
  let pendingServiceControl = null;
  let serviceConfirmation = '';
  let serviceHistory = [];
  let historyTarget = null;
  let historyLoading = false;
  let tunableBusy = null;
  let tunableError = '';
  let tunableStatus = '';
  let pendingTunableControl = null;
  let tunableInput = '';
  let tunableAudit = [];
  let tunableAuditTarget = null;
  let tunableAuditLoading = false;
  let packageBusy = null;
  let packageError = '';
  let packageStatus = '';
  let pendingPackageControl = null;
  let packageConfirmation = '';
  let installPackageName = '';
  let installRequirement = '';
  let systemAudit = null;
  let systemAuditLoading = false;
  let systemAuditError = '';
  let systemAuditStatus = '';

  $: availability = provider => {
    if (provider.probe_timed_out) return $t('Probe timed out');
    if (provider.circuit_open) return $t('Circuit open');
    return provider.available ? $t('Available') : $t('Unavailable');
  };

  const shortFingerprint = fingerprint =>
    fingerprint.length > 16 ? `${fingerprint.slice(0, 16)}…` : fingerprint;

  async function loadSystemAudit() {
    if (systemAuditLoading) return;
    systemAuditLoading = true;
    systemAuditError = '';
    systemAuditStatus = systemAudit === null
      ? $t('Loading bounded system audit…')
      : $t('Refreshing bounded system audit…');
    try {
      const response = await invoke('get_system_audit', { limit: 50 });
      systemAudit = response;
      const membershipCount = response.cluster_membership === null
        ? $t('unavailable')
        : response.cluster_membership.length;
      const certificateCount = response.cluster_certificate_rollout === null
        ? $t('unavailable')
        : response.cluster_certificate_rollout.length;
      systemAuditStatus = $t('Node-control entries: {nodes}; membership entries: {membership}; certificate-rollout entries: {certificates}.', {
        nodes: response.node_control.length,
        membership: membershipCount,
        certificates: certificateCount,
      });
    } catch (error) {
      systemAuditError = String(error);
      systemAuditStatus = systemAudit === null
        ? ''
        : $t('Refresh failed; showing the last successfully loaded audit.');
    } finally {
      systemAuditLoading = false;
    }
  }

  const serviceOperationLabel = target => {
    const verb = target.action === 'start'
      ? 'starting'
      : target.action === 'stop'
        ? 'stopping'
        : 'restarting';
    return `${verb} service ${target.name}`;
  };

  function requestServiceControl(action, service) {
    const target = {
      action,
      name: service.name,
      state: service.state,
      agentId: service.agent_id,
    };
    serviceError = '';
    serviceStatus = '';
    if (action === 'start') {
      executeServiceControl(target);
      return;
    }
    pendingServiceControl = target;
    serviceConfirmation = '';
  }

  function cancelServiceControl() {
    pendingServiceControl = null;
    serviceConfirmation = '';
  }

  async function executeServiceControl(target = pendingServiceControl) {
    if (
      !target ||
      serviceBusy ||
      (target.action !== 'start' && serviceConfirmation !== target.name)
    ) return;
    const frozenTarget = { ...target };
    serviceBusy = frozenTarget.name;
    serviceError = '';
    serviceStatus = frozenTarget.action === 'start'
      ? $t('Starting service {name}…', { name: frozenTarget.name })
      : frozenTarget.action === 'stop'
        ? $t('Stopping service {name}…', { name: frozenTarget.name })
        : $t('Restarting service {name}…', { name: frozenTarget.name });
    dispatch('operation', {
      label: serviceOperationLabel(frozenTarget),
      active: true,
    });
    try {
      const args = { serviceName: frozenTarget.name };
      if (frozenTarget.action !== 'start') {
        args.confirmServiceName = serviceConfirmation;
      }
      const updated = await invoke(`${frozenTarget.action}_service`, args);
      serviceStatus = $t('Service {name} is {state}.', { name: updated.name, state: updated.state });
      cancelServiceControl();
      dispatch('refresh');
      if (historyTarget === frozenTarget.name) {
        await loadServiceHistory(frozenTarget.name);
      }
    } catch (error) {
      serviceError = String(error);
      serviceStatus = '';
    } finally {
      serviceBusy = null;
      dispatch('operation', {
        label: serviceOperationLabel(frozenTarget),
        active: false,
      });
    }
  }

  async function loadServiceHistory(serviceName) {
    if (!serviceName || historyLoading) return;
    const frozenName = serviceName;
    historyTarget = frozenName;
    historyLoading = true;
    serviceError = '';
    try {
      const entries = await invoke('service_history', {
        serviceName: frozenName,
        limit: 50,
      });
      if (historyTarget === frozenName) serviceHistory = entries;
    } catch (error) {
      if (historyTarget === frozenName) {
        serviceHistory = [];
        serviceError = String(error);
      }
    } finally {
      historyLoading = false;
    }
  }

  function requestTunableControl(action, tunable) {
    pendingTunableControl = {
      action,
      name: tunable.name,
      value: tunable.value,
      revision: tunable.revision,
      minimum: tunable.minimum,
      maximum: tunable.maximum,
      persisted: tunable.persisted,
    };
    tunableInput = action === 'set' ? String(tunable.value) : '';
    tunableError = '';
    tunableStatus = '';
  }

  function cancelTunableControl() {
    pendingTunableControl = null;
    tunableInput = '';
  }

  function parseTunableValue(value) {
    if (!/^(0|[1-9]\d*)$/.test(value)) return null;
    const parsed = Number(value);
    return Number.isSafeInteger(parsed) ? parsed : null;
  }

  function parsedRollbackTarget(target, input) {
    if (!target || target.action !== 'rollback') return null;
    const parts = input.split('|');
    if (parts.length !== 2 || parts[1] !== target.name) return null;
    const revision = parseTunableValue(parts[0]);
    if (
      revision === null ||
      revision < 1 ||
      revision >= target.revision
    ) return null;
    return revision;
  }

  function canSubmitTunableControl(target, input, busy) {
    if (!target || busy) return false;
    if (target.action === 'rollback') {
      return parsedRollbackTarget(target, input) !== null;
    }
    const value = parseTunableValue(input);
    return (
      value !== null &&
      value >= target.minimum &&
      value <= target.maximum
    );
  }

  async function executeTunableControl() {
    if (!canSubmitTunableControl(pendingTunableControl, tunableInput, tunableBusy)) return;
    const frozenTarget = { ...pendingTunableControl };
    const value = frozenTarget.action === 'set'
      ? parseTunableValue(tunableInput)
      : null;
    const targetRevision = frozenTarget.action === 'rollback'
      ? parsedRollbackTarget(frozenTarget, tunableInput)
      : null;
    tunableBusy = frozenTarget.name;
    tunableError = '';
    tunableStatus = frozenTarget.action === 'set'
      ? $t('Updating {name}…', { name: frozenTarget.name })
      : $t('Rolling back {name}…', { name: frozenTarget.name });
    dispatch('operation', {
      label: `${frozenTarget.action === 'set' ? 'updating' : 'rolling back'} tunable ${frozenTarget.name}`,
      active: true,
    });
    try {
      const updated = frozenTarget.action === 'set'
        ? await invoke('set_operator_tunable', {
            tunableName: frozenTarget.name,
            value,
            expectedRevision: frozenTarget.revision,
          })
        : await invoke('rollback_operator_tunable', {
            tunableName: frozenTarget.name,
            targetRevision,
            expectedRevision: frozenTarget.revision,
            confirmTunableName: frozenTarget.name,
          });
      tunableStatus = $t('{name} is {value} at revision {revision}.', { name: updated.name, value: updated.value, revision: updated.revision });
      cancelTunableControl();
      dispatch('refresh');
      if (tunableAuditTarget === frozenTarget.name) {
        await loadTunableAudit(frozenTarget.name);
      }
    } catch (error) {
      tunableError = String(error);
      tunableStatus = '';
    } finally {
      tunableBusy = null;
      dispatch('operation', {
        label: `${frozenTarget.action === 'set' ? 'updating' : 'rolling back'} tunable ${frozenTarget.name}`,
        active: false,
      });
    }
  }

  async function loadTunableAudit(tunableName) {
    if (!tunableName || tunableAuditLoading) return;
    const frozenName = tunableName;
    tunableAuditTarget = frozenName;
    tunableAuditLoading = true;
    tunableError = '';
    try {
      const entries = await invoke('operator_tunable_audit', {
        tunableName: frozenName,
        limit: 50,
      });
      if (tunableAuditTarget === frozenName) tunableAudit = entries;
    } catch (error) {
      if (tunableAuditTarget === frozenName) {
        tunableAudit = [];
        tunableError = String(error);
      }
    } finally {
      tunableAuditLoading = false;
    }
  }

  const packageOperationLabel = target =>
    `${target.action === 'remove' ? 'removing' : target.action === 'rollback' ? 'rolling back' : target.action === 'run' ? 'running' : 'installing'} package ${target.name}`;

  function validInstallTarget(name, requirement) {
    return (
      name.length > 0 &&
      name.length <= 128 &&
      name.trim() === name &&
      requirement.length > 0 &&
      requirement.length <= 128 &&
      requirement.trim() === requirement
    );
  }

  async function installPackage() {
    if (
      packageBusy ||
      !validInstallTarget(installPackageName, installRequirement)
    ) return;
    const frozenTarget = {
      action: 'install',
      name: installPackageName,
      requirement: installRequirement,
    };
    packageBusy = frozenTarget.name;
    packageError = '';
    packageStatus = $t('Installing {name} {requirement}…', { name: frozenTarget.name, requirement: frozenTarget.requirement });
    dispatch('operation', {
      label: packageOperationLabel(frozenTarget),
      active: true,
    });
    try {
      const installed = await invoke('install_package', {
        packageName: frozenTarget.name,
        requirement: frozenTarget.requirement,
      });
      packageStatus = $t('Installed {name} {version}.', { name: installed.name, version: installed.version });
      installPackageName = '';
      installRequirement = '';
      dispatch('refresh');
    } catch (error) {
      packageError = String(error);
      packageStatus = '';
    } finally {
      packageBusy = null;
      dispatch('operation', {
        label: packageOperationLabel(frozenTarget),
        active: false,
      });
    }
  }

  async function runPackage(packageTarget) {
    if (!packageTarget || packageBusy) return;
    const frozenTarget = {
      action: 'run',
      name: packageTarget.name,
      version: packageTarget.version,
      digest: packageTarget.digest,
    };
    packageBusy = frozenTarget.name;
    packageError = '';
    packageStatus = $t('Running {name} {version}…', { name: frozenTarget.name, version: frozenTarget.version });
    dispatch('operation', {
      label: packageOperationLabel(frozenTarget),
      active: true,
    });
    try {
      const agentId = await invoke('run_installed_package', {
        packageName: frozenTarget.name,
      });
      packageStatus = $t('Started {name} as agent {agent}.', { name: frozenTarget.name, agent: agentId });
      dispatch('refresh');
    } catch (error) {
      packageError = String(error);
      packageStatus = '';
    } finally {
      packageBusy = null;
      dispatch('operation', {
        label: packageOperationLabel(frozenTarget),
        active: false,
      });
    }
  }

  function requestPackageControl(action, packageTarget) {
    pendingPackageControl = {
      action,
      name: packageTarget.name,
      version: packageTarget.version,
      digest: packageTarget.digest,
      publisher: packageTarget.publisher,
    };
    packageConfirmation = '';
    packageError = '';
    packageStatus = '';
  }

  function cancelPackageControl() {
    pendingPackageControl = null;
    packageConfirmation = '';
  }

  async function executePackageControl() {
    if (
      !pendingPackageControl ||
      packageBusy ||
      packageConfirmation !== `${pendingPackageControl.version}|${pendingPackageControl.name}`
    ) return;
    const frozenTarget = { ...pendingPackageControl };
    packageBusy = frozenTarget.name;
    packageError = '';
    packageStatus = frozenTarget.action === 'remove'
      ? $t('Removing {name} {version}…', { name: frozenTarget.name, version: frozenTarget.version })
      : $t('Rolling back {name} {version}…', { name: frozenTarget.name, version: frozenTarget.version });
    dispatch('operation', {
      label: packageOperationLabel(frozenTarget),
      active: true,
    });
    try {
      const args = {
        packageName: frozenTarget.name,
        expectedVersion: frozenTarget.version,
        expectedDigest: frozenTarget.digest,
        confirmPackageTarget: packageConfirmation,
      };
      if (frozenTarget.action === 'remove') {
        await invoke('remove_installed_package', args);
        packageStatus = $t('Removed {name} {version}.', { name: frozenTarget.name, version: frozenTarget.version });
      } else {
        const restored = await invoke('rollback_installed_package', args);
        packageStatus = $t('Rolled back {name} to {version}.', { name: restored.name, version: restored.version });
      }
      cancelPackageControl();
      dispatch('refresh');
    } catch (error) {
      packageError = String(error);
      packageStatus = '';
    } finally {
      packageBusy = null;
      dispatch('operation', {
        label: packageOperationLabel(frozenTarget),
        active: false,
      });
    }
  }
</script>

<section class="operations" aria-labelledby="operations-heading">
  <header>
    <h1 id="operations-heading">{$t('Operations')}</h1>
    <p>
      {$t('Atomic {scope}-scope snapshot from {kernel} (protocol {protocol}, {consistency} consistency).', { scope: state.scope, kernel: state.kernelVersion, protocol: state.protocolVersion, consistency: state.consistency })}
      {$t('This view is not an event history.')}
    </p>
  </header>

  <dl class="summary">
    <div>
      <dt>{$t('Agents')}</dt>
      <dd>{state.agents.length} / {state.totalVisibleAgents}</dd>
    </div>
    <div>
      <dt>{$t('Providers available')}</dt>
      <dd>{state.providers.filter(provider => provider.available && !provider.circuit_open).length} / {state.providers.length}</dd>
    </div>
    <div>
      <dt>{$t('Gate decisions')}</dt>
      <dd>{$t('{allowed} allowed · {denied} denied', { allowed: state.scopedGate.allowed, denied: state.scopedGate.denied })}</dd>
    </div>
    <div>
      <dt>{$t('Loaded packages')}</dt>
      <dd>{state.packages.length}</dd>
    </div>
    <div>
      <dt>{$t('Installed signed packages')}</dt>
      <dd>{state.installedPackages === null ? $t('Unavailable') : state.installedPackages.length}</dd>
    </div>
  </dl>

  <section aria-labelledby="agent-enforcement-heading">
    <h2 id="agent-enforcement-heading">{$t('Agent enforcement')}</h2>
    {#if state.agents.length === 0}
      <p class="empty">{$t('No agents are present in this caller scope.')}</p>
    {:else}
      <ul class="agent-grid">
        {#each state.agents as agent}
          <li>
            <div class="title-row">
              <span class="dot" aria-hidden="true" class:running={agent.state === 'Running'} class:paused={agent.state === 'Paused'} class:stopped={agent.state === 'Stopped'}></span>
              <strong>{agent.name}</strong>
              <span class="pill">{agent.state}</span>
            </div>
            <dl class="details">
              <div><dt>{$t('Scheduler')}</dt><dd>{agent.scheduler_state}</dd></div>
              <div><dt>{$t('Sandbox')}</dt><dd>{agent.sandbox_active ? $t('Active') : $t('Inactive')}</dd></div>
              <div><dt>{$t('Priority')}</dt><dd>{agent.priority}</dd></div>
              <div><dt>{$t('Checkpoints')}</dt><dd>{agent.checkpoint_count}</dd></div>
              <div><dt>{$t('Context')}</dt><dd>{$t('{active} / {budget} tokens', { active: agent.context_active_tokens, budget: agent.context_budget_tokens })}</dd></div>
              <div><dt>{$t('Spill storage')}</dt><dd>{$t('{count} bytes', { count: agent.stored_spill_bytes.toLocaleString() })}</dd></div>
              <div><dt>{$t('Namespaces')}</dt><dd>{agent.namespace_count}</dd></div>
              <div><dt>{$t('Gate')}</dt><dd>{$t('{allowed} allowed · {denied} denied · {audited} audited', { allowed: agent.gate.allowed, denied: agent.gate.denied, audited: agent.gate.audited })}</dd></div>
            </dl>
            <p class="capabilities">
              <span>{$t('Capabilities:')}</span>
              {agent.capabilities.length ? agent.capabilities.join(', ') : $t('none')}
            </p>
            {#if agent.cgroup}
              <p class="cgroup">
                {$t('Cgroup {id} ({scope}): {tools}/{toolLimit} tools, {tokens}/{tokenLimit} context tokens, {agents}/{agentLimit} agents.', {
                  id: agent.cgroup.id,
                  scope: agent.cgroup.scope,
                  tools: agent.cgroup.active_tool_calls,
                  toolLimit: agent.cgroup.concurrent_tool_limit,
                  tokens: agent.cgroup.context_tokens,
                  tokenLimit: agent.cgroup.context_token_limit,
                  agents: agent.cgroup.agent_count,
                  agentLimit: agent.cgroup.agent_limit,
                })}
              </p>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <section aria-labelledby="providers-heading">
    <h2 id="providers-heading">{$t('Provider health')}</h2>
    {#if state.providers.length === 0}
      <p class="empty">{$t('No providers are registered in this caller scope.')}</p>
    {:else}
      <div class="table-wrap">
        <table>
          <thead><tr><th>{$t('Provider')}</th><th>{$t('Status')}</th><th>{$t('API family')}</th><th>{$t('Failures')}</th><th>{$t('Probe')}</th></tr></thead>
          <tbody>
            {#each state.providers as provider}
              <tr>
                <th scope="row">{provider.name}<small>{provider.id} · {provider.provider_type}</small></th>
                <td>{availability(provider)}</td>
                <td>{provider.api_family}</td>
                <td>{provider.consecutive_failures}</td>
                <td>{provider.probe_duration_ms == null ? $t('Not sampled') : $t('{count} ms', { count: provider.probe_duration_ms })}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <section aria-labelledby="system-audit-heading">
    <div class="history-heading">
      <h2 id="system-audit-heading">{$t('System audit')}</h2>
      <button
        class="audit-load"
        on:click={loadSystemAudit}
        disabled={systemAuditLoading}
      >{systemAudit === null ? $t('Load system audit') : $t('Refresh system audit')}</button>
    </div>
    <p class="audit-scope">
      {$t('Global node-control, cluster-membership, and certificate-rollout history.')}
      {$t('These are bounded sequential public-API reads, not an atomic cross-ledger snapshot.')}
    </p>
    {#if systemAuditStatus}
      <p class="operation-status" role="status">{systemAuditStatus}</p>
    {/if}
    {#if systemAuditError}
      <p class="operation-error" role="alert">{systemAuditError}</p>
    {/if}
    {#if systemAudit !== null}
      {#each systemAudit.warnings as warning}
        <p class="unavailable" role="status">{warning}</p>
      {/each}
      <section class="system-audit-ledger" aria-labelledby="node-control-audit-heading">
        <h3 id="node-control-audit-heading">{$t('Node-control history')}</h3>
        {#if systemAudit.node_control.length === 0}
          <p class="empty">{$t('No retained node-control changes.')}</p>
        {:else}
          <div class="table-wrap">
            <table>
              <thead><tr><th>{$t('Time')}</th><th>{$t('Generation')}</th><th>{$t('Transition')}</th><th>{$t('Actor')}</th><th>{$t('Reason')}</th></tr></thead>
              <tbody>
                {#each systemAudit.node_control as entry}
                  <tr>
                    <th scope="row">{entry.changed_at}</th>
                    <td>{entry.generation}</td>
                    <td>{entry.previous} → {entry.current}</td>
                    <td>{entry.actor}</td>
                    <td>{entry.reason}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </section>

      <section class="system-audit-ledger" aria-labelledby="cluster-membership-audit-heading">
        <h3 id="cluster-membership-audit-heading">{$t('Cluster-membership history')}</h3>
        {#if systemAudit.cluster_membership === null}
          <p class="unavailable">
            {$t('Cluster-membership history is unavailable for this runtime.')}
            {$t('No empty history has been assumed.')}
          </p>
        {:else if systemAudit.cluster_membership.length === 0}
          <p class="empty">{$t('No retained cluster-membership changes.')}</p>
        {:else}
          <div class="table-wrap">
            <table>
              <thead><tr><th>{$t('Time')}</th><th>{$t('Generation')}</th><th>{$t('Node')}</th><th>{$t('Transition')}</th><th>{$t('Actor')}</th><th>{$t('Reason')}</th></tr></thead>
              <tbody>
                {#each systemAudit.cluster_membership as entry}
                  <tr>
                    <th scope="row">{entry.changed_at}</th>
                    <td>{$t('{generation} / member {member}', { generation: entry.membership_generation, member: entry.member_generation })}</td>
                    <td><code>{entry.node_id}</code></td>
                    <td>{entry.previous ?? $t('none')} → {entry.current}</td>
                    <td>{entry.actor}</td>
                    <td>{entry.reason}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </section>

      <section class="system-audit-ledger" aria-labelledby="certificate-rollout-audit-heading">
        <h3 id="certificate-rollout-audit-heading">{$t('Certificate-rollout history')}</h3>
        {#if systemAudit.cluster_certificate_rollout === null}
          <p class="unavailable">
            {$t('Certificate-rollout history requires replicated cluster authority.')}
            {$t('No empty history has been assumed.')}
          </p>
        {:else if systemAudit.cluster_certificate_rollout.length === 0}
          <p class="empty">{$t('No retained certificate-rollout changes.')}</p>
        {:else}
          <div class="table-wrap">
            <table>
              <thead><tr><th>{$t('Time')}</th><th>{$t('Generation')}</th><th>{$t('Node')}</th><th>{$t('Transition')}</th><th>{$t('Fingerprints')}</th><th>{$t('Actor')}</th><th>{$t('Reason')}</th></tr></thead>
              <tbody>
                {#each systemAudit.cluster_certificate_rollout as entry}
                  <tr>
                    <th scope="row">{entry.changed_at}</th>
                    <td>{$t('{generation} / member {member}', { generation: entry.trust_generation, member: entry.member_generation })}</td>
                    <td><code>{entry.node_id}</code></td>
                    <td>{entry.previous_phase ?? $t('none')} → {entry.current_phase ?? $t('complete')}</td>
                    <td>
                      <code title={entry.previous_tls_server_certificate_fingerprint}>
                        {shortFingerprint(entry.previous_tls_server_certificate_fingerprint)}
                      </code>
                      →
                      <code title={entry.next_tls_server_certificate_fingerprint}>
                        {shortFingerprint(entry.next_tls_server_certificate_fingerprint)}
                      </code>
                    </td>
                    <td>{entry.actor}</td>
                    <td>{entry.reason}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </section>
    {/if}
  </section>

  <section aria-labelledby="services-heading">
    <h2 id="services-heading">{$t('Services')}</h2>
    {#if state.services === null}
      <p class="unavailable">{$t('Service supervision is unavailable for this caller scope.')}</p>
    {:else if state.services.length === 0}
      <p class="empty">{$t('No supervised services are configured.')}</p>
    {:else}
      <div class="table-wrap">
        <table>
          <thead><tr><th>{$t('Service')}</th><th>{$t('State')}</th><th>{$t('Ready')}</th><th>{$t('Healthy')}</th><th>{$t('Restarts')}</th><th>{$t('Last failure')}</th><th>{$t('Controls')}</th></tr></thead>
          <tbody>
            {#each state.services as service}
              <tr>
                <th scope="row">{service.name}</th>
                <td>{service.state}</td>
                <td>{service.ready ? $t('Yes') : $t('No')}</td>
                <td>{service.healthy ? $t('Yes') : $t('No')}</td>
                <td>{service.restart_count}</td>
                <td>{service.last_failure || $t('None')}</td>
                <td>
                  <div class="service-actions">
                    {#if service.state === 'Inactive' || service.state === 'Failed'}
                      <button
                        on:click={() => requestServiceControl('start', service)}
                        disabled={Boolean(serviceBusy)}
                      >{$t('Start')}</button>
                    {:else if service.state === 'Running'}
                      <button
                        on:click={() => requestServiceControl('restart', service)}
                        disabled={Boolean(serviceBusy)}
                      >{$t('Restart')}</button>
                      <button
                        class="danger"
                        on:click={() => requestServiceControl('stop', service)}
                        disabled={Boolean(serviceBusy)}
                      >{$t('Stop')}</button>
                    {:else}
                      <span>{service.state}…</span>
                    {/if}
                    <button
                      on:click={() => loadServiceHistory(service.name)}
                      disabled={historyLoading}
                      aria-label={$t('View history for {name}', { name: service.name })}
                    >{$t('History')}</button>
                  </div>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>

      {#if pendingServiceControl}
        <div class="service-confirmation" role="group" aria-labelledby="service-confirmation-heading">
          <h3 id="service-confirmation-heading">
            {pendingServiceControl.action === 'stop' ? $t('Confirm service stop') : $t('Confirm service restart')}
          </h3>
          <p>
            {$t('Target service:')} <code>{pendingServiceControl.name}</code>
            {$t('(current state {state}, owner {owner}).', { state: pendingServiceControl.state, owner: pendingServiceControl.agentId || $t('none') })}
            {#if pendingServiceControl.action === 'stop'}
              {$t('Stopping ends its supervised agent and may block dependent services.')}
            {:else}
              {$t('Restarting replaces its supervised agent and can interrupt in-flight work.')}
            {/if}
            {$t('Type the exact service name to continue.')}
          </p>
          <label for="service-control-confirmation">{$t('Exact service name')}</label>
          <input
            id="service-control-confirmation"
            bind:value={serviceConfirmation}
            autocomplete="off"
            spellcheck="false"
          />
          <div class="service-actions">
            <button
              class="danger"
              on:click={() => executeServiceControl()}
              disabled={serviceConfirmation !== pendingServiceControl.name || Boolean(serviceBusy)}
            >{pendingServiceControl.action === 'stop' ? $t('Confirm stop') : $t('Confirm restart')}</button>
            <button on:click={cancelServiceControl}>{$t('Cancel')}</button>
          </div>
        </div>
      {/if}

      {#if serviceStatus}<p class="operation-status" role="status">{serviceStatus}</p>{/if}
      {#if serviceError}<p class="operation-error" role="alert">{serviceError}</p>{/if}

      {#if historyTarget}
        <section class="service-history" aria-labelledby="service-history-heading">
          <div class="history-heading">
            <h3 id="service-history-heading">{$t('Service history: {name}', { name: historyTarget })}</h3>
            <button
              on:click={() => loadServiceHistory(historyTarget)}
              disabled={historyLoading}
            >{$t('Refresh history')}</button>
          </div>
          {#if historyLoading}
            <p class="operation-status" role="status">{$t('Loading service history…')}</p>
          {:else if serviceHistory.length === 0}
            <p class="empty">{$t('No retained transitions for this service.')}</p>
          {:else}
            <div class="table-wrap">
              <table>
                <thead><tr><th>{$t('Time')}</th><th>{$t('Event')}</th><th>{$t('State')}</th><th>{$t('Owner')}</th><th>{$t('Reason')}</th></tr></thead>
                <tbody>
                  {#each serviceHistory as entry}
                    <tr>
                      <th scope="row">{entry.created_at}</th>
                      <td>{entry.event}</td>
                      <td>{entry.state}</td>
                      <td>{entry.agent_id || $t('None')}</td>
                      <td>{entry.reason || $t('None')}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        </section>
      {/if}
    {/if}
  </section>

  <section aria-labelledby="installed-packages-heading">
    <h2 id="installed-packages-heading">{$t('Installed signed packages')}</h2>
    <form class="package-install" on:submit|preventDefault={installPackage}>
      <div>
        <label for="install-package-name">{$t('Package name')}</label>
        <input
          id="install-package-name"
          bind:value={installPackageName}
          maxlength="128"
          autocomplete="off"
          spellcheck="false"
          placeholder="reviewer"
        />
      </div>
      <div>
        <label for="install-package-requirement">{$t('Version requirement')}</label>
        <input
          id="install-package-requirement"
          bind:value={installRequirement}
          maxlength="128"
          autocomplete="off"
          spellcheck="false"
          placeholder={$t('^1.2 or =1.2.3')}
        />
      </div>
      <button
        type="submit"
        disabled={Boolean(packageBusy) || !validInstallTarget(installPackageName, installRequirement)}
      >{$t('Install or upgrade')}</button>
    </form>

    {#if state.installedPackages === null}
      <p class="unavailable">
        {$t('Installed package state is unavailable for this refresh.')}
        {$t('No empty package list has been assumed.')}
      </p>
    {:else if state.installedPackages.length === 0}
      <p class="empty">{$t('No signed packages are installed in this caller scope.')}</p>
    {:else}
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>{$t('Package')}</th>
              <th>{$t('Version')}</th>
              <th>{$t('Publisher')}</th>
              <th>{$t('Digest')}</th>
              <th>{$t('Lock')}</th>
              <th>{$t('Controls')}</th>
            </tr>
          </thead>
          <tbody>
            {#each state.installedPackages as installedPackage}
              <tr>
                <th scope="row">
                  {installedPackage.name}
                  <small>{installedPackage.description || $t('No description')}</small>
                </th>
                <td>{installedPackage.version}</td>
                <td>{installedPackage.publisher}</td>
                <td><code>{installedPackage.digest.slice(0, 12)}…</code></td>
                <td>{$t('{count} packages', { count: installedPackage.lock_package_count })}</td>
                <td>
                  <div class="package-actions">
                    <button
                      on:click={() => runPackage(installedPackage)}
                      disabled={Boolean(packageBusy)}
                      aria-label={$t('Run {name} {version}', { name: installedPackage.name, version: installedPackage.version })}
                    >{$t('Run')}</button>
                    <button
                      on:click={() => requestPackageControl('rollback', installedPackage)}
                      disabled={Boolean(packageBusy)}
                      aria-label={$t('Rollback {name} {version}', { name: installedPackage.name, version: installedPackage.version })}
                    >{$t('Rollback')}</button>
                    <button
                      class="danger"
                      on:click={() => requestPackageControl('remove', installedPackage)}
                      disabled={Boolean(packageBusy)}
                      aria-label={$t('Remove {name} {version}', { name: installedPackage.name, version: installedPackage.version })}
                    >{$t('Remove')}</button>
                  </div>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}

    {#if pendingPackageControl}
      <div
        class="package-confirmation"
        role="group"
        aria-labelledby="package-confirmation-heading"
      >
        <h3 id="package-confirmation-heading">
          {pendingPackageControl.action === 'remove'
            ? $t('Remove {name} {version}', { name: pendingPackageControl.name, version: pendingPackageControl.version })
            : $t('Rollback {name} {version}', { name: pendingPackageControl.name, version: pendingPackageControl.version })}
        </h3>
        <p>
          {$t('Frozen target:')} <code>{pendingPackageControl.name}</code>
          {$t('version')} <code>{pendingPackageControl.version}</code>, {$t('digest')}
          <code>{pendingPackageControl.digest}</code>, {$t('published by {publisher}.', { publisher: pendingPackageControl.publisher })}
          {$t('The server compares both version and digest inside the package transaction and rejects a concurrent change.')}
          {#if pendingPackageControl.action === 'remove'}
            {$t('Removal prevents new runs from this package; already-created agents keep their own lifecycle.')}
          {:else}
            {$t('Rollback replaces this artifact with its retained prior version.')}
          {/if}
        </p>
        <p>
          {$t('Type the frozen version, a vertical bar, and the exact package name.')}
        </p>
        <label for="package-control-confirmation">{$t('Version|exact package name')}</label>
        <input
          id="package-control-confirmation"
          bind:value={packageConfirmation}
          autocomplete="off"
          spellcheck="false"
        />
        <div class="package-actions">
          <button
            class="danger"
            on:click={executePackageControl}
            disabled={Boolean(packageBusy) || packageConfirmation !== `${pendingPackageControl.version}|${pendingPackageControl.name}`}
          >{pendingPackageControl.action === 'remove' ? $t('Confirm remove') : $t('Confirm rollback')}</button>
          <button on:click={cancelPackageControl}>{$t('Cancel package change')}</button>
        </div>
      </div>
    {/if}

    {#if packageStatus}<p class="operation-status" role="status">{packageStatus}</p>{/if}
    {#if packageError}<p class="operation-error" role="alert">{packageError}</p>{/if}
  </section>

  <section aria-labelledby="packages-heading">
    <h2 id="packages-heading">{$t('Loaded packages')}</h2>
    {#if state.packages.length === 0}
      <p class="empty">{$t('No package-created agents are loaded in this caller scope.')}</p>
    {:else}
      <ul class="compact-list">
        {#each state.packages as packageInstance}
          <li>
            <strong>{packageInstance.name}</strong>
            <span>{packageInstance.agent_state} · {packageInstance.provider} · {packageInstance.profile}</span>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <section aria-labelledby="tunables-heading">
    <h2 id="tunables-heading">{$t('Operator tunables')}</h2>
    {#if state.tunables === null}
      <p class="unavailable">{$t('Operator tunables are unavailable for this caller scope.')}</p>
    {:else if state.tunables.length === 0}
      <p class="empty">{$t('No live operator tunables are registered.')}</p>
    {:else}
      <ul class="tunable-list">
        {#each state.tunables as tunable}
          <li class="tunable-card">
            <strong>{tunable.name}</strong>
            <p class="tunable-value">{tunable.value} · {$t('revision {revision}', { revision: tunable.revision })} · {tunable.persisted ? $t('persisted') : $t('runtime only')}</p>
            <p>{tunable.description}</p>
            <p>{$t('Allowed range: {minimum} to {maximum}', { minimum: tunable.minimum, maximum: tunable.maximum })}</p>
            <div class="tunable-actions">
              <button
                on:click={() => requestTunableControl('set', tunable)}
                disabled={Boolean(tunableBusy)}
                aria-label={$t('Set value: {name}', { name: tunable.name })}
              >{$t('Set value')}</button>
              <button
                class="danger"
                on:click={() => requestTunableControl('rollback', tunable)}
                disabled={Boolean(tunableBusy) || tunable.revision <= 1}
                aria-label={$t('Rollback {name}', { name: tunable.name })}
              >{$t('Rollback')}</button>
              <button
                on:click={() => loadTunableAudit(tunable.name)}
                disabled={tunableAuditLoading}
                aria-label={$t('View audit for {name}', { name: tunable.name })}
              >{$t('Audit')}</button>
            </div>
          </li>
        {/each}
      </ul>

      {#if pendingTunableControl}
        <div class="tunable-confirmation" role="group" aria-labelledby="tunable-confirmation-heading">
          <h3 id="tunable-confirmation-heading">
            {pendingTunableControl.action === 'set' ? $t('Set {name}', { name: pendingTunableControl.name }) : $t('Rollback {name}', { name: pendingTunableControl.name })}
          </h3>
          <p>
            {$t('Frozen target:')} <code>{pendingTunableControl.name}</code>
            {$t('at revision {revision}, current value {value}.', { revision: pendingTunableControl.revision, value: pendingTunableControl.value })}
            {$t('The server will reject this operation if another operator changes the revision first.')}
          </p>
          {#if pendingTunableControl.action === 'set'}
            <label for="tunable-control-input">
              {$t('New value ({minimum} to {maximum})', { minimum: pendingTunableControl.minimum, maximum: pendingTunableControl.maximum })}
            </label>
          {:else}
            <p>
              {$t('Rollback changes live enforcement.')}
              {$t('Type an older retained revision, a vertical bar, and the exact tunable name.')}
            </p>
            <label for="tunable-control-input">{$t('Target revision|exact tunable name')}</label>
          {/if}
          <input
            id="tunable-control-input"
            bind:value={tunableInput}
            inputmode={pendingTunableControl.action === 'set' ? 'numeric' : 'text'}
            autocomplete="off"
            spellcheck="false"
          />
          <div class="tunable-actions">
            <button
              class:danger={pendingTunableControl.action === 'rollback'}
              on:click={executeTunableControl}
              disabled={!canSubmitTunableControl(pendingTunableControl, tunableInput, tunableBusy)}
            >{pendingTunableControl.action === 'set' ? $t('Confirm set') : $t('Confirm rollback')}</button>
            <button on:click={cancelTunableControl}>{$t('Cancel tunable change')}</button>
          </div>
        </div>
      {/if}

      {#if tunableStatus}<p class="operation-status" role="status">{tunableStatus}</p>{/if}
      {#if tunableError}<p class="operation-error" role="alert">{tunableError}</p>{/if}

      {#if tunableAuditTarget}
        <section class="tunable-audit" aria-labelledby="tunable-audit-heading">
          <div class="history-heading">
            <h3 id="tunable-audit-heading">{$t('Tunable audit: {name}', { name: tunableAuditTarget })}</h3>
            <button
              on:click={() => loadTunableAudit(tunableAuditTarget)}
              disabled={tunableAuditLoading}
            >{$t('Refresh audit')}</button>
          </div>
          {#if tunableAuditLoading}
            <p class="operation-status" role="status">{$t('Loading tunable audit…')}</p>
          {:else if tunableAudit.length === 0}
            <p class="empty">{$t('No retained audit entries for this tunable.')}</p>
          {:else}
            <div class="table-wrap">
              <table>
                <thead><tr><th>{$t('Time')}</th><th>{$t('Action')}</th><th>{$t('Outcome')}</th><th>{$t('Revision')}</th><th>{$t('Value')}</th><th>{$t('Actor')}</th><th>{$t('Reason')}</th></tr></thead>
                <tbody>
                  {#each tunableAudit as entry}
                    <tr>
                      <th scope="row">{entry.created_at}</th>
                      <td>{entry.action}</td>
                      <td>{entry.outcome}</td>
                      <td>{entry.revision ?? $t('None')}</td>
                      <td>{entry.effective_value ?? $t('None')}</td>
                      <td>{entry.actor}</td>
                      <td>{entry.reason || $t('None')}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        </section>
      {/if}
    {/if}
  </section>
</section>

<style>
  .operations { padding: 1.5rem; overflow-y: auto; }
  header p { max-width: 54rem; color: #b9b9c8; line-height: 1.5; }
  h1 { margin: 0 0 0.5rem; font-size: 1.3rem; }
  h2 { margin: 1.75rem 0 0.75rem; font-size: 1rem; color: #d8d8e3; }
  .summary { display: grid; grid-template-columns: repeat(auto-fit, minmax(160px, 1fr)); gap: 0.75rem; margin: 1.25rem 0; }
  .summary div, .agent-grid > li, .compact-list li, .tunable-card { background: #1a1a2e; border: 1px solid #3f3f5a; border-radius: 8px; }
  .summary div { padding: 0.8rem; }
  .summary dt, .details dt { color: #b9b9c8; font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.04em; }
  .summary dd { margin: 0.3rem 0 0; font-weight: 650; }
  .agent-grid, .compact-list { padding: 0; margin: 0; list-style: none; }
  .agent-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(300px, 1fr)); gap: 0.75rem; }
  .agent-grid > li { padding: 0.9rem; }
  .title-row { display: flex; align-items: center; gap: 0.55rem; }
  .pill { margin-left: auto; padding: 0.15rem 0.45rem; border-radius: 999px; background: #2c2c45; font-size: 0.72rem; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: #a7a7b8; }
  .dot.running { background: #4ade80; }
  .dot.paused { background: #fbbf24; }
  .dot.stopped { background: #f87171; }
  .details { display: grid; grid-template-columns: 1fr 1fr; gap: 0.55rem; margin: 0.9rem 0; }
  .details dd { margin: 0.15rem 0 0; font-size: 0.8rem; }
  .capabilities, .cgroup { margin: 0.5rem 0 0; color: #b9b9c8; font-size: 0.78rem; line-height: 1.45; }
  .capabilities span { color: #d8d8e3; }
  .table-wrap { overflow-x: auto; }
  table { width: 100%; border-collapse: collapse; background: #1a1a2e; border: 1px solid #3f3f5a; font-size: 0.8rem; }
  th, td { padding: 0.65rem; border-bottom: 1px solid #34344b; text-align: left; }
  thead th { color: #b9b9c8; font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.04em; }
  tbody th { font-weight: 600; }
  small { display: block; margin-top: 0.2rem; color: #a7a7b8; font-weight: 400; }
  .compact-list { display: grid; gap: 0.5rem; }
  .compact-list li { display: flex; justify-content: space-between; gap: 1rem; padding: 0.7rem; }
  .compact-list span { color: #b9b9c8; }
  .tunable-list { display: grid; gap: 0.5rem; margin: 0; padding: 0; list-style: none; }
  .tunable-card { padding: 0.75rem; }
  .tunable-list p { margin: 0; color: #a7a7b8; font-size: 0.78rem; }
  .tunable-list .tunable-value { margin: 0.3rem 0; color: #b9b9c8; }
  .empty { color: #b9b9c8; font-size: 0.85rem; }
  .unavailable { padding: 0.75rem; border: 1px solid #6b531c; border-radius: 8px; background: #352a12; color: #fde68a; }
  .service-actions { display: flex; flex-wrap: wrap; gap: 0.4rem; align-items: center; }
  .service-actions button, .history-heading button {
    min-height: 40px;
    padding: 0.35rem 0.65rem;
    border: 1px solid #5b5b76;
    border-radius: 6px;
    background: #29293f;
    color: #e8e8f0;
    cursor: pointer;
  }
  .service-actions button:disabled, .history-heading button:disabled { opacity: 0.5; cursor: wait; }
  .service-actions .danger, .tunable-actions .danger, .package-actions .danger { background: #581717; border-color: #991b1b; color: #fecaca; }
  .service-confirmation { margin-top: 0.9rem; padding: 0.9rem; border: 1px solid #b91c1c; border-radius: 8px; background: #2b1518; }
  .service-confirmation h3 { margin: 0 0 0.5rem; }
  .service-confirmation p { color: #fecaca; line-height: 1.45; overflow-wrap: anywhere; }
  .service-confirmation label { display: block; margin-bottom: 0.35rem; font-weight: 700; }
  .service-confirmation input { width: 100%; min-height: 44px; border: 1px solid #77778e; border-radius: 7px; background: #11111d; color: #f5f5fa; padding: 0.5rem 0.65rem; }
  .operation-status { color: #93c5fd; }
  .operation-error { color: #fca5a5; overflow-wrap: anywhere; }
  .service-history { margin-top: 1rem; }
  .tunable-actions { display: flex; flex-wrap: wrap; gap: 0.4rem; margin-top: 0.7rem; }
  .tunable-actions button {
    min-height: 40px;
    padding: 0.35rem 0.65rem;
    border: 1px solid #5b5b76;
    border-radius: 6px;
    background: #29293f;
    color: #e8e8f0;
    cursor: pointer;
  }
  .tunable-actions button:disabled { opacity: 0.5; cursor: wait; }
  .tunable-confirmation { margin-top: 0.9rem; padding: 0.9rem; border: 1px solid #b91c1c; border-radius: 8px; background: #2b1518; }
  .tunable-confirmation h3 { margin: 0 0 0.5rem; }
  .tunable-confirmation p { color: #fecaca; line-height: 1.45; overflow-wrap: anywhere; }
  .tunable-confirmation label { display: block; margin-bottom: 0.35rem; font-weight: 700; }
  .tunable-confirmation input { width: 100%; min-height: 44px; border: 1px solid #77778e; border-radius: 7px; background: #11111d; color: #f5f5fa; padding: 0.5rem 0.65rem; }
  .tunable-audit { margin-top: 1rem; }
  .package-install {
    display: grid;
    grid-template-columns: minmax(12rem, 1fr) minmax(12rem, 1fr) auto;
    gap: 0.75rem;
    align-items: end;
    margin-bottom: 0.9rem;
  }
  .package-install div { min-width: 0; }
  .package-install label, .package-confirmation label {
    display: block;
    margin-bottom: 0.35rem;
    font-weight: 700;
  }
  .package-install input, .package-confirmation input {
    width: 100%;
    min-height: 44px;
    border: 1px solid #77778e;
    border-radius: 7px;
    background: #11111d;
    color: #f5f5fa;
    padding: 0.5rem 0.65rem;
  }
  .package-install button, .package-actions button {
    min-height: 40px;
    padding: 0.35rem 0.65rem;
    border: 1px solid #5b5b76;
    border-radius: 6px;
    background: #29293f;
    color: #e8e8f0;
    cursor: pointer;
  }
  .package-install button { min-height: 44px; }
  .package-install button:disabled, .package-actions button:disabled {
    opacity: 0.5;
    cursor: wait;
  }
  .package-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    align-items: center;
  }
  .package-confirmation {
    margin-top: 0.9rem;
    padding: 0.9rem;
    border: 1px solid #b91c1c;
    border-radius: 8px;
    background: #2b1518;
  }
  .package-confirmation h3 { margin: 0 0 0.5rem; }
  .package-confirmation p {
    color: #fecaca;
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .history-heading { display: flex; align-items: center; justify-content: space-between; gap: 0.75rem; }
  .history-heading h3 { margin: 0; }
  .history-heading h2 { margin: 1.75rem 0 0.75rem; }
  .audit-load {
    min-height: 40px;
    padding: 0.35rem 0.65rem;
    border: 1px solid #5b5b76;
    border-radius: 6px;
    background: #29293f;
    color: #e8e8f0;
    cursor: pointer;
  }
  .audit-load:disabled { opacity: 0.5; cursor: wait; }
  .audit-scope { max-width: 54rem; color: #b9b9c8; line-height: 1.5; }
  .system-audit-ledger { margin-top: 1rem; }
  .system-audit-ledger h3 { margin: 0 0 0.6rem; font-size: 0.9rem; }
  code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  @media (max-width: 700px) {
    .operations { padding: 1rem; }
    .agent-grid { grid-template-columns: 1fr; }
    .details { grid-template-columns: 1fr; }
    .compact-list li { flex-direction: column; }
    .package-install { grid-template-columns: 1fr; }
  }
</style>
