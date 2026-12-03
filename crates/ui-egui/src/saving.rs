//! Saving a presentation to its file on another computer (`ssh://…`) in the background: the
//! upload can take seconds, so a window shows the file being saved and the time so far instead of
//! freezing. A file someone else changed on the server since it was opened asks before it is
//! replaced; a failed save leaves the presentation unsaved and says why.

use crate::SlideApp;
use crate::app::files::SaveOutcome;
use craft::platform::clock::monotonic_ms;
use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::dialog::BlockingOverlay;
use craft::ui::display::{Shade, Text};
use deckcraft_engine::cmd::file::{RemoteSave, RemoteSaved, finish_remote_save, remote_save};
use deckcraft_engine::remote::RemoteError;
use serde_json::json;
use std::sync::mpsc::{Receiver, TryRecvError};

/// A presentation being uploaded on a background thread.
pub struct Saving {
    pub job: RemoteSave,
    pub started_ms: f64,
    /// Close the presentation once it is saved (Close › Save).
    pub close_after: bool,
    rx: Receiver<Result<RemoteSaved, RemoteError>>,
}

impl Saving {
    /// The file name shown in the window.
    pub fn name(&self) -> String {
        self.job.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(&self.job.path).to_string()
    }

    /// The server shown in the window.
    pub fn server(&self) -> String {
        deckcraft_engine::remote::RemotePath::parse(&self.job.path).map(|p| p.server()).unwrap_or_default()
    }
}

impl SlideApp {
    /// Save the presentation `uid` to its file on another computer without blocking the window;
    /// `overwrite` replaces the file there even if someone else changed it. False when nothing was
    /// started (its file isn't on another computer, or the presentation is closed): the caller
    /// saves the usual way. The answer settles the save through [`Self::poll_saving`].
    pub(crate) fn save_remote_in_background(&mut self, uid: u64, overwrite: bool, close_after: bool) -> bool {
        if let Some(s) = &self.saving {
            let name = s.name();
            self.set_status(format!("Still saving {name}"));
            return true;
        }
        if !self.activate_uid(uid) {
            return false;
        }
        let Some(job) = remote_save(&self.session, None, None, overwrite) else { return false };
        let (tx, rx) = std::sync::mpsc::channel();
        let upload = job.clone();
        let spawned = std::thread::Builder::new().name("deckcraft-save".into()).spawn(move || {
            let _ = tx.send(upload.run());
        });
        if spawned.is_err() {
            return false;
        }
        self.saving = Some(Saving { job, started_ms: monotonic_ms(), close_after, rx });
        true
    }

