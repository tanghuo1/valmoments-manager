<script lang="ts">
  // 双端区间 + 播放头。拖动时只暂存预览，松手提交一次。
  let {
    duration = 0,
    inSec = 0,
    outSec = 0,
    time = 0,
    onseek,
    onrange,
  }: { duration: number; inSec: number; outSec: number; time: number; onseek?: (s: number) => void; onrange?: (a: number, b: number) => void } = $props();
  let bar: HTMLDivElement;
  let drag: 'in' | 'out' | 'head' | null = null;
  let tmpIn = $state<number | null>(null);
  let tmpOut = $state<number | null>(null);
  const a = $derived(tmpIn ?? inSec);
  const b = $derived(tmpOut ?? outSec);
  const pct = (s: number) => (duration > 0 ? Math.max(0, Math.min(100, (s / duration) * 100)) : 0);
  function at(e: PointerEvent) {
    const r = bar.getBoundingClientRect();
    return Math.max(0, Math.min(duration, ((e.clientX - r.left) / r.width) * duration));
  }
  function down(e: PointerEvent, k: 'in' | 'out' | 'head') {
    drag = k;
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
    move(e);
    e.stopPropagation();
  }
  function move(e: PointerEvent) {
    if (!drag) return;
    const s = at(e);
    if (drag === 'in') tmpIn = Math.min(s, b - 0.02);
    else if (drag === 'out') tmpOut = Math.max(s, a + 0.02);
    else onseek?.(s);
  }
  function up() {
    if (drag === 'in' || drag === 'out') onrange?.(a, b);
    drag = null;
    tmpIn = tmpOut = null;
  }
  function key(e: KeyboardEvent, k: 'in' | 'out') {
    const d = e.shiftKey ? 1 : 0.1;
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      e.stopPropagation();
      const sign = e.key === 'ArrowLeft' ? -1 : 1;
      if (k === 'in') onrange?.(Math.max(0, Math.min(b - 0.02, a + sign * d)), b);
      else onrange?.(a, Math.min(duration, Math.max(a + 0.02, b + sign * d)));
    }
  }
</script>

<div class="bar" bind:this={bar} role="presentation" onpointerdown={(e) => down(e, 'head')} onpointermove={move} onpointerup={up}>
  <div class="shade" style="left:0;width:{pct(a)}%"></div>
  <div class="shade" style="left:{pct(b)}%;right:0"></div>
  <div class="sel" style="left:{pct(a)}%;width:{pct(b) - pct(a)}%"></div>
  <div class="head" style="left:{pct(time)}%"></div>
  <button class="h in" style="left:{pct(a)}%" aria-label="入点" role="slider" aria-valuenow={a} aria-valuemin={0} aria-valuemax={duration}
    onpointerdown={(e) => down(e, 'in')} onkeydown={(e) => key(e, 'in')}></button>
  <button class="h out" style="left:{pct(b)}%" aria-label="出点" role="slider" aria-valuenow={b} aria-valuemin={0} aria-valuemax={duration}
    onpointerdown={(e) => down(e, 'out')} onkeydown={(e) => key(e, 'out')}></button>
</div>

<style>
  .bar { position: relative; height: 34px; background: var(--hover); border-radius: var(--radius); cursor: pointer; touch-action: none; }
  .shade { position: absolute; top: 0; bottom: 0; background: #0005; border-radius: var(--radius); pointer-events: none; }
  .sel { position: absolute; top: 0; bottom: 0; border: 2px solid var(--accent); border-radius: 6px; pointer-events: none; }
  .head { position: absolute; top: -3px; bottom: -3px; width: 2px; background: var(--text); pointer-events: none; transform: translateX(-1px); }
  .h { position: absolute; top: 0; bottom: 0; width: 12px; min-height: 0; padding: 0; transform: translateX(-6px); background: var(--accent); border: none; border-radius: 4px; cursor: ew-resize; }
</style>
