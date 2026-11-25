import { describe, it, expect, vi, afterEach } from 'vitest';
import { detectClientKind } from './clientKind';
import { getElectronAPI, isBundledDesktopClient, isElectron } from './platform';

afterEach(() => {
  vi.unstubAllGlobals();
  delete (window as { backspace?: unknown }).backspace;
  delete window.backspaceTauri;
});

describe('detectClientKind', () => {
  it('reports desktop under the Electron bridge', () => {
    (window as { backspace?: unknown }).backspace = { platform: 'darwin' };
    expect(detectClientKind()).toBe('desktop');
    expect(isBundledDesktopClient()).toBe(false);
    (window as { backspace?: unknown }).backspace = { platform: 'darwin', bundledWebClient: true };
    expect(isBundledDesktopClient()).toBe(true);
  });

  it('reports a bundled desktop client under Tauri with no Electron API', () => {
    vi.stubGlobal('innerWidth', 500);
    window.backspaceTauri = Object.freeze({ bundledWebClient: true });

    expect(detectClientKind()).toBe('desktop');
    expect(isBundledDesktopClient()).toBe(true);
    expect(isElectron()).toBe(false);
    expect(getElectronAPI()).toBeNull();
  });
  it('reports mobile on a small viewport and web otherwise', () => {
    vi.stubGlobal('innerWidth', 500);
    expect(detectClientKind()).toBe('mobile');
    vi.stubGlobal('innerWidth', 1200);
    expect(detectClientKind()).toBe('web');
  });
});
