use super::*;
use crate::ext::{CmdOutput, FakeCmd};

fn chosen(s: &str) -> Result<Pick, Unsupported> {
    Ok(Pick::Chosen(s.into()))
}

#[test]
fn macos_folder_picker_trims_the_trailing_slash() {
    let fake = FakeCmd::new();
    fake.on("osascript -e", CmdOutput::ok("/work/app/\n"));
    assert_eq!(pick_folder(&fake, "macos"), chosen("/work/app"));
    let spec = &fake.specs()[0];
    assert_eq!(spec.program, "osascript");
    assert_eq!(spec.args[0], "-e");
    assert!(spec.args[1].to_string_lossy().contains("choose folder"));
    assert!(spec.args[1].to_string_lossy().contains("Finder"));
    assert_eq!(spec.timeout, Some(Duration::from_secs(300)));
}

#[test]
fn backslashes_are_trimmed_after_slashes_once_each() {
    let fake = FakeCmd::new();
    fake.on("osascript", CmdOutput::ok("C:\\work\\\n"));
    assert_eq!(pick_folder(&fake, "macos"), chosen("C:\\work"));
    let fake = FakeCmd::new();
    fake.on("osascript", CmdOutput::ok("/a//"));
    assert_eq!(pick_folder(&fake, "macos"), chosen("/a"));
}

#[test]
fn linux_uses_zenity_and_reports_a_missing_one() {
    let fake = FakeCmd::new();
    fake.on("zenity", CmdOutput::ok("/home/x/proj\n"));
    assert_eq!(pick_folder(&fake, "linux"), chosen("/home/x/proj"));
    assert_eq!(
        fake.calls(),
        ["zenity --file-selection --directory --title=Choose the project directory"]
    );
    let none = FakeCmd::new();
    none.missing("zenity");
    assert_eq!(
        pick_folder(&none, "linux"),
        Err(Unsupported(
            "Native picker requires 'zenity' on Linux. Enter the path manually or install zenity."
                .into()
        ))
    );
}

#[test]
fn cancel_and_timeout() {
    let fake = FakeCmd::new();
    fake.once("zenity", CmdOutput::fail(1, ""));
    fake.once("zenity", CmdOutput::ok("  \n"));
    fake.once(
        "zenity",
        CmdOutput {
            timed_out: true,
            ..CmdOutput::default()
        },
    );
    assert_eq!(pick_folder(&fake, "linux"), Ok(Pick::Cancelled));
    assert_eq!(pick_folder(&fake, "linux"), Ok(Pick::Cancelled));
    assert_eq!(pick_folder(&fake, "linux"), Ok(Pick::TimedOut));
}

#[test]
fn other_systems_are_unsupported() {
    let fake = FakeCmd::new();
    assert_eq!(
        pick_folder(&fake, "windows"),
        Err(Unsupported(
            "folder picker is not supported on windows".into()
        ))
    );
    assert_eq!(
        pick_file(&fake, "linux", ""),
        Err(Unsupported(
            "file picker currently works only on macOS — enter the path manually".into()
        ))
    );
    assert!(fake.calls().is_empty());
}

#[test]
fn the_file_picker_passes_the_default_location_and_keeps_the_path_as_is() {
    let fake = FakeCmd::new();
    fake.on("osascript", CmdOutput::ok("/work/app/PLAN.md\n"));
    assert_eq!(
        pick_file(&fake, "macos", "/work/app"),
        chosen("/work/app/PLAN.md")
    );
    let spec = &fake.specs()[0];
    assert_eq!(spec.args.len(), 3);
    assert_eq!(spec.args[2], "/work/app");
    assert!(spec.args[1].to_string_lossy().contains("choose file"));
    pick_file(&fake, "macos", "").unwrap();
    assert_eq!(fake.specs()[1].args.len(), 2);
    let slash = FakeCmd::new();
    slash.on("osascript", CmdOutput::ok("/dir/\n"));
    assert_eq!(pick_file(&slash, "macos", ""), chosen("/dir/"));
}

#[test]
fn a_picker_that_cannot_start_is_unsupported_not_a_crash() {
    let fake = FakeCmd::new();
    fake.missing("osascript");
    let err = pick_folder(&fake, "macos").unwrap_err();
    assert!(err.0.starts_with("native picker could not be started"));
}
