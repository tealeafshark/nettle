// SPDX-License-Identifier: GPL-3.0-only

//! Wayland-native XDG Desktop Portal `ScreenCast` session handler via `ashpd`.

use crate::settings::CaptureTarget;
use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, Session};
use std::os::fd::OwnedFd;
use std::sync::Arc;

/// Live Wayland ScreenCast portal session holding the Screencast session, node ID,
/// and optional PipeWire serial. Call `close().await` when finished so D-Bus releases
/// the portal session and COSMIC clears the screen-sharing indicator immediately.
pub struct PortalSession {
    _proxy: Arc<Screencast>,
    session: Arc<Session<Screencast>>,
    pub node_id: u32,
    pub serial: Option<u64>,
    pub width: u32,
    pub height: u32,
    pub target: CaptureTarget,
}

impl Clone for PortalSession {
    fn clone(&self) -> Self {
        Self {
            _proxy: Arc::clone(&self._proxy),
            session: Arc::clone(&self.session),
            node_id: self.node_id,
            serial: self.serial,
            width: self.width,
            height: self.height,
            target: self.target,
        }
    }
}

impl PortalSession {
    /// Explicitly closes the XDG Desktop Portal ScreenCast session over D-Bus.
    pub async fn close(self) {
        let _ = self.session.close().await;
    }
}

impl std::fmt::Debug for PortalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PortalSession")
            .field("node_id", &self.node_id)
            .field("serial", &self.serial)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("target", &self.target)
            .finish()
    }
}

/// Opens a fresh Wayland ScreenCast portal session and returns `(PortalSession, pipewire_fd)`
/// for a single clean PipeWire consumer.
pub async fn request_screencast(
    target: CaptureTarget,
    show_cursor: bool,
) -> Result<(PortalSession, Arc<OwnedFd>), String> {
    let proxy = Screencast::new()
        .await
        .map_err(|e| format!("XDG ScreenCast portal unavailable: {e}"))?;

    let session = proxy
        .create_session(CreateSessionOptions::default())
        .await
        .map_err(|e| format!("Failed to create ScreenCast session: {e}"))?;

    let types = match target {
        CaptureTarget::FullScreen | CaptureTarget::CroppedArea => SourceType::MONITOR,
        CaptureTarget::SingleApp => SourceType::WINDOW,
    };

    let cursor_mode = if show_cursor {
        CursorMode::EMBEDDED
    } else {
        CursorMode::HIDDEN
    };

    let select_opts = SelectSourcesOptions::default()
        .set_sources(types)
        .set_multiple(false)
        .set_cursor_mode(cursor_mode)
        .set_persist_mode(PersistMode::DoNot);

    proxy
        .select_sources(&session, select_opts)
        .await
        .map_err(|e| format!("Source selection cancelled or failed: {e}"))?;

    let response = proxy
        .start(&session, None, StartCastOptions::default())
        .await
        .map_err(|e| format!("ScreenCast start failed: {e}"))?
        .response()
        .map_err(|e| format!("ScreenCast picker cancelled: {e}"))?;

    let stream = response
        .streams()
        .first()
        .ok_or_else(|| "No screen or window was selected".to_string())?;

    let node_id = stream.pipe_wire_node_id();
    let serial = stream.pipewire_serial();
    let (width, height) = stream
        .size()
        .map(|(w, h)| (w.max(64) as u32, h.max(64) as u32))
        .unwrap_or((1920, 1080));

    eprintln!(
        "[nettle] Portal ScreenCast opened: target={target:?} node_id={node_id} serial={serial:?} size={width}x{height}"
    );

    let pipewire_fd = proxy
        .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
        .await
        .map_err(|e| format!("Failed to open PipeWire remote FD: {e}"))?;

    let portal = PortalSession {
        _proxy: Arc::new(proxy),
        session: Arc::new(session),
        node_id,
        serial,
        width,
        height,
        target,
    };

    Ok((portal, Arc::new(pipewire_fd)))
}
