import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const deps = vi.hoisted(() => ({
  stageScreenCapture: vi.fn(),
  selectScreenSource: vi.fn(),
  replaceScreenShareSource: vi.fn(),
  publishScreenShare: vi.fn(),
  stopStagedCapture: vi.fn(),
  room: null as { state: string } | null,
  sourcesCallback: null as ((sources: ElectronScreenSource[]) => void) | null,
}));

vi.mock('../../audio/AudioManager', () => ({ AudioManager: { getInstance: () => ({}) } }));
vi.mock('../../hooks/useLiveKit', () => ({ getActiveRoom: () => deps.room }));
vi.mock('../../utils/voice', () => ({ broadcastVoiceStatus: vi.fn() }));
vi.mock('../../utils/screenShare', () => ({
  stageScreenCapture: deps.stageScreenCapture,
  applyStagedCaptureConfig: vi.fn(),
  stopStagedCapture: deps.stopStagedCapture,
  publishScreenShare: deps.publishScreenShare,
  replaceScreenShareSource: deps.replaceScreenShareSource,
  isScreenCaptureSupported: () => true,
  isCaptureCancellation: (err: unknown) => err instanceof DOMException && err.name === 'NotAllowedError',
  canAddScreenShareAudioLater: () => false,
}));
vi.mock('./StreamQualityControls', () => ({
  StreamQualityControls: () => null,
  StreamSummary: () => null,
  StreamHostSubtitle: () => null,
}));

import { ScreenShareSetup } from './ScreenShareSetup';
import { useScreenShareSetupStore } from '../../stores/screenShareSetupStore';
import { useVoiceStore } from '../../stores/voiceStore';
import i18n from '../../i18n';

beforeEach(() => {
  vi.clearAllMocks();
  deps.sourcesCallback = null;
  deps.room = null;
  window.backspace = {
    getScreenSharePickerMode: vi.fn(async () => 'app'),
    onScreenShareSources: (callback: (sources: ElectronScreenSource[]) => void) => {
      deps.sourcesCallback = callback;
    },
    selectScreenSource: deps.selectScreenSource,
  } as unknown as BackspaceElectronAPI;
  useScreenShareSetupStore.setState({ isOpen: true, isStarting: false, mode: 'start' });
  useVoiceStore.setState({ isScreenSharing: false });
});

describe('source chooser for a running stream', () => {
  beforeEach(() => {
    deps.room = { state: 'connected' };
    useVoiceStore.setState({ isScreenSharing: true, isLiveKitConnected: true });
    useScreenShareSetupStore.setState({ mode: 'replace' });
    vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue(undefined);
  });
  afterEach(() => vi.restoreAllMocks());

  async function stagedChoice() {
    const track = Object.assign(new EventTarget(), { readyState: 'live', kind: 'video' });
    const stream = { getVideoTracks: () => [track], getTracks: () => [track] } as unknown as MediaStream;
    deps.stageScreenCapture.mockResolvedValue(stream);
    render(<ScreenShareSetup />);
    const choose = await screen.findByRole('button', { name: i18n.t('voice:screenPicker.choose') });
    await waitFor(() => expect(choose).toBeEnabled());
    fireEvent.click(choose);
    await waitFor(() => expect(screen.getByRole('button', { name: i18n.t('voice:screenPicker.replace'), exact: true })).toBeEnabled());
    return stream;
  }

  it('keeps the running stream alive while picking and on Cancel', async () => {
    const stream = await stagedChoice();
    expect(screen.getByText(i18n.t('voice:screenPicker.replaceTitle'))).toBeInTheDocument();
    expect(useVoiceStore.getState().isScreenSharing).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: i18n.t('common:actions.cancel'), exact: true }));
    expect(deps.stopStagedCapture).toHaveBeenCalledWith(stream);
    expect(deps.replaceScreenShareSource).not.toHaveBeenCalled();
    expect(useVoiceStore.getState().isScreenSharing).toBe(true);
  });

  it('applies the picked capture without publishing a new stream', async () => {
    deps.replaceScreenShareSource.mockResolvedValue(true);
    const stream = await stagedChoice();
    fireEvent.click(screen.getByRole('button', { name: i18n.t('voice:screenPicker.replace'), exact: true }));
    await waitFor(() => expect(useScreenShareSetupStore.getState().isOpen).toBe(false));
    expect(deps.replaceScreenShareSource).toHaveBeenCalledWith(deps.room, stream, expect.objectContaining({ isCurrent: expect.any(Function) }));
    expect(deps.publishScreenShare).not.toHaveBeenCalled();
    expect(useVoiceStore.getState().isScreenSharing).toBe(true);
  });

  it('closes and discards the staged capture if the live stream is stopped', async () => {
    const stream = await stagedChoice();
    act(() => useVoiceStore.setState({ isScreenSharing: false }));
    expect(useScreenShareSetupStore.getState().isOpen).toBe(false);
    expect(deps.stopStagedCapture).toHaveBeenCalledWith(stream);
  });
});

