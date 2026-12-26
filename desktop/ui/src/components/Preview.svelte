<script lang="ts">
  // 预览画布：始终等比放入可用区域。画布比例 = 输出画幅；fit 与导出 Layout 一致（stretch 填满 / contain 等比补黑边）。
  import { onMount } from 'svelte';
  import { Player } from '../lib/player';
  let {
    player = $bindable(),
    aspect = [16, 9] as [number, number],
    fit = 'stretch' as 'stretch' | 'contain' | 'cover',
    label = '视频预览',
    overlay = '',
  }: { player?: Player; aspect?: [number, number]; fit?: 'stretch' | 'contain' | 'cover'; label?: string; overlay?: string } = $props();
  let host: HTMLDivElement;
  let video: HTMLVideoElement;
  let box = $state({ w: 0, h: 0 });
  onMount(() => {
    player = new Player(video);
    const ro = new ResizeObserver(() => layout());
    ro.observe(host);
    layout();
    return () => {
      ro.disconnect();
      player?.clear();
    };
  });
  function layout() {
    if (!host) return;
    const W = host.clientWidth, H = host.clientHeight;
    const r = aspect[0] / aspect[1];
    let w = W, h = W / r;
    if (h > H) { h = H; w = H * r; }
    box = { w: Math.floor(w), h: Math.floor(h) };
  }
  $effect(() => { aspect; layout(); });
</script>

<div class="host" bind:this={host}>
  <div class="canvas" style="width:{box.w}px;height:{box.h}px" role="region" aria-label={label}>
    <!-- svelte-ignore a11y_media_has_caption -->
    <video bind:this={video} crossorigin="anonymous" playsinline preload="auto" style="object-fit:{fit === 'stretch' ? 'fill' : fit}"></video>
    {#if overlay}<div class="overlay">{overlay}</div>{/if}
  </div>
</div>

<style>
  .host { position: relative; flex: 1; min-height: 120px; display: grid; place-items: center; overflow: hidden; }
  .canvas { position: relative; background: #000; border-radius: 6px; overflow: hidden; }
  video { width: 100%; height: 100%; display: block; background: #000; }
  .overlay { position: absolute; inset: 0; display: grid; place-items: center; color: #fff; background: #0009; font-size: 13px; padding: 12px; text-align: center; }
</style>
