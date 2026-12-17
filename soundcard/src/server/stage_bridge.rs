//! SONAIRE by BenniX — Authenticated Background Media Engine, uBlock Ad-Shield & In-Browser Audio Extractor (v3.3.1).
//!
//! Runs inside the ephemeral off-screen active WebView2 (only visible inside `#loginModal` when signing in):
//! 1. `ADBLOCK_URL_FILTERS`: Native Chromium WebView2 network-level 204 ad/tracker blocking.
//! 2. `STAGE_ADBLOCK_AND_CAPTURE_JS`:
//!    - Strips YouTube `adPlacements`/`playerAds`/`adSlots` & hides all cosmetic ads
//!    - Intercepts ANY authenticated `googlevideo.com/videoplayback` audio URL (`audio/mp4` OR `audio/webm`!)
//!      carrying YouTube's genuine PO Token + cookies, fetches the complete audio in 512 KB Range chunks
//!      RIGHT INSIDE Chromium (0% HTTP 403 errors!), and streams either raw M4A (`AFILE_*`) or Chromium-decoded
//!      48 kHz stereo PCM (`APCM_*`) directly to Rust via native Win32 IPC — after which Rust destroys the
//!      ephemeral WebView2 immediately (0 MB Chrome RAM!) and runs Studio MDX-Net KARA-2 progressively!
//!    - Safety-net fallback: clean 4096-frame `ScriptProcessorNode` live PCM capture (`PCM:`) for live streams!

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

  // Track which videoIds we are downloading or already sent via full in-browser authenticated fetch
  const downloadingVids = new Set();
  const completedVids = new Set();
  let abortCurrentDownload = false;

  const host = (location.hostname || '').toLowerCase();
  const isYT = host.includes('youtube.com');
  const isYTM = host.includes('music.youtube.com');
  const isSpotify = host.includes('spotify.com');

  const rawOrigFetch = typeof window.fetch === 'function' ? window.fetch.bind(window) : null;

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

  function bytesToBase64(u8) {
    let bin = '';
    const chunk = 0x4000;
    for (let i = 0; i < u8.length; i += chunk) {
      bin += String.fromCharCode.apply(null, u8.subarray(i, i + chunk));
    }
    return btoa(bin);
  }

  function int16ToBase64(int16Arr) {
    const bytes = new Uint8Array(int16Arr.buffer, int16Arr.byteOffset, int16Arr.byteLength);
    return bytesToBase64(bytes);
  }

  /* =========================================================================
     1. IN-BROWSER AUTHENTICATED FULL AUDIO EXTRACTOR (ZERO 403, MP4 + WEBM OPUS!)
     ========================================================================= */
  async function downloadAndSendAudioInBrowser(vid, rawUrl, isMp4) {
    if (!rawOrigFetch || !vid || vid.length !== 11) return;
    if (downloadingVids.has(vid) || completedVids.has(vid)) return;
    downloadingVids.add(vid);
    abortCurrentDownload = false;

    try {
      const parsed = new URL(rawUrl);
      const clen = parseInt(parsed.searchParams.get('clen') || '0', 10) || 0;
      if (clen < 30000 || clen > 35000000) {
        // Live stream or invalid length -> let live PCM fallback handle it cleanly
        downloadingVids.delete(vid);
        return;
      }

      // Preserve ALL YouTube auth/PO-token params (`pot`, `n`, `sig`, `c`, `cver`, `ip`, `expire`...)
      // Strip ONLY transient player chunk cursors (`range`, `rn`, `rbuf`, `ump`, `srfvp`)
      parsed.searchParams.delete('range');
      parsed.searchParams.delete('rn');
      parsed.searchParams.delete('rbuf');
      parsed.searchParams.delete('ump');
      parsed.searchParams.delete('srfvp');
      const baseUrl = parsed.toString();

      sendIpc('DLPROG:' + JSON.stringify({ video_id: vid, pct: 0.08, msg: 'Đang tải luồng âm thanh gốc từ YouTube...' }));

      // Fetch in 512 KB Range chunks right inside Chromium (matches YouTube player's own requests -> 0% 403!)
      const chunkSize = 524288;
      const parts = [];
      let received = 0;
      let rn = 0;

      while (received < clen) {
        if (abortCurrentDownload || currentVideoId() !== vid) {
          downloadingVids.delete(vid);
          return;
        }
        const end = Math.min(received + chunkSize - 1, clen - 1);
        const sep = baseUrl.includes('?') ? '&' : '?';
        const chunkUrl = `${baseUrl}${sep}range=${received}-${end}&rn=${rn++}`;

        let resp = await rawOrigFetch(chunkUrl, { method: 'GET', credentials: 'include' });
        if (!resp.ok) {
          // Retry once with HTTP Range header instead of query param
          resp = await rawOrigFetch(baseUrl, {
            method: 'GET',
            credentials: 'include',
            headers: { 'Range': `bytes=${received}-${end}` }
          });
        }
        if (!resp.ok) {
          throw new Error('HTTP ' + resp.status);
        }
        const buf = new Uint8Array(await resp.arrayBuffer());
        if (!buf.length) break;
        parts.push(buf);
        received += buf.length;

        const pct = Math.min(0.88, 0.08 + (received / clen) * 0.78);
        sendIpc('DLPROG:' + JSON.stringify({
          video_id: vid,
          pct,
          msg: `Đang tải âm thanh gốc (${Math.round((received / clen) * 100)}%)...`
        }));
      }

      if (received < Math.min(30000, clen * 0.6)) {
        throw new Error('Incomplete audio download: ' + received);
      }

      // Concatenate into single ArrayBuffer
      const full = new Uint8Array(received);
      let off = 0;
      for (const p of parts) {
        full.set(p, off);
        off += p.length;
      }

      // Pause hidden <video> immediately so browser audio stops before Rust takes over
      const v = document.querySelector('video');
      if (v) { try { v.pause(); v.muted = true; } catch (_) {} }

      if (isMp4) {
        // Fast path: stream compact ~3-4 MB M4A directly to Rust (Symphonia decodes in ~40 ms!)
        sendIpc('AFILE_START:' + JSON.stringify({ video_id: vid, ext: 'm4a' }));
        const pkt = 196608; // 192 KB per IPC message
        for (let i = 0; i < full.length; i += pkt) {
          const slice = full.subarray(i, Math.min(i + pkt, full.length));
          sendIpc('AFILE_CHUNK:' + vid + ':' + bytesToBase64(slice));
        }
        completedVids.add(vid);
        sendIpc('AFILE_END:' + vid);
      } else {
        // WebM Opus path: decode natively in Chromium's C++ Opus decoder into crisp 48 kHz Stereo Int16 PCM!
        sendIpc('DLPROG:' + JSON.stringify({ video_id: vid, pct: 0.92, msg: 'Đang giải mã Opus 48 kHz phòng thu...' }));
        const AC = window.OfflineAudioContext || window.AudioContext || window.webkitAudioContext;
        const decCtx = new (window.AudioContext || window.webkitAudioContext)({ sampleRate: 48000 });
        const decoded = await decCtx.decodeAudioData(full.buffer.slice(0));
        try { decCtx.close(); } catch (_) {}

        const sr = decoded.sampleRate || 48000;
        const len = decoded.length;
        const chL = decoded.getChannelData(0);
        const chR = decoded.numberOfChannels > 1 ? decoded.getChannelData(1) : chL;

        sendIpc('APCM_START:' + JSON.stringify({ video_id: vid, sample_rate: sr, channels: 2, frames: len }));
        const blockFrames = 48000; // 1 second = 192 KB int16 stereo per IPC packet
        const i16 = new Int16Array(blockFrames * 2);
        for (let pos = 0; pos < len; pos += blockFrames) {
          const n = Math.min(blockFrames, len - pos);
          const outView = n === blockFrames ? i16 : new Int16Array(n * 2);
          for (let i = 0; i < n; i++) {
            const l = Math.max(-1, Math.min(1, chL[pos + i]));
            const r = Math.max(-1, Math.min(1, chR[pos + i]));
            outView[i * 2] = (l * 32767) | 0;
            outView[i * 2 + 1] = (r * 32767) | 0;
          }
          sendIpc('APCM_CHUNK:' + vid + ':' + int16ToBase64(outView));
        }
        completedVids.add(vid);
        sendIpc('APCM_END:' + vid);
      }
    } catch (err) {
      downloadingVids.delete(vid);
      // Fallback: let live <video> ScriptProcessorNode PCM capture stream seamlessly
      try {
        const v = document.querySelector('video');
        if (v && captureWanted) {
          v.muted = false;
          v.play().catch(() => {});
        }
      } catch (_) {}
    }
  }

  function inspectAudioUrl(url) {
    if (!isYT || !url || typeof url !== 'string') return;
    if (!url.includes('googlevideo.com/videoplayback')) return;
    const isMp4 = url.includes('mime=audio%2Fmp4') || url.includes('mime=audio/mp4') || url.includes('itag=140') || url.includes('itag=139');
    const isWebm = url.includes('mime=audio%2Fwebm') || url.includes('mime=audio/webm') || url.includes('itag=251') || url.includes('itag=250') || url.includes('itag=249');
    if (!isMp4 && !isWebm) return;
    const vid = currentVideoId();
    if (!vid || downloadingVids.has(vid) || completedVids.has(vid)) return;
    // Kick off in-browser authenticated full download immediately!
    downloadAndSendAudioInBrowser(vid, url, isMp4);
  }

  /* =========================================================================
     2. uBlock-Style YouTube Ad Stripper + Request Hooks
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

    if (rawOrigFetch) {
      window.fetch = async function(input, init) {
        const url = typeof input === 'string' ? input : (input && input.url ? input.url : '');
        if (url.includes('/pagead/') || url.includes('/api/stats/ads') || url.includes('/ptracking')) {
          adsBlocked++;
          return new Response('', { status: 204 });
        }
        inspectAudioUrl(url);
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
      inspectAudioUrl(this.__snUrl);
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
     3. Cosmetic Ad Shield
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
     4. Safety-Net Fallback Stereo PCM Capture (Zero Raw Speaker Bleed)
     ========================================================================= */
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
              const vid = currentVideoId();
              // Do not push duplicate live PCM if in-browser full download already succeeded!
              if (!captureWanted || !activeVideo || activeVideo.paused || completedVids.has(vid) || downloadingVids.has(vid)) return;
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
    abortCurrentDownload = true;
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
     5. Watchdog: Ad Skip + Resource Sniff + Auto-Play Kick + Login Telemetry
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
      // Scan PerformanceResourceTiming in case YouTube fetched audio before our JS fetch wrapper attached!
      try {
        const entries = performance.getEntriesByType('resource');
        for (let i = entries.length - 1; i >= Math.max(0, entries.length - 50); i--) {
          if (entries[i] && entries[i].name && entries[i].name.includes('googlevideo.com/videoplayback')) {
            inspectAudioUrl(entries[i].name);
          }
        }
      } catch (_) {}

      const player = document.querySelector('.html5-video-player');
      const v = document.querySelector('video');
      const vid = currentVideoId();
      const isAd = player && (player.classList.contains('ad-showing') || player.classList.contains('ad-interrupting'));
      if (isAd && v) {
        adsBlocked++;
        v.muted = true;
        if (isFinite(v.duration) && v.duration > 0) v.currentTime = v.duration;
        const skip = document.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern');
        if (skip) skip.click();
      } else if (v && captureWanted && !completedVids.has(vid)) {
        applyAudioRouting();
        // Always ensure unmuted full volume into ScriptProcessorNode (speaker bleed is impossible because muteGain=0.0!)
        if (v.muted) v.muted = false;
        if (v.volume < 0.99) v.volume = 1.0;
        if (audioCtx && audioCtx.state === 'suspended') {
          audioCtx.resume().catch(() => {});
        }
        if (v.paused && vid) {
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
        capture_active: !!(captureWanted && activeSource && v && !v.paused && !downloadingVids.has(vid) && !completedVids.has(vid)),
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
