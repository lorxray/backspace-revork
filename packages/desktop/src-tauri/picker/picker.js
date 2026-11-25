'use strict';

const form = document.querySelector('#picker-form');
const input = document.querySelector('#instance-url');
const button = form.querySelector('button');
const status = document.querySelector('#status');
const invoke = window.__TAURI_INTERNALS__.invoke;

window.refreshSavedBackspaceServer = async () => {
  try {
    const address = await invoke('saved_instance');
    if (address && !button.disabled) input.value = address;
  } catch (error) {
    status.textContent = String(error);
  }
};
window.refreshSavedBackspaceServer();

form.addEventListener('submit', async event => {
  event.preventDefault();
  if (button.disabled) return;
  button.disabled = true;
  input.disabled = true;
  status.textContent = 'Connecting…';
  try {
    await invoke('connect_instance', { address: input.value });
    status.textContent = '';
  } catch (error) {
    status.textContent = String(error);
  } finally {
    input.disabled = false;
    button.disabled = false;
  }
});
