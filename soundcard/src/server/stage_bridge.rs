//! SONAIRE by BenniX — Hidden Background Media Engine, uBlock Ad-Shield & Authenticated Stream Bridge.
//!
//! Operates inside the hidden background WebView2 (which ONLY becomes visible when the user
//! explicitly opens the On-Demand YouTube / Spotify Login Sheet!):
//! 1. `ADBLOCK_URL_FILTERS`: Native Chromium WebView2 network-level 204 ad/tracker blocking.
//! 2. `STAGE_ADBLOCK_AND_CAPTURE_JS`:
//!    - Strips YouTube `adPlacements`/`playerAds`/`adSlots` & hides all cosmetic ads
//!    - Intercepts authenticated `googlevideo.com/videoplayback` `audio/mp4` URLs from YouTube's
//!      own player and emits `AURL:{...}` to Rust for fast direct M4A download + Studio MDX-Net
//!      progressive separation (0% Chromium CPU while singing!)
//!    - Fallback: captures 48 kHz stereo PCM in clean `4096`-sample blocks (`muteGain = 0.0`)
//!      for Live Buffered Studio MDX-Net separation
//!    - Reports account login state (`logged_in: bool`) and Spotify/YouTube now-playing metadata!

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
    "*://spclient.wg.spotify.com/ads/*",
    "*://spclient.wg.spotify.com/ad-logic/*",
    "*://spclient.wg.spotify.com/gabo-receiver-service/*",
    "*://adeventtracker.spotify.com/*",
    "*://audio-ak-spotify-com.akamaized.net/*ad*",
    "*://*.taboola.com/*",
    "*://*.outbrain.com/*",
];

