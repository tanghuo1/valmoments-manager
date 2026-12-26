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
</script>

{#if app.confirmReq}
  {@const r = app.confirmReq}
  <div class="mask" role="presentation" onkeydown={(e) => e.key === 'Escape' && (e.stopPropagation(), done(false))}>
    <div class="dlg panel" role="alertdialog" aria-modal="true" aria-labelledby="cf-t">
      <h2 id="cf-t">{r.title}</h2>
      <p class="dim">{r.body}</p>
      {#if r.items?.length}
        <ul class="items scroll">
          {#each r.items as it}<li class="ellipsis" title={it}>{it}</li>{/each}
        </ul>
      {/if}
      {#if r.hidden}<p class="warn">其中 {r.hidden} 项被当前筛选隐藏，也会一起处理。</p>{/if}
      <div class="row" style="justify-content:flex-end">
        <button bind:this={cancelBtn} onclick={() => done(false)}>取消</button>
        <button class:primary={true} onclick={() => done(true)}>{r.ok}</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .mask { position: fixed; inset: 0; background: #0008; display: grid; place-items: center; z-index: 50; }
  .dlg { width: min(520px, 92vw); padding: var(--pad); display: flex; flex-direction: column; gap: 10px; max-height: 86vh; }
  .items { margin: 0; padding: 8px 8px 8px 24px; background: var(--bg); border-radius: var(--radius); max-height: 240px; }
  p { margin: 0; }
</style>
