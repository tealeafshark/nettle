// SPDX-License-Identifier: GPL-3.0-only

//! Main COSMIC Application model for Nettle — frosted native screen recorder & timeline editor.

use crate::capture::portal::{PortalSession, request_screencast};
use crate::capture::recorder::{CaptureWorker, RecordingConfig, next_recording_path};
use crate::editor::playback::{PcmBank, TimelinePlayback, VideoPreviewStream};
use crate::editor::timeline::{ClipRef, CropRect, Timeline};
use crate::fl;
use crate::media::export::{ExportProgress, run_export};
use crate::media::probe::{LoadedMediaBundle, WaveformData, decode_frame_at, load_media_bundle};
use crate::settings::{CaptureTarget, ExportFormat, ExportQuality, NettleSettings};
use crate::ui;
use crate::ui::export_window::ExportWindowState;
use cosmic::Application;
use cosmic::app::context_drawer;
use cosmic::dialog::file_chooser;
use cosmic::iced::{
    Alignment, Event, Size, Subscription, event, futures, keyboard, window,
};
use cosmic::prelude::*;
use cosmic::widget::{self, about::About, menu};
use futures::SinkExt;
use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

const APP_ICON: &[u8] = include_bytes!("../resources/icons/hicolor/scalable/apps/icon.svg");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppMode {
    #[default]
    Record,
    Edit,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum ContextPage {
    #[default]
    About,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuAction {
    OpenVideo,
    ExportVideo,
    Undo,
    Redo,
    OpenSettings,
    About,
}

impl menu::action::MenuAction for MenuAction {
    type Message = Message;

    fn message(&self) -> Self::Message {
        match self {
            MenuAction::OpenVideo => Message::OpenVideoDialog,
            MenuAction::ExportVideo => Message::OpenExportWindow,
            MenuAction::Undo => Message::EditUndo,
            MenuAction::Redo => Message::EditRedo,
            MenuAction::OpenSettings => Message::OpenSettingsWindow,
            MenuAction::About => Message::ToggleContextPage(ContextPage::About),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    // Mode switcher
    SwitchMode(AppMode),

    // Record mode
    RecordSelectTarget(CaptureTarget),
    RecordPickSource,
    RecordPreviewSessionReady(Result<(PortalSession, Arc<OwnedFd>), String>),
    RecordSessionReadyForCapture(Result<(PortalSession, Arc<OwnedFd>), String>),
    RecordSetCrop(CropRect),
    RecordCycleFps,
    RecordCycleCountdown,
    RecordStartPressed,
    RecordCountdownTick,
    RecordCancelCountdown,
    RecordStop,
    RecordFinalized(Option<PathBuf>),
    CapturePreviewTick,

    // Media loading into Edit Mode
    OpenVideoDialog,
    LoadVideoPath(PathBuf),
    MediaLoaded(Result<LoadedMediaBundle, String>),
    WindowFilesDropped(Vec<PathBuf>),

    // Edit Mode playback & frame scrubbing
    EditPlayPause,
    EditPlaybackTick,
    EditStepFrame(i64),
    TimelineScrub(u64),
    TimelineClickEmpty(u64),
    FrameDecoded {
        req_id: u64,
        frame: Option<(u32, u32, Vec<u8>)>,
    },

    // Edit Mode timeline editing (slice, unlink, move, trim, crop, delete, undo/redo)
    TimelineBeginClipDrag(ClipRef),
    TimelineMoveClip { target: ClipRef, start_ms: u64 },
    TimelineTrimLeft { target: ClipRef, start_ms: u64 },
    TimelineTrimRight { target: ClipRef, end_ms: u64 },
    TimelineEndClipDrag,
    TimelineWheelScroll(f32),
    EditSliceAtPlayhead,
    EditToggleLink,
    EditDeleteSelected(bool),
    EditToggleCropMode,
    EditBeginCropDrag,
    EditSetCrop(CropRect),
    EditCropAspect(Option<f32>),
    EditToggleSnap,
    EditToggleTrackMute(usize),
    EditToggleSelectedAudioMute,
    EditSetSelectedAudioGain(f32),
    EditSetZoom(f32),
    EditSetScrollMs(u64),
    EditUndo,
    EditRedo,

    // Export pop-out window
    OpenExportWindow,
    CloseExportWindow,
    ExportSetFormat(ExportFormat),
    ExportSetQuality(ExportQuality),
    ExportSetFileName(String),
    ExportPickFolder,
    ExportFolderPicked(PathBuf),
    ExportStart,
    ExportCancel,
    ExportProgressTick,
    ExportFinished(Result<PathBuf, String>),
    ExportRevealOutput(PathBuf),

    // Settings pop-out window
    OpenSettingsWindow,
    CloseSettingsWindow,
    SettingsPickSaveDir,
    SettingsSaveDirPicked(PathBuf),
    SettingsSetShowCursor(bool),
    SettingsSetRecordSystemAudio(bool),
    SettingsSetRecordMicAudio(bool),
    SettingsSetSeparateMicTrack(bool),
    SettingsSetAutoOpenEditor(bool),
    SettingsSetStageOpacity(f32),
    SettingsSetPanelOpacity(f32),
    SettingsSetDefaultExportFormat(ExportFormat),
    SettingsSetDefaultExportQuality(ExportQuality),
    SettingsReset,

    // Sub-window & global chrome
    DragSubWindow(window::Id),
    KeyShortcut(window::Id, keyboard::Key, keyboard::Modifiers),
    ToggleContextPage(ContextPage),
    LaunchUrl(String),
    Noop,
}

pub struct NettleApp {
    core: cosmic::Core,
    context_page: ContextPage,
    about: About,
    key_binds: HashMap<menu::KeyBind, MenuAction>,
    settings: NettleSettings,
    mode: AppMode,
    status_error: Option<String>,

    // Record mode state
    capture_target: CaptureTarget,
    portal_session: Option<PortalSession>,
    pending_record_fd: Option<Arc<OwnedFd>>,
    capture_worker: Option<Arc<CaptureWorker>>,
    record_preview_handle: Option<widget::image::Handle>,
    last_record_preview_seq: u64,
    record_crop: CropRect,
    is_recording: bool,
    countdown_remaining: Option<u32>,
    recording_elapsed_secs: f64,

    // Edit mode state
    timeline: Timeline,
    waveforms: HashMap<usize, WaveformData>,
    pcm_bank: PcmBank,
    playback: TimelinePlayback,
    playhead_ms: u64,
    is_playing: bool,
    selected_clip: Option<ClipRef>,
    snap_guide_ms: Option<u64>,
    crop_mode: bool,
    zoom_px_per_sec: f32,
    scroll_ms: u64,
    is_loading_media: bool,
    edit_preview_handle: Option<widget::image::Handle>,
    video_stream: Option<VideoPreviewStream>,
    last_video_stream_seq: u64,
    frame_req_id: u64,
    last_applied_frame_req: u64,
    last_decoded_src_ms: Option<(u64, u64)>,

    // Sub-windows
    export_state: Option<ExportWindowState>,
    export_progress: Option<Arc<ExportProgress>>,
    settings_window_id: Option<window::Id>,
}

impl cosmic::Application for NettleApp {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "io.github.tealeafshark.Nettle";

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(
        mut core: cosmic::Core,
        _flags: Self::Flags,
    ) -> (Self, Task<cosmic::Action<Self::Message>>) {
        core.window.content_container = false;

        let settings = NettleSettings::load();
        let about = About::default()
            .name(fl!("app-title"))
            .icon(widget::icon::from_svg_bytes(APP_ICON).symbolic(false))
            .author("Built by TeaLeafShark")
            .version(env!("CARGO_PKG_VERSION"))
            .license(env!("CARGO_PKG_LICENSE"));

        let mut app = Self {
            core,
            context_page: ContextPage::default(),
            about,
            key_binds: HashMap::new(),
            settings,
            mode: AppMode::Record,
            status_error: None,

            capture_target: CaptureTarget::FullScreen,
            portal_session: None,
            pending_record_fd: None,
            capture_worker: None,
            record_preview_handle: None,
            last_record_preview_seq: 0,
            record_crop: CropRect::default(),
            is_recording: false,
            countdown_remaining: None,
            recording_elapsed_secs: 0.0,

            timeline: Timeline::default(),
            waveforms: HashMap::new(),
            pcm_bank: Arc::new(HashMap::new()),
            playback: TimelinePlayback::spawn(),
            playhead_ms: 0,
            is_playing: false,
            selected_clip: None,
            snap_guide_ms: None,
            crop_mode: false,
            zoom_px_per_sec: 72.0,
            scroll_ms: 0,
            is_loading_media: false,
            edit_preview_handle: None,
            video_stream: None,
            last_video_stream_seq: 0,
            frame_req_id: 0,
            last_applied_frame_req: 0,
            last_decoded_src_ms: None,

            export_state: None,
            export_progress: None,
            settings_window_id: None,
        };

        let title_task = app.update_title();
        (app, title_task)
    }

    fn header_start(&self) -> Vec<Element<'_, Self::Message>> {
        let menu_bar = menu::bar(vec![
            menu::Tree::with_children(
                menu::root(fl!("file")).apply(Element::from),
                menu::items(
                    &self.key_binds,
                    vec![
                        menu::Item::Button(fl!("open-video"), None, MenuAction::OpenVideo),
                        menu::Item::Button(fl!("export-video"), None, MenuAction::ExportVideo),
                        menu::Item::Divider,
                        menu::Item::Button(fl!("settings"), None, MenuAction::OpenSettings),
                        menu::Item::Button(fl!("about"), None, MenuAction::About),
                    ],
                ),
            ),
            menu::Tree::with_children(
                menu::root(fl!("edit-menu")).apply(Element::from),
                menu::items(
                    &self.key_binds,
                    vec![
                        menu::Item::Button(fl!("undo"), None, MenuAction::Undo),
                        menu::Item::Button(fl!("redo"), None, MenuAction::Redo),
                    ],
                ),
            ),
        ]);
        vec![menu_bar.into()]
    }

    fn header_center(&self) -> Vec<Element<'_, Self::Message>> {
        let edit_enabled = !self.timeline.is_empty() && !self.is_recording;

        let rec_btn = widget::button::custom(
            widget::row::with_capacity(2)
                .push(widget::icon::from_name("media-record-symbolic").size(14))
                .push(widget::text::caption_heading(fl!("record-mode")).size(12.5))
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([6, 14])
        .class(if self.mode == AppMode::Record {
            cosmic::theme::Button::Suggested
        } else {
            cosmic::theme::Button::Standard
        })
        .on_press_maybe((!self.is_recording).then_some(Message::SwitchMode(AppMode::Record)));

        let edit_btn = widget::tooltip(
            widget::button::custom(
                widget::row::with_capacity(2)
                    .push(widget::icon::from_name("edit-cut-symbolic").size(14))
                    .push(widget::text::caption_heading(fl!("edit-mode")).size(12.5))
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([6, 14])
            .class(if self.mode == AppMode::Edit {
                cosmic::theme::Button::Suggested
            } else {
                cosmic::theme::Button::Standard
            })
            .on_press_maybe(edit_enabled.then_some(Message::SwitchMode(AppMode::Edit))),
            widget::text::caption(if edit_enabled {
                "Switch to visual timeline editor"
            } else {
                "Record a clip or open a video first to unlock Edit Mode"
            }),
            widget::tooltip::Position::Bottom,
        );

        let pill = widget::row::with_capacity(2)
            .push(rec_btn)
            .push(edit_btn)
            .spacing(4)
            .align_y(Alignment::Center);

        vec![pill.into()]
    }

    fn header_end(&self) -> Vec<Element<'_, Self::Message>> {
        let settings_btn = widget::button::icon(widget::icon::from_name("emblem-system-symbolic"))
            .icon_size(16)
            .padding(6)
            .on_press(Message::OpenSettingsWindow)
            .tooltip("Settings (Ctrl+,)");
        vec![settings_btn.into()]
    }

    fn context_drawer(&self) -> Option<context_drawer::ContextDrawer<'_, Self::Message>> {
        if !self.core.window.show_context {
            return None;
        }
        Some(match self.context_page {
            ContextPage::About => context_drawer::about(
                &self.about,
                |url| Message::LaunchUrl(url.to_string()),
                Message::ToggleContextPage(ContextPage::About),
            ),
        })
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Self::Message> {
        if self.export_state.as_ref().is_some_and(|e| e.window_id == id) {
            return Some(Message::CloseExportWindow);
        }
        if self.settings_window_id == Some(id) {
            return Some(Message::CloseSettingsWindow);
        }
        None
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Self::Message> {
        if let Some(ref exp) = self.export_state
            && exp.window_id == id
        {
            return ui::export_window::view(exp, self.timeline.total_duration_ms());
        }
        if self.settings_window_id == Some(id) {
            return ui::settings_window::view(id, &self.settings);
        }
        widget::space::horizontal().into()
    }

    fn view(&self) -> Element<'_, Self::Message> {
        match self.mode {
            AppMode::Record => ui::record_view::view(
                self.capture_target,
                self.portal_session.as_ref(),
                self.record_preview_handle.as_ref(),
                self.record_crop,
                self.is_recording,
                self.countdown_remaining,
                self.recording_elapsed_secs,
                self.status_error.as_deref(),
                &self.settings,
            ),
            AppMode::Edit => ui::edit_view::view(
                &self.timeline,
                &self.waveforms,
                self.edit_preview_handle.as_ref(),
                self.playhead_ms,
                self.is_playing,
                self.selected_clip,
                self.snap_guide_ms,
                self.crop_mode,
                self.zoom_px_per_sec,
                self.scroll_ms,
                self.is_loading_media,
                self.status_error.as_deref(),
                &self.settings,
            ),
        }
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        let mut subs = vec![event::listen_with(|evt, status, win_id| match evt {
            Event::Window(window::Event::FileDropped(paths)) => {
                Some(Message::WindowFilesDropped(paths))
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if status == event::Status::Ignored =>
            {
                Some(Message::KeyShortcut(win_id, key, modifiers))
            }
            _ => None,
        })];

        // Live preview / elapsed timer tick while capture worker is active
        if self.capture_worker.is_some() {
            subs.push(Subscription::run(|| {
                cosmic::iced::stream::channel(
                    2,
                    |mut emitter: futures::channel::mpsc::Sender<Message>| async move {
                        let mut interval = tokio::time::interval(Duration::from_millis(70));
                        loop {
                            interval.tick().await;
                            let _ = emitter.send(Message::CapturePreviewTick).await;
                        }
                    },
                )
            }));
        }

        // Countdown timer
        if self.countdown_remaining.is_some() {
            subs.push(Subscription::run(|| {
                cosmic::iced::stream::channel(
                    2,
                    |mut emitter: futures::channel::mpsc::Sender<Message>| async move {
                        let mut interval = tokio::time::interval(Duration::from_secs(1));
                        interval.tick().await; // skip immediate first tick
                        loop {
                            interval.tick().await;
                            let _ = emitter.send(Message::RecordCountdownTick).await;
                        }
                    },
                )
            }));
        }

        // Edit mode playback ticker
        if self.is_playing {
            subs.push(Subscription::run(|| {
                cosmic::iced::stream::channel(
                    2,
                    |mut emitter: futures::channel::mpsc::Sender<Message>| async move {
                        let mut interval = tokio::time::interval(Duration::from_millis(45));
                        loop {
                            interval.tick().await;
                            let _ = emitter.send(Message::EditPlaybackTick).await;
                        }
                    },
                )
            }));
        }

        // Export progress polling
        if self.export_state.as_ref().is_some_and(|e| e.is_exporting) {
            subs.push(Subscription::run(|| {
                cosmic::iced::stream::channel(
                    2,
                    |mut emitter: futures::channel::mpsc::Sender<Message>| async move {
                        let mut interval = tokio::time::interval(Duration::from_millis(120));
                        loop {
                            interval.tick().await;
                            let _ = emitter.send(Message::ExportProgressTick).await;
                        }
                    },
                )
            }));
        }

        Subscription::batch(subs)
    }

    #[allow(clippy::too_many_lines)]
    fn update(&mut self, message: Self::Message) -> Task<cosmic::Action<Self::Message>> {
        match message {
            // --- Mode Switching ---
            Message::SwitchMode(mode) => {
                if mode == AppMode::Edit && self.timeline.is_empty() {
                    return Task::none();
                }
                if self.is_recording {
                    return Task::none();
                }
                if mode == AppMode::Record {
                    self.stop_edit_playback();
                } else {
                    // Pause live capture preview when entering Edit Mode to save CPU
                    if let Some(worker) = self.capture_worker.take() {
                        tokio::task::spawn_blocking(move || {
                            let _ = worker.stop_gracefully();
                        });
                    }
                }
                self.mode = mode;
                self.status_error = None;
                return self.update_title();
            }

            // --- Record Mode ---
            Message::RecordSelectTarget(target) => {
                if !self.is_recording {
                    let changed_source_kind = (self.capture_target == CaptureTarget::SingleApp)
                        != (target == CaptureTarget::SingleApp);
                    self.capture_target = target;
                    if target == CaptureTarget::CroppedArea && self.record_crop.is_full_frame() {
                        // Start with a clear centered crop box so handles are immediately visible
                        self.record_crop = CropRect {
                            x: 0.15,
                            y: 0.15,
                            w: 0.70,
                            h: 0.70,
                        };
                    }
                    if changed_source_kind {
                        self.stop_capture_worker();
                        self.portal_session = None;
                        self.record_preview_handle = None;
                    }
                }
            }
            Message::RecordPickSource => {
                self.status_error = None;
                let old_worker = self.capture_worker.take();
                let old_session = self.portal_session.take();
                self.pending_record_fd = None;
                let target = self.capture_target;
                let show_cursor = self.settings.show_cursor;
                return Task::perform(
                    async move {
                        if let Some(w) = old_worker {
                            let _ = tokio::task::spawn_blocking(move || w.stop_gracefully()).await;
                        }
                        if let Some(s) = old_session {
                            s.close().await;
                        }
                        request_screencast(target, show_cursor).await
                    },
                    |res| cosmic::Action::App(Message::RecordPreviewSessionReady(res)),
                );
            }
            Message::RecordPreviewSessionReady(res) => match res {
                Ok((session, fd)) => {
                    self.status_error = None;
                    match CaptureWorker::start_preview(&session, fd.as_raw_fd()) {
                        Ok(worker) => {
                            self.capture_worker = Some(Arc::new(worker));
                            self.last_record_preview_seq = 0;
                        }
                        Err(err) => {
                            self.status_error = Some(err);
                        }
                    }
                    self.portal_session = Some(session);
                }
                Err(err) => {
                    self.status_error = Some(err);
                }
            },
            Message::RecordSessionReadyForCapture(res) => match res {
                Ok((session, fd)) => {
                    self.status_error = None;
                    self.portal_session = Some(session);
                    self.pending_record_fd = Some(fd);
                    if self.settings.countdown_secs > 0 {
                        self.countdown_remaining = Some(self.settings.countdown_secs);
                    } else {
                        self.launch_pending_recording();
                    }
                }
                Err(err) => {
                    self.status_error = Some(err);
                    self.portal_session = None;
                    self.pending_record_fd = None;
                    self.record_preview_handle = None;
                }
            },
            Message::RecordSetCrop(crop) => {
                self.record_crop = crop.clamped();
            }
            Message::RecordCycleFps => {
                self.settings.capture_fps = if self.settings.capture_fps >= 60 { 30 } else { 60 };
                self.settings.save();
            }
            Message::RecordCycleCountdown => {
                self.settings.countdown_secs = match self.settings.countdown_secs {
                    0 => 3,
                    3 => 5,
                    _ => 0,
                };
                self.settings.save();
            }
            Message::RecordStartPressed => {
                // In Cropped Area mode, if no preview is active yet, open the monitor preview
                // first so the user can drag the 8-handle crop box to frame their area!
                if self.capture_target == CaptureTarget::CroppedArea
                    && self.portal_session.is_none()
                {
                    return self.update(Message::RecordPickSource);
                }
                return self.prepare_fresh_session_for_recording();
            }
            Message::RecordCountdownTick => {
                if let Some(rem) = self.countdown_remaining {
                    if rem <= 1 {
                        self.countdown_remaining = None;
                        self.launch_pending_recording();
                    } else {
                        self.countdown_remaining = Some(rem - 1);
                    }
                }
            }
            Message::RecordCancelCountdown => {
                self.countdown_remaining = None;
                self.pending_record_fd = None;
                if let Some(s) = self.portal_session.take() {
                    return Task::perform(
                        async move {
                            s.close().await;
                        },
                        |()| cosmic::Action::App(Message::Noop),
                    );
                }
            }
            Message::RecordStop => {
                self.is_recording = false;
                self.countdown_remaining = None;
                let old_session = self.portal_session.take();
                if let Some(worker) = self.capture_worker.take() {
                    return Task::perform(
                        async move {
                            let path = tokio::task::spawn_blocking(move || worker.stop_gracefully())
                                .await
                                .ok()
                                .flatten();
                            if let Some(s) = old_session {
                                s.close().await;
                            }
                            path
                        },
                        |path| cosmic::Action::App(Message::RecordFinalized(path)),
                    );
                } else if let Some(s) = old_session {
                    return Task::perform(
                        async move {
                            s.close().await;
                        },
                        |()| cosmic::Action::App(Message::Noop),
                    );
                }
            }
            Message::RecordFinalized(maybe_path) => {
                self.recording_elapsed_secs = 0.0;
                self.portal_session = None;
                self.record_preview_handle = None;
                if let Some(path) = maybe_path {
                    if path.is_file() {
                        return self.update(Message::LoadVideoPath(path));
                    } else {
                        self.status_error =
                            Some("Recording file was not created (check terminal logs)".into());
                    }
                }
            }
            Message::CapturePreviewTick => {
                if let Some(ref worker) = self.capture_worker {
                    if self.is_recording {
                        self.recording_elapsed_secs = worker.elapsed_secs();
                    }
                    if let Some(frame) = worker.latest_frame()
                        && frame.seq != self.last_record_preview_seq
                    {
                        self.last_record_preview_seq = frame.seq;
                        self.record_preview_handle = Some(widget::image::Handle::from_rgba(
                            frame.width,
                            frame.height,
                            frame.rgba,
                        ));
                    }
                    if let Some(err) = worker.last_error() {
                        self.status_error = Some(err);
                    }
                    if !worker.is_running() && self.is_recording {
                        self.is_recording = false;
                        let partial_path = worker.output_path();
                        let old_session = self.portal_session.take();
                        let close_task = if let Some(s) = old_session {
                            Task::perform(
                                async move {
                                    s.close().await;
                                },
                                |()| cosmic::Action::App(Message::Noop),
                            )
                        } else {
                            Task::none()
                        };
                        // Matroska (.mkv) is crash-safe: if the COSMIC portal crashed mid-capture,
                        // recover whatever was already recorded into Edit Mode!
                        if let Some(path) = partial_path
                            && std::fs::metadata(&path).is_ok_and(|m| m.len() > 16_384)
                        {
                            self.status_error = Some(
                                "COSMIC portal reset mid-recording — recovered recorded clip!"
                                    .into(),
                            );
                            let load_task = self.update(Message::LoadVideoPath(path));
                            return Task::batch([close_task, load_task]);
                        }
                        return close_task;
                    }
                }
            }

            // --- Loading Video into Edit Mode ---
            Message::OpenVideoDialog => {
                return Task::perform(
                    async move {
                        let dialog = file_chooser::open::Dialog::new().title("Open Video to Edit");
                        match dialog.open_file().await {
                            Ok(resp) => resp.url().to_file_path().ok(),
                            Err(_) => None,
                        }
                    },
                    |maybe_path| match maybe_path {
                        Some(p) => cosmic::Action::App(Message::LoadVideoPath(p)),
                        None => cosmic::Action::App(Message::Noop),
                    },
                );
            }
            Message::WindowFilesDropped(paths) => {
                if let Some(first) = paths.into_iter().find(|p| p.is_file()) {
                    return self.update(Message::LoadVideoPath(first));
                }
            }
            Message::LoadVideoPath(path) => {
                self.stop_edit_playback();
                self.is_loading_media = true;
                self.status_error = None;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || load_media_bundle(&path))
                            .await
                            .unwrap_or_else(|e| Err(format!("Media loader panicked: {e}")))
                    },
                    |res| cosmic::Action::App(Message::MediaLoaded(res)),
                );
            }
            Message::MediaLoaded(res) => {
                self.is_loading_media = false;
                match res {
                    Ok(bundle) => {
                        let tl = Timeline::from_source(bundle.source);
                        let src_id = tl.primary_source().map(|s| s.id).unwrap_or(1);
                        let mut pcm_map = HashMap::new();
                        for (stream_idx, pcm) in bundle.pcm_streams {
                            pcm_map.insert((src_id, stream_idx), pcm);
                        }
                        self.pcm_bank = Arc::new(pcm_map);
                        self.waveforms = bundle.waveforms;
                        self.selected_clip = tl.video_clips.first().map(|c| ClipRef::Video(c.id));
                        self.timeline = tl;
                        self.playhead_ms = 0;
                        self.scroll_ms = 0;
                        self.crop_mode = false;
                        self.last_decoded_src_ms = None;
                        self.edit_preview_handle = bundle
                            .initial_frame
                            .map(|(w, h, rgba)| widget::image::Handle::from_rgba(w, h, rgba));
                        if self.settings.auto_open_editor || self.mode == AppMode::Edit {
                            self.stop_capture_worker();
                            self.mode = AppMode::Edit;
                        }
                        return self.update_title();
                    }
                    Err(err) => {
                        self.status_error = Some(err);
                    }
                }
            }

            // --- Edit Mode Playback & Scrubbing ---
            Message::EditPlayPause => {
                if self.timeline.is_empty() {
                    return Task::none();
                }
                if self.is_playing {
                    self.stop_edit_playback();
                } else {
                    if self.playhead_ms >= self.timeline.total_duration_ms() {
                        self.playhead_ms = 0;
                    }
                    self.playback
                        .play_from(&self.timeline, &self.pcm_bank, self.playhead_ms);
                    self.is_playing = true;
                    self.sync_video_stream_for_playhead();
                }
            }
            Message::EditPlaybackTick => {
                let pos = self.playback.position_ms();
                self.playhead_ms = pos.min(self.timeline.total_duration_ms());
                if !self.playback.is_playing() {
                    self.stop_edit_playback();
                    return self.request_preview_frame_for_playhead();
                }
                self.sync_video_stream_for_playhead();
                if let Some(ref stream) = self.video_stream
                    && let Some(frame) = stream.latest_frame()
                    && frame.seq != self.last_video_stream_seq
                {
                    self.last_video_stream_seq = frame.seq;
                    self.edit_preview_handle = Some(widget::image::Handle::from_rgba(
                        frame.width,
                        frame.height,
                        frame.rgba,
                    ));
                }
            }
            Message::EditStepFrame(dir) => {
                self.stop_edit_playback();
                let step = 100i64 * dir;
                let total = self.timeline.total_duration_ms();
                self.playhead_ms = (self.playhead_ms as i64 + step).clamp(0, total as i64) as u64;
                return self.request_preview_frame_for_playhead();
            }
            Message::TimelineScrub(ms) => {
                self.stop_edit_playback();
                self.playhead_ms = ms.min(self.timeline.total_duration_ms());
                return self.request_preview_frame_for_playhead();
            }
            Message::TimelineClickEmpty(ms) => {
                self.stop_edit_playback();
                self.selected_clip = None;
                self.playhead_ms = ms.min(self.timeline.total_duration_ms());
                return self.request_preview_frame_for_playhead();
            }
            Message::FrameDecoded { req_id, frame } => {
                if req_id > self.last_applied_frame_req {
                    self.last_applied_frame_req = req_id;
                    self.edit_preview_handle =
                        frame.map(|(w, h, rgba)| widget::image::Handle::from_rgba(w, h, rgba));
                }
            }

            // --- Timeline Editing Operations ---
            Message::TimelineBeginClipDrag(target) => {
                self.stop_edit_playback();
                self.selected_clip = Some(target);
                self.timeline.push_undo();
                self.snap_guide_ms = None;
            }
            Message::TimelineMoveClip { target, start_ms } => {
                let (_, snap) = self.timeline.move_clip(target, start_ms, self.playhead_ms);
                self.snap_guide_ms = snap;
                return self.request_preview_frame_for_playhead();
            }
            Message::TimelineTrimLeft { target, start_ms } => {
                self.timeline.trim_clip_left(target, start_ms);
                return self.request_preview_frame_for_playhead();
            }
            Message::TimelineTrimRight { target, end_ms } => {
                self.timeline.trim_clip_right(target, end_ms);
                return self.request_preview_frame_for_playhead();
            }
            Message::TimelineEndClipDrag => {
                self.snap_guide_ms = None;
            }
            Message::TimelineWheelScroll(dy) => {
                let factor = if dy > 0.0 { 1.12 } else { 0.89 };
                self.zoom_px_per_sec = (self.zoom_px_per_sec * factor).clamp(16.0, 220.0);
            }
            Message::EditSliceAtPlayhead => {
                self.stop_edit_playback();
                if self.timeline.slice_at(self.playhead_ms, self.selected_clip) {
                    self.status_error = None;
                }
            }
            Message::EditToggleLink => {
                if let Some(sel) = self.selected_clip {
                    self.timeline.toggle_link(sel);
                }
            }
            Message::EditDeleteSelected(ripple) => {
                self.stop_edit_playback();
                if let Some(sel) = self.selected_clip
                    && self.timeline.delete_clip(sel, ripple)
                {
                    self.selected_clip = None;
                    let total = self.timeline.total_duration_ms();
                    self.playhead_ms = self.playhead_ms.min(total);
                    return self.request_preview_frame_for_playhead();
                }
            }
            Message::EditToggleCropMode => {
                self.crop_mode = !self.crop_mode;
            }
            Message::EditBeginCropDrag => {
                self.timeline.push_undo();
            }
            Message::EditSetCrop(crop) => {
                let clean = if crop.is_full_frame() {
                    None
                } else {
                    Some(crop.clamped())
                };
                if let Some(ClipRef::Video(vid)) = self.selected_clip
                    && let Some(c) = self.timeline.video_clips.iter_mut().find(|c| c.id == vid)
                {
                    c.crop = clean;
                } else {
                    self.timeline.global_crop = clean;
                }
            }
            Message::EditCropAspect(maybe_ratio) => {
                self.timeline.push_undo();
                let (w, h) = self
                    .timeline
                    .primary_source()
                    .map(|s| (s.width, s.height))
                    .unwrap_or((1920, 1080));
                let rect = match maybe_ratio {
                    Some(r) => CropRect::centered_aspect(w, h, r),
                    None => CropRect::default(),
                };
                return self.update(Message::EditSetCrop(rect));
            }
            Message::EditToggleSnap => {
                self.timeline.snap_enabled = !self.timeline.snap_enabled;
            }
            Message::EditToggleTrackMute(idx) => {
                if idx < self.timeline.track_muted.len() {
                    self.timeline.push_undo();
                    self.timeline.track_muted[idx] = !self.timeline.track_muted[idx];
                }
            }
            Message::EditToggleSelectedAudioMute => {
                if let Some(ClipRef::Audio(aid)) = self.selected_clip
                    && let Some(c) = self.timeline.audio_clips.iter_mut().find(|c| c.id == aid)
                {
                    c.muted = !c.muted;
                }
            }
            Message::EditSetSelectedAudioGain(db) => {
                if let Some(ClipRef::Audio(aid)) = self.selected_clip
                    && let Some(c) = self.timeline.audio_clips.iter_mut().find(|c| c.id == aid)
                {
                    c.gain_db = db.clamp(-24.0, 12.0);
                }
            }
            Message::EditSetZoom(z) => {
                self.zoom_px_per_sec = z.clamp(16.0, 220.0);
            }
            Message::EditSetScrollMs(ms) => {
                self.scroll_ms = ms;
            }
            Message::EditUndo => {
                self.stop_edit_playback();
                if self.timeline.undo() {
                    return self.request_preview_frame_for_playhead();
                }
            }
            Message::EditRedo => {
                self.stop_edit_playback();
                if self.timeline.redo() {
                    return self.request_preview_frame_for_playhead();
                }
            }

            // --- Export Window ---
            Message::OpenExportWindow => {
                if self.timeline.is_empty() {
                    return Task::none();
                }
                self.stop_edit_playback();
                if let Some(ref exp) = self.export_state {
                    return window::gain_focus(exp.window_id);
                }
                let win_settings = window::Settings {
                    size: Size::new(560.0, 420.0),
                    min_size: Some(Size::new(480.0, 360.0)),
                    decorations: false,
                    transparent: true,
                    ..Default::default()
                };
                let (win_id, open_task) = window::open(win_settings);
                let base_name = self
                    .timeline
                    .primary_source()
                    .and_then(|s| s.path.file_stem())
                    .and_then(|s| s.to_str())
                    .map(|s| format!("{s}-edited"))
                    .unwrap_or_else(|| "nettle-export".to_string());

                self.export_state = Some(ExportWindowState {
                    window_id: win_id,
                    format: self.settings.default_export_format,
                    quality: self.settings.default_export_quality,
                    file_name: base_name,
                    output_dir: self.settings.save_dir.clone(),
                    is_exporting: false,
                    progress_permille: 0,
                    result: None,
                });
                let title_task =
                    self.set_window_title("Export Video — Nettle".to_string(), win_id);
                return Task::batch([
                    open_task.discard(),
                    title_task,
                    window::enable_blur(win_id),
                ]);
            }
            Message::CloseExportWindow => {
                if let Some(ref p) = self.export_progress {
                    p.cancelled.store(true, Ordering::Relaxed);
                }
                self.export_progress = None;
                if let Some(exp) = self.export_state.take() {
                    return window::close(exp.window_id);
                }
            }
            Message::ExportSetFormat(fmt) => {
                if let Some(ref mut exp) = self.export_state {
                    exp.format = fmt;
                    exp.result = None;
                }
            }
            Message::ExportSetQuality(q) => {
                if let Some(ref mut exp) = self.export_state {
                    exp.quality = q;
                    exp.result = None;
                }
            }
            Message::ExportSetFileName(name) => {
                if let Some(ref mut exp) = self.export_state {
                    exp.file_name = name;
                    exp.result = None;
                }
            }
            Message::ExportPickFolder => {
                return Task::perform(
                    async move {
                        let dialog = file_chooser::open::Dialog::new().title("Choose Export Folder");
                        match dialog.open_folder().await {
                            Ok(resp) => resp.url().to_file_path().ok(),
                            Err(_) => None,
                        }
                    },
                    |maybe| match maybe {
                        Some(p) => cosmic::Action::App(Message::ExportFolderPicked(p)),
                        None => cosmic::Action::App(Message::Noop),
                    },
                );
            }
            Message::ExportFolderPicked(dir) => {
                if let Some(ref mut exp) = self.export_state {
                    exp.output_dir = dir;
                }
            }
            Message::ExportStart => {
                if let Some(ref mut exp) = self.export_state {
                    let clean_name = exp.file_name.trim();
                    let stem = if clean_name.is_empty() {
                        "nettle-export"
                    } else {
                        clean_name
                    };
                    let out_path = exp
                        .output_dir
                        .join(format!("{stem}.{}", exp.format.extension()));
                    let fmt = exp.format;
                    let qual = exp.quality;
                    let tl = self.timeline.clone();
                    let progress = Arc::new(ExportProgress::default());
                    exp.is_exporting = true;
                    exp.progress_permille = 0;
                    exp.result = None;
                    self.export_progress = Some(Arc::clone(&progress));

                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                run_export(&tl, out_path, fmt, qual, progress)
                            })
                            .await
                            .unwrap_or_else(|e| Err(format!("Export thread failed: {e}")))
                        },
                        |res| cosmic::Action::App(Message::ExportFinished(res)),
                    );
                }
            }
            Message::ExportCancel => {
                if let Some(ref p) = self.export_progress {
                    p.cancelled.store(true, Ordering::Relaxed);
                }
            }
            Message::ExportProgressTick => {
                if let (Some(exp), Some(prog)) = (&mut self.export_state, &self.export_progress) {
                    exp.progress_permille = prog.permille.load(Ordering::Relaxed);
                }
            }
            Message::ExportFinished(res) => {
                self.export_progress = None;
                if let Some(ref mut exp) = self.export_state {
                    exp.is_exporting = false;
                    if res.is_ok() {
                        exp.progress_permille = 1000;
                    }
                    exp.result = Some(res);
                }
            }
            Message::ExportRevealOutput(path) => {
                let target = path.parent().unwrap_or(&path);
                let _ = open::that_detached(target);
            }

            // --- Settings Window ---
            Message::OpenSettingsWindow => {
                if let Some(win_id) = self.settings_window_id {
                    return window::gain_focus(win_id);
                }
                let win_settings = window::Settings {
                    size: Size::new(660.0, 560.0),
                    min_size: Some(Size::new(540.0, 440.0)),
                    decorations: false,
                    transparent: true,
                    ..Default::default()
                };
                let (win_id, open_task) = window::open(win_settings);
                self.settings_window_id = Some(win_id);
                let title_task = self.set_window_title("Settings — Nettle".to_string(), win_id);
                return Task::batch([
                    open_task.discard(),
                    title_task,
                    window::enable_blur(win_id),
                ]);
            }
            Message::CloseSettingsWindow => {
                if let Some(win_id) = self.settings_window_id.take() {
                    return window::close(win_id);
                }
            }
            Message::SettingsPickSaveDir => {
                return Task::perform(
                    async move {
                        let dialog =
                            file_chooser::open::Dialog::new().title("Choose Recordings Folder");
                        match dialog.open_folder().await {
                            Ok(resp) => resp.url().to_file_path().ok(),
                            Err(_) => None,
                        }
                    },
                    |maybe| match maybe {
                        Some(p) => cosmic::Action::App(Message::SettingsSaveDirPicked(p)),
                        None => cosmic::Action::App(Message::Noop),
                    },
                );
            }
            Message::SettingsSaveDirPicked(dir) => {
                self.settings.save_dir = dir;
                self.settings.save();
            }
            Message::SettingsSetShowCursor(v) => {
                self.settings.show_cursor = v;
                self.settings.save();
            }
            Message::SettingsSetRecordSystemAudio(v) => {
                self.settings.record_system_audio = v;
                self.settings.save();
            }
            Message::SettingsSetRecordMicAudio(v) => {
                self.settings.record_mic_audio = v;
                self.settings.save();
            }
            Message::SettingsSetSeparateMicTrack(v) => {
                self.settings.separate_mic_track = v;
                self.settings.save();
            }
            Message::SettingsSetAutoOpenEditor(v) => {
                self.settings.auto_open_editor = v;
                self.settings.save();
            }
            Message::SettingsSetStageOpacity(v) => {
                self.settings.stage_opacity = v.clamp(0.15, 1.0);
                self.settings.save();
            }
            Message::SettingsSetPanelOpacity(v) => {
                self.settings.panel_opacity = v.clamp(0.50, 1.0);
                self.settings.save();
            }
            Message::SettingsSetDefaultExportFormat(v) => {
                self.settings.default_export_format = v;
                self.settings.save();
            }
            Message::SettingsSetDefaultExportQuality(v) => {
                self.settings.default_export_quality = v;
                self.settings.save();
            }
            Message::SettingsReset => {
                self.settings = NettleSettings::default();
                self.settings.save();
            }

            // --- Sub-window & Shortcuts ---
            Message::DragSubWindow(id) => return window::drag(id),
            Message::KeyShortcut(win_id, key, modifiers) => {
                if self.settings_window_id == Some(win_id)
                    && matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape))
                {
                    return self.update(Message::CloseSettingsWindow);
                }
                if self.export_state.as_ref().is_some_and(|e| e.window_id == win_id)
                    && matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape))
                {
                    return self.update(Message::CloseExportWindow);
                }
                if self.core.main_window_id().is_none_or(|id| id == win_id) {
                    return self.handle_shortcut(key, modifiers);
                }
            }
            Message::ToggleContextPage(page) => {
                if self.context_page == page {
                    self.core.window.show_context = !self.core.window.show_context;
                } else {
                    self.context_page = page;
                    self.core.window.show_context = true;
                }
            }
            Message::LaunchUrl(url) => {
                let _ = open::that_detached(&url);
            }
            Message::Noop => {}
        }

        Task::none()
    }
}