pub const STAGE_ADBLOCK_AND_CAPTURE_JS: &str = r#"
(function() {
  if (window.__SONAIRE_STAGE_BOOTED__) return;
  window.__SONAIRE_STAGE_BOOTED__ = true;

  let adsBlocked = 0;
  let captureWanted = true;
  let audioCtx = null;
  let activeVideo = null;
  let activeSource = null;
  let scriptNode = null;
  let muteGain = null;
  const sourceMap = new WeakMap();
  let lastSavedVol = 1.0;
  let spotifyAdMuted = false;
  const sentAudioIds = new Set();

  const host = (location.hostname || '').toLowerCase();
  const isYT = host.includes('youtube.com');
  const isYTM = host.includes('music.youtube.com');
  const isSpotify = host.includes('spotify.com');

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

  function reportAudioStreamUrl(url) {
    if (!isYT || !url || typeof url !== 'string') return;
    if (!url.includes('googlevideo.com/videoplayback')) return;
    const isMp4Audio = url.includes('mime=audio%2Fmp4') || url.includes('mime=audio/mp4') || url.includes('itag=140');
    if (!isMp4Audio) return;
    const vid = currentVideoId();
    if (!vid || sentAudioIds.has(vid)) return;
    sentAudioIds.add(vid);
    sendIpc('AURL:' + JSON.stringify({
      video_id: vid,
      url: url,
      ua: navigator.userAgent || ''
    }));
  }

  /* =========================================================================
     1. uBlock-Style YouTube Ad Stripper + Authenticated Audio URL Interceptor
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

    const origFetch = window.fetch;
    if (typeof origFetch === 'function') {
      window.fetch = async function(input, init) {
        const url = typeof input === 'string' ? input : (input && input.url ? input.url : '');
        if (url.includes('/pagead/') || url.includes('/api/stats/ads') || url.includes('/ptracking')) {
          adsBlocked++;
          return new Response('', { status: 204 });
        }
        reportAudioStreamUrl(url);
        const resp = await origFetch.apply(this, arguments);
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
      reportAudioStreamUrl(this.__snUrl);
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
     2. Cosmetic Ad Shield
     ========================================================================= */
  function injectCosmeticCss() {
    if (document.getElementById('__sonaire_adshield_css__')) return;
    const style = document.createElement('style');
    style.id = '__sonaire_adshield_css__';
    style.textContent = `
      #masthead-ad, ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer,
      ytd-banner-promo-renderer, ytd-promoted-sparkles-web-renderer,
      ytd-promoted-video-renderer, ytd-display-ad-renderer, ytd-statement-banner-renderer,
      ytd-companion-slot-renderer, #player-ads, .ytp-ad-module, .ytp-ad-overlay-container,
      .ytp-ad-message-container, .ytd-merch-shelf-renderer,
      ytmusic-mealbar-promo-renderer, tp-yt-paper-dialog:has(ytmusic-mealbar-promo-renderer),
      [data-testid="ad-slot"], [data-testid="upgrade-button"],
      div[class*="AdBanner"], div[aria-label="Advertisement"] {
        display: none !important;
        visibility: hidden !important;
        height: 0 !important;
        max-height: 0 !important;
        pointer-events: none !important;
      }
    `;
    (document.head || document.documentElement).appendChild(style);
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', injectCosmeticCss);
  } else {
    injectCosmeticCss();
  }

  /* =========================================================================
     3. Clean 4096-Frame Fallback Stereo PCM Capture (Zero Raw Speaker Bleed)
     ========================================================================= */
  function int16ToBase64(int16Arr) {
    const bytes = new Uint8Array(int16Arr.buffer, int16Arr.byteOffset, int16Arr.byteLength);
    let bin = '';
    const chunk = 0x4000;
    for (let i = 0; i < bytes.length; i += chunk) {
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }
    return btoa(bin);
  }

  function applyAudioRouting() {
    if (!isYT) return;
    const v = document.querySelector('video');
    if (!v) return;

    if (captureWanted) {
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
        if (activeVideo !== v || !scriptNode) {
          if (activeSource) {
            try { activeSource.disconnect(); } catch (_) {}
          }
          if (!scriptNode) {
            scriptNode = audioCtx.createScriptProcessor(4096, 2, 2);
            muteGain = audioCtx.createGain();
            muteGain.gain.value = 0.0;
            const i16 = new Int16Array(4096 * 2);
            scriptNode.onaudioprocess = function(ev) {
              if (!captureWanted || !activeVideo || activeVideo.paused) return;
              const chL = ev.inputBuffer.getChannelData(0);
              const chR = ev.inputBuffer.numberOfChannels > 1 ? ev.inputBuffer.getChannelData(1) : chL;
              for (let i = 0; i < chL.length; i++) {
                const l = Math.max(-1, Math.min(1, chL[i]));
                const r = Math.max(-1, Math.min(1, chR[i]));
                i16[i * 2] = (l * 32767) | 0;
                i16[i * 2 + 1] = (r * 32767) | 0;
              }
              sendIpc('PCM:' + int16ToBase64(i16));
            };
            scriptNode.connect(muteGain);
            muteGain.connect(audioCtx.destination);
          }
          activeVideo = v;
          activeSource = src;
        }
        try { activeSource.disconnect(); } catch (_) {}
        activeSource.connect(scriptNode);
      } catch (_) {}
    } else if (activeSource && audioCtx) {
      try { activeSource.disconnect(); } catch (_) {}
      try { activeSource.connect(audioCtx.destination); } catch (_) {}
    }
  }

  window.__SONAIRE_SET_CAPTURE__ = function(enabled) {
    captureWanted = !!enabled;
    applyAudioRouting();
  };

  window.__SONAIRE_STOP_HIDDEN__ = function() {
    captureWanted = false;
    const v = document.querySelector('video');
    if (v) {
      try { v.pause(); v.muted = true; } catch (_) {}
    }
  };

  window.__SONAIRE_PLAY_PAUSE__ = function() {
    if (isSpotify) {
      const btn = document.querySelector('[data-testid="control-button-playpause"]');
      if (btn) btn.click();
      return;
    }
    const v = document.querySelector('video');
    if (v) {
      if (v.paused) v.play().catch(() => {});
      else v.pause();
    }
  };

  window.__SONAIRE_SEEK__ = function(sec) {
    const v = document.querySelector('video');
    if (v && isFinite(sec)) v.currentTime = Math.max(0, sec);
  };

  document.addEventListener('click', () => {
    if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
    if (captureWanted) applyAudioRouting();
  }, true);

  /* =========================================================================
     4. Watchdog: Ad Skip + Performance Resource Sniff + Login & Track Telemetry
     ========================================================================= */
  function parseClock(txt) {
    if (!txt) return 0;
    const parts = txt.trim().split(':').map(Number);
    if (parts.some(isNaN)) return 0;
    if (parts.length === 2) return parts[0] * 60 + parts[1];
    if (parts.length === 3) return parts[0] * 3600 + parts[1] * 60 + parts[2];
    return 0;
  }

  setInterval(() => {
    injectCosmeticCss();

    if (isYT) {
      // Also scan PerformanceResourceTiming in case audio fetch happened before our fetch hook!
      try {
        const entries = performance.getEntriesByType('resource');
        for (let i = entries.length - 1; i >= Math.max(0, entries.length - 40); i--) {
          if (entries[i] && entries[i].name && entries[i].name.includes('googlevideo.com/videoplayback')) {
            reportAudioStreamUrl(entries[i].name);
          }
        }
      } catch (_) {}

      const player = document.querySelector('.html5-video-player');
      const v = document.querySelector('video');
      const isAd = player && (player.classList.contains('ad-showing') || player.classList.contains('ad-interrupting'));
      if (isAd && v) {
        adsBlocked++;
        v.muted = true;
        if (isFinite(v.duration) && v.duration > 0) v.currentTime = v.duration;
        const skip = document.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern');
        if (skip) skip.click();
      } else if (v && captureWanted) {
        applyAudioRouting();
        if (v.paused && currentVideoId()) {
          v.play().catch(() => {});
        }
      }

      const ytLoggedIn = !!(
        document.querySelector('#avatar-btn, ytmusic-settings-button img.yt-img-shadow, button#avatar-btn') &&
        !document.querySelector('a.sign-in-link, ytd-button-renderer a[href*="ServiceLogin"]')
      );

      let title = '';
      let artist = '';
      if (isYTM) {
        const tEl = document.querySelector('ytmusic-player-bar .title');
        const aEl = document.querySelector('ytmusic-player-bar .byline');
        title = tEl ? tEl.textContent.trim() : '';
        artist = aEl ? (aEl.textContent.split('•')[0] || '').trim() : '';
      } else {
        const h1 = document.querySelector('h1.ytd-watch-metadata yt-formatted-string, h1.title yt-formatted-string');
        const ch = document.querySelector('#owner #channel-name a, ytd-channel-name a');
        title = h1 ? h1.textContent.trim() : (document.title || '').replace(/\s*-\s*YouTube$/i, '').trim();
        artist = ch ? ch.textContent.trim() : '';
      }

      sendIpc('TEL:' + JSON.stringify({
        platform: isYTM ? 'ytmusic' : 'youtube',
        title,
        artist,
        current_time: v && isFinite(v.currentTime) ? v.currentTime : 0,
        duration: v && isFinite(v.duration) ? v.duration : 0,
        paused: v ? v.paused : true,
        capture_active: !!(captureWanted && activeSource && v && !v.paused),
        drm_protected: false,
        logged_in: ytLoggedIn,
        ads_blocked_script: adsBlocked
      }));
      return;
    }

    if (isSpotify) {
      const titleEl = document.querySelector('[data-testid="context-item-info-title"] a, [data-testid="context-item-info-title"]');
      const artistEl = document.querySelector('[data-testid="context-item-info-subtitles"]');
      const posEl = document.querySelector('[data-testid="playback-position"]');
      const durEl = document.querySelector('[data-testid="playback-duration"]');
      const playBtn = document.querySelector('[data-testid="control-button-playpause"]');
      const spLoggedIn = !!document.querySelector('[data-testid="user-widget-link"], button[data-testid="user-widget-link"]');
      const isAd = !!document.querySelector('[data-testid="context-item-info-ad-title"]') ||
                   /^Advertisement\b/i.test(document.title || '');

      const medias = document.querySelectorAll('audio, video');
      if (isAd) {
        if (!spotifyAdMuted) { adsBlocked++; spotifyAdMuted = true; }
        medias.forEach(m => { if (!m.muted) { lastSavedVol = m.volume; m.muted = true; } });
      } else if (spotifyAdMuted) {
        spotifyAdMuted = false;
        medias.forEach(m => { m.muted = false; m.volume = lastSavedVol; });
      }

      const aria = (playBtn && playBtn.getAttribute('aria-label') || '').toLowerCase();
      const paused = aria.includes('play') || aria.includes('phát');

      sendIpc('TEL:' + JSON.stringify({
        platform: 'spotify',
        title: titleEl ? titleEl.textContent.trim() : '',
        artist: artistEl ? artistEl.textContent.trim() : '',
        current_time: parseClock(posEl ? posEl.textContent : ''),
        duration: parseClock(durEl ? durEl.textContent : ''),
        paused,
        capture_active: false,
        drm_protected: true,
        logged_in: spLoggedIn,
        ads_blocked_script: adsBlocked
      }));
    }
  }, 250);
})();
"#;
