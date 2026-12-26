'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const { app, shell } = require('electron');
const { maintainPortableShortcut, WINDOWS_APP_ID } = require('../dist/windowsPortableShortcut');

if (process.platform !== 'win32') app.exit(0);

async function checkPortableShortcut() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'backspace-shortcut-test-'));
  const programs = path.join(root, 'Programs');
  const temp = path.join(root, 'Temp');
  const launcher = path.join(root, 'Backspace-1.12.0-portable-x64.exe');
  const nextLauncher = path.join(root, 'Backspace-1.12.1-portable-x64.exe');
  const extracted = path.join(temp, 'random contents', 'Backspace.exe');
  const separateInstallation = path.join(root, 'Installed Backspace.exe');
  const icon = path.resolve(__dirname, '../build/icon.ico');
  const shortcut = path.join(programs, 'Backspace.lnk');
  const clsid = '{F105C726-D3AA-4A66-9181-6E54E87792AA}';
  let stopWatching = () => {};

  function writeLink(target, options = {}) {
    assert.ok(shell.writeShortcutLink(shortcut, 'create', {
      target, cwd: path.dirname(target), appUserModelId: WINDOWS_APP_ID, toastActivatorClsid: clsid, ...options,
    }));
  }

  function assertRepaired(target) {
    const link = shell.readShortcutLink(shortcut);
    assert.equal(link.target, target);
    assert.equal(link.cwd, path.dirname(target));
    assert.equal(link.icon, icon);
    assert.equal(link.iconIndex, 0);
    assert.equal(link.appUserModelId, WINDOWS_APP_ID);
    assert.equal(link.toastActivatorClsid, clsid);
  }

  try {
    fs.mkdirSync(programs);
    fs.mkdirSync(path.dirname(extracted), { recursive: true });
    for (const file of [launcher, separateInstallation, extracted]) fs.writeFileSync(file, 'fixture');

    // The old Electron shortcut survives while its temporary target is gone.
    writeLink(extracted);
    fs.unlinkSync(extracted);
    stopWatching = maintainPortableShortcut({ programs, temp, launcher, icon });
    assertRepaired(launcher);

    // Electron can recreate it with the current extraction after startup.
    fs.writeFileSync(extracted, 'current extraction');
    writeLink(extracted);
    for (let attempt = 0; attempt < 60 && shell.readShortcutLink(shortcut).target !== launcher; attempt++) await delay(50);
    assertRepaired(launcher);
    stopWatching();

    // A standard portable update moves the launcher, while its icon stays put.
    fs.renameSync(launcher, nextLauncher);
    stopWatching = maintainPortableShortcut({ programs, temp, launcher: nextLauncher, icon });
    assertRepaired(nextLauncher);
    stopWatching();

    writeLink(separateInstallation, { icon: separateInstallation, iconIndex: 0 });
    stopWatching = maintainPortableShortcut({ programs, temp, launcher: nextLauncher, icon });
    assert.equal(shell.readShortcutLink(shortcut).target, separateInstallation);
    stopWatching();

    writeLink(extracted, { appUserModelId: 'org.example.different-app' });
    stopWatching = maintainPortableShortcut({ programs, temp, launcher: nextLauncher, icon });
    assert.equal(shell.readShortcutLink(shortcut).target, extracted);
    console.log('Verified Windows shortcut repair at startup, after a toast rewrite, and after a portable rename.');
  } finally {
    stopWatching();
    assert.equal(path.dirname(root), path.resolve(os.tmpdir()));
    assert.ok(path.basename(root).startsWith('backspace-shortcut-test-'));
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
}

app.whenReady().then(checkPortableShortcut).then(
  () => app.exit(0),
  error => { console.error(error); app.exit(1); },
);