impl NettleApp {
    fn stop_capture_worker(&mut self) {
        if let Some(worker) = self.capture_worker.take() {
            tokio::task::spawn_blocking(move || {
                let _ = worker.stop_gracefully();
            });
        }
    }

    fn stop_edit_playback(&mut self) {
        self.playback.stop();
        if let Some(stream) = self.video_stream.take() {
            stream.stop();
        }
        self.last_video_stream_seq = 0;
        self.is_playing = false;
    }

    fn sync_video_stream_for_playhead(&mut self) {
        let active = self.timeline.video_at(self.playhead_ms);
        match active {
            None => {
                if let Some(stream) = self.video_stream.take() {
                    stream.stop();
                }
                self.edit_preview_handle = None;
            }
            Some((clip, src_ms)) => {
                let already_streaming = self
                    .video_stream
                    .as_ref()
                    .is_some_and(|s| s.clip_id == clip.id);
                if !already_streaming {
                    if let Some(old) = self.video_stream.take() {
                        old.stop();
                    }
                    self.last_video_stream_seq = 0;
                    if let Some(src) = self.timeline.source_by_id(clip.source_id) {
                        self.video_stream = VideoPreviewStream::start(
                            clip.id,
                            src.path.clone(),
                            src_ms,
                            src.width,
                            src.height,
                        );
                    }
                }
            }
        }
    }