afterEach(() => {
  cleanup();
  delete window.backspace;
  delete window.backspaceTauri;
  useScreenShareSetupStore.setState({ isOpen: false, isStarting: false });
});

describe('Windows WebView2 system picker', () => {
  let audioPreference: boolean;

  beforeEach(() => {
    delete window.backspace;
    window.backspaceTauri = {
      bundledWebClient: true,
      screenShare: { canRequestOwnAudioExclusion: true },
    };
    deps.room = { state: 'connected' };
    audioPreference = useVoiceStore.getState().screenShareConfig.shareAudio;
    useVoiceStore.getState().setScreenShareConfig({ shareAudio: true });
    useVoiceStore.setState({ isLiveKitConnected: true });
    vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue(undefined);
  });

  afterEach(() => {
    useVoiceStore.getState().setScreenShareConfig({ shareAudio: audioPreference });
    vi.restoreAllMocks();
  });

  function stageWithAudio(audioTracks: MediaStreamTrack[]) {
    const video = Object.assign(new EventTarget(), { readyState: 'live' });
    const stream = {
      getVideoTracks: () => [video],
      getAudioTracks: () => audioTracks,
    } as unknown as MediaStream;
    deps.stageScreenCapture.mockResolvedValue(stream);
    render(<ScreenShareSetup />);
    fireEvent.click(screen.getByRole('button', { name: i18n.t('voice:screenPicker.choose'), exact: true }));
    return stream;
  }

  it('makes video-only an explicit choice when Windows omits requested audio', async () => {
    deps.publishScreenShare.mockResolvedValue(true);
    const stream = stageWithAudio([]);

    expect(await screen.findByText(i18n.t('voice:screenPicker.windowsPickerNoAudio'))).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: i18n.t('voice:screenPicker.start'), exact: true })).not.toBeInTheDocument();
    expect(deps.publishScreenShare).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: i18n.t('voice:screenPicker.startWithoutAudio'), exact: true }));
    await waitFor(() => expect(deps.publishScreenShare).toHaveBeenCalledExactlyOnceWith(
      deps.room, stream, expect.objectContaining({ pickerMode: 'system' }),
    ));
  });

  it('distinguishes a preference change after the source was picked', async () => {
    useVoiceStore.getState().setScreenShareConfig({ shareAudio: false });
    stageWithAudio([]);
    const start = await screen.findByRole('button', { name: i18n.t('voice:screenPicker.start'), exact: true });
    await waitFor(() => expect(start).toBeEnabled());

    act(() => useVoiceStore.getState().setScreenShareConfig({ shareAudio: true }));
    expect(screen.getByText(i18n.t('voice:screenPicker.audioNeedsRepick'))).toBeInTheDocument();
    expect(screen.queryByText(i18n.t('voice:screenPicker.windowsPickerNoAudio'))).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: i18n.t('voice:screenPicker.startWithoutAudio'), exact: true })).toBeEnabled();
  });

  it('shows exclusion only from the audio track setting and withdraws it when the track ends', async () => {
    const audio = Object.assign(new EventTarget(), {
      readyState: 'live',
      getSettings: () => ({ restrictOwnAudio: true }),
    });
    stageWithAudio([audio as unknown as MediaStreamTrack]);

    expect(await screen.findByText(i18n.t('voice:streamSettings.systemAudioNote.excluded'))).toBeInTheDocument();
    act(() => {
      audio.readyState = 'ended';
      audio.dispatchEvent(new Event('ended'));
    });

    expect(screen.queryByText(i18n.t('voice:streamSettings.systemAudioNote.excluded'))).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: i18n.t('voice:screenPicker.startWithoutAudio'), exact: true })).toBeEnabled();
  });
});

