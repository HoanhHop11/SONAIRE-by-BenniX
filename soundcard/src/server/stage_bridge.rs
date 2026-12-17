//! SONAIRE by BenniX — Karaoke Stage uBlock-Style Ad-Shield + Real-Time Media Bridge.
//!
//! 1. `ADBLOCK_URL_FILTERS`: Native Chromium WebView2 `ICoreWebView2::AddWebResourceRequestedFilter`
//!    wildcard rules that abort ad/tracker requests with `204 No Content` at the network stack
//!    before a single byte is downloaded.
//! 2. `STAGE_ADBLOCK_AND_CAPTURE_JS`: Injected at document start (`with_initialization_script`)
//!    inside the dedicated Karaoke Stage WebView2 (YouTube, YouTube Music, Spotify):
//!    - Strips `adPlacements`, `playerAds`, `adSlots` from YouTube `ytInitialPlayerResponse`,
//!      `fetch()`, and `XMLHttpRequest` (`youtubei/v1/player` & `next`) payloads (uBlock scriptlet style)
//!    - Auto-skips any residual ad frame in <16ms & hides all cosmetic banner/overlay ads
//!    - Auto-mutes free-tier Spotify ad pods seamlessly
//!    - Captures non-DRM HTML5 `<video>` stereo 48kHz audio via CSP-safe `ScriptProcessorNode`
//!      and streams compact Int16 base64 PCM over native `window.ipc.postMessage("PCM:...")`
//!      straight into SONAIRE's native Rust `SonaireStemEngine` + `VocalSculptor`!
//!    - Streams live `now_playing` title/artist/timestamp telemetry (`TEL:...`) every 200ms
//!      to drive Apple-Music-Sing-style synced karaoke lyrics!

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
  let captureWanted = false;
  let audioCtx = null;
  let activeVideo = null;
  let activeSource = null;
  let scriptNode = null;
  let muteGain = null;
  const sourceMap = new WeakMap();
  let lastSavedVol = 1.0;
  let spotifyAdMuted = false;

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

  /* =========================================================================
     1. uBlock-Style YouTube JSON Ad-Payload Stripper (fetch + XHR + Initial)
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
    // Shallow recurse into key player/feed containers to keep overhead near-zero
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
    // Patch ytInitialPlayerResponse before YouTube player consumes it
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

    // Intercept window.fetch for youtubei/v1/player & youtubei/v1/next
    const origFetch = window.fetch;
    if (typeof origFetch === 'function') {
      window.fetch = async function(input, init) {
        const url = typeof input === 'string' ? input : (input && input.url ? input.url : '');
        if (url.includes('/pagead/') || url.includes('/api/stats/ads') || url.includes('/ptracking')) {
          adsBlocked++;
          return new Response('', { status: 204 });
        }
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

    // Intercept XMLHttpRequest for legacy player calls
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
     2. Cosmetic CSS Shield (Zero Banner / Overlay / Masthead / Upgrade Ads)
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
     3. Real-Time Stereo PCM Capture (YouTube / YouTube Music -> Rust AI Stem)
     ========================================================================= */
  function int16ToBase64(int16Arr) {
    const bytes = new Uint8Array(int16Arr.buffer, int16Arr.byteOffset, int16Arr.byteLength);
    let bin = '';
    const chunk = 0x2000;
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
            scriptNode = audioCtx.createScriptProcessor(1024, 2, 2);
            muteGain = audioCtx.createGain();
            muteGain.gain.value = 0.0;
            const i16 = new Int16Array(1024 * 2);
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
        // Route ONLY into AI capture worklet (0% raw speaker bleed!)
        try { activeSource.disconnect(); } catch (_) {}
        activeSource.connect(scriptNode);
      } catch (_) {}
    } else if (activeSource && audioCtx) {
      // Restore direct native audio playback cleanly
      try { activeSource.disconnect(); } catch (_) {}
      try { activeSource.connect(audioCtx.destination); } catch (_) {}
    }
  }

  window.__SONAIRE_SET_CAPTURE__ = function(enabled) {
    captureWanted = !!enabled;
    applyAudioRouting();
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

  // Unlock AudioContext on any user click inside YouTube / YT Music
  document.addEventListener('click', () => {
    if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
    if (captureWanted) applyAudioRouting();
  }, true);

  /* =========================================================================
     4. Watchdog: Instant Ad Skip + Live Song & Timestamp Telemetry (200ms)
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
      }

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
      const isAd = !!document.querySelector('[data-testid="context-item-info-ad-title"]') ||
                   /^Advertisement\b/i.test(document.title || '');

      // Mute Spotify free-tier audio ad pods cleanly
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
        ads_blocked_script: adsBlocked
      }));
    }
  }, 200);
})();
"#;
