<script>
  // Slowly drifting stars behind the app (Preferences → Appearance). Still
  // when the system asks for reduced motion.
  import { onMount } from 'svelte';

  let canvas;

  onMount(() => {
    const context = canvas.getContext('2d');
    if (!context) return;
    const still = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    let stars = [];
    let frame = 0;
    const resize = () => {
      canvas.width = innerWidth;
      canvas.height = innerHeight;
      stars = Array.from({ length: Math.round((innerWidth * innerHeight) / 9000) }, () => ({
        x: Math.random() * innerWidth, y: Math.random() * innerHeight, r: Math.random() * 1.3 + 0.2, v: Math.random() * 0.15 + 0.03,
      }));
    };
    const draw = () => {
      context.clearRect(0, 0, canvas.width, canvas.height);
      context.fillStyle = getComputedStyle(document.documentElement).getPropertyValue('--muted') || '#a7a7b8';
      for (const star of stars) {
        if (!still) star.y = (star.y + star.v) % canvas.height;
        context.globalAlpha = 0.25 + star.r / 3;
        context.beginPath();
        context.arc(star.x, star.y, star.r, 0, Math.PI * 2);
        context.fill();
      }
      if (!still) frame = requestAnimationFrame(draw);
    };
    resize();
    draw();
    const onResize = () => { resize(); if (still) draw(); };
    addEventListener('resize', onResize);
    return () => { cancelAnimationFrame(frame); removeEventListener('resize', onResize); };
  });
</script>

<canvas bind:this={canvas} aria-hidden="true"></canvas>

<style>
  canvas { position: fixed; inset: 0; z-index: -1; pointer-events: none; }
</style>
