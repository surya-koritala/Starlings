<script>
  // A guide rendered from markdown.js blocks; links to other guides open
  // them here, others open outside.
  import { createEventDispatcher } from 'svelte';
  import { blocks } from './markdown.js';

  export let text = '';
  const dispatch = createEventDispatcher();
  $: parsed = blocks(text);

  function follow(event, href) {
    const guide = /^(?:\.\/)?([A-Z_]+\.md)(#.*)?$/.exec(href);
    if (guide) { event.preventDefault(); dispatch('guide', guide[1]); }
  }
</script>

{#snippet spans(list)}
  {#each list as span}
    {#if span.kind === 'code'}<code>{span.text}</code>{:else if span.kind === 'strong'}<strong>{span.text}</strong>{:else if span.kind === 'link'}<a href={span.href} target={/^https?:/.test(span.href) ? '_blank' : undefined} rel="noopener noreferrer" on:click={event => follow(event, span.href)}>{span.text}</a>{:else}{span.text}{/if}
  {/each}
{/snippet}

<div class="markdown">
  {#each parsed as block}
    {#if block.kind === 'heading'}
      <svelte:element this={`h${Math.min(block.level + 1, 6)}`} id={block.id}>{@render spans(block.spans)}</svelte:element>
    {:else if block.kind === 'paragraph'}
      <p>{@render spans(block.spans)}</p>
    {:else if block.kind === 'quote'}
      <blockquote>{@render spans(block.spans)}</blockquote>
    {:else if block.kind === 'list'}
      <svelte:element this={block.ordered ? 'ol' : 'ul'}>{#each block.items as item}<li>{@render spans(item)}</li>{/each}</svelte:element>
    {:else if block.kind === 'code'}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre class="pg-pre" tabindex="0">{block.text}</pre>
    {:else if block.kind === 'table'}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="table" tabindex="0" role="region" aria-label={block.head.map(cell => cell.map(span => span.text).join('')).join(', ')}>
        <table class="pg-table">
          <thead><tr>{#each block.head as cell}<th scope="col">{@render spans(cell)}</th>{/each}</tr></thead>
          <tbody>{#each block.rows as row}<tr>{#each row as cell}<td>{@render spans(cell)}</td>{/each}</tr>{/each}</tbody>
        </table>
      </div>
    {/if}
  {/each}
</div>

<style>
  .markdown { line-height: 1.55; max-width: 52rem; }
  .markdown :global(code) { font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace; background: var(--surface-2); padding: 0 0.25em; border-radius: 4px; }
  .markdown a { color: var(--accent); }
  blockquote { margin: 0.5rem 0; padding-left: 0.75rem; border-left: 3px solid var(--border-2); color: var(--muted); }
  .table { overflow-x: auto; }
</style>
