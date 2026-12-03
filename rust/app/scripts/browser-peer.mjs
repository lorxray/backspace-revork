import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { readFile, realpath } from 'node:fs/promises';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export async function startBrowserPeer(executable, sdkPath, profile, grant) {
  const sdk = await readFile(await realpath(sdkPath));
  const browserPath = await realpath(executable);
  let published = false;
  let subscribed = false;
  let received = false;
  let failure;
  const html = `<!doctype html><meta charset="utf-8"><script src="/livekit.js"></script>
<script type="module">
  const grant = ${JSON.stringify(grant)};
  const { Room, RoomEvent, Track } = window.LivekitClient;
  const ctx = new AudioContext();
  const room = new Room();
  const status = (state) => fetch('/' + state, { method: 'POST' });
  room.on(RoomEvent.TrackSubscribed, (track) => {
    if (track.kind !== Track.Kind.Audio) return;
    status('subscribed');
    const element = document.createElement('audio');
    element.muted = true;
    document.body.appendChild(track.attach(element));
    const timer = setInterval(async () => {
      const report = await track.getRTCStatsReport();
      for (const stats of report?.values() ?? []) {
        if (stats.type === 'inbound-rtp' && stats.kind === 'audio'
          && stats.totalSamplesReceived >= 4800 && stats.totalAudioEnergy > 0.0001) {
          clearInterval(timer);
          await status('received');
        }
      }
    }, 40);
  });
  let step = 'initialize audio';
  try {
    await ctx.resume();
    step = 'connect to LiveKit';
    await room.connect(grant.url, grant.token);
    step = 'create synthetic tone';
    const destination = ctx.createMediaStreamDestination();
    const oscillator = ctx.createOscillator();
    const gain = ctx.createGain();
    oscillator.frequency.value = 1100;
    gain.gain.value = 0.18;
    oscillator.connect(gain).connect(destination);
    oscillator.start();
    step = 'publish synthetic tone';
    await room.localParticipant.publishTrack(destination.stream.getAudioTracks()[0], {
      source: Track.Source.Microphone,
    });
    await status('published');
  } catch (error) {
    const message = String(error?.message ?? error).replaceAll(grant.token, '[fixture token]');
    await fetch('/failed', { method: 'POST', body: step + ' — ' + message.slice(0, 400) });
  }
</script>`;
  const host = createServer((request, response) => {
    if (request.method === 'GET' && request.url === '/') {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(html);
    } else if (request.method === 'GET' && request.url === '/livekit.js') {
      response.writeHead(200, { 'content-type': 'text/javascript' }).end(sdk);
    } else if (request.method === 'POST' && request.url === '/published') {
      published = true;
      response.writeHead(204).end();
    } else if (request.method === 'POST' && request.url === '/subscribed') {
      subscribed = true;
      response.writeHead(204).end();
    } else if (request.method === 'POST' && request.url === '/received') {
      received = true;
      response.writeHead(204).end();
    } else if (request.method === 'POST' && request.url === '/failed') {
      let detail = '';
      request.setEncoding('utf8');
      request.on('data', (chunk) => { if (detail.length < 512) detail += chunk.slice(0, 512 - detail.length); });
      request.on('end', () => {
        failure = new Error('Browser fixture failed to ' + detail);
        response.writeHead(204).end();
      });
    } else {
      response.writeHead(404).end();
    }
  });
  host.listen(0, '127.0.0.1');
  await once(host, 'listening');
  const child = spawn(browserPath, [
    '--headless',
    '--disable-background-networking',
    '--disable-component-update',
    '--no-first-run',
    '--no-proxy-server',
    '--autoplay-policy=no-user-gesture-required',
    '--user-data-dir=' + path.join(profile, 'browser'),
    'http://127.0.0.1:' + host.address().port,
  ], { windowsHide: true, stdio: 'ignore' });
  const exited = once(child, 'close');
  child.on('error', (error) => { failure = error; });
  const close = async () => {
    if (child.exitCode === null && child.signalCode === null) child.kill();
    await exited.catch(() => {});
    await new Promise((resolve) => host.close(resolve));
  };
  try {
    await once(child, 'spawn');
    for (let attempt = 0; attempt < 160 && !published && !failure && child.exitCode === null; attempt++) {
      await sleep(100);
    }
    if (failure) throw failure;
    assert.ok(published, 'the browser publishes its synthetic tone before the Rust recipient joins');
    return {
      async verify() {
        for (let attempt = 0; attempt < 50 && !received && !failure; attempt++) await sleep(100);
        assert.ok(subscribed, 'the browser subscribed to the Rust participant');
        assert.ok(received, 'the browser decoded non-silent audio from the Rust participant');
      },
      close,
    };
  } catch (error) {
    await close();
    throw error;
  }
}