    fn prepare_fresh_session_for_recording(&mut self) -> Task<cosmic::Action<Message>> {
        let old_preview = self.capture_worker.take();
        let old_session = self.portal_session.take();
        self.pending_record_fd = None;
        let target = self.capture_target;
        let show_cursor = self.settings.show_cursor;

        Task::perform(
            async move {
                if let Some(prev) = old_preview {
                    let _ = tokio::task::spawn_blocking(move || prev.stop_gracefully()).await;
                }
                if let Some(s) = old_session {
                    s.close().await;
                }
                request_screencast(target, show_cursor).await
            },
            |res| cosmic::Action::App(Message::RecordSessionReadyForCapture(res)),
        )
    }

    fn launch_pending_recording(&mut self) {
        let Some(ref session) = self.portal_session else {
            return;
        };
        let Some(fd) = self.pending_record_fd.take() else {
            return;
        };
        let out_path = next_recording_path(&self.settings.save_dir);
        let crop = if self.capture_target == CaptureTarget::CroppedArea
            && !self.record_crop.is_full_frame()
        {
            Some(self.record_crop)
        } else {
            None
        };
        let cfg = RecordingConfig {
            output_path: out_path,
            fps: self.settings.capture_fps,
            crop,
            record_system_audio: self.settings.record_system_audio,
            record_mic_audio: self.settings.record_mic_audio,
            separate_mic_track: self.settings.separate_mic_track,
        };
        match CaptureWorker::start_recording(session, fd.as_raw_fd(), &cfg) {
            Ok(worker) => {
                self.capture_worker = Some(Arc::new(worker));
                self.is_recording = true;
                self.recording_elapsed_secs = 0.0;
                self.last_record_preview_seq = 0;
                self.status_error = None;
            }
            Err(err) => {
                self.status_error = Some(err);
                self.is_recording = false;
            }
        }
    }

