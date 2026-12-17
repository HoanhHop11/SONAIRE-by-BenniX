//! SONAIRE by BenniX v4.0.0 — Pure Ad-Free Cinema KTV Video Bridge.
//!
//! Transforms YouTube Studio Karaoke videos into a 100% clean, ad-free, chrome-free Full-Stage
//! KTV Cinema inside SONAIRE:
//! 1. `ADBLOCK_URL_FILTERS`: Native Chromium WebView2 network-level 204 ad/tracker blocking.
//! 2. `STAGE_CINEMA_JS`:
//!    - Strips YouTube `adPlacements`/`playerAds`/`adSlots` + cosmetic ad banners + auto-skip
//!    - Injects Full-Bleed Cinema CSS on `youtube.com/watch` (hides all YouTube header, sidebar,
//!      comments, overlays, and bottom bar -> 100% pure HD Karaoke video with crisp built-in sweep lyrics!)
//!    - Automatically disables Cinema CSS on login pages or when Login Modal is open (`__SONAIRE_SET_CINEMA__(false)`)
//!    - Live Cinema Control API: Play/Pause, Seek, Volume, Tempo (`0.85x–1.15x` pitch-preserved),
//!      and real-time stereo Hann granular Key Transpose (`-6..+6 semitones`, 0% extra CPU at 0 st!)
//!    - Emits `TEL:{...}` & `ENDED:{video_id}` IPC so SONAIRE auto-advances the KTV Queue seamlessly!

pub const ADBLOCK_URL_FILTERS: &[&str] = &[
    "*://*.doubleclick.net/*",
    "*://*.googlesyndication.com/*",
    "*://*.googleadservices.com/*",
    "*://adservice.google.*/*",
    "*://*.google-analytics.com/*",
    "*://*.googletagmanager.com/*",
    "*://*.youtube.com/pagead/*",
    "*://*.youtube.com/api/stats/ads*",
    "*://*.youtube.com/ptracking*",
    "*://*.youtube.com/get_midroll_info*",
    "*://*.youtube.com/youtubei/v1/log_event*",
    "*://*.googlevideo.com/ptracking*",
    "*://*.taboola.com/*",
    "*://*.outbrain.com/*",
];

