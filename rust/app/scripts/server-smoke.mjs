import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { spawn } from 'node:child_process';
import { createSocket } from 'node:dgram';
import { once } from 'node:events';
import { copyFile, mkdir, mkdtemp, realpath, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { networkInterfaces, tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { startBrowserPeer } from './browser-peer.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const tempRoot = await realpath(tmpdir());
const scratch = await mkdtemp(path.join(tempRoot, 'backspace-native-smoke-'));
const databasePath = path.join(scratch, 'backspace.db');
const uploads = path.join(scratch, 'uploads');
const serverDir = process.env.BACKSPACE_NATIVE_TEST_SERVER_DIR
  ? path.resolve(process.env.BACKSPACE_NATIVE_TEST_SERVER_DIR)
  : path.join(root, 'packages/server');
const servers = [];
let livekit;
let browser;
const livekitLog = [];

async function reservePort() {
  const probe = createServer();
  probe.listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const { port } = probe.address();
  await new Promise((resolve, reject) => probe.close(error => error ? reject(error) : resolve()));
  return port;
}

async function waitForHttp(child, url, name) {
  for (let attempt = 0; attempt < 120; attempt++) {
    if (child.exitCode !== null) throw new Error(name + ' exited before becoming ready');
    const response = await fetch(url, { signal: AbortSignal.timeout(500) }).catch(() => null);
    if (response?.ok) return;
    await sleep(150);
  }
  throw new Error(name + ' did not become ready');
}

async function startLiveKit(binary) {
  const mediaIp = process.env.BACKSPACE_NATIVE_TEST_MEDIA_IP;
  assert.ok(!mediaIp || Object.values(networkInterfaces()).flat().some(
    address => address.family === 'IPv4' && !address.internal && address.address === mediaIp,
  ), 'the fixture media address must belong to a local IPv4 interface');
  const port = await reservePort();
  let tcp;
  do { tcp = await reservePort(); } while (tcp === port);
  const udpProbe = createSocket('udp4');
  udpProbe.bind(0, mediaIp || '127.0.0.1');
  await once(udpProbe, 'listening');
  const udp = udpProbe.address().port;
  await new Promise(resolve => udpProbe.close(resolve));
  const config = [
    'port: ' + port,
    'rtc:',
    '  tcp_port: ' + tcp,
    '  udp_port: ' + udp,
    '  use_external_ip: false',
    '  enable_loopback_candidate: ' + !mediaIp,
    ...(mediaIp ? ['  ips:', '    includes:', '      - ' + mediaIp + '/32'] : []),
  ].join('\n');
  livekit = spawn(await realpath(path.resolve(binary)), [
    '--dev', '--bind', '127.0.0.1', '--node-ip', mediaIp || '127.0.0.1', '--config-body', config,
  ], { cwd: scratch, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
  for (const stream of [livekit.stdout, livekit.stderr]) {
    createInterface({ input: stream }).on('line', line => {
      const fields = line.split('\t');
      if (fields.length < 5) return;
      livekitLog.push(fields.slice(0, 5).join(' '));
      if (livekitLog.length > 120) livekitLog.shift();
    });
  }
  await once(livekit, 'spawn');
  await waitForHttp(livekit, 'http://127.0.0.1:' + port, 'LiveKit fixture');
  return 'ws://127.0.0.1:' + port;
}

async function startServer(port, mediaUrl, federation, secondary = false) {
  const origin = 'http://' + (secondary ? 'localhost' : '127.0.0.1') + ':' + port;
  const instanceUploads = secondary ? path.join(scratch, 'peer-uploads') : uploads;
  await mkdir(instanceUploads);
  const server = spawn(process.execPath, ['--import', 'tsx/esm', 'src/index.ts'], {
    cwd: serverDir,
    windowsHide: true,
    stdio: 'ignore',
    env: {
      ...process.env,
      NODE_ENV: 'test',
      // The isolated suites share a loopback address and exercise bursts from
      // several accounts. Keep the production server's per-IP limits intact.
      DISABLE_RATE_LIMITS: '1',
      PORT: String(port),
      HOST: '127.0.0.1',
      TRUSTED_PROXY_HOPS: '0',
      DB_PATH: secondary ? path.join(scratch, 'peer.db') : databasePath,
      UPLOAD_DIR: instanceUploads,
      BACKUP_DISABLED: '1',
      PUBLIC_ORIGIN: origin,
      DIRECTORY_ENDPOINT: '',
      TELEMETRY_ENDPOINT: origin,
      BACKSPACE_UPDATE_CHECK: '0',
      FEDERATION_ALLOW_PRIVATE_PEERS: federation ? 'true' : 'false',
      DISABLE_FEDERATION_WORKERS: federation ? '0' : '1',
      JWT_SECRET: randomBytes(32).toString('hex'),
      LIVEKIT_URL: mediaUrl ?? '',
      LIVEKIT_API_KEY: mediaUrl ? 'devkey' : '',
      LIVEKIT_API_SECRET: mediaUrl ? 'secret' : '',
    },
  });
  servers.push(server);
  await once(server, 'spawn');
  await waitForHttp(server, origin + '/api/health', 'Backspace fixture');
  return origin;
}

async function request(origin, route, { method = 'GET', token, body } = {}) {
  const response = await fetch(origin + route, {
    method,
    headers: {
      ...(token ? { authorization: 'Bearer ' + token } : {}),
      ...(body ? { 'content-type': 'application/json' } : {}),
    },
    body: body ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(5000),
  });
  assert.ok(response.ok, method + ' ' + route + ' returned ' + response.status);
  return response.json();
}

function seedMessages(spaceId, channelId, userId) {
  const require = createRequire(path.join(serverDir, 'package.json'));
  const Database = require('better-sqlite3');
  const database = new Database(databasePath);
  try {
    const insert = database.prepare(
      'INSERT INTO messages (id, channel_id, user_id, content, created_at) VALUES (?, ?, ?, ?, ?)',
    );
    const first = BigInt(spaceId) - 10000n;
    const timestamp = Date.now() - 60000;
    database.transaction(() => {
      for (let index = 0; index < 54; index++) {
        insert.run(
          (first + BigInt(index)).toString(), channelId, userId,
          'История ' + index, timestamp + index,
        );
      }
    })();
  } finally {
    database.close();
  }
}

function seedRelayIdentity(dbPath, user, homeOrigin) {
  const require = createRequire(path.join(serverDir, 'package.json'));
  const Database = require('better-sqlite3');
  const database = new Database(dbPath);
  try {
    // The federation server normally expands bare homes to production HTTPS
    // URLs. The loopback fixture uses ephemeral HTTP origins with ports.
    database.prepare([
      'INSERT INTO users (id, username, display_name, password_hash, status,',
      'is_admin, home_instance, home_user_id, created_at)',
      "VALUES (?, ?, ?, '!federation-replicated', 'offline', 0, ?, ?, ?)",
    ].join(' ')).run(
      'fixture-' + randomBytes(8).toString('hex'),
      user.username + '@' + new URL(homeOrigin).hostname,
      user.displayName,
      homeOrigin,
      user.id,
      Date.now(),
    );
  } finally {
    database.close();
  }
}

try {
  const args = process.argv.slice(2);
  const federation = args.includes('--federation');
  if (federation) args.splice(args.indexOf('--federation'), 1);
  const [option, executable, ...extra] = args;
  assert.ok(!option || (option === '--livekit' && executable && !extra.length),
    'usage: node rust/app/scripts/server-smoke.mjs [--livekit <livekit-server.exe>] [--federation]');
  const mediaUrl = executable ? await startLiveKit(executable) : null;
  const browserBinary = process.env.BACKSPACE_NATIVE_TEST_BROWSER;
  assert.ok(!browserBinary || mediaUrl, 'the browser peer requires --livekit');
  const origin = await startServer(await reservePort(), mediaUrl, federation);
  const username = 'native_smoke_' + randomBytes(5).toString('hex');
  const password = 'NativeSmoke_' + randomBytes(12).toString('hex');
  const { token, user } = await request(origin, '/api/auth/register', {
    method: 'POST', body: { username, password, displayName: 'Нативный тест' },
  });
  const { id: spaceId } = await request(origin, '/api/spaces', {
    method: 'POST', token, body: { name: 'Тестовое пространство' },
  });
  const { channels } = await request(origin, '/api/spaces/' + spaceId, { token });
  const channel = channels.find(candidate => candidate.type === 'text' && candidate.name === 'general');
  assert.ok(channel, 'fixture contains a general text channel');
  seedMessages(spaceId, channel.id, user.id);
  const [searchChannel, actionsChannel, stickersChannel] = await Promise.all(['search', 'actions', 'stickers'].map(name =>
    request(origin, '/api/spaces/' + spaceId + '/channels', {
      method: 'POST', token, body: { type: 'text', name: 'native-test-' + name },
    })
  ));
  const voiceChannel = channels.find(candidate => candidate.type === 'voice');
  const peerUsername = 'native_peer_' + randomBytes(5).toString('hex');
  const peerPassword = 'NativePeer_' + randomBytes(12).toString('hex');
  const peer = await request(origin, '/api/auth/register', {
    method: 'POST',
    body: { username: peerUsername, password: peerPassword, displayName: 'Тестовый участник' },
  });
  assert.ok(voiceChannel, 'fixture contains a voice channel');
  const { inviteCode } = await request(origin, '/api/spaces/' + spaceId + '/invite', {
    method: 'POST', token,
  });
  await request(origin, '/api/spaces/' + spaceId + '/join', {
    method: 'POST', token: peer.token, body: { inviteCode },
  });
  const mediaEnvironment = {};
  if (federation) {
    const remoteOrigin = await startServer(await reservePort(), mediaUrl, federation, true);
    const remoteUsername = 'federation_peer_' + randomBytes(5).toString('hex');
    const remotePassword = 'NativePeer_' + randomBytes(12).toString('hex');
    const remote = await request(remoteOrigin, '/api/auth/register', {
      method: 'POST', body: { username: remoteUsername, password: remotePassword },
    });
    // Use the separate main-server peer account for relay checks so the
    // real registration of a federated account still starts with no row.
    seedRelayIdentity(databasePath, remote.user, remoteOrigin);
    seedRelayIdentity(path.join(scratch, 'peer.db'), peer.user, origin);
    const remoteSpace = await request(remoteOrigin, '/api/spaces', {
      method: 'POST', token: remote.token, body: { name: 'Пространство связанного сервера' },
    });
    const remoteDetails = await request(remoteOrigin, '/api/spaces/' + remoteSpace.id, { token: remote.token });
    const remoteChat = remoteDetails.channels.find(channel => channel.name === 'general' && channel.type === 'text');
    assert.ok(remoteChat, 'peer has a general text channel');
    const remoteInvite = await request(remoteOrigin, '/api/spaces/' + remoteSpace.id + '/invite', {
      method: 'POST', token: remote.token,
    });
    Object.assign(mediaEnvironment, {
      BACKSPACE_NATIVE_TEST_REMOTE_ORIGIN: remoteOrigin,
      BACKSPACE_NATIVE_TEST_REMOTE_USERNAME: remoteUsername,
      BACKSPACE_NATIVE_TEST_REMOTE_PASSWORD: remotePassword,
      BACKSPACE_NATIVE_TEST_REMOTE_SPACE: remoteSpace.id,
      BACKSPACE_NATIVE_TEST_REMOTE_CHANNEL: remoteChat.id,
      BACKSPACE_NATIVE_TEST_REMOTE_INVITE: remoteInvite.inviteCode,
      BACKSPACE_NATIVE_TEST_REMOTE_AUDIO: mediaUrl ? '1' : '0',
    });
  }
  if (mediaUrl) {
    await copyFile(path.join(root, 'rust/app/assets/logo-mark.png'), path.join(uploads, 'fixture-avatar.png'));
    await request(origin, '/api/users/@me', {
      method: 'PATCH', token, body: { avatar: '/api/uploads/fixture-avatar.png' },
    });
    // Each WebRTC scenario gets its own room, so transport teardown from the
    // previous scenario cannot disconnect the next participant with that identity.
    for (const kind of ['AUDIO', 'CAMERA', 'MICROPHONE', 'SCREEN', 'SCREEN_CONTROLS']) {
      const channel = await request(origin, '/api/spaces/' + spaceId + '/channels', {
        method: 'POST', token, body: { type: 'voice', name: 'native-test-' + kind.toLowerCase() },
      });
      if (kind === 'MICROPHONE') {
        const [publisher, listener] = await Promise.all([token, peer.token].map(token =>
          request(origin, '/api/livekit/token', {
            method: 'POST', token, body: { channelId: channel.id },
          }),
        ));
        assert.equal(publisher.url, listener.url);
        mediaEnvironment.BACKSPACE_NATIVE_TEST_MICROPHONE_URL = publisher.url;
        mediaEnvironment.BACKSPACE_NATIVE_TEST_MICROPHONE_PUBLISHER_TOKEN = publisher.token;
        mediaEnvironment.BACKSPACE_NATIVE_TEST_MICROPHONE_LISTENER_TOKEN = listener.token;
      } else {
        mediaEnvironment['BACKSPACE_NATIVE_TEST_' + kind + '_CHANNEL'] = channel.id;
      }
    }
    if (browserBinary) {
      const mixed = await request(origin, '/api/spaces/' + spaceId + '/channels', {
        method: 'POST', token, body: { type: 'voice', name: 'native-test-browser-peer' },
      });
      const [nativeGrant, browserGrant] = await Promise.all([token, peer.token].map(token =>
        request(origin, '/api/livekit/token', {
          method: 'POST', token, body: { channelId: mixed.id },
        }),
      ));
      const sdk = path.join(serverDir, '../web/node_modules/livekit-client/dist/livekit-client.umd.js');
      browser = await startBrowserPeer(browserBinary, sdk, scratch, browserGrant);
      mediaEnvironment.BACKSPACE_NATIVE_TEST_BROWSER_ROOM = nativeGrant.url;
      mediaEnvironment.BACKSPACE_NATIVE_TEST_BROWSER_TOKEN = nativeGrant.token;
    }
  }
  const cargo = spawn('cargo', [
    'test', '--locked', process.env.BACKSPACE_NATIVE_TEST_FILTER || 'isolated_server_native_',
    '--', '--ignored', '--nocapture', '--test-threads=1',
    ...(federation ? [] : ['--skip', 'federation::']),
    ...(browser ? [] : ['--skip', 'media_smoke::isolated_server_native_browser_audio_round_trip']),
    ...(mediaUrl ? [] : ['--skip', 'dm_call_smoke::', '--skip', 'media_smoke::', '--skip', 'screen_smoke::', '--skip', 'voice_smoke::']),
  ], {
    cwd: path.join(root, 'rust/app'),
    stdio: 'inherit',
    windowsHide: true,
    env: {
      ...process.env,
      CARGO_PROFILE_DEV_DEBUG: '0',
      BACKSPACE_NATIVE_TEST_ORIGIN: origin,
      BACKSPACE_NATIVE_TEST_USERNAME: username,
      BACKSPACE_NATIVE_TEST_PASSWORD: password,
      BACKSPACE_NATIVE_TEST_SPACE: spaceId,
      BACKSPACE_NATIVE_TEST_CHANNEL: channel.id,
      BACKSPACE_NATIVE_TEST_SEARCH_CHANNEL: searchChannel.id,
      BACKSPACE_NATIVE_TEST_ACTIONS_CHANNEL: actionsChannel.id,
      BACKSPACE_NATIVE_TEST_STICKERS_CHANNEL: stickersChannel.id,
      BACKSPACE_NATIVE_TEST_VOICE_CHANNEL: voiceChannel.id,
      BACKSPACE_NATIVE_TEST_PEER_USERNAME: peerUsername,
      BACKSPACE_NATIVE_TEST_PEER_PASSWORD: peerPassword,
      ...mediaEnvironment,
    },
  });
  const [code] = await once(cargo, 'exit');
  if (code !== 0 && livekitLog.length) console.error(livekitLog.join('\n'));
  assert.equal(code, 0, 'native server integration test must pass');
  if (browser) {
    await browser.verify();
    console.log('Chromium and Rust received each other’s synthetic audio over LiveKit.');
  }
} finally {
  await browser?.close();
  for (const child of [...servers, livekit]) {
    if (child?.pid && child.exitCode === null && child.signalCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
  }
  const resolved = await realpath(scratch);
  assert.equal(path.dirname(resolved), tempRoot);
  assert.match(path.basename(resolved), /^backspace-native-smoke-[a-zA-Z0-9]+$/);
  await rm(resolved, { recursive: true, force: true, maxRetries: 5, retryDelay: 250 });
}
