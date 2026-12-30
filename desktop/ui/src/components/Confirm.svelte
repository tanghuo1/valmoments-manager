<script lang="ts">
  import { app } from '../lib/state.svelte';
  let cancelBtn: HTMLButtonElement | undefined = $state();
  $effect(() => {
    if (app.confirmReq) queueMicrotask(() => cancelBtn?.focus()); // 默认焦点在取消
  });
  function done(v: boolean) {
    const r = app.confirmReq;
    app.confirmReq = null;
    r?.resolve(v);
  }
  function pick(id: string) {
    const r = app.confirmReq;
    app.confirmReq = null;
    if (r?.choose) r.choose(id);
    else r?.resolve(id === 'ok');
  }
  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.stopPropagation();
      e.preventDefault();
      if (app.confirmReq?.choose) pick('cancel');
      else done(false);
    }
  }
</script>

<svelte:window onkeydown={(e) => app.confirmReq && onKey(e)} />

{#if app.confirmReq}
  {const r = $derived(app.confirmReq)}
  <div class="mask" role="presentation">
    <div class="dlg panel" role="alertdialog" aria-modal="true" aria-labelledby="cf-t">
      <h2 id="cf-t">{r.title}</h2>
      <p class="dim">{r.body}</p>
      {#if r.items?.length}
        <ul class="items scroll">
          {#each r.items as it}<li class="ellipsis" title={it}>{it}</li>{/each}
        </ul>
      {/if}
      {#if r.hidden}<p class="warn">其中 {r.hidden} 项被当前筛选隐藏，也会一起处理。</p>{/if}
      <div class="row wrap" style="justify-content:flex-end">
        <button bind:this={cancelBtn} onclick={() => (r.choose ? pick('cancel') : done(false))}>取消</button>
        {#if r.options}
          {#each r.options as o}
            <button class={{ primary: !!o.primary, danger: !!o.danger }} onclick={() => pick(o.id)}>{o.label}</button>
          {/each}
        {:else}
          <button class={{ primary: true, danger: !!r.danger }} onclick={() => done(true)}>{r.ok}</button>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .mask { position: fixed; inset: 0; background: #0008; display: grid; place-items: center; z-index: 50; }
  .dlg { width: min(520px, 92vw); padding: var(--pad); display: flex; flex-direction: column; gap: 10px; max-height: 86vh; }
  .items { margin: 0; padding: 8px 8px 8px 24px; background: var(--bg); border-radius: var(--radius); max-height: 240px; }
  p { margin: 0; }
  .danger:not(.primary) { color: var(--accent); }
</style>
