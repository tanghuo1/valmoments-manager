<script lang="ts">
  // 原声波形：后端按区间解码出峰值（可见时才请求），区间变化后重取。
  import { invoke } from '@tauri-apps/api/core';
  let { clipId, inPts, outPts }: { clipId: string; inPts: string; outPts: string } = $props();
  let cv = $state<HTMLCanvasElement>();
  let peaks = $state<number[] | null>(null);
  let none = $state(false);
  $effect(() => {
    const key = `${clipId}:${inPts}:${outPts}`;
    let alive = true;
    peaks = null;
    none = false;
    invoke<number[] | null>('waveform', { clipId, inPts, outPts, buckets: 160 })
      .then((p) => { if (alive && key === `${clipId}:${inPts}:${outPts}`) { if (p) peaks = p; else none = true; } })
      .catch(() => { if (alive) none = true; });
    return () => { alive = false; };
  });
  $effect(() => {
    if (!cv || !peaks) return;
    const ctx = cv.getContext('2d')!;
    const w = (cv.width = cv.clientWidth * devicePixelRatio), h = (cv.height = cv.clientHeight * devicePixelRatio);
    ctx.clearRect(0, 0, w, h);
    ctx.fillStyle = getComputedStyle(cv).color;
    const n = peaks.length;
    for (let i = 0; i < n; i++) {
      const v = Math.max(0.02, peaks[i]) * h * 0.9;
      ctx.fillRect((i / n) * w, (h - v) / 2, Math.max(1, w / n - 1), v);
    }
  });
</script>

<div class="wf">
  {#if none}<span class="dim">无音轨（导出时补静音）</span>{:else}<canvas bind:this={cv}></canvas>{/if}
</div>

<style>
  .wf { flex: 1; min-height: 0; color: var(--k3); font-size: 11px; display: flex; align-items: center; }
  canvas { width: 100%; height: 100%; }
</style>
