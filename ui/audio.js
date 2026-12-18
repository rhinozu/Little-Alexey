"use strict";
// One audio controller for the whole window: independent Music, Voice and SFX channels on one
// AudioContext. Everything is local (assets/audio); nothing is fetched from the network.
//
// 0.8.1: music is streamed, not decoded. 0.8.0 decoded every track to PCM with decodeAudioData:
// a 241 s stereo MP3 becomes 241 × 48 000 × 2 × 4 bytes ≈ 93 MB of float samples (Classic: the
// playing and the next track, up to ≈ 45 MB), and the buffers stayed in memory after «Музыка» was
// turned off. Now each track is fetched once as a compressed Blob (1–6 MB), played by an <audio>
// element and routed through the same Web Audio channels (gain, ducking, cross-fades). A Blob URL
// can seek even though the app's asset protocol has no byte ranges. Short sounds (voice lines, the
// completion sound) are kept compressed and decoded only for the moment they play.
(() => {
  // One sound set per theme. `gain` in dB evens loudness: music to −15 LUFS; voice lines are
  // levelled in their files (Classic −17.5 LUFS, Survival −18 LUFS); the completion sound matches
  // quest-complete (−16.5 LUFS) without clipping.
  const SETS = {
    "wow-v2": {
      music: {
        crossfade: 1.0,     // s between tracks
        tracks: [
          { url: "assets/audio/music/stormwind01-moment.mp3", start: 0.0, end: 49.6, gain: 0.0 },
          { url: "assets/audio/music/stormwind02-moment.mp3", start: 0.4, end: 30.2, gain: -1.6 },
          { url: "assets/audio/music/stormwind03-moment.mp3", start: 0.2, end: 65.6, gain: 0.2 },
        ],
      },
      voices: [1, 2, 3, 4, 5, 6].map((n) => `assets/audio/voice/greeting-0${n}.ogg`),
      voiceGain: 0,
      sfx: { url: "assets/audio/sfx/quest-complete.ogg", gain: 0, end: null, overlap: "queue" },
    },
    survival: {
      music: {
        crossfade: 2.5,     // the end of the theme fades into its own beginning
        // −19.4 LUFS; 2.9 s of silence at the start and 3.3 s at the end are skipped.
        tracks: [{ url: "assets/audio/survival/music/main-theme.mp3", start: 2.8, end: 237.9, gain: 4.4 }],
      },
      // 0.8.1: eight short spoken lines of Bob instead of all 424 reactions: Hey! · Huh? · What? ·
      // Hmm. · Come on! · Uh-oh. · Psst! · Who's there? (scripts/survival_voice_select.py;
      // design/Audio_Survival/voice_lines_0.8.1.json). Levelled in the files like the Classic greetings.
      voices: [1, 2, 3, 4, 5, 6, 7, 8].map((n) => `assets/audio/survival/voice/bob-line-0${n}.ogg`),
      voiceGain: 0,
      // −25.9 LUFS, peak −6 dBFS; its silent tail (after 8.6 s) is not played. A completion that
      // comes while it still sounds is not queued: no pile of 9-second fanfares.
      sfx: { url: "assets/audio/survival/sfx/level-up.mp3", gain: 8.0, end: 8.6, overlap: "skip" },
    },
  };
  let set = SETS["wow-v2"];
  let themeId = "wow-v2";
  const db = (value) => Math.pow(10, value / 20);
  const VOLUME = { music: 0.2, voice: 0.8, sfx: 0.7 };
  const FADE_IN = 0.8;      // s, music start and resume
  const FADE_OUT = 0.6;     // s, music off
  const DUCK = 0.55;        // music level while a voice line plays
  const SFX_GAP = 0.12;     // s between queued completion sounds
  const SFX_QUEUE_MAX = 8;  // a burst of finished items never stacks up minutes of fanfares
  const PREPARE = 4;        // s before a transition the next track is opened (fetched, seeked)
  const TICK = 200;         // ms, transition check (also driven by the element's timeupdate)
  const IDLE_RELEASE = 30;  // s a stopped track stays loaded before its memory is freed

  const Ctx = window.AudioContext || window.webkitAudioContext;
  let ctx = null;
  let channels = null;
  const listeners = new Set();
  let unlocked = false;

  function report(event, detail) {
    for (const listener of listeners) {
      try { listener(event, detail); } catch { /* a listener never breaks audio */ }
    }
  }

  function context() {
    if (ctx) return ctx;
    if (!Ctx) return null;
    try {
      ctx = new Ctx({ latencyHint: "playback" });
    } catch (error) {
      report("error", "AudioContext: " + error);
      return null;
    }
    const master = ctx.createGain();
    master.connect(ctx.destination);
    channels = {};
    for (const name of ["music", "voice", "sfx"]) {
      const gain = ctx.createGain();
      gain.gain.value = VOLUME[name];
      gain.connect(master);
      channels[name] = gain;
    }
    // Ducking stage of the music channel, separate from its on/off fades.
    channels.duck = ctx.createGain();
    channels.duck.connect(channels.music);
    ctx.addEventListener("statechange", () => report("state", ctx.state));
    return ctx;
  }

  // ---------- Short sounds: compressed bytes cached, decoded only to play ----------
  const bytes = new Map();      // url → ArrayBuffer (compressed file)
  const fetching = new Map();
  const live = new Set();       // AudioBuffers of sounds that are playing right now
  function fetchBytes(url) {
    if (bytes.has(url)) return Promise.resolve(bytes.get(url));
    if (fetching.has(url)) return fetching.get(url);
    const job = fetch(url)
      .then((response) => {
        if (!response.ok) throw new Error(url + ": " + response.status);
        return response.arrayBuffer();
      })
      .then((data) => { bytes.set(url, data); fetching.delete(url); return data; })
      .catch((error) => { fetching.delete(url); throw error; });
    fetching.set(url, job);
    return job;
  }
  async function decode(url) {
    const audio = context();
    if (!audio) throw new Error("Web Audio недоступен");
    const data = await fetchBytes(url);
    // decodeAudioData takes ownership of its argument; the cached bytes stay usable.
    return audio.decodeAudioData(data.slice(0));
  }
  /** Keeps the compressed bytes of `keep` and of nothing else of the given kind. */
  function trimBytes(urls, keep) {
    for (const url of urls) if (!keep.includes(url)) bytes.delete(url);
  }

  // Autoplay: WebView2 in Tauri allows it; if a policy still holds the context, sound starts on
  // the first click or key press. No error is shown for that.
  function unlock() {
    const audio = context();
    if (!audio) return Promise.resolve(false);
    if (audio.state === "running") { unlocked = true; return Promise.resolve(true); }
    return audio.resume().then(() => { unlocked = audio.state === "running"; return unlocked; }).catch(() => false);
  }
  function armGestureUnlock() {
    const handler = () => {
      unlock().then((ok) => {
        if (!ok) return;
        for (const type of ["pointerdown", "keydown"]) document.removeEventListener(type, handler, true);
        if (music.wanted && !music.playing()) void music.start();
      });
    };
    for (const type of ["pointerdown", "keydown"]) document.addEventListener(type, handler, true);
  }

  function ramp(param, value, seconds) {
    const now = ctx.currentTime;
    param.cancelScheduledValues(now);
    param.setValueAtTime(param.value, now);
    param.linearRampToValueAtTime(value, now + Math.max(0.01, seconds));
  }

  function waitFor(element, event, ms = 10000) {
    return new Promise((resolve, reject) => {
      const done = (ok, value) => {
        clearTimeout(timer);
        element.removeEventListener(event, onEvent);
        element.removeEventListener("error", onError);
        if (ok) resolve(value); else reject(value);
      };
      const onEvent = () => done(true);
      const onError = () => done(false, new Error("media: " + (element.error ? element.error.code + " " + element.error.message : "error")));
      const timer = setTimeout(() => done(false, new Error("media: " + event + " не дождались")), ms);
      element.addEventListener(event, onEvent);
      element.addEventListener("error", onError);
    });
  }

  // ---------- Music: playlist 01 → 02 → 03 → 01, streamed ----------
  // A deck is one track playing on a player: an <audio> element with its MediaElementAudioSourceNode
  // and gain into the duck stage. Players (at most three) are made once and reused: Chromium keeps
  // memory of every element that was connected to an AudioContext and of every load, so new
  // elements or reloads on each theme change or «Музыка» off/on would pile up. Each track plays from
  // `start` to `end` (its tail below about −42 dBFS is skipped); the next one is opened PREPARE s
  // ahead on another player and starts `crossfade` s before the end; the two cross-fade on the
  // audio clock. A player that stops keeps its track loaded for IDLE_RELEASE s, so turning music
  // back on or returning to the theme continues without a reload; after that the element is emptied
  // and the Blob revoked. Nothing of an inactive theme is fetched.
  const music = {
    wanted: false,
    switchTimer: 0,
    stopTimer: 0,
    ticker: 0,
    decks: [],            // { index, player, el, gain, end, state: "ready" | "playing" | "fading" }
    players: [],          // reusable { el, node, gain, deck, url, idle }
    pending: null,        // promise of the deck being opened for the next transition
    track: 0,             // every launch starts at 01
    position: null,       // saved position of the paused track (this session)
    generation: 0,
    blobs: new Map(),     // track url → { src, size }
    blobJobs: new Map(),

    level(index) { return db(set.music.tracks[index].gain); },

    blob(url) {
      if (this.blobs.has(url)) return Promise.resolve(this.blobs.get(url));
      if (this.blobJobs.has(url)) return this.blobJobs.get(url);
      const job = fetch(url)
        .then((response) => {
          if (!response.ok) throw new Error(url + ": " + response.status);
          return response.blob();
        })
        .then((data) => {
          const media = { src: URL.createObjectURL(data), size: data.size };
          this.blobJobs.delete(url);
          this.blobs.set(url, media);
          return media;
        })
        .catch((error) => { this.blobJobs.delete(url); throw error; });
      this.blobJobs.set(url, job);
      return job;
    },

    /** Revokes the Blobs of tracks no deck uses (all of them when `all`). */
    dropBlobs(all = false) {
      const used = new Set(all ? [] : this.players.map((player) => player.url).filter(Boolean));
      for (const [url, media] of this.blobs) {
        if (used.has(url)) continue;
        URL.revokeObjectURL(media.src);
        this.blobs.delete(url);
      }
    },

    /** Empties an idle player: frees its decoder, buffers and its hold on the Blob. */
    empty(player) {
      clearTimeout(player.idle);
      player.url = null;
      try { player.el.pause(); } catch { /* not playing */ }
      player.el.removeAttribute("src");
      try { player.el.load(); } catch { /* nothing to reset */ }
    },

    /** A free player for `url`: the one that still has it loaded, else an empty or the oldest idle one. */
    player(url) {
      let free = this.players.find((player) => !player.deck && player.url === url);
      if (free) { clearTimeout(free.idle); return { player: free, warm: true }; }
      free = this.players.find((player) => !player.deck && !player.url);
      if (!free && this.players.length < 3) {
        const el = new Audio();
        el.preload = "auto";
        const node = ctx.createMediaElementSource(el);
        const gain = ctx.createGain();
        gain.gain.value = 0;
        node.connect(gain);
        gain.connect(channels.duck);
        free = { el, node, gain, deck: null, url: null, idle: 0, since: 0 };
        el.addEventListener("timeupdate", () => { if (free.deck) this.tick(); });
        el.addEventListener("ended", () => { if (free.deck) this.ended(free.deck); });
        this.players.push(free);
      }
      if (!free) free = this.players.filter((player) => !player.deck).sort((x, y) => x.since - y.since)[0];
      if (!free) {
        // All busy (an outgoing track still fading): the oldest deck gives its player up.
        const oldest = this.decks[0];
        this.release(oldest);
        free = oldest.player;
      }
      if (free.url) this.empty(free);
      return { player: free, warm: false };
    },

    async open(index, offset, generation) {
      const track = set.music.tracks[index];
      const media = await this.blob(track.url);
      if (generation !== this.generation || !this.wanted) { this.dropBlobs(); return null; }
      const { player, warm } = this.player(track.url);
      const el = player.el;
      const deck = { index, player, el, gain: player.gain, end: track.end, state: "ready" };
      player.deck = deck;
      player.url = track.url;
      this.decks.push(deck);
      const param = player.gain.gain;
      param.cancelScheduledValues(ctx.currentTime);
      param.setValueAtTime(0, ctx.currentTime);
      try {
        if (!warm || !el.getAttribute("src")) {
          el.src = media.src;
          await waitFor(el, "loadedmetadata");
        }
        if (deck.state === "released") return null;
        if (Number.isFinite(el.duration)) deck.end = Math.min(track.end, el.duration);
        if (Math.abs(el.currentTime - offset) > 0.05) {
          el.currentTime = offset;
          if (el.seeking) await waitFor(el, "seeked");
        }
        if (deck.state === "released") return null;
        if (generation !== this.generation || !this.wanted) { this.release(deck); return null; }
      } catch (error) {
        if (deck.state === "released") return null;
        this.release(deck);
        this.empty(player);
        throw error;
      }
      return deck;
    },

    async play(deck, fadeIn) {
      await deck.el.play();
      if (deck.state === "released") return;
      const now = ctx.currentTime;
      const param = deck.gain.gain;
      param.cancelScheduledValues(now);
      param.setValueAtTime(0, now);
      param.linearRampToValueAtTime(this.level(deck.index), now + Math.max(0.02, fadeIn));
      deck.state = "playing";
      report("track", deck.index + 1);
    },

    release(deck) {
      if (!deck || deck.state === "released") return;
      this.decks = this.decks.filter((other) => other !== deck);
      deck.state = "released";
      const player = deck.player;
      if (player.deck !== deck) return;
      player.deck = null;
      const param = player.gain.gain;
      param.cancelScheduledValues(ctx.currentTime);
      param.setValueAtTime(0, ctx.currentTime);
      try { player.el.pause(); } catch { /* never started */ }
      // The track stays loaded for a while (music back on, theme switched back), then it is freed.
      player.since = Date.now();
      clearTimeout(player.idle);
      player.idle = setTimeout(() => { if (!player.deck) { this.empty(player); this.dropBlobs(); } }, IDLE_RELEASE * 1000);
    },

    /** Frees every idle player and unused Blob at once (exit). */
    flush() {
      for (const player of this.players) if (!player.deck) this.empty(player);
      this.dropBlobs();
    },

    /** The track you hear: during a cross-fade, the incoming one. */
    main() {
      const audible = this.decks.filter((deck) => deck.state === "playing");
      return audible[audible.length - 1] || null;
    },

    playing() {
      return this.decks.filter((deck) => deck.state === "playing" || deck.state === "fading").length;
    },

    where() {
      const main = this.main();
      if (main) return { track: main.index + 1, time: main.el.currentTime };
      return { track: this.track + 1, time: this.position ?? set.music.tracks[this.track].start };
    },

    /** Opens the next track ahead of its transition (fetch, metadata, seek to its start). */
    prepare(after) {
      if (this.pending) return this.pending;
      const generation = this.generation;
      const index = (after.index + 1) % set.music.tracks.length;
      this.pending = this.open(index, set.music.tracks[index].start, generation)
        .catch((error) => { report("error", "music: " + error); return null; });
      return this.pending;
    },

    async crossfade(main) {
      const generation = this.generation;
      main.state = "fading";
      const left = Math.max(0.05, main.end - main.el.currentTime);
      ramp(main.gain.gain, 0, Math.min(left, set.music.crossfade));
      setTimeout(() => { if (main.state === "fading") this.release(main); this.dropBlobs(); }, (left + 0.1) * 1000);
      const next = await this.prepare(main);
      this.pending = null;
      if (generation !== this.generation || !this.wanted) return;
      if (!next) {
        // The next track could not be opened: try it once more from scratch (an error is reported).
        const index = (main.index + 1) % set.music.tracks.length;
        void this.begin(set.music.tracks[index].start, index, set.music.crossfade);
        return;
      }
      try {
        await this.play(next, set.music.crossfade);
      } catch (error) {
        if (next.state === "released") return;
        this.release(next);
        report("error", "music: " + error);
      }
    },

    tick() {
      if (!this.wanted) return;
      const main = this.main();
      if (!main) return;
      const time = main.el.currentTime;
      const fadeAt = main.end - set.music.crossfade;
      if (time >= fadeAt - PREPARE && !this.pending && !this.decks.some((deck) => deck.state === "ready")) void this.prepare(main);
      if (time >= fadeAt) void this.crossfade(main);
    },

    ended(deck) {
      // Normally a deck is released by its cross-fade before its file ends; this covers a track
      // whose transition could not start (a failed open) so the playlist still goes on.
      const wasMain = deck.state === "playing";
      if (deck.state !== "released") this.release(deck);
      if (wasMain && this.wanted && !this.main()) {
        const index = (deck.index + 1) % set.music.tracks.length;
        void this.begin(set.music.tracks[index].start, index, FADE_IN);
      }
    },

    async begin(offset, index, fadeIn) {
      const generation = this.generation;
      let deck;
      try {
        deck = await this.open(index, offset, generation);
        if (!deck) return;
        await this.play(deck, fadeIn);
      } catch (error) {
        if (deck && deck.state === "released") return;   // halted meanwhile (theme, «Музыка» off)
        if (deck) this.release(deck);
        if (error && error.name === "NotAllowedError") { report("blocked", "music"); return; }
        report("error", "music: " + error);
        return;
      }
      if (generation !== this.generation) return;
      clearInterval(this.ticker);
      this.ticker = setInterval(() => this.tick(), TICK);
      report("music", "on");
    },

    halt() {
      this.generation += 1;
      clearInterval(this.ticker);
      this.ticker = 0;
      for (const deck of this.decks.slice()) this.release(deck);
      this.decks = [];
      this.pending = null;
    },

    async start() {
      this.wanted = true;
      clearTimeout(this.stopTimer);
      const audio = context();
      if (!audio) return;
      if (audio.state === "running") unlocked = true;
      else if (!(await unlock())) { report("blocked", "music"); return; }
      if (!this.wanted) return;
      const main = this.main() || this.decks.find((deck) => deck.state === "fading" && deck.stopping);
      if (main && main.stopping) {
        // Turned back on during the fade-out: bring the same track back up.
        main.stopping = false;
        main.state = "playing";
        ramp(main.gain.gain, this.level(main.index), FADE_IN);
        return;
      }
      if (main) return;
      this.halt();
      await this.begin(this.position ?? set.music.tracks[this.track].start, this.track, FADE_IN);
    },

    seek(seconds) {
      const main = this.main();
      if (!main || !this.wanted) return;
      const index = main.index;
      this.halt();
      void this.begin(seconds, index, 0.05);
    },

    stop(seconds = FADE_OUT) {
      this.wanted = false;
      const main = this.main();
      if (!main) { this.halt(); this.dropBlobs(); return; }
      for (const deck of this.decks) {
        if (!deck.gain) continue;
        ramp(deck.gain.gain, 0, seconds);
        if (deck === main) { deck.state = "fading"; deck.stopping = true; }
      }
      clearTimeout(this.stopTimer);
      this.stopTimer = setTimeout(() => {
        if (this.wanted) return;
        // Keep the track and position you were hearing, for this session; free everything else.
        this.track = main.index;
        this.position = Math.min(main.el.currentTime, main.end - set.music.crossfade - 0.1);
        this.halt();
        this.dropBlobs();
        report("music", "off");
      }, seconds * 1000 + 40);
    },

    stats() {
      let blobBytes = 0;
      for (const media of this.blobs.values()) blobBytes += media.size;
      return { decks: this.decks.length, players: this.players.length, loaded: this.players.filter((p) => p.url).length, blobs: this.blobs.size, blobBytes };
    },
  };

  // ---------- Voice: strict order 1→N→1 of the theme's set, a new click cuts the current line ----------
  // Only the line that plays and the next one are kept (compressed); a line is decoded when its
  // turn comes and released when it ends.
  const voice = {
    next: { "wow-v2": 0, survival: 0 },
    current: null,
    token: 0,
    async play() {
      const audio = context();
      if (!audio) return null;
      const token = ++this.token;
      this.cut();
      const theme = themeId;
      const voices = set.voices;
      const index = this.next[theme] % voices.length;
      this.next[theme] = (index + 1) % voices.length;
      if (audio.state !== "running") await unlock();
      let buffer;
      try {
        buffer = await decode(voices[index]);
      } catch (error) {
        report("error", "voice: " + error);
        return null;
      }
      if (token !== this.token || theme !== themeId) return null;   // a newer click (or theme) won meanwhile
      const following = voices[(index + 1) % voices.length];
      trimBytes(voices, [voices[index], following]);
      fetchBytes(following).catch(() => {});
      const gain = audio.createGain();
      gain.gain.value = db(set.voiceGain);
      gain.connect(channels.voice);
      const source = audio.createBufferSource();
      source.buffer = buffer;
      source.connect(gain);
      live.add(buffer);
      const line = { source, gain, index };
      this.current = line;
      ramp(channels.duck.gain, DUCK, 0.15);
      source.addEventListener("ended", () => {
        source.disconnect();
        gain.disconnect();
        live.delete(buffer);
        if (this.current === line) {
          this.current = null;
          ramp(channels.duck.gain, 1, 0.45);
        }
      });
      source.start();
      report("voice", index + 1);
      return index + 1;
    },
    cut() {
      const line = this.current;
      if (!line) return;
      this.current = null;
      // 20 ms fade avoids a click when a line is cut in the middle.
      ramp(line.gain.gain, 0, 0.02);
      try { line.source.stop(ctx.currentTime + 0.025); } catch { /* already stopped */ }
    },
  };

  // ---------- SFX: completion sound, once per saved task, never overlapping ----------
  const sfx = {
    played: new Set(),
    queue: [],
    busy: false,
    source: null,
    questComplete(taskId) {
      if (taskId == null || this.played.has(taskId)) return false;
      this.played.add(taskId);
      if (set.sfx.overlap === "skip" && (this.busy || this.queue.length)) { report("sfx-skipped", taskId); return false; }
      if (this.queue.length >= SFX_QUEUE_MAX) return false;
      this.queue.push(taskId);
      void this.drain();
      return true;
    },
    async drain() {
      if (this.busy) return;
      this.busy = true;
      try {
        while (this.queue.length) {
          const taskId = this.queue.shift();
          const audio = context();
          if (!audio) break;
          if (audio.state !== "running" && !(await unlock())) { this.queue.length = 0; break; }
          const sound = set.sfx;
          let buffer;
          try {
            buffer = await decode(sound.url);
          } catch (error) {
            report("error", "sfx: " + error);
            break;
          }
          await new Promise((resolve) => {
            const source = audio.createBufferSource();
            const gain = audio.createGain();
            gain.gain.value = db(sound.gain);
            source.buffer = buffer;
            source.connect(gain);
            gain.connect(channels.sfx);
            this.source = source;
            live.add(buffer);
            source.addEventListener("ended", () => { source.disconnect(); gain.disconnect(); live.delete(buffer); this.source = null; resolve(); });
            if (sound.end) {
              // fade the last 0.15 s before the cut, no click
              gain.gain.setValueAtTime(db(sound.gain), audio.currentTime + Math.max(0, sound.end - 0.15));
              gain.gain.linearRampToValueAtTime(0, audio.currentTime + sound.end);
              source.start(0, 0, sound.end);
            } else source.start();
            report("sfx", taskId);
          });
          await new Promise((resolve) => setTimeout(resolve, SFX_GAP * 1000));
        }
      } finally {
        this.busy = false;
      }
    },
  };

  // ---------- Theme: switch the whole sound set ----------
  // The old music fades out (0.5 s) and is released before the new one starts, so two themes never
  // sound together; with «Музыка» off nothing starts. A voice line or completion sound of the old
  // theme is stopped.
  function setTheme(id) {
    const next = SETS[id] ? id : "wow-v2";
    if (next === themeId) return;
    const wasWanted = music.wanted;
    voice.token += 1;
    voice.cut();
    sfx.queue.length = 0;
    if (sfx.source) { try { sfx.source.stop(); } catch { /* ended */ } }
    clearTimeout(music.stopTimer);
    clearTimeout(music.switchTimer);
    const old = music.decks.slice();
    const fade = ctx && music.playing() ? 0.5 : 0;
    for (const deck of old) if (deck.gain) ramp(deck.gain.gain, 0, fade);
    music.generation += 1;            // nothing of the old theme opens a next track
    clearInterval(music.ticker);
    music.pending = null;
    const finish = () => {
      for (const deck of old) music.release(deck);
      // The old theme's track is freed IDLE_RELEASE s later (unless the theme comes back first).
      music.dropBlobs();
      bytes.clear();
      themeId = next;
      set = SETS[next];
      music.track = 0;
      music.position = null;
      report("theme", next);
      if (wasWanted && music.wanted) void music.start();
      // The completion sound and the next voice line of the new set are fetched ahead (compressed).
      if (ctx) {
        fetchBytes(set.sfx.url).catch(() => {});
        fetchBytes(set.voices[voice.next[next] % set.voices.length]).catch(() => {});
      }
    };
    if (fade) music.switchTimer = setTimeout(finish, fade * 1000 + 40);
    else finish();
  }

  function shutdown() {
    clearTimeout(music.stopTimer);
    clearTimeout(music.switchTimer);
    music.halt();
    music.flush();
    music.dropBlobs(true);
    if (ctx && ctx.state !== "closed") ctx.close().catch(() => {});
  }
  window.addEventListener("pagehide", shutdown);

  window.LittleAlexeyAudio = Object.freeze({
    init(musicOn) {
      armGestureUnlock();
      // Small files are fetched ahead (compressed) so the first click answers at once.
      fetchBytes(set.sfx.url).catch(() => {});
      fetchBytes(set.voices[voice.next[themeId] % set.voices.length]).catch(() => {});
      if (musicOn) void music.start();
      else void unlock();
    },
    setMusic(on) { if (on) void music.start(); else music.stop(); },
    musicPosition: () => music.where(),
    /** Moves the playing track to `seconds` (used by the diagnostics tests to reach a transition). */
    seekMusic(seconds) { music.seek(seconds); },
    playVoice: () => voice.play(),
    setTheme,
    questComplete: (taskId) => sfx.questComplete(taskId),
    state: () => ({
      context: ctx ? ctx.state : "none",
      unlocked,
      music: { wanted: music.wanted, playing: music.playing() > 0, decks: music.playing(), ...music.stats(), ...music.where() },
      theme: themeId,
      voice: { next: voice.next[themeId] + 1, playing: Boolean(voice.current), count: set.voices.length },
      sfx: { queued: sfx.queue.length, busy: sfx.busy, played: [...sfx.played] },
      // Memory the controller holds: compressed short sounds, decoded sounds playing right now.
      memory: {
        compressedBytes: [...bytes.values()].reduce((sum, data) => sum + data.byteLength, 0),
        decodedBytes: [...live].reduce((sum, buffer) => sum + buffer.length * buffer.numberOfChannels * 4, 0),
        ...music.stats(),
      },
      volumes: { ...VOLUME },
      duck: channels ? channels.duck.gain.value : 1,
    }),
    onEvent: (listener) => listeners.add(listener),
    shutdown,
  });
})();
