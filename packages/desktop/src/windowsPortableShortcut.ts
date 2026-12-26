import { app, shell } from 'electron';
import fs from 'node:fs';
import path from 'node:path';

export const WINDOWS_APP_ID = 'com.backspace.desktop';
const SHORTCUT_NAME = 'Backspace.lnk';

function samePath(a: string | undefined, b: string): boolean {
  return !!a && path.normalize(a).toLowerCase() === path.normalize(b).toLowerCase();
}

export function maintainPortableShortcut(options: {
  programs: string;
  temp: string;
  launcher: string;
  icon: string;
}): () => void {
  const { programs, temp, launcher, icon } = options;
  const linkPath = path.join(programs, SHORTCUT_NAME);
  const cwd = path.dirname(launcher);

  function repair(): void {
    let link: Electron.ShortcutDetails;
    try { link = shell.readShortcutLink(linkPath); } catch { return; }
    if (link.appUserModelId?.toLowerCase() !== WINDOWS_APP_ID || !link.toastActivatorClsid
      || link.args || !path.isAbsolute(link.target)) return;

    const relative = path.relative(temp, link.target);
    const extracted = path.basename(relative).toLowerCase() === 'backspace.exe'
      && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
    const currentLauncher = samePath(link.target, launcher);
    const managedIcon = link.iconIndex === 0 && (samePath(link.icon, icon) || samePath(link.icon, link.target));
    const missingIcon = currentLauncher && link.icon && path.isAbsolute(link.icon) && !fs.existsSync(link.icon);
    if (!extracted && !managedIcon && !missingIcon) return;
    // Keep an existing shortcut to another working installation or portable.
    if (!extracted && !currentLauncher && fs.existsSync(link.target)) return;
    if (currentLauncher && samePath(link.icon, icon) && link.iconIndex === 0 && samePath(link.cwd, cwd)) return;

    // Update only these fields so Windows toast activation keeps its CLSID.
    if (!shell.writeShortcutLink(linkPath, 'update', { target: launcher, cwd, icon, iconIndex: 0 })) {
      console.warn('[portable] Could not update the Backspace Start menu shortcut');
    }
  }

  let watcher: fs.FSWatcher | undefined;
  let pending: NodeJS.Timeout | undefined;
  try {
    // Electron writes its toast shortcut on a background thread. It can put
    // the extracted EXE back in the shortcut after startup or first use.
    watcher = fs.watch(programs, { persistent: false }, (_event, file) => {
      if (file && file.toLowerCase() !== SHORTCUT_NAME.toLowerCase()) return;
      clearTimeout(pending);
      pending = setTimeout(repair, 100).unref();
    });
    watcher.on('error', () => watcher?.close());
  } catch { /* The shortcut is optional, for example on a restricted profile. */ }
  repair();
  return () => { watcher?.close(); clearTimeout(pending); };
}

export function preparePortableTaskbar(launcher: string, packagedIcon: string): string {
  // Explorer needs a real file outside app.asar. Keep its icon path valid
  // even when an update renames the versioned portable executable.
  let icon = launcher;
  try {
    const cached = path.join(app.getPath('userData'), 'taskbar.ico');
    const bytes = fs.readFileSync(packagedIcon);
    if (!fs.existsSync(cached) || !fs.readFileSync(cached).equals(bytes)) fs.writeFileSync(cached, bytes);
    icon = cached;
  } catch { /* The portable executable has the same embedded icon. */ }

  const programs = path.join(app.getPath('appData'), 'Microsoft', 'Windows', 'Start Menu', 'Programs');
  app.once('will-quit', maintainPortableShortcut({ programs, temp: app.getPath('temp'), launcher, icon }));
  return icon;
}
