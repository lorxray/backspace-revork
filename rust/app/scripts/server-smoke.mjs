import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, realpath, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const tempRoot = await realpath(tmpdir());
const scratch = await mkdtemp(path.join(tempRoot, 'backspace-native-smoke-'));
const databasePath = path.join(scratch, 'backspace.db');
const uploads = path.join(scratch, 'uploads');
const serverDir = path.join(root, 'packages/server');
let server;

async function reservePort() {
  const probe = createServer();
  probe.listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const { port } = probe.address();
  await new Promise((resolve, reject) => probe.close(error => error ? reject(error) : resolve()));
  return port;
}

async function startServer(port) {
  const origin = 'http://127.0.0.1:' + port;
  await mkdir(uploads);
  server = spawn(process.execPath, ['--import', 'tsx/esm', 'src/index.ts'], {
    cwd: serverDir,
    windowsHide: true,
    stdio: 'ignore',
    env: {
      ...process.env,
      NODE_ENV: 'test',
      PORT: String(port),
      HOST: '127.0.0.1',
      DB_PATH: databasePath,
      UPLOAD_DIR: uploads,
      BACKUP_DISABLED: '1',
      PUBLIC_ORIGIN: origin,
      DIRECTORY_ENDPOINT: '',
      TELEMETRY_ENDPOINT: origin,
      BACKSPACE_UPDATE_CHECK: '0',
      DISABLE_FEDERATION_WORKERS: '1',
      JWT_SECRET: randomBytes(32).toString('hex'),
      LIVEKIT_URL: '',
      LIVEKIT_API_KEY: '',
      LIVEKIT_API_SECRET: '',
    },
  });
  await once(server, 'spawn');
  for (let attempt = 0; attempt < 80; attempt++) {
    if (server.exitCode !== null) throw new Error('Backspace fixture exited before becoming ready');
    const response = await fetch(origin + '/api/health', { signal: AbortSignal.timeout(500) })
      .catch(() => null);
    if (response?.ok) return origin;
    await sleep(150);
  }
  throw new Error('Backspace fixture did not become ready');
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

try {
  const origin = await startServer(await reservePort());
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
  const cargo = spawn('cargo', [
    'test', '--locked', '--manifest-path', 'rust/app/Cargo.toml',
    'isolated_server_native_chat_round_trip', '--', '--ignored', '--nocapture',
  ], {
    cwd: root,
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
    },
  });
  const [code] = await once(cargo, 'exit');
  assert.equal(code, 0, 'native server integration test must pass');
} finally {
  if (server?.pid && server.exitCode === null && server.signalCode === null) {
    server.kill();
    await once(server, 'exit');
  }
  const resolved = await realpath(scratch);
  assert.equal(path.dirname(resolved), tempRoot);
  assert.match(path.basename(resolved), /^backspace-native-smoke-[a-zA-Z0-9]+$/);
  await rm(resolved, { recursive: true, force: true, maxRetries: 5, retryDelay: 250 });
}
