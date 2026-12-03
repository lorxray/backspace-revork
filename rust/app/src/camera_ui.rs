use std::sync::Arc;

use eframe::egui::{self, Context, RichText, ScrollArea, Ui};
use livekit::prelude::{ConnectionState, Room};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use crate::{
    camera_capture::{self, CameraDevice, CameraError},
    camera_share,
    ui_navigation::camera_control,
};

enum DeviceMenu {
    Loading(oneshot::Receiver<Result<Vec<CameraDevice>, CameraError>>),
    Ready(Vec<CameraDevice>),
}

enum CaptureState {
    Starting,
    Broadcasting,
    Ended(Result<(), String>),
}

struct Capture {
    stop: Option<oneshot::Sender<()>>,
    updates: watch::Receiver<CaptureState>,
}

#[derive(Default)]
pub(crate) struct CameraUi {
    devices: Option<DeviceMenu>,
    capture: Option<Capture>,
    status: Option<String>,
}

impl CameraUi {
    pub(crate) fn is_broadcasting(&self) -> bool {
        self.capture.as_ref().is_some_and(|capture| {
            capture.stop.is_some()
                && matches!(*capture.updates.borrow(), CaptureState::Broadcasting)
        })
    }

    pub(crate) fn stop(&mut self) {
        self.devices = None;
        if let Some(capture) = &mut self.capture
            && let Some(stop) = capture.stop.take()
        {
            let _ = stop.send(());
        }
    }

    pub(crate) fn poll(&mut self) -> bool {
        if let Some(DeviceMenu::Loading(receiver)) = &mut self.devices {
            match receiver.try_recv() {
                Ok(Ok(devices)) => self.devices = Some(DeviceMenu::Ready(devices)),
                Ok(Err(error)) => {
                    self.devices = None;
                    self.status = Some(error.to_string());
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.devices = None;
                    self.status = Some("Не удалось получить список камер.".into());
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        let Some(capture) = &mut self.capture else {
            return false;
        };
        let channel_state = capture.updates.has_changed();
        let changed = channel_state.as_ref().copied().unwrap_or(true);
        if changed {
            let update = capture.updates.borrow_and_update();
            match &*update {
                CaptureState::Ended(result) => self.status = result.as_ref().err().cloned(),
                _ if channel_state.is_err() => {
                    self.status = Some("Камера остановилась неожиданно.".into())
                }
                _ => return true,
            }
            drop(update);
            self.capture = None;
        }
        changed
    }

    pub(crate) fn button(&mut self, ui: &mut Ui, runtime: &Handle, room: Option<&Room>) {
        let clicked = if let Some(capture) = &self.capture {
            let label = match (&*capture.updates.borrow(), capture.stop.is_some()) {
                (_, false) => "Камера выключается…",
                (CaptureState::Starting, true) => "Отменить включение камеры",
                _ => "Выключить камеру",
            };
            camera_control(ui, label, capture.stop.is_some(), self.is_broadcasting()).clicked()
        } else {
            camera_control(
                ui,
                "Включить камеру",
                room.is_some_and(camera_available),
                false,
            )
            .clicked()
        };
        if clicked {
            self.toggle(ui.ctx(), runtime, room);
        }
        if let Some(status) = &self.status {
            ui.label(RichText::new(status).size(13.0));
        }
    }

    pub(crate) fn toggle(&mut self, ctx: &Context, runtime: &Handle, room: Option<&Room>) -> bool {
        if self.capture.is_some() {
            self.stop();
            return false;
        }
        if self.devices.take().is_some() || !room.is_some_and(camera_available) {
            return false;
        }
        self.status = None;
        let (send, receive) = oneshot::channel();
        self.devices = Some(DeviceMenu::Loading(receive));
        let repaint = ctx.clone();
        runtime.spawn_blocking(move || {
            let _ = send.send(camera_capture::cameras());
            repaint.request_repaint();
        });
        true
    }

    pub(crate) fn menu(&mut self, ctx: &Context, runtime: &Handle, room: Option<Arc<Room>>) {
        let Some(devices) = &self.devices else { return };
        let mut selected = None;
        let response = egui::Modal::new(egui::Id::new("camera-selection")).show(ctx, |ui| {
            ui.heading("Камера");
            match devices {
                DeviceMenu::Loading(_) => {
                    ui.spinner();
                }
                DeviceMenu::Ready(devices) if devices.is_empty() => {
                    ui.label("Windows не обнаружила камер.");
                }
                DeviceMenu::Ready(devices) => {
                    ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                        for device in devices {
                            ui.push_id(device.id(), |ui| {
                                if ui.button(device.name()).clicked() {
                                    selected = Some(device.clone());
                                }
                            });
                        }
                    });
                }
            }
            ui.button("Отмена").clicked()
        });
        if response.inner || response.should_close() {
            self.devices = None;
        } else if let Some(device) = selected {
            self.devices = None;
            if let Some(room) = room.filter(|room| camera_available(room)) {
                self.start(ctx, runtime, room, device);
            }
        }
    }

    fn start(&mut self, ctx: &Context, runtime: &Handle, room: Arc<Room>, device: CameraDevice) {
        let (send, stopped) = oneshot::channel();
        let (update, updates) = watch::channel(CaptureState::Starting);
        self.capture = Some(Capture {
            stop: Some(send),
            updates,
        });
        let repaint = ctx.clone();
        runtime.spawn(async move {
            let result = camera_share::run(room, device, stopped, async || {
                update.send_replace(CaptureState::Broadcasting);
                repaint.request_repaint();
            })
            .await;
            update.send_replace(CaptureState::Ended(result));
            repaint.request_repaint();
        });
    }
}

fn camera_available(room: &Room) -> bool {
    room.connection_state() == ConnectionState::Connected && camera_share::can_publish(room)
}
