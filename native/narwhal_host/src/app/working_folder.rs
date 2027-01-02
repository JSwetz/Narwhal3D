// SPDX-License-Identifier: GPL-3.0-or-later
//! SetWorkingFolder (#1946): the folder in which the file choosers start, until the app
//! closes. OURS: a document with a file of its own still saves and exports beside that file;
//! what is opened or imported comes from the working folder. No Undo step: a setting of the
//! app, not of the document.
use super::docstate::DocPrompt;
use super::file_dialogs::start_dir;
use super::{App, Changed};
use std::path::{Path, PathBuf};

pub(super) const NAME: &str = "SetWorkingFolder";

impl App {
    /// The folder a chooser starts in: to open a file, the working folder, else the
    /// document's; to save one, the document's, else the working folder. Else the home
    /// folder. A working folder that is gone counts as none.
    pub(super) fn chooser_dir(&self, open: bool) -> PathBuf {
        let doc = self.doc_file();
        let beside = doc.as_deref().and_then(Path::parent);
        let beside = beside.filter(|d| !d.as_os_str().is_empty() && d.is_dir());
        let working = self.working_folder.as_deref().filter(|d| d.is_dir());
        let first = if open {
            working.or(beside)
        } else {
            beside.or(working)
        };
        first.map_or_else(|| start_dir(None), Path::to_path_buf)
    }

    pub(super) fn working_folder_question(&self) -> String {
        match &self.working_folder {
            Some(d) => format!("Working folder (now {}):", d.display()),
            None => "Working folder:".into(),
        }
    }

    /// `SetWorkingFolder` with the folder typed or chosen; `None` asks for it.
    pub(super) fn set_working_folder(&mut self, typed: Option<PathBuf>) -> Result<String, String> {
        let Some(typed) = typed else {
            self.doc_prompt = Some(DocPrompt::WorkingFolder);
            self.ask_states();
            return Ok(String::new());
        };
        let folder = super::nzcmds::user_path(&typed.to_string_lossy());
        let shown = folder.display();
        if !folder.is_dir() {
            let why = if folder.exists() {
                "is not a folder"
            } else {
                "does not exist"
            };
            let kept = match &self.working_folder {
                Some(d) => format!("the working folder is still {}", d.display()),
                None => "no working folder is set".into(),
            };
            return Err(format!("{NAME}: {shown} {why}; {kept}"));
        }
        let said = format!("{NAME}: the file windows now start in {shown}");
        self.working_folder = Some(folder);
        Ok(said)
    }

    /// The typed answer; Enter alone keeps what is set.
    pub(super) fn working_folder_input(&mut self, line: &str) -> Changed {
        if line.is_empty() {
            self.doc_prompt = Some(DocPrompt::WorkingFolder);
            return self.doc_prompt_cancel();
        }
        let said = self.set_working_folder(Some(line.into()));
        self.hud.cmd.message(said.unwrap_or_else(|e| e));
        self.sync();
        Changed {
            redraw: true,
            ..Default::default()
        }
    }
}

#[cfg(test)]
#[path = "working_folder_tests.rs"]
mod tests;