    fn request_preview_frame_for_playhead(&mut self) -> Task<cosmic::Action<Message>> {
        let Some((clip, src_ms)) = self.timeline.video_at(self.playhead_ms) else {
            self.edit_preview_handle = None;
            self.last_decoded_src_ms = None;
            return Task::none();
        };
        // Quantize frame requests to 80 ms buckets so continuous scrubbing/playback stays snappy
        let bucket = (clip.source_id, src_ms / 80);
        if self.last_decoded_src_ms == Some(bucket) {
            return Task::none();
        }
        self.last_decoded_src_ms = Some(bucket);

        let Some(src) = self.timeline.source_by_id(clip.source_id) else {
            return Task::none();
        };
        let path = src.path.clone();
        let w = src.width;
        let h = src.height;
        self.frame_req_id = self.frame_req_id.wrapping_add(1);
        let req_id = self.frame_req_id;

        Task::perform(
            async move {
                let frame =
                    tokio::task::spawn_blocking(move || decode_frame_at(&path, src_ms, w, h, 880))
                        .await
                        .ok()
                        .flatten();
                (req_id, frame)
            },
            |(req_id, frame)| cosmic::Action::App(Message::FrameDecoded { req_id, frame }),
        )
    }

    fn handle_shortcut(
        &mut self,
        key: keyboard::Key,
        modifiers: keyboard::Modifiers,
    ) -> Task<cosmic::Action<Message>> {
        if modifiers.control() {
            match key.as_ref() {
                keyboard::Key::Character("o") | keyboard::Key::Character("O") => {
                    return self.update(Message::OpenVideoDialog);
                }
                keyboard::Key::Character("e") | keyboard::Key::Character("E") => {
                    return self.update(Message::OpenExportWindow);
                }
                keyboard::Key::Character(",") => {
                    return self.update(Message::OpenSettingsWindow);
                }
                keyboard::Key::Character("z") | keyboard::Key::Character("Z") => {
                    if modifiers.shift() {
                        return self.update(Message::EditRedo);
                    }
                    return self.update(Message::EditUndo);
                }
                _ => {}
            }
            return Task::none();
        }

        if self.mode != AppMode::Edit {
            return Task::none();
        }

        match key.as_ref() {
            keyboard::Key::Character(" ") => return self.update(Message::EditPlayPause),
            keyboard::Key::Character("s") | keyboard::Key::Character("S") => {
                return self.update(Message::EditSliceAtPlayhead);
            }
            keyboard::Key::Character("u") | keyboard::Key::Character("U") => {
                return self.update(Message::EditToggleLink);
            }
            keyboard::Key::Character("c") | keyboard::Key::Character("C") => {
                return self.update(Message::EditToggleCropMode);
            }
            keyboard::Key::Character(",") => return self.update(Message::EditStepFrame(-1)),
            keyboard::Key::Character(".") => return self.update(Message::EditStepFrame(1)),
            keyboard::Key::Named(keyboard::key::Named::Delete | keyboard::key::Named::Backspace) => {
                return self.update(Message::EditDeleteSelected(modifiers.shift()));
            }
            _ => {}
        }

        Task::none()
    }

    fn update_title(&mut self) -> Task<cosmic::Action<Message>> {
        let title = match self.mode {
            AppMode::Record => "Nettle — Record".to_string(),
            AppMode::Edit => {
                if let Some(name) = self
                    .timeline
                    .primary_source()
                    .and_then(|s| s.path.file_name())
                    .and_then(|s| s.to_str())
                {
                    format!("{name} — Nettle Edit")
                } else {
                    "Nettle — Edit".to_string()
                }
            }
        };
        if let Some(id) = self.core.main_window_id() {
            self.set_window_title(title, id)
        } else {
            Task::none()
        }
    }
}
