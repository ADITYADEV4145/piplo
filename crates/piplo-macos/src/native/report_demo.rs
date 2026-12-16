use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString, NSURL};
use piplo_workflows::{Scope, fixture};
use std::{
    io::{self, BufRead, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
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
    let root = fixture()?;
    let source = Scope::open(root.path())?;
    let target = Scope::open(output)?;
    println!("Offline · synthetic reports · no network or app activation during writing.");
    println!("Type: Compare the latest two reports and make a summary");
    let mut input = io::stdin().lock();
    require(
        &mut input,
        "compare the latest two reports and make a summary",
    )?;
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
    let mut draft = target.prepare(&source, comparison)?;
    println!(
        "Output: {}\n{}",
        draft.destination(&target).display(),
        draft.diff()
    );
    println!(
        "Type approve, then switch to a disposable TextEdit document in five seconds and keep typing. Type stop before delivery to cancel."
    );
    require(&mut input, "approve")?;
    drop(input);
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    let (command, commands) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else {
                break;
            };
            match line.trim().to_ascii_lowercase().as_str() {
                "stop" => {
                    signal.store(true, Ordering::Release);
                    let _ = command.try_send(false);
                    break;
                }
                "reveal" => {
                    let _ = command.try_send(true);
                }
                _ => (),
            }
        }
    });
    std::thread::sleep(Duration::from_secs(5));
    if stop.load(Ordering::Acquire) {
        return Err(io::Error::other("cancelled before writing"));
    }
    let workspace = NSWorkspace::sharedWorkspace();
    let frontmost = || {
        workspace.frontmostApplication().and_then(|app| {
            let id = app.bundleIdentifier()?.to_string();
            Some((id, app.processIdentifier()))
        })
    };
    let before = frontmost().filter(|(id, _)| id == "com.apple.TextEdit")
        .ok_or_else(|| io::Error::other("TextEdit is not frontmost; open a disposable document and keep it focused before approving again"))?;
    let receipt = draft.publish(&source, &target, &stop)?;
    let unchanged = frontmost().as_ref() == Some(&before);
    println!(
        "Verified {} ({} bytes); TextEdit frontmost before and after: {unchanged}.",
        receipt.path.display(),
        receipt.bytes
    );
    println!(
        "Optional: switch back and type reveal in 20 seconds to show the verified draft in Finder. This explicitly changes focus."
    );
    io::stdout().flush()?;
    if commands.recv_timeout(Duration::from_secs(20)) == Ok(true) {
        let path = receipt
            .path
            .to_str()
            .ok_or_else(|| io::Error::other("Finder requires a UTF-8 file path"))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        workspace.activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    }
    Ok(())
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
