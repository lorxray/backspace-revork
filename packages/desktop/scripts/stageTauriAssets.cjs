'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { bundleDir, verifyBundle } = require('./webClientBundle.cjs');

const desktopDir = fs.realpathSync(path.join(__dirname, '..'));
const distDir = fs.realpathSync(path.join(desktopDir, 'dist'));
const frontendDir = path.join(distDir, 'tauri-web');
const pickerDir = path.join(desktopDir, 'src-tauri', 'picker');

verifyBundle(bundleDir);
if (path.relative(desktopDir, distDir) !== 'dist'
    || (fs.existsSync(frontendDir)
        && path.relative(distDir, fs.realpathSync(frontendDir)) !== 'tauri-web')) {
  throw new Error('The Tauri asset directory must be inside the desktop build output');
}
fs.rmSync(frontendDir, { recursive: true, force: true });
fs.cpSync(bundleDir, frontendDir, { recursive: true });
for (const filename of ['picker.html', 'picker.css', 'picker.js']) {
  fs.copyFileSync(path.join(pickerDir, filename), path.join(frontendDir, filename));
}
