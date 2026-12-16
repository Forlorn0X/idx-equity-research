// Interactive full-screen halftone glowing-dots wave canvas.
//
// Performance model: the canvas only paints when it needs to. While the
// pointer is moving or a click ripple is alive it runs at display refresh
// rate; once the pointer settles it drops to a slow ambient tick and stops
// entirely when the tab is hidden or the user prefers reduced motion.
// Gradients are pre-rendered into sprites, dots are drawn in alpha buckets so
// the canvas state changes a handful of times per frame instead of per dot,
// and the grid is sized for a smooth 60fps WebView2 on integrated GPUs.
(function () {
  'use strict';

  var canvas = document.getElementById('halftoneBg');
  if (!canvas || !canvas.getContext) return;
  var ctx = canvas.getContext('2d', { alpha: false });
  if (!ctx) return;

  var root = document.documentElement;
  var fxBtn = document.getElementById('fxBtn');
  var fxOn = localStorage.getItem('idx-fx') !== 'off';
  root.dataset.fx = fxOn ? 'on' : 'off';
  if (fxBtn) fxBtn.classList.toggle('is-active', fxOn);

  var reduced = !!(window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches);

  var W = 0, H = 0, DPR = 1, COLS = 96, ROWS = 64, N = 0;
  var twFreq, twPhase, twAmp;
  var projX, projY, projR, projB, projG;
  var ptr = { x: -9999, y: -9999, tx: -9999, ty: -9999, active: false, speed: 0 };
  var ripples = [];
  var rafId = 0, idleTimer = 0, resizeTimer = 0;
  var t = 0;
  var lastPointerMove = 0;

  var BUCKETS = 8;      // dot alpha buckets
  var GLOW_BUCKETS = 4; // halo alpha buckets
  var GLOW_MAX = 0.65;
  var IDLE_FPS = 12;    // slow ambient wave when nobody is interacting
  var INTERACT_HOLD_MS = 500;

  // Pre-rendered crisp circular halftone dot + soft radial glow sprites.
  function makeSprite(size, rgb, soft) {
    var c = document.createElement('canvas');
    c.width = size;
    c.height = size;
    var g = c.getContext('2d');
    var half = size * 0.5;
    var gr = g.createRadialGradient(half, half, 0, half, half, half);
    if (soft) {
      gr.addColorStop(0, 'rgba(' + rgb + ',0.62)');
      gr.addColorStop(0.35, 'rgba(' + rgb + ',0.24)');
      gr.addColorStop(1, 'rgba(' + rgb + ',0)');
    } else {
      gr.addColorStop(0, 'rgba(' + rgb + ',1)');
      gr.addColorStop(0.72, 'rgba(' + rgb + ',0.96)');
      gr.addColorStop(1, 'rgba(' + rgb + ',0)');
    }
    g.fillStyle = gr;
    g.fillRect(0, 0, size, size);
    return c;
  }
  var dotDark = makeSprite(24, '255,255,255', false);
  var glowDark = makeSprite(48, '255,255,255', true);
  var dotLight = makeSprite(24, '20,23,28', false);
  var glowLight = makeSprite(48, '20,23,28', true);

  // Cached ambient cursor illumination (replaces a per-frame radial gradient).
  function makeAmbient(rgb, a0, aMid) {
    var c = document.createElement('canvas');
    c.width = 256;
    c.height = 256;
    var g = c.getContext('2d');
    var gr = g.createRadialGradient(128, 128, 0, 128, 128, 128);
    gr.addColorStop(0, 'rgba(' + rgb + ',' + a0 + ')');
    gr.addColorStop(0.5, 'rgba(' + rgb + ',' + aMid + ')');
    gr.addColorStop(1, 'rgba(' + rgb + ',0)');
    g.fillStyle = gr;
    g.fillRect(0, 0, 256, 256);
    return c;
  }
  var ambientDark = makeAmbient('255,255,255', 0.095, 0.03);
  var ambientLight = makeAmbient('18,22,28', 0.085, 0.03);

  function rebuildGrid() {
    // Cap DPR below 2: the dots are soft sprites, so 1.5x looks the same and
    // cuts the pixel fill cost by ~44% on high-DPI screens.
    DPR = Math.min(window.devicePixelRatio || 1, 1.5);
    W = window.innerWidth;
    H = window.innerHeight;
    canvas.width = Math.max(1, Math.floor(W * DPR));
    canvas.height = Math.max(1, Math.floor(H * DPR));
    ctx.setTransform(DPR, 0, 0, DPR, 0, 0);

    if (W < 720) {
      COLS = 56;
      ROWS = 40;
    } else {
      COLS = Math.min(104, Math.max(84, Math.round(W / 16)));
      ROWS = Math.min(72, Math.max(54, Math.round(H / 14.6)));
    }
    N = COLS * ROWS;
    twFreq = new Float32Array(N);
    twPhase = new Float32Array(N);
    twAmp = new Float32Array(N);
    projX = new Float32Array(N);
    projY = new Float32Array(N);
    projR = new Float32Array(N);
    projB = new Uint8Array(N);
    projG = new Uint8Array(N);
    for (var i = 0; i < N; i++) {
      var h1 = Math.sin(i * 12.9898 + 78.233) * 43758.5453;
      var r1 = h1 - Math.floor(h1);
      var h2 = Math.sin(i * 39.3468 + 11.135) * 24634.6345;
      var r2 = h2 - Math.floor(h2);
      var h3 = Math.sin(i * 91.113 + 27.719) * 15731.743;
      var r3 = h3 - Math.floor(h3);
      twFreq[i] = 0.75 + r1 * 2.6;
      twPhase[i] = r2 * 6.28318;
      twAmp[i] = r3 > 0.82 ? 1.0 : (r3 > 0.58 ? 0.48 : 0.12);
      projB[i] = 255;
    }
  }

  function clearTimers() {
    if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = 0;
    }
    if (idleTimer) {
      clearTimeout(idleTimer);
      idleTimer = 0;
    }
  }

  // Ask for a frame as soon as possible (used by pointer events, ripples,
  // resize, theme changes and the fx toggle).
  function requestDraw() {
    if (!fxOn || document.hidden) return;
    if (idleTimer) {
      clearTimeout(idleTimer);
      idleTimer = 0;
    }
    if (!rafId) rafId = requestAnimationFrame(renderFrame);
  }

  function renderFrame(ts) {
    rafId = 0;
    if (!fxOn || document.hidden) return;
    if (!reduced) t = ts * 0.00058;
    drawScene();

    if (reduced) return;

    var interacting = ripples.length > 0 ||
      (ptr.active && (ts - lastPointerMove < INTERACT_HOLD_MS || ptr.speed > 0.6));
    if (interacting) {
      rafId = requestAnimationFrame(renderFrame);
    } else {
      idleTimer = setTimeout(function () {
        idleTimer = 0;
        if (fxOn && !document.hidden) rafId = requestAnimationFrame(renderFrame);
      }, 1000 / IDLE_FPS);
    }
  }

  function drawScene() {
    var isLight = root.dataset.theme === 'light';
    var rgb = isLight ? '20,23,28' : '255,255,255';
    var dotImg = isLight ? dotLight : dotDark;
    var glowImg = isLight ? glowLight : glowDark;
    var ambientImg = isLight ? ambientLight : ambientDark;

    ctx.globalAlpha = 1;
    ctx.fillStyle = isLight ? '#e9ecef' : '#030405';
    ctx.fillRect(0, 0, W, H);

    if (ptr.active) {
      ptr.x += (ptr.tx - ptr.x) * 0.17;
      ptr.y += (ptr.ty - ptr.y) * 0.17;
      ptr.speed *= 0.90;
    } else {
      ptr.speed *= 0.85;
    }
    for (var ri = ripples.length - 1; ri >= 0; ri--) {
      var rp = ripples[ri];
      rp.r += 7.0;
      rp.life = 1.0 - rp.r / rp.maxR;
      if (rp.life <= 0) ripples.splice(ri, 1);
    }

    var nearNodes = [];
    var interactR = Math.min(245, Math.max(165, W * 0.165)) + ptr.speed * 1.7;
    var interactR2 = interactR * interactR;

    // Subtle ambient cursor illumination across the halftone field.
    if (ptr.active) {
      var ar = interactR * 1.18;
      ctx.drawImage(ambientImg, ptr.x - ar, ptr.y - ar, ar * 2, ar * 2);
    }

    // Full-bleed undulating 3D perspective halftone dot sheet.
    var padX = W * 0.14;
    var padY = H * 0.16;
    var spanX = W + padX * 2;
    var spanY = H + padY * 2;
    var idx = 0;

    for (var r = 0; r < ROWS; r++) {
      var vn = r / (ROWS - 1);
      var persp = 0.72 + vn * 0.56;
      var baseY = -padY + vn * spanY;
      for (var c = 0; c < COLS; c++, idx++) {
        projB[idx] = 255;
        projG[idx] = 0;

        var un = c / (COLS - 1);
        var uCentered = (un - 0.5) * 2.0;

        // Multi-octave organic data-terrain waves sweeping across the viewport.
        var w1 = Math.sin(un * 7.2 + vn * 4.2 + t * 1.15) * 0.42;
        var w2 = Math.cos(un * 11.4 - vn * 6.8 - t * 0.82) * 0.26;
        var w3 = Math.sin((un * 5.4 - vn * 7.6) + t * 0.62) * 0.22;
        var w4 = Math.cos((un * 3.1 + vn * 5.2) * 1.7 - t * 0.48) * 0.18;
        var elev = w1 + w2 + w3 + w4;

        var sx = W * 0.5 + uCentered * (spanX * 0.5) * persp + w2 * 18.0 * persp;
        var sy = baseY - elev * (H * 0.072) * persp;
        if (sx < -20 || sx > W + 20 || sy < -20 || sy > H + 20) continue;

        var crest = Math.max(0, Math.min(1, 0.42 + elev * 0.46));
        var crestCurve = crest * crest;

        // Randomly glowing data dots pulsing across the screen.
        var tw = Math.sin(t * twFreq[idx] * 2.7 + twPhase[idx]);
        var spark = (tw > 0.76) ? Math.pow((tw - 0.76) / 0.24, 2) * twAmp[idx] : 0;

        // Real-time cursor interaction: magnetic displacement + crest lift.
        var curBoost = 0;
        if (ptr.active) {
          var dx = sx - ptr.x;
          var dy = sy - ptr.y;
          var d2 = dx * dx + dy * dy;
          if (d2 < interactR2) {
            var d = Math.sqrt(d2) + 0.001;
            var q = 1.0 - d / interactR;
            var q2 = q * q;
            var push = (22 + ptr.speed * 0.95) * q2;
            var lift = Math.sin(q * 3.14159) * 16 * q;
            sx += (dx / d) * push;
            sy += (dy / d) * push - lift;
            curBoost = q2;
          }
        }

        // Click shockwave ripples.
        var ripBoost = 0;
        for (var k = 0; k < ripples.length; k++) {
          var rp2 = ripples[k];
          var rdx = sx - rp2.x, rdy = sy - rp2.y;
          var rd = Math.sqrt(rdx * rdx + rdy * rdy) + 0.001;
          var band = Math.abs(rd - rp2.r);
          if (band < 50) {
            var rb = (1.0 - band / 50) * rp2.life;
            sy -= rb * 18;
            sx += (rdx / rd) * rb * 10;
            if (rb > ripBoost) ripBoost = rb;
          }
        }

        var depthAlpha = 0.58 + vn * 0.42;
        var alpha = (0.10 + crestCurve * 0.66) * depthAlpha + spark * 0.78 + curBoost * 0.86 + ripBoost * 0.68;
        if (alpha < 0.05) continue;
        if (alpha > 1.0) alpha = 1.0;

        var rad = (0.70 + vn * 0.58 + crestCurve * 0.88) + spark * 1.20 + curBoost * 1.85 + ripBoost * 1.25;
        projX[idx] = sx;
        projY[idx] = sy;
        projR[idx] = rad;
        projB[idx] = Math.min(BUCKETS - 1, (alpha * BUCKETS) | 0);

        // Soft halo for sparkling and cursor-activated dots.
        var glow = spark + curBoost * 0.95 + ripBoost * 0.85;
        if (glow > 0.30) {
          var ga = Math.min(GLOW_MAX, glow * 0.58);
          projG[idx] = Math.min(GLOW_BUCKETS, Math.max(1, Math.ceil((ga / GLOW_MAX) * GLOW_BUCKETS)));
        }
        if (curBoost > 0.34 && nearNodes.length < 24) nearNodes.push(idx);
      }
    }

    // Halos first, batched by alpha bucket so globalAlpha changes 4 times.
    for (var gb = GLOW_BUCKETS; gb >= 1; gb--) {
      ctx.globalAlpha = (gb * GLOW_MAX) / GLOW_BUCKETS;
      for (var gi = 0; gi < N; gi++) {
        if (projG[gi] !== gb) continue;
        var gr = projR[gi] * 3.4;
        ctx.drawImage(glowImg, projX[gi] - gr, projY[gi] - gr, gr * 2, gr * 2);
      }
    }

    // Dots batched by alpha bucket: 8 state changes instead of one per dot.
    for (var b = 0; b < BUCKETS; b++) {
      ctx.globalAlpha = (b + 0.5) / BUCKETS;
      for (var di = 0; di < N; di++) {
        if (projB[di] !== b) continue;
        var dr = projR[di];
        ctx.drawImage(dotImg, projX[di] - dr, projY[di] - dr, dr * 2, dr * 2);
      }
    }

    // Fine telemetry filaments linking cursor-excited nodes.
    if (nearNodes.length > 2) {
      ctx.globalAlpha = 1;
      ctx.lineWidth = 0.7;
      for (var a = 0; a < nearNodes.length; a++) {
        var ia = nearNodes[a], ax = projX[ia], ay = projY[ia];
        for (var bb = a + 1; bb < nearNodes.length; bb++) {
          var ib = nearNodes[bb], bx = projX[ib], by = projY[ib];
          var ld = Math.hypot(ax - bx, ay - by);
          if (ld > 10 && ld < 78) {
            var la = (1.0 - ld / 78) * 0.26;
            ctx.strokeStyle = 'rgba(' + rgb + ',' + la.toFixed(3) + ')';
            ctx.beginPath();
            ctx.moveTo(ax, ay);
            ctx.lineTo(bx, by);
            ctx.stroke();
          }
        }
      }
    }
    ctx.globalAlpha = 1;
  }

  // Pointer listeners are skipped entirely for reduced-motion users.
  if (!reduced) {
    window.addEventListener('pointermove', function (e) {
      lastPointerMove = performance.now();
      var dx = ptr.active ? (e.clientX - ptr.tx) : 0;
      var dy = ptr.active ? (e.clientY - ptr.ty) : 0;
      ptr.speed = Math.min(54, ptr.speed * 0.65 + Math.hypot(dx, dy) * 0.55);
      ptr.tx = e.clientX;
      ptr.ty = e.clientY;
      if (!ptr.active) {
        ptr.x = e.clientX;
        ptr.y = e.clientY;
        ptr.active = true;
      }
      requestDraw();
    }, { passive: true });
    window.addEventListener('pointerdown', function (e) {
      if (!fxOn) return;
      ripples.push({ x: e.clientX, y: e.clientY, r: 14, maxR: Math.max(W, H) * 0.40, life: 1.0 });
      if (ripples.length > 4) ripples.shift();
      requestDraw();
    }, { passive: true });
    window.addEventListener('pointerleave', function () {
      ptr.active = false;
      requestDraw();
    }, { passive: true });
  }

  window.addEventListener('resize', function () {
    if (resizeTimer) clearTimeout(resizeTimer);
    resizeTimer = setTimeout(function () {
      resizeTimer = 0;
      rebuildGrid();
      requestDraw();
    }, 80);
  }, { passive: true });

  document.addEventListener('visibilitychange', function () {
    if (document.hidden) {
      clearTimers();
    } else if (fxOn) {
      requestDraw();
    }
  });

  if (fxBtn) {
    fxBtn.addEventListener('click', function () {
      fxOn = !fxOn;
      localStorage.setItem('idx-fx', fxOn ? 'on' : 'off');
      root.dataset.fx = fxOn ? 'on' : 'off';
      fxBtn.classList.toggle('is-active', fxOn);
      if (fxOn) {
        rebuildGrid();
        requestDraw();
      } else {
        clearTimers();
      }
    });
  }

  // Redraw once when the theme flips (no continuous loop needed).
  if (window.MutationObserver) {
    new MutationObserver(function () {
      requestDraw();
    }).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
  }

  rebuildGrid();
  if (fxOn) requestDraw();
})();
