// Put into every frame of the page when it starts to load. Once a second it
// tells the trial what media the frame plays, and with which codecs. Hooks
// only `addSourceBuffer` and `RTCPeerConnection`, to read; changes nothing.
(() => {
  if (window.__spTrial) return;
  const types = new Set(), calls = [];
  Object.defineProperty(window, '__spTrial', {value: true});
  if (window.MediaSource) {
    const add = MediaSource.prototype.addSourceBuffer;
    MediaSource.prototype.addSourceBuffer = function (type) { types.add(String(type)); return add.call(this, type); };
  }
  if (window.RTCPeerConnection) {
    window.RTCPeerConnection = new Proxy(window.RTCPeerConnection, {
      construct(target, args) { const pc = Reflect.construct(target, args); calls.push(pc); return pc; },
    });
  }
  const callState = async (pc) => {
    const stats = new Map(await pc.getStats());
    const inbound = [], pairs = [];
    for (const s of stats.values()) {
      if (s.type === 'inbound-rtp') {
        const codec = stats.get(s.codecId);
        inbound.push({kind: s.kind, codec: codec && codec.mimeType, frames: s.framesDecoded, dropped: s.framesDropped, lost: s.packetsLost, decoder: s.decoderImplementation});
      }
      if (s.type === 'candidate-pair' && s.nominated) {
        const local = stats.get(s.localCandidateId);
        pairs.push(local && {type: local.candidateType, address: local.address, protocol: local.protocol});
      }
    }
    return {state: pc.connectionState, inbound, pairs};
  };
  let last = '';
  setInterval(async () => {
    const elements = [...document.querySelectorAll('video,audio')].slice(0, 20).map((m) => {
      const q = m.getVideoPlaybackQuality ? m.getVideoPlaybackQuality() : {};
      return {tag: m.tagName, time: m.currentTime, paused: m.paused, width: m.videoWidth, height: m.videoHeight,
        frames: q.totalVideoFrames, dropped: q.droppedVideoFrames,
        audioBytes: m.webkitAudioDecodedByteCount, videoBytes: m.webkitVideoDecodedByteCount, error: m.error && m.error.message};
    });
    const webrtc = await Promise.all(calls.slice(-10).map(callState));
    if (!elements.length && !webrtc.length && !types.size) return;
    const report = JSON.stringify({kind: 'media', page: location.host + location.pathname, elements, sources: [...types].slice(0, 20), webrtc});
    if (report !== last) console.log('SPTRIAL:' + (last = report));
  }, 1000);
})();
