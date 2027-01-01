/*!
 * Windyisle web island: a playable copy of the Windows app's island, for the website.
 * Classic script, no dependencies. Sizes, spring and fades follow src/main.rs and src/cards.rs.
 *
 *   var isl = Windyisle.mount(stageElement, {
 *     theme: 'solid' | 'gradient' | 'wallpaper',  wallpaper: ['#hex', '#hex'],
 *     top: 8,            // px from the top of the stage (unscaled)
 *     x: 0.5,            // centre of the pill, as a fraction of the stage width
 *     playing: true,     // a song plays from the start (no audio, only the display)
 *     label: 'Playable Windyisle demo'
 *   });
 *   isl.open(card?)  isl.close()  isl.next()  isl.prev()
 *   isl.notify({app, title, body})       isl.setTheme(name)  isl.setWallpaper([a, b])
 *   isl.play(index?)  isl.pause()  isl.toggle()  isl.nextSong()  isl.prevSong()
 *   isl.startCall(name?)  isl.endCall()  isl.setTimer(seconds, start = true)
 *   isl.setWeather({cond: 'clear'|'partly'|'cloudy'|'rain', wind: km/h})
 *   isl.setMotion(false) pauses motion, isl.setHome(xFraction, top) moves its resting place
 *   isl.on(event, fn)   events: open, close, card, play, pause, song, call, callend, mute,
 *                               timerstart, timerdone, notify, opennotice, opencall, theme, input, move
 *   isl.userActive()    true while the visitor is using the island, or did in the last few seconds
 *   isl.direct(card|null)  the page takes over: closes the menu, output list and toast, springs
 *                       the island home and shows that card (null = the pill). While a drag or a
 *                       seek is held down it waits, and applies on release.
 *   Cards: call, song, clock, timer, calendar, weather, mixer, system
 */