pub const STAGE_CINEMA_JS: &str = r#"
(function() {
  if (window.__SONAIRE_CINEMA_BOOTED__) return;
  window.__SONAIRE_CINEMA_BOOTED__ = true;

  let adsBlocked = 0;
  let cinemaEnabled = true;
  let desiredVolume = 0.90;
  let desiredTempo = 1.00;
  let desiredKey = 0.0;
  let endedSentForVid = '';

  // Live Stereo Dual-Head Hann Granular Key Transpose (0% CPU when desiredKey === 0!)
  let audioCtx = null;
  let mediaSrc = null;
  let pitchNode = null;
  let attachedVideo = null;
  const sourceMap = new WeakMap();

  const host = (location.hostname || '').toLowerCase();
  const isYT = host.includes('youtube.com');
  const isGoogleAuth = host.includes('accounts.google.');

  function sendIpc(msg) {
    try {
      if (window.ipc && typeof window.ipc.postMessage === 'function') {
        window.ipc.postMessage(msg);
      }
    } catch (_) {}
  }

  function currentVideoId() {
    try {
      const u = new URL(location.href);
      return u.searchParams.get('v') || '';
    } catch (_) { return ''; }
  }

  function isWatchPage() {
    return isYT && (location.pathname === '/watch' || !!currentVideoId());
  }

  /* =========================================================================
     1. uBlock-Style YouTube JSON Ad Stripper & Request Blocker
     ========================================================================= */
  const AD_KEYS = [
    'adPlacements', 'playerAds', 'adSlots', 'adBreakHeartbeatParams',
    'adBreakParams', 'promotedSparklesWebRenderer', 'displayAdRenderer',
    'bannerPromoRenderer', 'inFeedAdLayoutRenderer', 'adSlotRenderer',
    'mealbarPromoRenderer', 'actionCompanionAdRenderer', 'promotedVideoRenderer'
  ];

  function stripAdsObj(obj) {
    if (!obj || typeof obj !== 'object') return false;
    let stripped = false;
    if (Array.isArray(obj)) {
      for (let i = obj.length - 1; i >= 0; i--) {
        const it = obj[i];
        if (it && typeof it === 'object') {
          if (it.adSlotRenderer || it.promotedSparklesWebRenderer || it.displayAdRenderer ||
              it.inFeedAdLayoutRenderer || it.promotedVideoRenderer || it.bannerPromoRenderer) {
            obj.splice(i, 1);
            adsBlocked++;
            stripped = true;
            continue;
          }
          if (stripAdsObj(it)) stripped = true;
        }
      }
      return stripped;
    }
    for (const k of AD_KEYS) {
      if (k in obj) {
        if (Array.isArray(obj[k]) && obj[k].length > 0) adsBlocked += obj[k].length;
        else if (obj[k]) adsBlocked++;
        delete obj[k];
        stripped = true;
      }
    }
    for (const k of ['contents', 'twoColumnWatchNextResults', 'results', 'primaryContents',
                     'sectionListRenderer', 'itemSectionRenderer', 'richGridRenderer',
                     'playerResponse', 'response', 'overlay']) {
      if (obj[k] && typeof obj[k] === 'object') {
        if (stripAdsObj(obj[k])) stripped = true;
      }
    }
    return stripped;
  }

  if (isYT) {
    let _ytInitResp = window.ytInitialPlayerResponse;
    if (_ytInitResp) stripAdsObj(_ytInitResp);
    try {
      Object.defineProperty(window, 'ytInitialPlayerResponse', {
        configurable: true,
        get() { return _ytInitResp; },
        set(v) {
          if (v && typeof v === 'object') stripAdsObj(v);
          _ytInitResp = v;
        }
      });
    } catch (_) {}

    const rawOrigFetch = typeof window.fetch === 'function' ? window.fetch.bind(window) : null;
    if (rawOrigFetch) {
      window.fetch = async function(input, init) {
        const url = typeof input === 'string' ? input : (input && input.url ? input.url : '');
        if (url.includes('/pagead/') || url.includes('/api/stats/ads') || url.includes('/ptracking')) {
          adsBlocked++;
          return new Response('', { status: 204 });
        }
        const resp = await rawOrigFetch.apply(this, arguments);
        if (url.includes('/youtubei/v1/player') || url.includes('/youtubei/v1/next') || url.includes('/youtubei/v1/browse')) {
          try {
            const clone = resp.clone();
            const txt = await clone.text();
            if (txt && (txt.includes('adPlacements') || txt.includes('playerAds') || txt.includes('adSlots') || txt.includes('adSlotRenderer'))) {
              const data = JSON.parse(txt);
              if (stripAdsObj(data)) {
                return new Response(JSON.stringify(data), {
                  status: resp.status,
                  statusText: resp.statusText,
                  headers: resp.headers
                });
              }
            }
          } catch (_) {}
        }
        return resp;
      };
    }

    const origOpen = XMLHttpRequest.prototype.open;
    const origSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function(method, url) {
      this.__snUrl = String(url || '');
      return origOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function() {
      if (this.__snUrl && (this.__snUrl.includes('/pagead/') || this.__snUrl.includes('/api/stats/ads'))) {
        adsBlocked++;
        return;
      }
      return origSend.apply(this, arguments);
    };
  }

  /* =========================================================================
     2. Cosmetic Ad Shield + Full-Bleed Cinema KTV CSS
     ========================================================================= */
  function syncStyles() {
    if (!document.head && !document.documentElement) return;
    if (!document.getElementById('__sonaire_adshield_css__')) {
      const adCss = document.createElement('style');
      adCss.id = '__sonaire_adshield_css__';
      adCss.textContent = `
        #masthead-ad, ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer,
        ytd-banner-promo-renderer, ytd-promoted-sparkles-web-renderer,
        ytd-promoted-video-renderer, ytd-display-ad-renderer, ytd-statement-banner-renderer,
        ytd-companion-slot-renderer, #player-ads, .ytp-ad-module, .ytp-ad-overlay-container,
        .ytp-ad-message-container, .ytd-merch-shelf-renderer,
        ytd-enforcement-message-view-model, tp-yt-paper-dialog:has(ytd-enforcement-message-view-model) {
          display: none !important;
          visibility: hidden !important;
          height: 0 !important;
          max-height: 0 !important;
          pointer-events: none !important;
        }
      `;
      (document.head || document.documentElement).appendChild(adCss);
    }

    const shouldCinema = cinemaEnabled && isWatchPage() && !isGoogleAuth;
    let cinCss = document.getElementById('__sonaire_cinema_css__');
    if (shouldCinema) {
      if (!cinCss) {
        cinCss = document.createElement('style');
        cinCss.id = '__sonaire_cinema_css__';
        cinCss.textContent = `
          html, body {
            overflow: hidden !important;
            background: #000000 !important;
            margin: 0 !important;
            padding: 0 !important;
            width: 100vw !important;
            height: 100vh !important;
          }
          #masthead-container, #secondary, #below, #chat, ytd-mini-guide-renderer,
          tp-yt-app-drawer, ytd-popup-container, .ytp-chrome-top, .ytp-chrome-bottom,
          .ytp-gradient-top, .ytp-gradient-bottom, .ytp-watermark, .ytp-ce-element,
          .ytp-cards-button, .ytp-pause-overlay, .ytp-suggested-action,
          .ytp-paid-content-overlay, .ytp-endscreen-content,
          .ytp-autonav-endscreen-countdown-overlay, .iv-branding {
            display: none !important;
            opacity: 0 !important;
            pointer-events: none !important;
          }
          #movie_player, .html5-video-player {
            position: fixed !important;
            inset: 0 !important;
            width: 100vw !important;
            height: 100vh !important;
            max-width: 100vw !important;
            max-height: 100vh !important;
            z-index: 999999 !important;
            background: #000000 !important;
            border-radius: 0 !important;
          }
          .html5-video-container {
            position: fixed !important;
            inset: 0 !important;
            width: 100vw !important;
            height: 100vh !important;
            display: flex !important;
            align-items: center !important;
            justify-content: center !important;
            background: #000000 !important;
          }
          video.html5-main-video {
            position: fixed !important;
            inset: 0 !important;
            width: 100vw !important;
            height: 100vh !important;
            left: 0 !important;
            top: 0 !important;
            object-fit: contain !important;
            background: #000000 !important;
          }
        `;
        (document.head || document.documentElement).appendChild(cinCss);
      }
    } else if (cinCss) {
      cinCss.remove();
    }
  }

  /* =========================================================================
     3. Real-Time Stereo Dual-Head Hann Granular Key Transpose (-6 .. +6 st)
     ========================================================================= */
  function createPitchProcessor(ctx) {
    const N = 8192;
    const MASK = N - 1;
    const W = 2048; // ~42.6 ms grain window -> silky smooth vocals & instruments!
    const bufL = new Float32Array(N);
    const bufR = new Float32Array(N);
    let wr = 0;
    let ph = 0.0;

    const node = ctx.createScriptProcessor(2048, 2, 2);
    node.onaudioprocess = function(ev) {
      const inL = ev.inputBuffer.getChannelData(0);
      const inR = ev.inputBuffer.numberOfChannels > 1 ? ev.inputBuffer.getChannelData(1) : inL;
      const outL = ev.outputBuffer.getChannelData(0);
      const outR = ev.outputBuffer.getChannelData(1);

      if (Math.abs(desiredKey) < 0.05) {
        outL.set(inL);
        outR.set(inR);
        return;
      }

      const ratio = Math.pow(2.0, desiredKey / 12.0);
      const step = (1.0 - ratio) / W;

      for (let i = 0; i < inL.length; i++) {
        bufL[wr] = inL[i];
        bufR[wr] = inR[i];

        const p1 = ph;
        let p2 = ph + 0.5;
        if (p2 >= 1.0) p2 -= 1.0;

        // Exact complementary Hann weights: w1 + w2 === 1.0000 always (zero tremolo!)
        const w1 = 0.5 * (1.0 - Math.cos(6.28318530718 * p1));
        const w2 = 1.0 - w1;

        const d1 = 64.0 + p1 * W;
        const d2 = 64.0 + p2 * W;

        const r1 = wr - d1;
        const i1a = Math.floor(r1);
        const f1 = r1 - i1a;
        const idx1a = i1a & MASK;
        const idx1b = (i1a + 1) & MASK;

        const r2 = wr - d2;
        const i2a = Math.floor(r2);
        const f2 = r2 - i2a;
        const idx2a = i2a & MASK;
        const idx2b = (i2a + 1) & MASK;

        const s1L = bufL[idx1a] + (bufL[idx1b] - bufL[idx1a]) * f1;
        const s2L = bufL[idx2a] + (bufL[idx2b] - bufL[idx2a]) * f2;
        const s1R = bufR[idx1a] + (bufR[idx1b] - bufR[idx1a]) * f1;
        const s2R = bufR[idx2a] + (bufR[idx2b] - bufR[idx2a]) * f2;

        outL[i] = s1L * w1 + s2L * w2;
        outR[i] = s1R * w1 + s2R * w2;

        wr = (wr + 1) & MASK;
        ph += step;
        if (ph >= 1.0) ph -= 1.0;
        else if (ph < 0.0) ph += 1.0;
      }
    };
    return node;
  }

  function syncAudioGraph(v) {
    if (!v || !isWatchPage()) return;
    // Apply volume & pitch-preserved tempo natively
    try {
      v.muted = desiredVolume <= 0.001;
      v.volume = Math.max(0, Math.min(1, desiredVolume));
      if (Math.abs(v.playbackRate - desiredTempo) > 0.005) {
        v.playbackRate = desiredTempo;
      }
      if ('preservesPitch' in v) v.preservesPitch = true;
      if ('webkitPreservesPitch' in v) v.webkitPreservesPitch = true;
    } catch (_) {}

    const needPitch = Math.abs(desiredKey) >= 0.05;
    if (!needPitch && !audioCtx) {
      // Pure native Chromium audio pipeline: 0% extra CPU & 0 ms extra delay!
      return;
    }

    try {
      if (!audioCtx) {
        const AC = window.AudioContext || window.webkitAudioContext;
        audioCtx = new AC({ sampleRate: 48000 });
      }
      if (audioCtx.state === 'suspended') {
        audioCtx.resume().catch(() => {});
      }
      let src = sourceMap.get(v);
      if (!src) {
        src = audioCtx.createMediaElementSource(v);
        sourceMap.set(v, src);
      }
      if (attachedVideo !== v) {
        if (mediaSrc) { try { mediaSrc.disconnect(); } catch (_) {} }
        mediaSrc = src;
        attachedVideo = v;
      }
      try { mediaSrc.disconnect(); } catch (_) {}
      if (pitchNode) { try { pitchNode.disconnect(); } catch (_) {} }

      if (needPitch) {
        if (!pitchNode) pitchNode = createPitchProcessor(audioCtx);
        mediaSrc.connect(pitchNode);
        pitchNode.connect(audioCtx.destination);
      } else {
        mediaSrc.connect(audioCtx.destination);
      }
    } catch (_) {}
  }

  /* =========================================================================
     4. Cinema Control API (Called by SONAIRE Bottom Cinema Control Dock)
     ========================================================================= */
  window.__SONAIRE_SET_CINEMA__ = function(enabled) {
    cinemaEnabled = !!enabled;
    syncStyles();
  };

  window.__SONAIRE_PLAY_PAUSE__ = function() {
    const v = document.querySelector('video');
    if (!v) return;
    if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
    if (v.paused) v.play().catch(() => {});
    else v.pause();
  };

  window.__SONAIRE_PLAY__ = function() {
    const v = document.querySelector('video');
    if (v) {
      if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
      v.play().catch(() => {});
    }
  };

  window.__SONAIRE_PAUSE__ = function() {
    const v = document.querySelector('video');
    if (v) v.pause();
  };

  window.__SONAIRE_SEEK__ = function(sec) {
    const v = document.querySelector('video');
    if (v && isFinite(sec)) {
      v.currentTime = Math.max(0, Math.min(isFinite(v.duration) ? v.duration : sec, sec));
      endedSentForVid = '';
    }
  };

  window.__SONAIRE_SET_VOLUME__ = function(vol) {
    desiredVolume = Math.max(0.0, Math.min(1.0, Number(vol) || 0.0));
    const v = document.querySelector('video');
    if (v) syncAudioGraph(v);
  };

  window.__SONAIRE_SET_TEMPO__ = function(rate) {
    desiredTempo = Math.max(0.75, Math.min(1.25, Number(rate) || 1.0));
    const v = document.querySelector('video');
    if (v) syncAudioGraph(v);
  };

  window.__SONAIRE_SET_KEY__ = function(semitones) {
    desiredKey = Math.max(-6.0, Math.min(6.0, Number(semitones) || 0.0));
    const v = document.querySelector('video');
    if (v) syncAudioGraph(v);
  };

  window.__SONAIRE_STOP__ = function() {
    const v = document.querySelector('video');
    if (v) {
      try { v.pause(); v.muted = true; } catch (_) {}
    }
  };

  /* =========================================================================
     5. Watchdog: Ad Skip + Cinema CSS + Auto-Next Prevention + Telemetry
     ========================================================================= */
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', syncStyles);
  } else {
    syncStyles();
  }

  document.addEventListener('click', () => {
    if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
  }, true);

  setInterval(() => {
    syncStyles();
    if (!isYT) return;

    const player = document.querySelector('.html5-video-player');
    const v = document.querySelector('video');
    const vid = currentVideoId();

    // Disable YouTube's built-in autoplay toggle so SONAIRE's own KTV Queue controls next song!
    const autoBtn = document.querySelector('.ytp-autonav-toggle-button[aria-checked="true"]');
    if (autoBtn) {
      try { autoBtn.click(); } catch (_) {}
    }

    const isAd = player && (player.classList.contains('ad-showing') || player.classList.contains('ad-interrupting'));
    if (isAd && v) {
      adsBlocked++;
      v.muted = true;
      if (isFinite(v.duration) && v.duration > 0) v.currentTime = v.duration;
      const skip = document.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern');
      if (skip) skip.click();
    } else if (v && isWatchPage()) {
      syncAudioGraph(v);
      // Detect end of karaoke song cleanly so SONAIRE advances the KTV Queue!
      const nearEnd = v.ended || (isFinite(v.duration) && v.duration > 20 && v.currentTime >= v.duration - 0.35);
      if (nearEnd && vid && endedSentForVid !== vid) {
        endedSentForVid = vid;
        try { v.pause(); } catch (_) {}
        sendIpc('ENDED:' + vid);
      } else if (!nearEnd && endedSentForVid === vid && v.currentTime < (v.duration || 999) - 2.0) {
        endedSentForVid = '';
      }
    }

    const ytLoggedIn = !!(
      document.querySelector('#avatar-btn, button#avatar-btn, img#img[alt*="Avatar"]') &&
      !document.querySelector('a.sign-in-link, ytd-button-renderer a[href*="ServiceLogin"]')
    );

    const h1 = document.querySelector('h1.ytd-watch-metadata yt-formatted-string, h1.title yt-formatted-string');
    const ch = document.querySelector('#owner #channel-name a, ytd-channel-name a');
    const title = h1 ? h1.textContent.trim() : (document.title || '').replace(/\s*-\s*YouTube$/i, '').trim();
    const artist = ch ? ch.textContent.trim() : '';

    sendIpc('TEL:' + JSON.stringify({
      platform: isWatchPage() ? 'youtube' : 'login',
      video_id: vid,
      title,
      artist,
      current_time: v && isFinite(v.currentTime) ? v.currentTime : 0,
      duration: v && isFinite(v.duration) ? v.duration : 0,
      paused: v ? v.paused : true,
      ended: !!(v && v.ended),
      key_semitones: desiredKey,
      tempo_rate: desiredTempo,
      volume: desiredVolume,
      logged_in: ytLoggedIn,
      ads_blocked_script: adsBlocked
    }));
  }, 150);
})();
"#;
