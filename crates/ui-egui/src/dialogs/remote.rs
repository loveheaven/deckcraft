//! Files on another computer, reached through ssh: Open from SSH Server, and the question asked
//! when Save finds that someone else changed the file there.

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use deckcraft_engine::remote::RemotePath;
use egui::Context;
use serde_json::Value;

use crate::SlideApp;

/// The save a "changed on the server" question answers for.
pub(crate) struct RemoteChange {
    /// The file on the server (`ssh://…`).
    pub path: String,
    /// The presentation the upload came from.
    pub uid: u64,
    /// Close the presentation once it is saved (Close › Save).
    pub close_after: bool,
}

/// The server and folder of the file from another computer opened last, to start from.
fn last_remote(app: &SlideApp) -> Option<(String, String)> {
    let p = app.ui.recent.iter().find_map(|r| RemotePath::parse(r).ok())?;
    let folder = match p.path.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/"),
        None => "~/".to_string(),
    };
    Some((p.server(), folder))
}

/// File › Open from SSH Server…: a server and the path of a presentation there. It opens in the
/// background like File › Open, and Save writes it back there.
pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
    let (server, folder) = last_remote(app).unwrap_or_default();
    let fields = DialogFields::from_pairs([("server", server), ("path", folder)]);
    HostedParamDialog::new(ctx, "openRemote", fields, move |fields| {
        let rows = vec![
            Param::new("server", "Server:", ParamKind::text("")).hint("user@host, host:port or a Host from ~/.ssh/config"),
            Param::new("path", "File:", ParamKind::text("")).hint("/srv/decks/plan.pptx or ~/plan.pptx"),
        ];
        ParamDialog::new("openRemote", "Open from SSH Server", rows)
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_label("Open".into())
            .footer_note("Your ssh settings, keys and agent are used. A server that asks for a password can't be used: add a key for it.")
    })
}

/// Opens the named file on the server, in the background like File › Open.
pub(crate) fn finish_open(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
    let location = RemotePath::location(result.fields.text("server").unwrap_or_default(), result.fields.text("path").unwrap_or_default())?;
    app.open_path_in_background(&location);
    Ok(())
}

/// Save found the file on the server changed since it was opened: replace it, or keep it (the
/// presentation stays unsaved, to save under another name). Enter doesn't replace.
pub(crate) fn open_changed(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
    let name = app
        .dialogs
        .remote_change
        .as_ref()
        .map_or_else(String::new, |change| change.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(&change.path).to_string());
    HostedParamDialog::new(ctx, "remoteChanged", DialogFields::default(), move |_| {
        ParamDialog::new("remoteChanged", "Save to the Server", Vec::new()).ok_label("Replace".into()).footer_note(format!(
            "“{name}” was changed on the server since you opened it.\n\
                 Replace it with your version? The changes made there will be lost. To keep both, cancel and save yours under another name."
        ))
    })
}

/// Replaces the file there with the presentation, as the question offered.
pub(crate) fn finish_changed(app: &mut SlideApp, _: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
    let Some(change) = app.dialogs.remote_change.take() else {
        return Err("the presentation is no longer waiting to be saved".into());
    };
    if !app.activate_uid(change.uid) {
        let name = change.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(&change.path);
        return Err(format!("{name} wasn't saved: the presentation is closed"));
    }
    if app.save_remote_in_background(change.uid, true, change.close_after) {
        return Ok(());
    }
    app.run("file.save", serde_json::json!({"overwrite": true})).map(|_| ())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::test_harness::harness;
    use deckcraft_engine::Session;

    /// The dialog starts from the server and folder of the last file opened from another computer.
    #[test]
    fn starts_from_the_last_server_and_folder() {
        let mut h = harness(Session::new(), crate::Services::default());
        let app = h.state_mut();
        assert_eq!(last_remote(app), None);
        app.ui.recent = vec!["/local/a.pptx".into(), "ssh://me@box:2200/srv/decks/q3.pptx".into(), "ssh://other/~/b.pptx".into()];
        assert_eq!(last_remote(app), Some(("me@box:2200".into(), "/srv/decks/".into())));
        app.ui.recent = vec!["ssh://other/~/b.pptx".into()];
        assert_eq!(last_remote(app), Some(("other".into(), "~/".into())));
    }
}