describe('legacy desktop source picker cancellation', () => {
  it('denies a late source list, settles capture, and allows setup to reopen', async () => {
    let denyCapture!: (reason: unknown) => void;
    deps.stageScreenCapture.mockReturnValue(new Promise<MediaStream>((_resolve, reject) => {
      denyCapture = reject;
    }));
    deps.selectScreenSource.mockImplementation((sourceId: string | null) => {
      if (sourceId === null) denyCapture(new DOMException('Picker cancelled', 'NotAllowedError'));
    });
    render(<ScreenShareSetup />);
    const choose = await screen.findByRole('button', { name: i18n.t('voice:screenPicker.choose') });
    await waitFor(() => expect(choose).toBeEnabled());
    fireEvent.click(choose);
    expect(deps.stageScreenCapture).toHaveBeenCalledOnce();
    expect(useScreenShareSetupStore.getState().isStarting).toBe(true);

    // Cancel happens before the main process sends its source-list event.
    fireEvent.click(screen.getByRole('button', { name: i18n.t('common:actions.close'), exact: true }));
    expect(useScreenShareSetupStore.getState().isOpen).toBe(false);
    expect(deps.selectScreenSource).not.toHaveBeenCalled();

    await act(async () => { deps.sourcesCallback?.([]); });
    expect(deps.selectScreenSource).toHaveBeenCalledExactlyOnceWith(null);
    await waitFor(() => expect(useScreenShareSetupStore.getState().isStarting).toBe(false));
    expect(screen.queryByTestId('screen-share-setup')).not.toBeInTheDocument();

    act(() => { useScreenShareSetupStore.getState().open(); });
    expect(screen.getByTestId('screen-share-setup')).toBeInTheDocument();
    expect(deps.stageScreenCapture).toHaveBeenCalledOnce();
  });
});

describe('progressive desktop source picker', () => {
  const windowSource = { id: 'window:12:0', name: 'Film player', isScreen: false, thumbnailDataUrl: '', appIconDataUrl: null };

  it('allows selecting a window before previews finish, then fills its thumbnail', async () => {
    let finishPreviews!: (sources: ElectronScreenSource[]) => void;
    window.backspace!.getScreenSourceList = vi.fn(async () => [windowSource]);
    window.backspace!.getScreenSources = vi.fn(() => new Promise(resolve => { finishPreviews = resolve; }));
    window.backspace!.preselectScreenSource = vi.fn(async () => {});
    deps.stageScreenCapture.mockReturnValue(new Promise(() => {}));
    useVoiceStore.setState({ lastScreenShareSourceId: null });
    render(<ScreenShareSetup />);
    fireEvent.click(await screen.findByRole('button', { name: /Windows/ }));
    const tile = await screen.findByRole('button', { name: 'Film player' });
    expect(tile).toBeEnabled();
    expect(within(tile).queryByRole('img')).not.toBeInTheDocument();
    fireEvent.click(tile);
    await waitFor(() => expect(window.backspace!.preselectScreenSource).toHaveBeenCalledWith(windowSource.id, expect.any(Boolean)));
    await act(async () => finishPreviews([{ ...windowSource, thumbnailDataUrl: 'data:image/png;base64,preview' }]));
    expect(within(tile).getByRole('img', { name: 'Film player' })).toHaveAttribute('src', 'data:image/png;base64,preview');
    expect(deps.stageScreenCapture).toHaveBeenCalledOnce();
  });

  it('keeps source choices when thumbnail capture fails', async () => {
    window.backspace!.getScreenSourceList = vi.fn(async () => [windowSource]);
    window.backspace!.getScreenSources = vi.fn().mockRejectedValue(new Error('Preview capture failed'));
    const warning = vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(<ScreenShareSetup />);
    fireEvent.click(await screen.findByRole('button', { name: /Windows/ }));
    expect(await screen.findByRole('button', { name: 'Film player' })).toBeEnabled();
    await waitFor(() => expect(warning).toHaveBeenCalled());
    warning.mockRestore();
  });
});
