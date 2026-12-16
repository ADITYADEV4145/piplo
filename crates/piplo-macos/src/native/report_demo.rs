use super::{action_fixture::run_hero_drive, report_status};
use objc2::rc::autoreleasepool;
use piplo_workflows::{Scope, bundled_reports};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

pub(crate) fn run_report_demo(output: &Path) -> u8 {
    match autoreleasepool(|_| run(output)) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Report demo stopped: {error}");
            1
        }
    }
}

fn run(output: &Path) -> io::Result<()> {
    let source = bundled_reports()?;
    let target = Scope::open(output)?;
    println!("Offline · synthetic reports · no network or app activation during writing.");
    println!("Type: Compare the latest two reports and make a summary");
    let mut input = io::stdin().lock();
    require(
        &mut input,
        "compare the latest two reports and make a summary",
    )?;
    println!("Guide and Drive use an isolated synthetic app window. Type drive to open it.");
    require(&mut input, "drive")?;
    if run_hero_drive() != 0 {
        return Err(io::Error::other(
            "Drive did not verify the filtered document; nothing written",
        ));
    }
    println!("Drive verified December draft #12. Return to Terminal for the offline comparison.");
    let mut comparison = source.compare(&["r-dec.txt", "r-oct.txt", "r-nov.txt"])?;
    println!(
        "Selected: {}, {}",
        comparison.previous.source, comparison.latest.source
    );
    println!("Type: Actually, only compare latency and accuracy");
    require(&mut input, "actually, only compare latency and accuracy")?;
    comparison.focus_metrics();
    println!("Type: Make it a table");
    require(&mut input, "make it a table")?;
    comparison.make_table();
    let draft = target.prepare(&source, comparison)?;
    println!(
        "Output: {}\n{}",
        draft.destination(&target).display(),
        draft.diff()
    );
    println!(
        "Type approve, then switch to a disposable TextEdit document within five seconds and keep typing. Use the Piplo menu-bar item to stop."
    );
    require(&mut input, "approve")?;
    io::stdout().flush()?;
    report_status::run(source, target, draft)
}

fn require(input: &mut impl BufRead, expected: &str) -> io::Result<()> {
    let mut line = String::new();
    input.read_line(&mut line)?;
    if line
        .trim()
        .trim_end_matches('.')
        .eq_ignore_ascii_case(expected)
    {
        Ok(())
    } else {
        Err(io::Error::other("no approved next step; nothing written"))
    }
}