(function () {
  'use strict';

  var CARD_W = 380, CARD_H = 188, PILL_H = 34, BOX_W = 404, BOX_H = 204, MAX_R = 30;
  var FADE = 0.38, TRAVEL = 36, GONE = 0.42, HOVER_DELAY = 120, LEAVE_DELAY = 450, NOTICE_TIME = 5000;
  var FONT = '"Segoe UI Variable Text", "Segoe UI", system-ui, -apple-system, "Helvetica Neue", Arial, sans-serif';
  var ORDER = ['call', 'song', 'clock', 'timer', 'calendar', 'weather', 'mixer', 'system'];
  var NAMES = { call: 'Call', song: 'Song', clock: 'Clock', timer: 'Timer', calendar: 'Calendar', weather: 'Weather', mixer: 'Volume mixer', system: 'System' };
  var reducedQuery = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : { matches: false };
  var forceStill = false;
  var reduced = { get matches() { return forceStill || reducedQuery.matches; } };
  var uid = 0;

  function smooth(t) { t = Math.max(0, Math.min(1, t)); return t * t * (3 - 2 * t); }
  function clamp(v, a, b) { return Math.max(a, Math.min(b, v)); }
  function esc(s) { return String(s).replace(/[&<>"]/g, function (c) { return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]; }); }

  // Slightly underdamped spring with fixed substeps, as in the app.
  function Spring(v) { this.v = v; this.vel = 0; }
  Spring.prototype.step = function (target, dt) {
    for (var i = 0; i < 8; i++) {
      var d = dt / 8;
      this.vel += ((target - this.v) * 210 - this.vel * 24) * d;
      this.v += this.vel * d;
    }
    if (Math.abs(target - this.v) < 0.1 && Math.abs(this.vel) < 2) { this.v = target; this.vel = 0; return false; }
    return true;
  };

  /* ---------- drawing helpers ---------- */
  var PATHS = {
    prev: '<path d="M6 6v12M18 6.5 8.5 12l9.5 5.5z"/>',
    next: '<path d="M18 6v12M6 6.5 15.5 12 6 17.5z"/>',
    play: '<path d="M8 5.5v13l10.5-6.5z"/>',
    pause: '<path d="M8.5 5v14M15.5 5v14"/>',
    mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>',
    micoff: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M4 4l16 16"/>',
    vol: '<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>',
    mute: '<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M16 9.5l5 5M21 9.5l-5 5"/>',
    timer: '<circle cx="12" cy="13.5" r="7"/><path d="M12 13.5V10M10 3h4"/>',
    plus: '<path d="M12 6v12M6 12h12"/>',
    minus: '<path d="M6 12h12"/>',
    chev: '<path d="M7 10l5 5 5-5"/>',
    chevup: '<path d="M7 14l5-5 5 5"/>',
    x: '<path d="M7 7l10 10M17 7 7 17"/>',
    bell: '<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4"/>',
    check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
    down: '<path d="M12 5v14M6.5 13.5 12 19l5.5-5.5"/>',
    up: '<path d="M12 19V5M6.5 10.5 12 5l5.5 5.5"/>',
    speaker: '<rect x="6" y="3" width="12" height="18" rx="2.5"/><circle cx="12" cy="14" r="3"/><circle cx="12" cy="7.5" r="1"/>',
    headphones: '<path d="M4 17v-4a8 8 0 0 1 16 0v4"/><rect x="3.5" y="14" width="4" height="6" rx="1.5"/><rect x="16.5" y="14" width="4" height="6" rx="1.5"/>'
  };
  function ico(name, size, sw) {
    return '<svg class="i" viewBox="0 0 24 24" width="' + size + '" height="' + size + '"' + (sw ? ' style="stroke-width:' + sw + '"' : '') + ' aria-hidden="true">' + PATHS[name] + '</svg>';
  }
  // Simple made-up app icons: no real brands.
  var APPS = {
    chat: ['#6d5dfc', '<path d="M6.5 8.5a2 2 0 0 1 2-2h7a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2H11l-3 2.5v-2.5a2 2 0 0 1-1.5-2z" fill="#fff"/>'],
    browser: ['#2b7de9', '<g fill="none" stroke="#fff" stroke-width="1.4"><circle cx="12" cy="12" r="6.5"/><path d="M5.5 12h13M12 5.5c-2.4 2-2.4 11 0 13M12 5.5c2.4 2 2.4 11 0 13"/></g>'],
    music: ['#1c9d52', '<path d="M10 16.5V7.5l7-1.5v9" fill="none" stroke="#fff" stroke-width="1.8" stroke-linejoin="round"/><circle cx="8.4" cy="16.6" r="2" fill="#fff"/><circle cx="15.4" cy="15.1" r="2" fill="#fff"/>'],
    game: ['#56607a', '<path d="M7.5 8.5h9a2.5 2.5 0 0 1 2.4 1.9l.9 3.8a1.6 1.6 0 0 1-2.7 1.5l-1.6-1.7h-7l-1.6 1.7a1.6 1.6 0 0 1-2.7-1.5l.9-3.8a2.5 2.5 0 0 1 2.4-1.9z" fill="#fff"/><path d="M8.5 10.5v2.4M7.3 11.7h2.4" stroke="#56607a" stroke-width="1.2"/><circle cx="15" cy="11" r=".9" fill="#56607a"/><circle cx="16.6" cy="12.5" r=".9" fill="#56607a"/>'],
    phone: ['#0f7f7a', '<rect x="8.5" y="5.5" width="7" height="13" rx="1.6" fill="none" stroke="#fff" stroke-width="1.5"/><path d="M11 16h2" stroke="#fff" stroke-width="1.5" stroke-linecap="round"/>']
  };
  function appIcon(kind, size) {
    var a = APPS[kind] || APPS.chat;
    return '<svg viewBox="0 0 24 24" width="' + size + '" height="' + size + '" aria-hidden="true"><circle cx="12" cy="12" r="12" fill="' + a[0] + '"/>' + a[1] + '</svg>';
  }

  var SONGS = [
    { t: 'Little Island', a: 'The Windy Isles', d: 211, bg: ['#7a3443', '#4b2a5e'], acc: '#ff9f8f', cov: 'sun', c: ['#ffc25c', '#ff6f61', '#5b3596'] },
    { t: 'Meltemi', a: 'Harbour Lights', d: 178, bg: ['#173f5f', '#0f524f'], acc: '#7fe0f5', cov: 'waves', c: ['#9ad8ff', '#2a7fc1', '#0d3b66'] },
    { t: 'Olive Road', a: 'Kaia Moss', d: 224, bg: ['#3b4a1e', '#5a3a1a'], acc: '#d9e47a', cov: 'hills', c: ['#f6e3a6', '#9bb35a', '#4b5e2a'] },
    { t: 'Night Ferry', a: 'Low Tide Club', d: 245, bg: ['#1d2150', '#4a1f47'], acc: '#ffa8e0', cov: 'moon', c: ['#262b6e', '#b964b3', '#fff3c4'] },
    { t: 'Harbour at dusk', a: 'A video in your browser', d: 96, bg: ['#5a3a16', '#1f3d55'], acc: '#ffd27a', cov: 'boat', c: ['#ffcf7a', '#e0794a', '#1f4e79'] }
  ];
  function coverSvg(s) {
    var id = 'wic' + (++uid), c = s.c, g, m;
    if (s.cov === 'sun') {
      g = [c[1], c[2]];
      m = '<circle cx="30" cy="33" r="15" fill="' + c[0] + '"/><g fill="' + c[1] + '"><rect x="10" y="33" width="40" height="2"/><rect x="10" y="38" width="40" height="2.4"/><rect x="10" y="43" width="40" height="2.8"/></g>';
    } else if (s.cov === 'waves') {
      g = [c[0], c[2]];
      m = '<path d="M0 34q7.5-6 15 0t15 0 15 0 15 0V60H0z" fill="' + c[1] + '"/><path d="M0 44q7.5-6 15 0t15 0 15 0 15 0V60H0z" fill="' + c[2] + '"/><circle cx="42" cy="16" r="6" fill="#fff" opacity=".85"/>';
    } else if (s.cov === 'hills') {
      g = [c[0], c[0]];
      m = '<circle cx="40" cy="18" r="7" fill="#fff" opacity=".8"/><path d="M0 40q15-16 32-4t28-6V60H0z" fill="' + c[1] + '"/><path d="M0 50q20-12 38-2t22-2V60H0z" fill="' + c[2] + '"/>';
    } else if (s.cov === 'moon') {
      g = [c[0], c[1]];
      m = '<circle cx="36" cy="20" r="9" fill="' + c[2] + '"/><circle cx="40" cy="17" r="8" fill="' + c[0] + '"/><rect y="42" width="60" height="18" fill="#191c48"/><path d="M14 42l6-6h14l4 6z" fill="' + c[2] + '" opacity=".9"/>';
    } else {
      g = [c[0], c[1]];
      m = '<rect y="38" width="60" height="22" fill="' + c[2] + '"/><path d="M22 36h16l-3 5H25z" fill="#fff"/><path d="M30 14v21M30 15l9 18h-9z" fill="#fff" stroke="#fff" stroke-width="1"/>';
    }
    return '<svg viewBox="0 0 60 60" preserveAspectRatio="xMidYMid slice" aria-hidden="true"><defs><linearGradient id="' + id + '" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="' + g[0] + '"/><stop offset="1" stop-color="' + g[1] + '"/></linearGradient></defs><rect width="60" height="60" fill="url(#' + id + ')"/>' + m + '</svg>';
  }

  function weatherIcon(kind, size) {
    var sun = '<circle cx="12" cy="12" r="5" fill="#ffb300"/><g stroke="#ffb300" stroke-width="1.8" stroke-linecap="round"><path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.5 1.5M17.2 17.2l1.5 1.5M5.3 18.7l1.5-1.5M17.2 6.8l1.5-1.5"/></g>';
    var cloud = function (x, y, f) { return '<path transform="translate(' + x + ' ' + y + ')" d="M7 18h10.5a4 4 0 0 0 .3-8 5.5 5.5 0 0 0-10.6 1.2A3.5 3.5 0 0 0 7 18z" fill="' + f + '"/>'; };
    var body;
    if (kind === 'clear') body = sun;
    else if (kind === 'partly') body = '<g transform="translate(-3 -3) scale(.85)">' + sun + '</g>' + cloud(1, 3, '#eef1f8');
    else if (kind === 'cloudy') body = cloud(-3, -3, '#b9c2d3') + cloud(1, 2, '#eef1f8');
    else body = cloud(0, -3, '#c9d2e3') + '<g stroke="#7fb2ff" stroke-width="1.8" stroke-linecap="round"><path d="M8 18.5l-1 3M12 18.5l-1 3M16 18.5l-1 3"/></g>';
    return '<svg viewBox="0 0 24 24" width="' + size + '" height="' + size + '" aria-hidden="true">' + body + '</svg>';
  }
  var WEATHER = {
    clear: { t: 29, w: 'Clear', f: 30, days: ['clear', 'clear', 'partly', 'clear', 'partly'], hi: [30, 31, 29, 30, 28], lo: [21, 22, 21, 22, 20] },
    partly: { t: 26, w: 'Partly cloudy', f: 27, days: ['clear', 'partly', 'partly', 'rain', 'clear'], hi: [28, 29, 27, 23, 27], lo: [19, 20, 19, 17, 18] },
    cloudy: { t: 22, w: 'Cloudy', f: 21, days: ['cloudy', 'cloudy', 'partly', 'rain', 'partly'], hi: [23, 22, 24, 20, 24], lo: [17, 16, 17, 15, 17] },
    rain: { t: 18, w: 'Rain', f: 16, days: ['rain', 'rain', 'cloudy', 'partly', 'clear'], hi: [19, 18, 21, 23, 25], lo: [14, 14, 15, 16, 17] }
  };

  var measureCtx = null;
  function measure(text, size, bold) {
    if (!measureCtx) measureCtx = document.createElement('canvas').getContext('2d');
    measureCtx.font = (bold ? '600 ' : '400 ') + size + 'px ' + FONT;
    return Math.ceil(measureCtx.measureText(text).width) + 1;
  }
  function durationText(s) {
    s = Math.max(0, Math.floor(s));
    var h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, sec = s % 60;
    return (h ? h + ':' + (m < 10 ? '0' : '') + m : m) + ':' + (sec < 10 ? '0' : '') + sec;
  }
  function hexRgb(h) { h = h.replace('#', ''); if (h.length === 3) h = h.replace(/./g, '$&$&'); var n = parseInt(h, 16); return [n >> 16 & 255, n >> 8 & 255, n & 255]; }
  function lum(c) { return c.map(function (v) { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }).reduce(function (a, v, i) { return a + v * [0.2126, 0.7152, 0.0722][i]; }, 0); }
  // Darkened until white text is easy to read on it, like the app does with wallpaper colours.
  function readable(hex) {
    var c = hexRgb(hex);
    while (lum(c) > 0.09) c = c.map(function (v) { return v * 0.88; });
    return 'rgb(' + c.map(Math.round).join(' ') + ')';
  }

  /* ---------- the island ---------- */
  function mount(stage, opts) {
    opts = opts || {};
    var handlers = {};
    function on(evt, fn) { (handlers[evt] = handlers[evt] || []).push(fn); return api; }
    function emit(evt, data) { (handlers[evt] || []).forEach(function (fn) { try { fn(data); } catch (e) { setTimeout(function () { throw e; }); } }); }

    var now0 = performance.now();
    var S = {
      open: false, last: opts.card || 'song', theme: opts.theme || 'solid', wall: opts.wallpaper || ['#2a6f97', '#a44a3f'],
      clockBg: 'theme', keepOpen: false, sound: false, weather: 'partly', wind: 11,
      player: 0,
      players: [
        { kind: 'music', name: 'Music', list: [0, 1, 2, 3], i: 0, pos: 83, playing: opts.playing !== false, t0: now0 },
        { kind: 'browser', name: 'Browser', list: [4], i: 0, pos: 12, playing: false, t0: now0 }
      ],
      call: null,
      timer: { mode: 'timer', len: 300, state: 'idle', end: 0, left: 0, sw0: 0, swAcc: 0 },
      apps: [
        { n: 'Voice chat', k: 'chat', v: 1, m: false },
        { n: 'Browser', k: 'browser', v: 0.45, m: false },
        { n: 'Music', k: 'music', v: 0.7, m: false },
        { n: 'Game', k: 'game', v: 0.3, m: false }
      ],
      outputs: ['Headphones', 'Speakers'], out: 0, choosing: false,
      sys: { cpu: 0.24, gpu: 0.41, mem: 0.52, down: 11.8 * 1048576, up: 820 * 1024 },
      toast: null, lastInput: 0, hover: false
    };
    var P = function () { return S.players[S.player]; };
    var song = function () { var p = P(); return SONGS[p.list[p.i]]; };
    function pos() { var p = P(); return p.playing ? Math.min(song().d, p.pos + (performance.now() - p.t0) / 1000) : p.pos; }

    /* DOM */
    stage.classList.add('wi-stage');
    var posEl = document.createElement('div');
    posEl.className = 'wi-pos';
    posEl.innerHTML =
      '<svg class="wi-edge" width="' + BOX_W + '" height="' + BOX_H + '" aria-hidden="true"><rect/></svg>' +
      '<div class="wi" tabindex="0" role="group" aria-roledescription="island"></div>' +
      '<svg class="wi-focus" width="' + BOX_W + '" height="' + BOX_H + '" aria-hidden="true"><rect/></svg>' +
      '<div class="wi-live" aria-live="polite"></div>';
    stage.appendChild(posEl);
    var wi = posEl.querySelector('.wi'), edge = posEl.querySelector('.wi-edge rect'), ring = posEl.querySelector('.wi-focus rect'), live = posEl.querySelector('.wi-live');
    var hintId = 'wih' + (++uid);
    wi.setAttribute('aria-label', opts.label || 'Windyisle demo island');
    wi.setAttribute('aria-describedby', hintId);
    var hint = document.createElement('span');
    hint.id = hintId; hint.className = 'wi-live'; hint.textContent = 'Press Enter to open it. Arrow keys change the card, Escape closes it, Shift+F10 opens its menu.';
    posEl.appendChild(hint);

    var views = {}, R = {};
    function addView(key, w, h, html) {
      var el = document.createElement('div');
      el.className = 'wi-view ' + (key.indexOf('pill') === 0 ? 'wi-rest' : '');
      el.hidden = true; el.inert = true; el.setAttribute('data-view', key);
      el.style.width = w + 'px'; el.style.height = h + 'px'; el.style.left = (BOX_W / 2 - w / 2) + 'px';
      el.innerHTML = html;
      wi.appendChild(el);
      var refs = {};
      el.querySelectorAll('[data-r]').forEach(function (n) { refs[n.getAttribute('data-r')] = n; });
      views[key] = { el: el, w: w, h: h };
      R[key] = refs;
      return el;
    }
    var bars = function (n) { var s = ''; for (var i = 0; i < n; i++) s += '<i></i>'; return s; };
    function box(x, y, w, h, extra) { return 'style="left:' + x + 'px;top:' + y + 'px;width:' + w + 'px;height:' + h + 'px;' + (extra || '') + '"'; }

    addView('pill-clock', 120, PILL_H, '<div class="row" ' + box(0, 0, 120, PILL_H, 'display:flex;align-items:center;padding:0 13px;width:100%') + '><span class="time" data-r="time"></span><span class="date" data-r="date" style="margin-left:auto;padding-left:10px"></span><span class="xtra" data-r="x"></span></div>');
    addView('pill-play', 200, PILL_H, '<div class="row" ' + box(0, 0, 200, PILL_H, 'display:flex;align-items:center;padding:0 13px 0 6px;width:100%') + '><span class="cover" data-r="cover" style="position:relative;width:22px;height:22px;border-radius:7px;flex:none"></span><span class="l b" data-r="t" style="margin-left:8px;font-size:12px;flex:1"></span><span class="bars" data-r="bars" style="width:21px;height:16px;margin-left:10px;flex:none">' + bars(5) + '</span><span class="xtra" data-r="x"></span></div>');

    addView('card-song', CARD_W, CARD_H,
      '<div class="cover" data-r="cover" ' + box(18, 18, 62, 62, 'border-radius:14px') + '></div>' +
      '<div class="l song-t" data-r="t" ' + box(94, 26, 226, 22) + '></div>' +
      '<div class="l song-a" data-r="a" ' + box(94, 48, 226, 22) + '></div>' +
      '<div class="bars" data-r="bars" ' + box(334, 38, 27, 22) + '>' + bars(5) + '</div>' +
      '<div class="l r tm" data-r="pos" ' + box(10, 92, 44, 16) + '></div>' +
      '<div class="prog" data-r="prog" role="slider" tabindex="0" aria-label="Song position" aria-valuemin="0" ' + box(54, 88, 272, 24) + '>' +
      '<svg width="256" height="24" viewBox="0 0 256 24" aria-hidden="true"><rect class="rest" data-r="rest" y="10" height="4" rx="2"/><path class="wave" data-r="wave"/><rect class="knob" data-r="knob" y="4" width="4" height="16" rx="2"/></svg></div>' +
      '<div class="l tm" data-r="dur" ' + box(326, 92, 44, 16) + '></div>' +
      '<button data-r="prev" aria-label="Previous song" ' + box(108, 118, 40, 40) + '>' + ico('prev', 17) + '</button>' +
      '<button data-r="toggle" aria-label="Pause" ' + box(170, 118, 40, 40) + '>' + ico('pause', 23) + '</button>' +
      '<button data-r="next" aria-label="Next song" ' + box(232, 118, 40, 40) + '>' + ico('next', 17) + '</button>' +
      '<div class="players" data-r="players" ' + box(18, 122, 88, 32) + '>' +
      '<button data-p="0" ' + box(0, 0, 28, 28, 'position:relative;left:auto;top:auto') + '>' + appIcon('music', 28) + '</button>' +
      '<button data-p="1" ' + box(0, 0, 19, 19, 'position:relative;left:auto;top:auto') + '>' + appIcon('browser', 19) + '</button></div>');

    var meter = '';
    for (var mi = 0; mi < 36; mi++) meter += '<i></i>';
    addView('card-call', CARD_W, CARD_H,
      '<div data-r="icon" ' + box(22, 16, 34, 34) + '>' + appIcon('chat', 34) + '</div>' +
      '<div class="l b" data-r="name" ' + box(68, 14, 210, 20, 'font-size:15px') + '></div>' +
      '<div class="l dim" data-r="status" ' + box(68, 34, 220, 20, 'font-size:12px') + '>In a call</div>' +
      '<button class="btn" data-r="openc" ' + box(292, 20, 68, 26) + '>Open</button>' +
      '<button class="mic" data-r="mic" aria-pressed="false" aria-label="Mute microphone" ' + box(20, 66, 38, 38) + '>' + ico('mic', 17) + '</button>' +
      '<div class="meter" data-r="meter" ' + box(74, 67, 286, 36) + '>' + meter + '</div>' +
      '<div class="l" ' + box(20, 122, 60, 30, 'font-size:12.5px') + '>Volume</div>' +
      '<input type="range" data-r="vol" data-app="0" min="0" max="100" aria-label="Call volume" ' + box(82, 124, 200, 26) + '>' +
      '<div class="l r pct" data-r="volp" ' + box(288, 124, 40, 26) + '></div>' +
      '<button data-r="volm" data-mute="0" aria-label="Mute the call" ' + box(336, 125, 24, 24) + '>' + ico('vol', 14, 1.5) + '</button>');

    addView('card-clock', CARD_W, CARD_H,
      '<div data-r="pic" ' + box(0, 0, CARD_W, CARD_H, 'display:none') + '></div>' +
      '<div class="l c big" data-r="time" ' + box(0, 34, CARD_W, 72, 'font-size:62px') + '></div>' +
      '<div class="l c" data-r="date" ' + box(0, 112, CARD_W, 24, 'font-size:16px') + '></div>');

    var presets = '';
    [1, 5, 10, 25, 60].forEach(function (m, i) { presets += '<button class="btn" data-min="' + m + '" ' + box(35 + i * 63, 102, 58, 22, 'font-size:12px') + '>' + m + ' min</button>'; });
    addView('card-timer', CARD_W, CARD_H,
      '<button class="btn" data-r="mt" ' + box(94, 12, 94, 24) + '>Timer</button>' +
      '<button class="btn" data-r="ms" ' + box(192, 12, 94, 24) + '>Stopwatch</button>' +
      '<div class="l c big" data-r="big" aria-live="off" ' + box(60, 40, 260, 56, 'font-size:46px') + '></div>' +
      '<button class="btn" data-r="minus" aria-label="One minute less" ' + box(40, 54, 30, 30) + '>' + ico('minus', 13, 2) + '</button>' +
      '<button class="btn" data-r="plus" aria-label="One minute more" ' + box(310, 54, 30, 30) + '>' + ico('plus', 13, 2) + '</button>' +
      '<div class="grp" data-r="presets">' + presets + '</div>' +
      '<div class="track" data-r="track" ' + box(60, 110, 260, 5) + '><i data-r="fill"></i></div>' +
      '<button class="btn" data-r="reset" ' + box(86, 132, 100, 30) + '>Reset</button>' +
      '<button class="btn on" data-r="go" ' + box(140, 132, 100, 30) + '>Start</button>');

    addView('card-calendar', CARD_W, CARD_H,
      '<div class="l b dim" data-r="wd" ' + box(24, 26, 106, 20, 'font-size:14px') + '></div>' +
      '<div class="l b" data-r="day" ' + box(24, 48, 106, 62, 'font-size:54px') + '></div>' +
      '<div class="l dim" data-r="month" ' + box(24, 114, 106, 20, 'font-size:13px') + '></div>' +
      '<div class="cal" data-r="cal" ' + box(138, 12, 220.5, 160, 'height:auto') + '></div>');

    addView('card-weather', CARD_W, CARD_H,
      '<div data-r="icon" ' + box(18, 16, 56, 56, 'display:grid;place-items:center') + '></div>' +
      '<div class="l b" data-r="temp" ' + box(82, 16, 110, 56, 'font-size:42px') + '></div>' +
      '<div class="l r b" ' + box(196, 14, 168, 24) + '>Naxos, Greece</div>' +
      '<div class="l r" data-r="words" ' + box(170, 40, 194, 18, 'font-size:12.5px') + '></div>' +
      '<div class="l r dim" data-r="details" ' + box(170, 57, 194, 18, 'font-size:11.5px') + '></div>' +
      '<div class="days" data-r="days" ' + box(16, 88, 348, 72) + '></div>');

    var rows = '';
    S.apps.forEach(function (a, i) {
      var y = 10 + (i + 1) * 26;
      rows += '<div ' + box(22, y + 4, 18, 18) + '>' + appIcon(a.k, 18) + '</div>' +
        '<div class="l" ' + box(50, y, 100, 26, 'font-size:12.5px') + '>' + a.n + '</div>' +
        '<input type="range" min="0" max="100" data-app="' + i + '" aria-label="' + a.n + ' volume" ' + box(162, y, 118, 26) + '>' +
        '<div class="l r pct" data-pct="' + i + '" ' + box(286, y, 40, 26) + '></div>' +
        '<button data-mute="' + i + '" aria-label="Mute ' + a.n + '" ' + box(334, y + 1, 24, 24) + '>' + ico('vol', 14, 1.5) + '</button>';
    });
    var outs = '';
    S.outputs.forEach(function (o, i) { outs += '<button data-out="' + i + '" role="menuitemradio" ' + box(18, 36 + i * 26, 344, 26, 'position:absolute') + '><span style="width:18px;display:grid;place-items:center" data-chk></span>' + o + '</button>'; });
    addView('card-mixer', CARD_W, CARD_H,
      '<button class="out" data-r="out" aria-haspopup="true" aria-expanded="false" ' + box(18, 10, 344, 24) + '><span data-r="outi" style="display:grid;place-items:center;width:18px"></span><span data-r="outn" style="margin-left:4px"></span><span data-r="outc" style="margin-left:auto;padding-right:6px;display:grid"></span></button>' +
      '<div class="grp" data-r="apps">' + rows + '</div><div data-r="outs" role="menu" aria-label="Sound output" class="outs grp" hidden>' + outs + '</div>');

    var sysRows = '';
    [['CPU', 'cpu'], ['GPU', 'gpu'], ['Memory', 'mem']].forEach(function (r, i) {
      var y = 10 + i * 39;
      sysRows += '<div class="l dim" ' + box(26, y, 80, 39) + '>' + r[0] + '</div>' +
        '<div class="track" ' + box(108, y + 16.5, 194, 6) + '><i data-s="' + r[1] + '"></i></div>' +
        '<div class="l r b" data-p="' + r[1] + '" ' + box(306, y, 48, 39) + '></div>';
    });
    addView('card-system', CARD_W, CARD_H, sysRows +
      '<div class="l dim" ' + box(26, 127, 80, 39) + '>Network</div>' +
      '<div class="l dim" ' + box(108, 127, 14, 39) + '>' + ico('down', 12) + '</div><div class="l b" data-r="down" ' + box(128, 127, 100, 39) + '></div>' +
      '<div class="l dim" ' + box(232, 127, 14, 39) + '>' + ico('up', 12) + '</div><div class="l b" data-r="up" ' + box(252, 127, 100, 39) + '></div>');

    addView('toast', CARD_W, 76,
      '<div class="badge" ' + box(16, 18, 40, 40) + ' data-r="badge">' + ico('bell', 18) + '</div>' +
      '<div class="l dim" data-r="app" ' + box(68, 10, 262, 18, 'font-size:11px') + '></div>' +
      '<div class="l b" data-r="title" ' + box(68, 28, 262, 19, 'font-size:13.5px') + '></div>' +
      '<div class="l dim" data-r="body" ' + box(68, 47, 262, 19, 'font-size:12.5px') + '></div>' +
      '<button data-r="close" aria-label="Dismiss notification" ' + box(336, 25, 26, 26) + '>' + ico('x', 11, 1.8) + '</button>');

    var dots = document.createElement('div');
    dots.className = 'wi-dots';
    dots.style.left = BOX_W / 2 + 'px';
    dots.setAttribute('role', 'group');
    dots.setAttribute('aria-label', 'Cards');
    wi.appendChild(dots);

    /* state of the animation */
    var W = new Spring(120), H = new Spring(PILL_H);
    var cur = null, prev = null, vt = 1, slide = 0;
    var levels = [0, 0, 0, 0, 0], targets = [0, 0, 0, 0, 0], waveH = 0, phase = 0;
    var meterLv = [], meterClock = 0, speaking = true, speakSwitch = 0;
    for (var k = 0; k < 36; k++) meterLv.push(0.05);
    var seeking = null, visible = true;

    function tabs() { return ORDER.filter(function (t) { return t !== 'call' || S.call; }); }
    function sizeOf(key) {
      return [views[key].w, views[key].h];
    }
    function restKey() { return P().playing ? 'pill-play' : 'pill-clock'; }
    function isCard(key) { return key && key.indexOf('card-') === 0; }

    /* ---------- the resting pill ---------- */
    function extrasHtml() {
      var h = '';
      var tt = timerPillText();
      if (tt) h += '<span>' + ico('timer', 14, 1.8) + tt + '</span>';
      if (S.call) h += '<i class="pdot" title="Microphone in use"></i>';
      return h;
    }
    function extrasWidth() {
      var w = 0, tt = timerPillText();
      if (tt) w += 10 + 17 + measure(tt, 12, true);
      if (S.call) w += 16;
      return w;
    }
    function pillWidth(key) {
      var x = extrasWidth();
      if (key === 'pill-play') return Math.round(36 + Math.min(measure(song().t, 12, true), 160) + 10 + 21 + x + 15);
      var d = new Date();
      return Math.round(13 + measure(timeText(d), 14, true) + 10 + measure(shortDate(d), 12, false) + x + 15);
    }
    function timeText(d) { return d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }); }
    function shortDate(d) { return d.toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' }).replace(/,/g, ''); }

    function layoutPill(key) {
      var v = views[key], w = pillWidth(key);
      v.w = w; v.el.style.width = w + 'px'; v.el.style.left = (BOX_W / 2 - w / 2) + 'px';
      v.el.firstChild.style.width = w + 'px';
      return w;
    }
    var lastExtras = '';
    function updatePills() {
      var d = new Date(), ex = extrasHtml();
      R['pill-clock'].time.textContent = timeText(d);
      R['pill-clock'].date.textContent = shortDate(d);
      if (ex !== lastExtras) { R['pill-clock'].x.innerHTML = ex; R['pill-play'].x.innerHTML = ex; lastExtras = ex; }
      R['pill-play'].t.textContent = song().t;
      var changed = false;
      ['pill-clock', 'pill-play'].forEach(function (key) {
        var before = views[key].w, w = layoutPill(key);
        if (w !== before && cur === key) changed = true;
      });
      if (changed) kick();
    }

    /* ---------- colours ---------- */
    function applyLook() {
      var a, b, angle = '90deg', acc = '#fff';
      var key = cur;
      if (key === 'pill-play' || key === 'card-song') { var s = song(); a = s.bg[0]; b = s.bg[1]; angle = '135deg'; acc = s.acc; }
      else if (key === 'card-clock' && S.clockBg === 'color') { a = b = '#1c3a66'; }
      else if (key === 'card-clock' && S.clockBg === 'picture') { a = b = '#08080a'; }
      else if (S.theme === 'gradient') { a = '#4338ca'; b = '#be185d'; }
      else if (S.theme === 'wallpaper') { a = readable(S.wall[1] || S.wall[0]); b = readable(S.wall[0]); }
      else { a = b = '#08080a'; }
      wi.style.setProperty('--wi-a', a);
      wi.style.setProperty('--wi-b', b);
      wi.style.setProperty('--wi-angle', angle);
      wi.style.setProperty('--wi-accent', acc);
    }

    /* ---------- showing views ---------- */
    function show(key, dir) {
      if (key === cur) return;
      if (prev && prev !== key) { views[prev].el.hidden = true; }
      prev = cur; cur = key;
      vt = prev ? 0 : 1;
      slide = dir || 0;
      if (prev) { views[prev].el.inert = true; }
      var v = views[key];
      if (key === 'pill-clock' || key === 'pill-play') layoutPill(key);
      v.el.hidden = false; v.el.inert = false;
      if (isCard(key)) { refreshCard(key.slice(5)); renderDots(); }
      if (key === 'pill-play' || key === 'card-song') refreshSong(false);
      applyLook();
      if (prev && wi.contains(document.activeElement) && document.activeElement !== wi && views[prev].el.contains(document.activeElement)) wi.focus({ preventScroll: true });
      kick();
    }

    function open(card, fromUser) {
      var list = tabs();
      if (!card || list.indexOf(card) < 0) card = list.indexOf(S.last) >= 0 ? S.last : list[0];
      if (S.toast) dropToast(true);
      var key = 'card-' + card;
      var dir = 0;
      if (isCard(cur) && cur !== key) dir = list.indexOf(card) > list.indexOf(cur.slice(5)) ? 1 : -1;
      var was = S.open;
      S.open = true; S.last = card;
      wi.classList.add('open');
      show(key, dir);
      if (!was) emit('open', card);
      emit('card', card);
      if (fromUser) say(NAMES[card] + ' card');
    }
    function close() {
      clearTimeout(leaveTimer); clearTimeout(hoverTimer);
      if (S.toast) return;
      var had = S.open;
      S.open = false; S.choosing = false;
      wi.classList.remove('open');
      show(restKey(), 0);
      if (had) emit('close');
    }
    function stepCard(d, fromUser) {
      var list = tabs(), i = list.indexOf(S.open && isCard(cur) ? cur.slice(5) : S.last);
      if (!S.open) return open(null, fromUser);
      i = (i + d + list.length) % list.length;
      open(list[i], fromUser);
    }

    function renderDots() {
      var list = tabs(), c = cur && isCard(cur) ? cur.slice(5) : '';
      var html = '';
      list.forEach(function (t) { html += '<button data-tab="' + t + '" aria-label="' + NAMES[t] + ' card"' + (t === c ? ' aria-current="true"' : '') + '></button>'; });
      if (dots.innerHTML !== html) dots.innerHTML = html;
    }

    /* ---------- toasts ---------- */
    var toastTimer = 0, toastReturn = null;
    function notify(n, kind) {
      n = n || {};
      var r = R.toast;
      r.app.textContent = n.app || 'Phone';
      r.title.textContent = n.title || 'New message';
      r.body.textContent = n.body || '';
      r.badge.innerHTML = kind === 'timeup' ? ico('timer', 18) : ico('bell', 18);
      if (!S.toast) toastReturn = S.open && isCard(cur) ? cur.slice(5) : null;
      S.toast = { n: n, kind: kind || 'notice' };
      if (cur === 'toast') { views.toast.el.classList.remove('wi-pop'); }
      show('toast', 0);
      clearTimeout(toastTimer);
      toastTimer = setTimeout(expireToast, kind === 'timeup' ? 60000 : (n.time || NOTICE_TIME));
      say((n.app ? n.app + ': ' : '') + (n.title || '') + '. ' + (n.body || ''));
      beep(kind === 'timeup' ? 880 : 660, kind === 'timeup' ? 3 : 1);
      emit('notify', n);
    }
    function expireToast() {
      if (S.hover) { toastTimer = setTimeout(expireToast, 800); return; }
      dropToast(false);
    }
    function dropToast(quiet) {
      clearTimeout(toastTimer);
      if (!S.toast) return;
      S.toast = null;
      if (quiet) return;
      var back = toastReturn && (S.hover || S.keepOpen || wi.contains(document.activeElement));
      if (back) { var c = toastReturn; toastReturn = null; open(c); }
      else { S.open = false; wi.classList.remove('open'); show(restKey(), 0); }
    }

    /* ---------- song ---------- */
    function setPlaying(on) {
      var p = P();
      if (on === p.playing) return;
      p.pos = pos(); p.t0 = performance.now(); p.playing = on;
      refreshSong(false);
      if (!S.open && !S.toast) show(restKey(), 0);
      else applyLook();
      emit(on ? 'play' : 'pause', song());
      kick();
    }
    function changeSong(d) {
      var p = P();
      if (d < 0 && pos() > 3) { p.pos = 0; p.t0 = performance.now(); refreshSong(false); return; }
      p.i = (p.i + d + p.list.length) % p.list.length;
      p.pos = 0; p.t0 = performance.now();
      refreshSong(true);
      applyLook();
      updatePills();
      emit('song', song());
    }
    function playIndex(i) {
      var p = S.players[0];
      S.player = 0;
      if (typeof i === 'number') { p.i = ((i % 4) + 4) % 4; p.pos = 0; p.t0 = performance.now(); }
      refreshSong(true);
      setPlaying(true);
      updatePills(); applyLook();
      emit('song', song());
    }
    var lastSongKey = '';
    function refreshSong(animate) {
      var s = song(), p = P(), r = R['card-song'], rp = R['pill-play'];
      var skey = S.player + ':' + p.i;
      if (skey !== lastSongKey) {
        lastSongKey = skey;
        r.cover.innerHTML = coverSvg(s); rp.cover.innerHTML = coverSvg(s);
        r.t.textContent = s.t; r.a.textContent = s.a; rp.t.textContent = s.t;
        r.dur.textContent = durationText(s.d);
        r.prog.setAttribute('aria-valuemax', s.d);
        if (animate && !reduced.matches) [r.cover, r.t, r.a].forEach(function (n) { n.animate([{ opacity: 0, transform: 'translateY(8px)' }, { opacity: 1, transform: 'none' }], { duration: 360, easing: 'ease-out' }); });
      }
      r.toggle.innerHTML = ico(p.playing ? 'pause' : 'play', 23);
      r.toggle.setAttribute('aria-label', p.playing ? 'Pause' : 'Play');
      r.players.querySelectorAll('button').forEach(function (b) {
        var i = +b.getAttribute('data-p'), size = i === S.player ? 28 : 19;
        b.style.width = b.style.height = size + 'px';
        b.setAttribute('aria-label', 'Control ' + S.players[i].name);
        b.setAttribute('aria-pressed', i === S.player ? 'true' : 'false');
      });
      drawProgress();
    }
    function drawProgress() {
      var s = song(), r = R['card-song'];
      var t = seeking !== null ? seeking * s.d : pos();
      var x = 256 * clamp(t / s.d, 0, 1);
      r.knob.setAttribute('x', (x - 2).toFixed(1));
      var restX = x + 6;
      r.rest.setAttribute('x', restX.toFixed(1));
      r.rest.setAttribute('width', Math.max(0, 256 - restX).toFixed(1));
      var to = x - 6, d = '';
      if (to > 0) {
        var steps = Math.ceil(to / 1.5);
        for (var i = 0; i <= steps; i++) {
          var px = to * i / Math.max(1, steps);
          var ends = smooth(Math.min(px, to - px) / 14);
          var py = 12 + 3.2 * waveH * ends * Math.sin((px - phase) / 24 * Math.PI * 2);
          d += (i ? 'L' : 'M') + px.toFixed(1) + ' ' + py.toFixed(2);
        }
      }
      r.wave.setAttribute('d', d);
      r.pos.textContent = durationText(t);
      r.prog.setAttribute('aria-valuenow', Math.floor(t));
      r.prog.setAttribute('aria-valuetext', durationText(t) + ' of ' + durationText(s.d));
    }

    /* ---------- call ---------- */
    function startCall(name) {
      S.call = { name: name || 'Maria', muted: false };
      R['card-call'].name.textContent = S.call.name;
      refreshCall();
      updatePills();
      renderDots();
      emit('call', S.call);
      open('call');
    }
    function endCall() {
      if (!S.call) return;
      S.call = null;
      if (cur === 'card-call') { S.last = 'song'; if (S.open) open('song'); }
      if (S.last === 'call') S.last = 'song';
      updatePills(); renderDots();
      emit('callend');
    }
    function refreshCall() {
      if (!S.call) return;
      var r = R['card-call'], m = S.call.muted;
      r.status.textContent = m ? 'Microphone muted in Windows' : 'In a call';
      r.mic.innerHTML = ico(m ? 'micoff' : 'mic', 17);
      r.mic.classList.toggle('on', m);
      r.mic.setAttribute('aria-pressed', m ? 'true' : 'false');
      r.meter.classList.toggle('muted', m);
      refreshVolumes();
    }

    /* ---------- mixer ---------- */
    function refreshVolumes() {
      var all = wi.querySelectorAll('input[data-app]');
      all.forEach(function (inp) {
        var a = S.apps[+inp.getAttribute('data-app')], v = Math.round(a.v * 100);
        if (+inp.value !== v) inp.value = v;
        inp.style.setProperty('--v', v + '%');
        inp.classList.toggle('muted', a.m);
        inp.setAttribute('aria-valuetext', v + '%' + (a.m ? ', muted' : ''));
      });
      S.apps.forEach(function (a, i) {
        wi.querySelectorAll('[data-pct="' + i + '"]').forEach(function (n) { n.textContent = Math.round(a.v * 100) + '%'; n.classList.toggle('muted', a.m); });
        wi.querySelectorAll('button[data-mute="' + i + '"]').forEach(function (b) { b.innerHTML = ico(a.m ? 'mute' : 'vol', 14, 1.5); b.setAttribute('aria-pressed', a.m ? 'true' : 'false'); b.style.color = a.m ? 'var(--dim)' : ''; });
      });
      var rc = R['card-call'];
      rc.volp.textContent = Math.round(S.apps[0].v * 100) + '%';
      rc.volp.classList.toggle('muted', S.apps[0].m);
      var rm = R['card-mixer'];
      rm.outi.innerHTML = ico(S.out === 0 ? 'headphones' : 'speaker', 14, 1.5);
      rm.outn.textContent = S.outputs[S.out];
      rm.outc.innerHTML = ico(S.choosing ? 'chevup' : 'chev', 12, 1.8);
      rm.out.setAttribute('aria-expanded', S.choosing ? 'true' : 'false');
      rm.out.setAttribute('aria-label', 'Sound output: ' + S.outputs[S.out]);
      rm.apps.hidden = S.choosing; rm.outs.hidden = !S.choosing;
      rm.outs.querySelectorAll('button').forEach(function (b) {
        var i = +b.getAttribute('data-out');
        b.setAttribute('aria-checked', i === S.out ? 'true' : 'false');
        b.querySelector('[data-chk]').innerHTML = i === S.out ? ico('check', 13, 2) : '';
        b.style.fontWeight = i === S.out ? '600' : '400';
      });
    }

    /* ---------- timer ---------- */
    function timerRemaining() {
      var t = S.timer;
      if (t.state === 'run') return Math.max(0, (t.end - Date.now()) / 1000);
      if (t.state === 'pause') return t.left;
      return t.len;
    }
    function stopwatchTime() { var t = S.timer; return t.swAcc + (t.state === 'run' ? (Date.now() - t.sw0) / 1000 : 0); }
    function timerText() { return S.timer.mode === 'stopwatch' ? durationText(stopwatchTime()) : durationText(Math.ceil(timerRemaining() - 0.001)); }
    function timerPillText() { return S.timer.state === 'idle' ? '' : timerText(); }
    function timerStart() {
      var t = S.timer;
      if (t.mode === 'timer') { t.end = Date.now() + (t.state === 'pause' ? t.left : t.len) * 1000; }
      else { t.sw0 = Date.now(); }
      var fresh = t.state === 'idle';
      t.state = 'run';
      if (fresh) emit('timerstart', t.mode === 'timer' ? t.len : 0);
      refreshTimer(); updatePills();
    }
    function timerPause() {
      var t = S.timer;
      if (t.mode === 'timer') t.left = timerRemaining(); else t.swAcc = stopwatchTime();
      t.state = 'pause';
      refreshTimer(); updatePills();
    }
    function timerReset() { var t = S.timer; t.state = 'idle'; t.swAcc = 0; refreshTimer(); updatePills(); }
    function setTimer(seconds, start) {
      var t = S.timer;
      t.mode = 'timer'; t.len = Math.max(1, Math.round(seconds)); t.state = 'idle';
      if (start !== false) timerStart(); else { refreshTimer(); updatePills(); }
    }
    function timerDone() {
      var t = S.timer, len = t.len;
      t.state = 'idle';
      refreshTimer(); updatePills();
      notify({ app: 'Timer', title: "Time's up", body: (len < 60 ? len + ' sec' : Math.round(len / 60) + ' min') + ' timer finished' }, 'timeup');
      emit('timerdone', len);
    }
    function refreshTimer() {
      var t = S.timer, r = R['card-timer'], sw = t.mode === 'stopwatch', started = t.state !== 'idle';
      r.big.textContent = timerText();
      r.mt.classList.toggle('on', !sw); r.ms.classList.toggle('on', sw);
      r.mt.setAttribute('aria-pressed', !sw ? 'true' : 'false'); r.ms.setAttribute('aria-pressed', sw ? 'true' : 'false');
      var choose = !sw && !started;
      r.minus.hidden = r.plus.hidden = r.presets.hidden = !choose;
      r.presets.querySelectorAll('button').forEach(function (b) { var on = t.len === +b.getAttribute('data-min') * 60; b.classList.toggle('on', on); b.setAttribute('aria-pressed', on ? 'true' : 'false'); });
      r.track.hidden = !( !sw && started);
      r.fill.style.transform = 'scaleX(' + (t.len ? timerRemaining() / t.len : 0).toFixed(4) + ')';
      r.reset.hidden = !started;
      r.go.textContent = t.state === 'run' ? 'Pause' : started ? 'Resume' : 'Start';
      r.go.style.left = (started ? 194 : 140) + 'px';
    }

    /* ---------- other cards ---------- */
    var lastDay = '';
    function refreshClockish() {
      var d = new Date(), r = R['card-clock'];
      r.time.textContent = timeText(d);
      r.date.textContent = d.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' });
      var dayKey = d.toDateString();
      if (dayKey === lastDay) return;
      lastDay = dayKey;
      var c = R['card-calendar'];
      c.wd.textContent = d.toLocaleDateString([], { weekday: 'long' });
      c.day.textContent = d.getDate();
      c.month.textContent = d.toLocaleDateString([], { month: 'long', year: 'numeric' });
      var html = '', monday = new Date(2023, 0, 2);
      for (var i = 0; i < 7; i++) { var wd = new Date(monday); wd.setDate(2 + i); html += '<span class="h">' + wd.toLocaleDateString([], { weekday: 'short' }) + '</span>'; }
      var first = new Date(d.getFullYear(), d.getMonth(), 1), offset = (first.getDay() + 6) % 7;
      var days = new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();
      for (i = 0; i < offset; i++) html += '<span></span>';
      for (i = 1; i <= days; i++) html += i === d.getDate() ? '<span class="today" aria-current="date">' + i + '</span>' : '<span>' + i + '</span>';
      c.cal.innerHTML = html;
      refreshWeather();
    }
    function refreshWeather() {
      var w = WEATHER[S.weather] || WEATHER.partly, r = R['card-weather'], d = new Date();
      r.icon.innerHTML = weatherIcon(S.weather, 48);
      r.temp.textContent = w.t + '\u00b0';
      r.words.textContent = w.w;
      r.details.textContent = 'Feels ' + w.f + '\u00b0, wind ' + Math.round(S.wind) + ' km/h';
      var html = '';
      for (var i = 0; i < 5; i++) {
        var day = new Date(d); day.setDate(d.getDate() + i);
        html += '<div><span class="dim" style="font-size:11.5px">' + day.toLocaleDateString([], { weekday: 'short' }) + '</span>' + weatherIcon(w.days[i], 20) + '<span><b>' + w.hi[i] + '\u00b0</b> <span class="lo">' + w.lo[i] + '\u00b0</span></span></div>';
      }
      r.days.innerHTML = html;
      r.days.setAttribute('aria-label', 'Sample forecast');
    }
    function speed(b) { var k = b / 1024; return k < 1000 ? Math.round(k) + ' KB/s' : (k / 1024).toFixed(1) + ' MB/s'; }
    function refreshSystem() {
      var r = views['card-system'].el;
      ['cpu', 'gpu', 'mem'].forEach(function (k) {
        r.querySelector('[data-s="' + k + '"]').style.transform = 'scaleX(' + S.sys[k].toFixed(3) + ')';
        r.querySelector('[data-p="' + k + '"]').textContent = Math.round(S.sys[k] * 100) + '%';
      });
      R['card-system'].down.textContent = speed(S.sys.down);
      R['card-system'].up.textContent = speed(S.sys.up);
    }
    function driftSystem() {
      var s = S.sys, n = function (v, lo, hi, step) { return clamp(v + (Math.random() - 0.5) * step, lo, hi); };
      s.cpu = n(s.cpu, 0.08, 0.6, 0.08); s.gpu = n(s.gpu, 0.1, 0.7, 0.06); s.mem = n(s.mem, 0.48, 0.58, 0.01);
      s.down = clamp(s.down * (0.75 + Math.random() * 0.5), 200 * 1024, 40 * 1048576);
      s.up = clamp(s.up * (0.75 + Math.random() * 0.5), 30 * 1024, 4 * 1048576);
    }
    function refreshClockBg() {
      var pic = R['card-clock'].pic;
      if (S.clockBg === 'picture') {
        pic.style.display = 'block';
        if (!pic.firstChild) pic.innerHTML = '<svg viewBox="0 0 380 188" width="380" height="188" preserveAspectRatio="xMidYMid slice" aria-hidden="true"><defs><linearGradient id="wisky' + uid + '" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#f7a35c"/><stop offset=".6" stop-color="#e2616a"/><stop offset="1" stop-color="#5a3a7a"/></linearGradient></defs><rect width="380" height="188" fill="url(#wisky' + uid + ')"/><circle cx="270" cy="112" r="34" fill="#ffd36e"/><path d="M0 120q60-30 120-8t110-20 150 16v80H0z" fill="#3d2a5c"/><path d="M0 146q95-18 190 0t190-6v48H0z" fill="#1f3f6b"/><rect width="380" height="188" fill="#000" opacity=".38"/></svg>';
      } else pic.style.display = 'none';
    }
    function refreshCard(id) {
      if (id === 'song') refreshSong(false);
      else if (id === 'call') refreshCall();
      else if (id === 'clock' || id === 'calendar') { refreshClockish(); refreshClockBg(); }
      else if (id === 'timer') refreshTimer();
      else if (id === 'weather') refreshWeather();
      else if (id === 'mixer') refreshVolumes();
      else if (id === 'system') refreshSystem();
    }

    /* ---------- placement on the stage ---------- */
    var stageW = stage.clientWidth || 400, stageH = stage.clientHeight || 240, scale = 1;
    var home = { fx: opts.x == null ? 0.5 : opts.x, top: opts.top == null ? 8 : opts.top };
    var cx = null, top = home.top, moved = false;
    function place() {
      scale = Math.min(1, (stageW - 16) / CARD_W);
      if (!moved || cx === null) { cx = stageW * home.fx; top = home.top; }
      var half = CARD_W / 2 * scale;
      cx = clamp(cx, Math.min(half + 4, stageW / 2), Math.max(stageW - half - 4, stageW / 2));
      top = clamp(top, 0, Math.max(0, stageH - CARD_H * scale - 4));
      posEl.style.transform = 'translate(' + (cx - BOX_W / 2 * scale).toFixed(1) + 'px,' + top.toFixed(1) + 'px) scale(' + scale.toFixed(4) + ')';
    }
    if (window.ResizeObserver) new ResizeObserver(function (e) { var r = e[0].contentRect; stageW = r.width; stageH = r.height; place(); }).observe(stage);
    else window.addEventListener('resize', function () { stageW = stage.clientWidth; stageH = stage.clientHeight; place(); });
    if (window.IntersectionObserver) new IntersectionObserver(function (e) { visible = e[0].isIntersecting; if (visible) kick(); }).observe(stage);
    document.addEventListener('visibilitychange', function () { if (!document.hidden) { updatePills(); kick(); } });

    /* ---------- frame loop ---------- */
    var raf = 0, lastT = 0, barClock = 0;
    function kick() { if (!raf && visible && !document.hidden) { lastT = 0; raf = requestAnimationFrame(frame); } }
    function frame(t) {
      raf = 0;
      var dt = lastT ? Math.min(0.05, (t - lastT) / 1000) : 1 / 60;
      lastT = t;
      var busy = stepAll(dt);
      render();
      if (busy && visible && !document.hidden) raf = requestAnimationFrame(frame);
    }
    function stepAll(dt) {
      var still = reduced.matches, busy = false;
      var size = cur ? sizeOf(cur) : [120, PILL_H];
      if (still) { W.v = size[0]; H.v = size[1]; W.vel = H.vel = 0; }
      else { busy = W.step(size[0], dt) | H.step(size[1], dt) || busy; }
      if (vt < 1) { vt = Math.min(1, vt + dt / (still ? 0.15 : FADE)); busy = true; }
      var playing = P().playing;
      var songShown = cur === 'card-song' || prev === 'card-song' && vt < 1;
      var barsShown = cur === 'pill-play' || songShown;
      if (barsShown && !still) {
        barClock -= dt;
        if (barClock <= 0) { barClock = 0.11; for (var i = 0; i < 5; i++) targets[i] = playing ? 0.25 + Math.random() * 0.75 : 0; }
        for (i = 0; i < 5; i++) levels[i] += (targets[i] - levels[i]) * Math.min(1, dt * 14);
        busy = true;
      }
      var wTarget = playing && !still ? 1 : 0;
      if (Math.abs(waveH - wTarget) > 0.001) { waveH += (wTarget - waveH) * Math.min(1, dt * 5); busy = true; } else waveH = wTarget;
      if (songShown && waveH > 0) { phase += dt * 22; busy = true; }
      if (S.call && (cur === 'card-call') && !S.call.muted && !still) {
        meterClock -= dt; speakSwitch -= dt;
        if (speakSwitch <= 0) { speaking = !speaking; speakSwitch = speaking ? 1 + Math.random() * 2 : 0.4 + Math.random() * 1.2; }
        if (meterClock <= 0) { meterClock = 0.07; meterLv.shift(); meterLv.push(speaking ? 0.15 + Math.random() * 0.85 : Math.random() * 0.08); }
        busy = true;
      }
      return busy;
    }
    function render() {
      var w = W.v, h = H.v, r = Math.min(h / 2, MAX_R), L = (BOX_W - w) / 2, B = BOX_H - h;
      wi.style.clipPath = 'inset(0px ' + L.toFixed(2) + 'px ' + B.toFixed(2) + 'px ' + L.toFixed(2) + 'px round ' + r.toFixed(2) + 'px)';
      edge.setAttribute('x', (L + 0.5).toFixed(2)); edge.setAttribute('y', '0.5');
      edge.setAttribute('width', Math.max(0, w - 1).toFixed(2)); edge.setAttribute('height', Math.max(0, h - 1).toFixed(2));
      edge.setAttribute('rx', Math.max(0, r - 0.5).toFixed(2));
      ring.setAttribute('x', (L - 3).toFixed(2)); ring.setAttribute('y', '-3');
      ring.setAttribute('width', (w + 6).toFixed(2)); ring.setAttribute('height', (h + 6).toFixed(2)); ring.setAttribute('rx', (r + 3).toFixed(2));

      var still = reduced.matches, s = smooth(vt);
      var arriving = smooth((vt - 0.28) / 0.72);
      if (prev && views[prev]) {
        var pe = views[prev].el;
        if (vt < GONE && prev !== cur) {
          pe.hidden = false;
          pe.style.opacity = (1 - smooth(vt / GONE)).toFixed(3);
          pe.style.transform = still ? '' : 'translateX(' + (-slide * TRAVEL * s).toFixed(2) + 'px)';
        } else pe.hidden = true;
      }
      if (cur) {
        var ce = views[cur].el;
        ce.style.opacity = vt >= 1 ? '' : arriving.toFixed(3);
        ce.style.transform = still || vt >= 1 ? '' : 'translateX(' + (slide * TRAVEL * (1 - s)).toFixed(2) + 'px)';
      }
      var dotOp = isCard(cur) ? (isCard(prev) && vt < 1 ? 1 : arriving) : (isCard(prev) && vt < GONE ? 1 - smooth(vt / GONE) : 0);
      dots.style.opacity = dotOp.toFixed(3);
      dots.style.visibility = dotOp > 0.01 ? 'visible' : 'hidden';

      var barSets = [R['pill-play'].bars, R['card-song'].bars];
      for (var j = 0; j < 2; j++) {
        var hh = j ? 22 : 16, kids = barSets[j].children;
        for (var i = 0; i < 5; i++) kids[i].style.transform = 'scaleY(' + ((3 + levels[i] * (hh - 3)) / hh).toFixed(3) + ')';
      }
      if (cur === 'card-song' || prev === 'card-song') drawProgress();
      if (cur === 'card-call' && S.call) {
        var m = R['card-call'].meter.children;
        for (i = 0; i < 36; i++) m[i].style.transform = 'scaleY(' + ((4 + meterLv[i] * 32) / 36).toFixed(3) + ')';
      }
    }

    /* ---------- ticks: clock, song position, timer, system ---------- */
    var tickN = 0;
    setInterval(function () {
      tickN++;
      var p = P();
      if (p.playing && pos() >= song().d - 0.05) changeSong(1);
      if (S.timer.state === 'run' && S.timer.mode === 'timer' && timerRemaining() <= 0) timerDone();
      if (document.hidden) return;
      if (tickN % 6 === 0) { driftSystem(); if (cur === 'card-system') refreshSystem(); }
      if (tickN % 2 === 0) {
        updatePills();
        if (cur === 'card-clock' || cur === 'card-calendar') refreshClockish();
        if (cur === 'card-song' && !raf) drawProgress();
      }
      if (cur === 'card-timer') refreshTimer();
    }, 250);

    /* ---------- sound (off until the visitor turns it on) ---------- */
    var audio = null;
    function beep(freq, times) {
      if (!S.sound) return;
      try {
        audio = audio || new (window.AudioContext || window.webkitAudioContext)();
        for (var i = 0; i < times; i++) {
          var o = audio.createOscillator(), g = audio.createGain(), t = audio.currentTime + i * 0.28;
          o.frequency.value = freq; o.type = 'sine';
          g.gain.setValueAtTime(0.0001, t); g.gain.exponentialRampToValueAtTime(0.12, t + 0.02); g.gain.exponentialRampToValueAtTime(0.0001, t + 0.22);
          o.connect(g); g.connect(audio.destination); o.start(t); o.stop(t + 0.24);
        }
      } catch (e) { /* no audio, no problem */ }
    }

    function say(text) { live.textContent = ''; setTimeout(function () { live.textContent = text; }, 30); }
    function touched() { S.lastInput = Date.now(); emit('input'); }

    /* ---------- input ---------- */
    var hoverTimer = 0, leaveTimer = 0, drag = null, suppressClick = false, pressing = false;
    wi.addEventListener('pointerenter', function (e) {
      if (e.pointerType === 'touch') return;
      S.hover = true; touched();
      clearTimeout(leaveTimer);
      if (!S.open && !S.toast && !drag) hoverTimer = setTimeout(function () { open(null, true); }, HOVER_DELAY);
    });
    wi.addEventListener('pointerleave', function (e) {
      if (e.pointerType === 'touch') return;
      S.hover = false;
      clearTimeout(hoverTimer);
      var a = document.activeElement, keyboardInside = a !== wi && wi.contains(a) && a.matches(':focus-visible');
      if (S.open && !S.keepOpen && !menuOpen() && !drag && seeking === null && !keyboardInside) leaveTimer = setTimeout(close, LEAVE_DELAY);
    });

    wi.addEventListener('pointerdown', function (e) {
      touched();
      if (e.button !== 0) return;
      var control = e.target.closest('button, input, [role="slider"]');
      if (control) return;
      drag = { id: e.pointerId, x: e.clientX, y: e.clientY, cx: cx, top: top, moving: false, touch: e.pointerType === 'touch', swipe: e.pointerType === 'touch' && S.open };
      pressing = true;
      try { wi.setPointerCapture(e.pointerId); } catch (err) { /* ignore */ }
    });
    wi.addEventListener('pointermove', function (e) {
      if (!drag || e.pointerId !== drag.id) return;
      var dx = e.clientX - drag.x, dy = e.clientY - drag.y;
      if (drag.swipe) return;
      if (!drag.moving) {
        if (Math.max(Math.abs(dx), Math.abs(dy)) < 6) return;
        drag.moving = true;
        clearTimeout(hoverTimer);
        wi.classList.add('dragging');
        if (S.open) close();
      }
      moved = true;
      cx = drag.cx + dx; top = drag.top + dy;
      place();
    });
    function endDrag(e) {
      if (!drag || (e && e.pointerId !== drag.id)) return;
      var d = drag; drag = null; pressing = false;
      wi.classList.remove('dragging');
      if (pendingDirect) setTimeout(function () { if (pendingDirect) direct(pendingDirect.card); }, 0);
      if (d.moving) { suppressClick = true; setTimeout(function () { suppressClick = false; }, 0); say('Island moved'); emit('move', { x: cx, y: top }); return; }
      if (e && e.type === 'pointerup' && d.swipe) {
        var dx = e.clientX - d.x, dy = e.clientY - d.y;
        if (Math.abs(dx) > 40 && Math.abs(dx) > Math.abs(dy)) { stepCard(dx < 0 ? 1 : -1, true); suppressClick = true; setTimeout(function () { suppressClick = false; }, 0); }
      }
    }
    wi.addEventListener('pointerup', endDrag);
    wi.addEventListener('pointercancel', function (e) { if (drag && e.pointerId === drag.id) { drag = null; pressing = false; wi.classList.remove('dragging'); } });
    wi.addEventListener('lostpointercapture', function (e) { if (drag && e.pointerId === drag.id && drag.moving) endDrag(null); });

    wi.addEventListener('click', function (e) {
      if (suppressClick) { e.stopPropagation(); return; }
      var t = e.target.closest('button, [data-tab]');
      if (cur === 'toast' && !t) {
        var n = S.toast && S.toast.n;
        dropToast(false);
        emit('opennotice', n);
        return;
      }
      if (!t) {
        if (!S.open) open(null, true);
        return;
      }
      act(t);
    });

    function act(b) {
      touched();
      var r = b.getAttribute('data-r'), tab = b.getAttribute('data-tab');
      if (tab) return open(tab, true);
      if (b.hasAttribute('data-p')) { S.players[S.player].pos = pos(); S.players[S.player].t0 = performance.now(); S.player = +b.getAttribute('data-p'); S.players[S.player].t0 = performance.now(); refreshSong(true); applyLook(); updatePills(); if (!S.open) show(restKey(), 0); emit('song', song()); return; }
      if (b.hasAttribute('data-min')) { S.timer.len = +b.getAttribute('data-min') * 60; return refreshTimer(); }
      if (b.hasAttribute('data-mute')) { var a = S.apps[+b.getAttribute('data-mute')]; a.m = !a.m; return refreshVolumes(); }
      if (b.hasAttribute('data-out')) { S.out = +b.getAttribute('data-out'); S.choosing = false; refreshVolumes(); R['card-mixer'].out.focus({ preventScroll: true }); say('Sound output: ' + S.outputs[S.out]); return; }
      switch (r) {
        case 'toggle': return setPlaying(!P().playing);
        case 'prev': return changeSong(-1);
        case 'next': return changeSong(1);
        case 'mic': S.call.muted = !S.call.muted; refreshCall(); emit('mute', S.call.muted); return;
        case 'openc': emit('opencall', S.call); R['card-call'].status.textContent = 'Opens the call app'; setTimeout(refreshCall, 1600); return;
        case 'mt': if (S.timer.state === 'idle' || S.timer.mode !== 'timer') { S.timer.mode = 'timer'; S.timer.state = 'idle'; updatePills(); } return refreshTimer();
        case 'ms': if (S.timer.mode !== 'stopwatch') { S.timer.mode = 'stopwatch'; S.timer.state = 'idle'; S.timer.swAcc = 0; updatePills(); } return refreshTimer();
        case 'minus': S.timer.len = Math.max(60, Math.floor(S.timer.len / 60) * 60 - 60); return refreshTimer();
        case 'plus': S.timer.len = Math.min(5940, Math.floor(S.timer.len / 60) * 60 + 60); return refreshTimer();
        case 'go': return S.timer.state === 'run' ? timerPause() : timerStart();
        case 'reset': return timerReset();
        case 'out': S.choosing = !S.choosing; refreshVolumes(); if (S.choosing) { var f = R['card-mixer'].outs.querySelector('button'); if (f) f.focus({ preventScroll: true }); } return;
        case 'close': dropToast(false); return;
      }
    }

    wi.addEventListener('input', function (e) {
      var inp = e.target;
      if (!inp.hasAttribute('data-app')) return;
      touched();
      var a = S.apps[+inp.getAttribute('data-app')];
      a.v = inp.value / 100;
      if (a.m && a.v > 0) a.m = false;
      refreshVolumes();
    });

    // progress: drag the | handle to seek
    var prog = R['card-song'].prog;
    function seekAt(e) { var rc = prog.getBoundingClientRect(); seeking = clamp((e.clientX - rc.left - 8 * scale) / (256 * scale), 0, 1); drawProgress(); }
    prog.addEventListener('pointerdown', function (e) {
      if (e.button !== 0) return;
      touched();
      e.stopPropagation();
      prog.setPointerCapture(e.pointerId);
      prog.classList.add('seek');
      seekAt(e);
    });
    prog.addEventListener('pointermove', function (e) { if (seeking !== null && prog.hasPointerCapture(e.pointerId)) seekAt(e); });
    function commitSeek() {
      if (seeking === null) return;
      var p = P(); p.pos = seeking * song().d; p.t0 = performance.now();
      seeking = null; prog.classList.remove('seek'); drawProgress();
      if (pendingDirect) direct(pendingDirect.card);
    }
    prog.addEventListener('pointerup', commitSeek);
    prog.addEventListener('lostpointercapture', commitSeek);
    prog.addEventListener('keydown', function (e) {
      var step = { ArrowRight: 5, ArrowUp: 5, ArrowLeft: -5, ArrowDown: -5, PageUp: 15, PageDown: -15 }[e.key];
      var p = P();
      if (step) { p.pos = clamp(pos() + step, 0, song().d - 1); }
      else if (e.key === 'Home') p.pos = 0;
      else if (e.key === 'End') p.pos = song().d - 1;
      else return;
      e.preventDefault(); e.stopPropagation(); touched();
      p.t0 = performance.now(); drawProgress();
    });

    // The wheel changes cards only if the pointer moved over the island since the page last
    // scrolled, so a pointer that just rests there while the page scrolls never gets stuck.
    // Browsers send still pointer events after a scroll, so a move counts only if it really moved,
    // and arriving on the island counts only if the page wasn't just scrolling under the pointer.
    var wheelAcc = 0, wheelAt = 0, wheelIdle = 0, wheelArmed = false, scrolledAt = 0;
    wi.addEventListener('pointermove', function (e) { if (e.movementX || e.movementY) wheelArmed = true; });
    wi.addEventListener('pointerenter', function () { if (performance.now() - scrolledAt > 300) wheelArmed = true; });
    window.addEventListener('scroll', function () { wheelArmed = false; scrolledAt = performance.now(); }, { passive: true });
    wi.addEventListener('wheel', function (e) {
      if (!S.open || !isCard(cur) || !wheelArmed) return;
      e.preventDefault();
      touched();
      var d = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
      if (e.deltaMode === 1) d *= 16;
      wheelAcc += d;
      clearTimeout(wheelIdle); wheelIdle = setTimeout(function () { wheelAcc = 0; }, 200);
      var t = performance.now();
      if (Math.abs(wheelAcc) >= 40 && t - wheelAt > 220) { stepCard(wheelAcc > 0 ? 1 : -1, true); wheelAcc = 0; wheelAt = t; }
    }, { passive: false });

    wi.addEventListener('keydown', function (e) {
      var tg = e.target, field = tg.matches('input, [role="slider"]');
      if (e.key === 'Escape') {
        if (S.choosing) { S.choosing = false; refreshVolumes(); R['card-mixer'].out.focus(); e.preventDefault(); return; }
        touched();
        if (S.toast) dropToast(false); else close();
        wi.focus({ preventScroll: true }); e.preventDefault(); return;
      }
      if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
        e.preventDefault(); var rc = wi.getBoundingClientRect(); openMenu(rc.left + rc.width / 2, rc.top + 40 * scale); return;
      }
      if (tg === wi && (e.key === 'Enter' || e.key === ' ')) {
        e.preventDefault(); touched();
        if (cur === 'toast') { var n = S.toast && S.toast.n; dropToast(false); emit('opennotice', n); }
        else if (!S.open) open(null, true);
        return;
      }
      if (field) return;
      if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
        e.preventDefault(); touched();
        stepCard(e.key === 'ArrowRight' ? 1 : -1, true);
      }
    });
    wi.addEventListener('focus', function () { if (wi.matches(':focus-visible')) posEl.classList.add('kbd'); });
    wi.addEventListener('blur', function () { posEl.classList.remove('kbd'); });
    wi.addEventListener('focusout', function (e) {
      var to = e.relatedTarget;
      if (to && (wi.contains(to) || menu.contains(to))) return;
      if (S.open && !S.keepOpen && !S.hover) close();
    });
    document.addEventListener('pointerdown', function (e) {
      if (!S.open || S.keepOpen) return;
      if (wi.contains(e.target) || menu.contains(e.target) || (e.target.closest && e.target.closest('[data-wi-keep]'))) return;
      if (e.pointerType === 'touch' || !S.hover) close();
    });

    /* ---------- right-click menu ---------- */
    var menu = document.createElement('div');
    menu.className = 'wi-menu'; menu.hidden = true;
    menu.setAttribute('role', 'menu'); menu.setAttribute('aria-label', 'Windyisle menu');
    menu.innerHTML =
      '<p aria-hidden="true">Theme</p>' +
      '<button role="menuitemradio" data-m="theme:solid">Solid color</button>' +
      '<button role="menuitemradio" data-m="theme:gradient">Gradient</button>' +
      '<button role="menuitemradio" data-m="theme:wallpaper">Follow wallpaper</button>' +
      '<hr><p aria-hidden="true">Clock background</p>' +
      '<button role="menuitemradio" data-m="clock:theme">Match theme</button>' +
      '<button role="menuitemradio" data-m="clock:color">Night blue</button>' +
      '<button role="menuitemradio" data-m="clock:picture">Picture</button>' +
      '<hr>' +
      '<button role="menuitemcheckbox" data-m="keep">Keep it open</button>' +
      '<button role="menuitemcheckbox" data-m="sound">Sound</button>' +
      '<button role="menuitem" data-m="reset">Reset position</button>';
    document.body.appendChild(menu);
    var menuItems = [].slice.call(menu.querySelectorAll('button'));
    function menuOpen() { return !menu.hidden; }
    function syncMenu() {
      menuItems.forEach(function (b) {
        var m = b.getAttribute('data-m'), on = null;
        if (m.indexOf('theme:') === 0) on = S.theme === m.slice(6);
        else if (m.indexOf('clock:') === 0) on = S.clockBg === m.slice(6);
        else if (m === 'keep') on = S.keepOpen;
        else if (m === 'sound') on = S.sound;
        if (on !== null) b.setAttribute('aria-checked', on ? 'true' : 'false');
      });
    }
    function openMenu(x, y) {
      touched();
      syncMenu();
      menu.hidden = false;
      var w = menu.offsetWidth, h = menu.offsetHeight;
      menu.style.left = clamp(x, 4, window.innerWidth - w - 4) + 'px';
      menu.style.top = clamp(y, 4, window.innerHeight - h - 4) + 'px';
      menuItems[0].focus({ preventScroll: true });
    }
    function closeMenu(refocus) { if (menu.hidden) return; menu.hidden = true; if (refocus) wi.focus({ preventScroll: true }); }
    wi.addEventListener('contextmenu', function (e) { e.preventDefault(); clearTimeout(leaveTimer); openMenu(e.clientX, e.clientY); });
    menu.addEventListener('click', function (e) {
      var b = e.target.closest('button'); if (!b) return;
      var m = b.getAttribute('data-m');
      if (m.indexOf('theme:') === 0) setTheme(m.slice(6));
      else if (m.indexOf('clock:') === 0) { S.clockBg = m.slice(6); refreshClockBg(); applyLook(); if (S.clockBg !== 'theme') open('clock', true); }
      else if (m === 'keep') S.keepOpen = !S.keepOpen;
      else if (m === 'sound') { S.sound = !S.sound; if (S.sound) beep(660, 1); }
      else if (m === 'reset') { moved = false; place(); say('Island back in its place'); }
      closeMenu(true);
    });
    menu.addEventListener('keydown', function (e) {
      var i = menuItems.indexOf(document.activeElement);
      if (e.key === 'ArrowDown') i = (i + 1) % menuItems.length;
      else if (e.key === 'ArrowUp') i = (i - 1 + menuItems.length) % menuItems.length;
      else if (e.key === 'Home') i = 0;
      else if (e.key === 'End') i = menuItems.length - 1;
      else if (e.key === 'Escape') { e.preventDefault(); return closeMenu(true); }
      else if (e.key === 'Tab') { e.preventDefault(); return closeMenu(true); }
      else return;
      e.preventDefault(); menuItems[i].focus();
    });
    document.addEventListener('pointerdown', function (e) { if (!menu.hidden && !menu.contains(e.target)) closeMenu(false); }, true);
    window.addEventListener('blur', function () { closeMenu(false); });
    window.addEventListener('scroll', function () { closeMenu(false); }, { passive: true });

    var pendingDirect = null;
    function springHome() {
      if (!reduced.matches) {
        posEl.style.transition = 'transform .5s cubic-bezier(.34,1.4,.5,1)';
        setTimeout(function () { posEl.style.transition = ''; }, 520);
      }
      moved = false; place();
    }
    function direct(card) {
      if (drag || seeking !== null) { pendingDirect = { card: card }; return; }
      pendingDirect = null;
      closeMenu(false);
      clearTimeout(hoverTimer); clearTimeout(leaveTimer);
      if (S.choosing) { S.choosing = false; refreshVolumes(); }
      if (S.toast) dropToast(true);
      if (moved) springHome();
      if (card) open(card); else close();
    }

    function setTheme(name) {
      if (['solid', 'gradient', 'wallpaper'].indexOf(name) < 0) return;
      S.theme = name; applyLook(); emit('theme', name);
    }

    /* ---------- start ---------- */
    refreshSong(false); refreshCall(); refreshVolumes(); refreshTimer(); refreshClockish(); refreshSystem(); refreshWeather();
    updatePills();
    cur = null;
    show(restKey(), 0);
    W.v = sizeOf(cur)[0];
    place();
    render();

    var api = {
      el: wi,
      open: function (card) { open(card, false); return api; },
      close: function () { close(); return api; },
      next: function () { stepCard(1, false); return api; },
      prev: function () { stepCard(-1, false); return api; },
      notify: function (n) { notify(n, 'notice'); return api; },
      setTheme: function (n) { setTheme(n); return api; },
      setWallpaper: function (c) { S.wall = c; applyLook(); return api; },
      play: function (i) { playIndex(i); return api; },
      pause: function () { setPlaying(false); return api; },
      toggle: function () { setPlaying(!P().playing); return api; },
      nextSong: function () { changeSong(1); return api; },
      prevSong: function () { changeSong(-1); return api; },
      startCall: function (name) { startCall(name); return api; },
      endCall: function () { endCall(); return api; },
      mute: function (on) { if (S.call) { S.call.muted = on == null ? !S.call.muted : !!on; refreshCall(); emit('mute', S.call.muted); } return api; },
      setTimer: function (s, start) { setTimer(s, start); return api; },
      setWeather: function (o) { if (o.cond && WEATHER[o.cond]) S.weather = o.cond; if (o.wind != null) S.wind = o.wind; refreshWeather(); return api; },
      on: on,
      userActive: function () { return S.hover || !!drag || menuOpen() || (wi.contains(document.activeElement) && document.activeElement !== document.body) || Date.now() - S.lastInput < 6000; },
      state: function () { return { open: S.open, card: S.open && isCard(cur) ? cur.slice(5) : null, playing: P().playing, song: song(), call: S.call, theme: S.theme, timer: S.timer.state }; },
      direct: function (card) { direct(card || null); return api; },
      setMotion: function (on) { forceStill = !on; kick(); return api; },
      setHome: function (fx, t) { home.fx = fx; if (t != null) home.top = t; if (!moved) place(); return api; },
      songs: SONGS.slice(0, 4)
    };
    return api;
  }

  window.Windyisle = { mount: mount, appIcon: appIcon, cover: function (i) { return coverSvg(SONGS[i]); } };
})();
