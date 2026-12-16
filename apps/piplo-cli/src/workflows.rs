use piplo_workflows::{Receipt, Recording, Scope, Step, Store, Workflow, bundled_reports, fixture};
use std::{
    ffi::OsString,
    io::{self, BufRead, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

const NAMES: &[&str] = &["r-dec.txt", "r-oct.txt", "r-nov.txt"];

pub fn demo(input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let root = fixture()?;
    let source = bundled_reports()?;
    let target = Scope::open(&root.path().join("drafts"))?;
    let mut comparison = None;
    let mut prepared = None::<piplo_workflows::Draft>;
    let mut last_receipt = None::<Receipt>;
    writeln!(output, "Offline · disposable reports · no account needed")?;
    writeln!(
        output,
        "Compare the latest two reports and make a summary → Actually, only compare latency and accuracy → Make it a table → preview → approve. Type stop any time before approval."
    )?;
    for line in input.lines() {
        let text = line?;
        match text.trim().to_ascii_lowercase().trim_end_matches('.') {
            "compare the latest two reports and make a summary" => {
                prepared = None;
                let selected = source.compare(NAMES)?;
                writeln!(
                    output,
                    "Selected: {}, {}",
                    selected.previous.source, selected.latest.source
                )?;
                comparison = Some(selected);
            }
            "actually, only compare latency and accuracy" => {
                prepared = None;
                if let Some(comparison) = &mut comparison {
                    comparison.focus_metrics();
                    writeln!(output, "Only latency and accuracy selected.")?;
                }
            }
            "make it a table" => {
                prepared = None;
                if let Some(comparison) = &mut comparison {
                    comparison.make_table();
                    writeln!(output, "Table selected.")?;
                }
            }
            "preview" => {
                if let Some(comparison) = &comparison {
                    let draft = target.prepare(&source, comparison.clone())?;
                    writeln!(
                        output,
                        "Output: {}\n{}",
                        draft.destination(&target).display(),
                        draft.diff()
                    )?;
                    prepared = Some(draft);
                }
            }
            "approve" => {
                if let Some(mut approved) = prepared.take() {
                    comparison = None;
                    let receipt = approved.publish(&source, &target, &AtomicBool::new(false))?;
                    writeln!(
                        output,
                        "Verified {} ({} bytes).",
                        receipt.path.display(),
                        receipt.bytes
                    )?;
                    last_receipt = Some(receipt);
                } else {
                    writeln!(output, "No fresh draft to approve.")?;
                }
            }
            "stop" => {
                comparison = None;
                prepared = None;
                writeln!(output, "Stopped. No pending write.")?;
            }
            "undo" => {
                if let Some(receipt) = last_receipt.as_mut() {
                    undo(receipt, &target, &mut output)?;
                } else {
                    writeln!(output, "No verified draft to undo.")?;
                }
            }
            "quit" => break,
            _ => writeln!(output, "Unknown command. Nothing written.")?,
        }
    }
    Ok(())
}

fn undo(receipt: &mut Receipt, output: &Scope, mut writer: impl Write) -> io::Result<()> {
    match receipt.undo(output) {
        Ok(()) => writeln!(writer, "Undo verified: removed {}", receipt.path.display()),
        Err(error) => writeln!(writer, "Undo refused: {error}"),
    }
}

pub fn teach(args: &[OsString], mut input: impl BufRead, mut writer: impl Write) -> io::Result<()> {
    let help = || {
        io::Error::other(
            "Experimental Teach: teach STORE review|save|edit|dry-run|replay NAME SOURCE OUTPUT FILE FILE... [--focused] [--table]; teach STORE delete NAME",
        )
    };
    let [db, action, name, args @ ..] = args else {
        return Err(help());
    };
    let action = action.to_str().ok_or_else(help)?;
    let name = name.to_str().ok_or_else(help)?;
    if action == "delete" && args.is_empty() {
        let store = Store::open(Path::new(db))?;
        writeln!(writer, "Deleted: {}", store.delete(name)?)?;
        return Ok(());
    }
    let [source, output, names @ ..] = args else {
        return Err(help());
    };
    let source = Scope::open(Path::new(source))?;
    let output = Scope::open(Path::new(output))?;
    let mut paired = Vec::new();
    let mut steps = vec![Step::LatestTwo];
    for argument in names {
        let arg = argument.to_str().ok_or_else(help)?;
        match arg {
            "--focused" => steps.push(Step::LatencyAndAccuracy),
            "--table" => steps.push(Step::Table),
            _ => paired.push(arg),
        }
    }
    steps.push(Step::PreviewDraft);
    match action {
        "review" | "save" | "edit" => {
            let (workflow, draft) = if action == "edit" {
                let workflow = Workflow::new(steps)?;
                let draft = workflow.dry_run(&source, &output, &paired)?;
                (workflow, draft)
            } else {
                let mut recording = Recording::start(&source, &output);
                for step in steps {
                    recording.record(step)?;
                }
                recording.review(&paired)?
            };
            writeln!(
                writer,
                "Experimental Teach · {:?}\nOutput: {}\n{}",
                workflow.steps(),
                draft.destination(&output).display(),
                draft.diff()
            )?;
            if action != "review" {
                let mut store = Store::open(Path::new(db))?;
                if action == "edit" && store.load(name)?.is_none() {
                    return Err(io::Error::other("no named workflow to edit"));
                }
                writeln!(
                    writer,
                    "Saved version {}. No report written.",
                    store.save(name, &workflow)?
                )?;
            }
        }
        "dry-run" | "replay" if steps.len() == 2 => {
            let store = Store::open(Path::new(db))?;
            let (version, workflow) = store
                .load(name)?
                .ok_or_else(|| io::Error::other("no named workflow"))?;
            let mut draft = workflow.dry_run(&source, &output, &paired)?;
            writeln!(
                writer,
                "Version {version} · requires fresh approval · no report written\nOutput: {}\n{}",
                draft.destination(&output).display(),
                draft.diff()
            )?;
            if action == "replay" {
                writeln!(
                    writer,
                    "Type approve to publish this draft, or stop to cancel."
                )?;
                writer.flush()?;
                let mut command = String::new();
                input.read_line(&mut command)?;
                if command.trim() != "approve" {
                    writeln!(writer, "Stopped. No report written.")?;
                    return Ok(());
                }
                if store.load(name)? != Some((version, workflow)) {
                    return Err(io::Error::other("workflow changed; review a fresh replay"));
                }
                let mut receipt = draft.publish(&source, &output, &AtomicBool::new(false))?;
                writeln!(
                    writer,
                    "Verified {} ({} bytes).",
                    receipt.path.display(),
                    receipt.bytes
                )?;
                writeln!(
                    writer,
                    "Type undo to remove the unedited draft, or press Return to finish."
                )?;
                writer.flush()?;
                command.clear();
                input.read_line(&mut command)?;
                if command.trim() == "undo" {
                    undo(&mut receipt, &output, &mut writer)?;
                }
            }
        }
        _ => return Err(help()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teach_replay_previews_then_requires_fresh_approval_for_one_write() {
        let root = fixture().unwrap();
        let destination = root.path().join("drafts");
        let mut args = vec![
            root.path().join("teach.sqlite3").into_os_string(),
            "save".into(),
            "monthly".into(),
            root.path().into(),
            destination.clone().into_os_string(),
            "r-nov.txt".into(),
            "r-dec.txt".into(),
        ];
        teach(&args, io::empty(), io::sink()).unwrap();
        args[1] = "replay".into();
        teach(&args, "stop\n".as_bytes(), io::sink()).unwrap();
        teach(&args, io::empty(), io::sink()).unwrap();
        args[1] = "dry-run".into();
        teach(&args, "approve\n".as_bytes(), io::sink()).unwrap();
        assert_eq!(std::fs::read_dir(&destination).unwrap().count(), 0);
        args[1] = "replay".into();
        let mut output = Vec::new();
        teach(&args, "approve\napprove\n".as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert_eq!(output.matches("Verified ").count(), 1);
        assert_eq!(std::fs::read_dir(&destination).unwrap().count(), 1);
        assert!(
            std::fs::read_to_string(destination.join("summary.md"))
                .unwrap()
                .contains("98.7 %")
        );
    }

    #[test]
    fn hero_corrections_and_stop_do_not_publish_stale_drafts() {
        let commands = "Compare the latest two reports and make a summary\nActually, only compare latency and accuracy\nMake it a table\npreview\nstop\napprove\nCompare the latest two reports and make a summary\nActually, only compare latency and accuracy\nMake it a table\npreview\napprove\napprove\n";
        let mut output = Vec::new();
        demo(commands.as_bytes(), &mut output).unwrap();
        let out = String::from_utf8(output).unwrap();
        assert!(out.contains("| accuracy | Missing | 98.7 % |"));
        assert!(out.contains("/fixtures/r-nov.txt"));
        assert!(out.contains("Stopped. No pending write.\nNo fresh draft to approve."));
        assert_eq!(out.matches("Verified ").count(), 1);
        assert_eq!(out.matches("No fresh draft to approve.").count(), 2);
    }
}
