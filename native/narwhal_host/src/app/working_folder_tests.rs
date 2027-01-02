// SPDX-License-Identifier: GPL-3.0-or-later
//! SetWorkingFolder (#1946) as typed: where each file chooser starts afterwards.
use crate::app::file_dialogs::tests::{chooser_app, scratch};
use crate::app::file_dialogs::{start_dir, FileRequest};
use crate::app::tests::{app, last, typed};
use crate::app::{App, Chosen};
use std::path::{Path, PathBuf};

fn esc(a: &mut App) {
    a.key(crate::app::Key::Esc, 0, "");
}

struct Folders(PathBuf);

impl Folders {
    fn new(tag: &str) -> Self {
        let root = scratch(tag);
        for d in ["work", "other", "own"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        Self(root)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set(a: &mut App, folder: &Path) {
    typed(a, &format!("SetWorkingFolder {}\n", folder.display()));
    let said = format!(
        "SetWorkingFolder: the file windows now start in {}",
        folder.display()
    );
    assert_eq!(last(a), said);
}

/// The title and the folder of every chooser asked.
fn starts(asked: &[FileRequest]) -> Vec<(&str, &Path)> {
    asked
        .iter()
        .map(|r| (r.title.as_str(), r.start_dir.as_path()))
        .collect()
}

#[test]
fn every_file_chooser_of_a_new_document_starts_in_the_typed_folder() {
    let f = Folders::new("wf-new");
    let (mut a, asked) = chooser_app(vec![None; 10]);
    typed(&mut a, "Open\n");
    assert_eq!(asked.borrow()[0].start_dir, start_dir(None));
    asked.borrow_mut().clear();
    set(&mut a, &f.at("work"));
    for word in ["Open", "Import", "Insert", "Picture"] {
        typed(&mut a, &format!("{word}\n"));
    }
    typed(&mut a, "ImportAnnotationStyles\nBrowse\n");
    esc(&mut a);
    typed(&mut a, "Point\n0,0,0\nSelAll\n");
    for word in ["Save", "SaveAs", "Export"] {
        typed(&mut a, &format!("{word}\n"));
    }
    a.library_choose("Library", true, &[]);
    let asked = asked.borrow();
    let work = f.at("work");
    let titles = [
        "Open",
        "Import",
        "Insert",
        "Picture",
        "Import Annotation Styles",
        "Save",
        "Save As",
        "Export",
        "Library",
    ];
    let want: Vec<(&str, &Path)> = titles.iter().map(|t| (*t, work.as_path())).collect();
    assert_eq!(starts(&asked), want);
    assert_eq!(asked[5].file_name.as_deref(), Some("Untitled.narwhal"));
    assert!(asked.iter().all(|r| !r.folder));
    assert_eq!(a.capture_request().start_dir, work);
}

#[test]
fn a_document_with_a_file_saves_beside_it_and_opens_from_the_working_folder() {
    let f = Folders::new("wf-own");
    let (mut a, asked) = chooser_app(vec![None; 6]);
    typed(&mut a, "Point\n0,0,0\n");
    let file = f.at("own").join("part.narwhal");
    typed(&mut a, &format!("Save {}\n", file.display()));
    assert_eq!(a.doc_file(), Some(file));
    typed(&mut a, "Open\n");
    set(&mut a, &f.at("work"));
    typed(&mut a, "SelAll\n");
    for word in ["SaveAs", "Export", "Open", "Import"] {
        typed(&mut a, &format!("{word}\n"));
    }
    let (own, work) = (f.at("own"), f.at("work"));
    let want = [
        ("Open", own.as_path()),
        ("Save As", own.as_path()),
        ("Export", own.as_path()),
        ("Open", work.as_path()),
        ("Import", work.as_path()),
    ];
    assert_eq!(starts(&asked.borrow()), want);
    assert_eq!(a.capture_request().start_dir, own);
}

#[test]
fn a_folder_that_is_not_there_or_a_file_is_refused_and_the_old_one_stays() {
    let f = Folders::new("wf-bad");
    let (gone, file) = (f.at("gone"), f.at("note.txt"));
    std::fs::write(&file, "x").unwrap();
    let mut a = app();
    typed(&mut a, &format!("SetWorkingFolder {}\n", gone.display()));
    assert_eq!(
        last(&a),
        format!(
            "SetWorkingFolder: {} does not exist; no working folder is set",
            gone.display()
        )
    );
    assert_eq!(a.chooser_dir(true), start_dir(None));
    set(&mut a, &f.at("work"));
    let work = f.at("work");
    for (bad, why) in [(&gone, "does not exist"), (&file, "is not a folder")] {
        // Typed with the command, and at its question.
        for line in ["SetWorkingFolder ", "SetWorkingFolder\n"] {
            typed(&mut a, &format!("{line}{}\n", bad.display()));
            let said = format!(
                "SetWorkingFolder: {} {why}; the working folder is still {}",
                bad.display(),
                work.display()
            );
            assert_eq!(last(&a), said);
            assert_eq!(a.chooser_dir(true), work);
        }
    }
}

#[test]
fn the_question_names_the_folder_and_esc_or_enter_keeps_it() {
    let f = Folders::new("wf-ask");
    let mut a = app();
    typed(&mut a, "SetWorkingFolder\n");
    assert_eq!(a.working_folder_question(), "Working folder:");
    assert!(a.doc_prompt.is_some());
    typed(&mut a, &format!("\"{}\"\n", f.at("work").display()));
    assert_eq!(a.chooser_dir(true), f.at("work"));
    assert!(a.doc_prompt.is_none());
    for enter in [false, true] {
        typed(&mut a, "SetWorkingFolder\n");
        let asks = format!("Working folder (now {}):", f.at("work").display());
        assert_eq!(a.working_folder_question(), asks);
        if enter {
            typed(&mut a, "\n");
        } else {
            esc(&mut a);
        }
        assert_eq!(last(&a), "SetWorkingFolder cancelled");
        assert!(a.doc_prompt.is_none());
        assert_eq!(a.chooser_dir(true), f.at("work"));
    }
}

#[test]
fn with_windows_the_folder_is_chosen_in_one_and_cancel_keeps_the_old() {
    let f = Folders::new("wf-win");
    let (mut a, asked) = chooser_app(vec![Some(f.at("work")), None, Some(f.at("other"))]);
    typed(&mut a, "SetWorkingFolder\n");
    assert_eq!(a.chooser_dir(true), f.at("work"));
    typed(&mut a, "SetWorkingFolder\n");
    assert_eq!(last(&a), "SetWorkingFolder cancelled");
    assert_eq!(a.chooser_dir(true), f.at("work"));
    typed(&mut a, "SetWorkingFolder\n");
    assert_eq!(a.chooser_dir(true), f.at("other"));
    let asked = asked.borrow();
    assert!(asked.iter().all(|r| r.folder && r.open));
    let (home, work) = (start_dir(None), f.at("work"));
    let title = "Set Working Folder";
    let want = [(title, &*home), (title, &*work), (title, &*work)];
    assert_eq!(starts(&asked), want);
}

/// The desktop's own folder window opens after the typed line is done, and where there is
/// none the command line asks.
#[test]
fn the_desktop_window_is_for_folders_and_without_one_the_command_line_asks() {
    let f = Folders::new("wf-desk");
    let mut a = app();
    set(&mut a, &f.at("work"));
    a.dialogs = true;
    a.file_chooser = |_, _, _, _| panic!("a file window");
    a.folder_chooser = |title, start| {
        assert_eq!(title, "Set Working Folder");
        Chosen::Path(start.parent().unwrap().join("other"))
    };
    typed(&mut a, "SetWorkingFolder\n");
    assert_eq!(a.chooser_dir(true), f.at("work"), "not yet");
    a.run_deferred_file();
    assert_eq!(a.chooser_dir(true), f.at("other"));
    assert!(a.refocus);
    a.folder_chooser = |_, _| Chosen::Cancelled;
    typed(&mut a, "SetWorkingFolder\n");
    a.run_deferred_file();
    assert_eq!(last(&a), "SetWorkingFolder cancelled");
    assert!(a.doc_prompt.is_none());
    a.folder_chooser = |_, _| Chosen::Unavailable;
    typed(&mut a, "SetWorkingFolder\n");
    a.run_deferred_file();
    assert!(a.doc_prompt.is_some());
    typed(&mut a, &format!("{}\n", f.at("work").display()));
    assert_eq!(a.chooser_dir(true), f.at("work"));
}

#[test]
fn it_stays_for_the_session_and_a_folder_that_is_gone_later_counts_as_none() {
    let f = Folders::new("wf-stay");
    let mut a = app();
    set(&mut a, &f.at("work"));
    assert!(!a.is_dirty());
    typed(&mut a, "New\n");
    assert_eq!(a.chooser_dir(true), f.at("work"));
    typed(&mut a, "Undo\n");
    assert_eq!(a.chooser_dir(true), f.at("work"));
    std::fs::remove_dir(f.at("work")).unwrap();
    assert_eq!(a.chooser_dir(true), start_dir(None));
    assert_eq!(a.chooser_dir(false), start_dir(None));
}

#[test]
fn the_file_menu_has_the_row_and_it_runs() {
    use narwhal_host_chrome::content::MenuRow;
    assert!(crate::app::HOST_RUN_COMMANDS.contains(&"SetWorkingFolder"));
    assert!(crate::help_lines::help_line("SetWorkingFolder").is_some());
    let mut a = app();
    a.enable_chrome().unwrap();
    let menus = a.hud.chrome.as_ref().unwrap().menus();
    let rows = &menus.iter().find(|(t, _)| t == "File").unwrap().1;
    let row = rows.iter().find(|r| r.label() == "Set Working Folder...");
    let Some(MenuRow::Item {
        command: Some(command),
        enabled: true,
        ..
    }) = row
    else {
        panic!("no enabled row");
    };
    let command = command.clone();
    a.run_chrome_command(&command);
    assert!(a.doc_prompt.is_some());
}