    /// Take the upload's result when it has arrived and settle the save that started it.
    pub(crate) fn poll_saving(&mut self) {
        let Some(s) = &self.saving else { return };
        let r = match s.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(RemoteError::Failed(format!("{}: saving stopped unexpectedly", s.job.path))),
        };
        let Some(s) = self.saving.take() else { return };
        let uid = s.job.uid;
        match r {
            Ok(saved) => {
                let open = finish_remote_save(&mut self.session, &s.job, saved.stamp);
                self.save_settled(uid, SaveOutcome::Saved);
                self.set_status(format!("Saved {}", s.job.path));
                if open && s.close_after && self.activate_uid(uid) {
                    let _ = self.run("file.close", json!({}));
                }
            }
            Err(RemoteError::Changed) => {
                // The save has not failed: the answer decides whether it replaces the file there.
                self.dialogs.remote_change = Some(crate::dialogs::remote::RemoteChange { path: s.job.path, uid, close_after: s.close_after });
                self.open_dialog("remoteChanged", json!({}));
                self.save_settled(uid, SaveOutcome::Pending);
            }
            Err(RemoteError::Failed(e)) => {
                self.save_settled(uid, SaveOutcome::Failed(e.clone()));
                self.notify(format!("The presentation wasn't saved. {e}"));
            }
        }
    }

    /// Make the presentation `uid` the active one; false when it is closed.
    pub(crate) fn activate_uid(&mut self, uid: u64) -> bool {
        match self.session.documents().iter().position(|d| d.uid == uid) {
            Some(i) => {
                self.session.set_active(i);
                true
            }
            None => false,
        }
    }

    /// The progress window over everything while a presentation uploads. It has no Cancel: a
    /// stopped upload could still have replaced the file. ssh gives up on a server that stops
    /// answering.
    pub(crate) fn saving_ui(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &self.saving else { return };
        let (name, server) = (s.name(), s.server());
        let secs = ((monotonic_ms() - s.started_ms) / 1000.0).max(0.0);
        let mut open = true;
        BlockingOverlay::new("Saving presentation").scrim(true).opened(Bind::bound(&mut open)).message(format!("Saving {name} to {server}…")).show(
            ui,
            |ui, _| {
                Text::new(format!("Uploading: {secs:.0} s")).shade(Shade::Muted).show(ui);
            },
        );
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::test_harness::harness;
    use deckcraft_engine::Session;
    use serde_json::json;

    /// A presentation opened from another computer, without a server: its file is `path`.
    fn remote_app(path: &str) -> egui_kittest::Harness<'static, SlideApp> {
        let mut s = Session::new();
        let f = deckcraft_engine::cmd::file::LoadedFile {
            path: path.into(),
            doc: Default::default(),
            native: true,
            damaged: Default::default(),
            stamp: Some("1 1".into()),
        };
        let token = s.stage_loaded(f);
        s.execute("file.adopt", &json!({"path": path, "token": token})).unwrap();
        harness(s, crate::Services::default())
    }

    /// The upload's result, as if the thread had sent it.
    fn answered(app: &mut SlideApp, result: Result<RemoteSaved, RemoteError>, close_after: bool) {
        let job = remote_save(&app.session, None, None, false).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(result).unwrap();
        app.saving = Some(Saving { job, started_ms: 0.0, close_after, rx });
        app.poll_saving();
    }

    /// Save on a file from another computer uploads in the background; when it fails the
    /// presentation stays unsaved and the reason is shown.
    #[test]
    fn a_failed_upload_leaves_the_presentation_unsaved_and_says_why() {
        // `.invalid` never resolves: the thread's own ssh fails, and its answer is replaced below.
        let mut h = remote_app("ssh://deckcraft-test.invalid/~/deck.pptx");
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        h.state_mut().save();
        assert!(h.state().saving.is_some(), "the upload runs on a thread");
        assert!(h.state().session.active().unwrap().is_dirty(), "not saved before the upload ends");
        h.state_mut().saving = None;
        answered(h.state_mut(), Err(RemoteError::Failed("ssh: Could not resolve hostname".into())), false);
        assert!(h.state().session.active().unwrap().is_dirty());
        h.run_steps(1);
        assert!(
            craft::ui::runtime::toast::snapshot(&h.ctx).iter().any(|(_, card)| {
                card.toast.message.as_str().contains("resolve") || card.toast.title.as_ref().is_some_and(|title| title.as_str().contains("resolve"))
            }),
            "the reason is shown"
        );
    }

    /// Someone else changed the file there: the app asks before replacing it, and closes nothing.
    #[test]
    fn a_file_changed_on_the_server_asks_first() {
        let mut h = remote_app("ssh://box/~/deck.pptx");
        answered(h.state_mut(), Err(RemoteError::Changed), true);
        assert_eq!(h.state().dialogs.requests.last().map(|r| r.id.as_str()), Some("remoteChanged"));
        assert_eq!(h.state().session.documents().len(), 1, "Close › Save doesn't close an unsaved presentation");
    }

    /// Close › Save closes the presentation once the upload succeeded.
    #[test]
    fn close_after_saving_closes_once_saved() {
        let mut h = remote_app("ssh://box/~/deck.pptx");
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        answered(h.state_mut(), Ok(RemoteSaved { stamp: Some("2 2".into()), bytes: 1 }), true);
        h.run_steps(1);
        assert!(h.state().session.documents().is_empty());
    }
}
