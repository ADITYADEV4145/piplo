use crate::package::checked;
use piplo_models::store::{Artifact, Manifest, Store as Model};
use piplo_providers::ledger::{Ledger, Unit};
use piplo_workflows::{Step, Store, Workflow};
use std::{fs, io, path::Path, process::Command};

fn require(condition: bool, message: &str) -> io::Result<()> {
    condition
        .then_some(())
        .ok_or_else(|| io::Error::other(message))
}

fn bundle_probe(app: &Path) -> io::Result<()> {
    let output =
        checked(Command::new(app.join("Contents/MacOS/piplo-desktop")).arg("--verify-bundle"))?;
    require(
        output.stdout == b"Bundled synthetic reports readable.\n",
        "unexpected bundle probe result",
    )
}

pub(crate) fn run(bundle: &Path, root: &Path) -> io::Result<()> {
    require(
        cfg!(all(target_os = "macos", target_arch = "aarch64")),
        "bundle-test requires Apple Silicon macOS",
    )?;
    fs::create_dir(root)?;
    let applications = root.join("Applications");
    let state = root.join("Application Support/Piplo");
    fs::create_dir(&applications)?;
    fs::create_dir_all(&state)?;
    let installed = applications.join("Piplo.app");
    let replacement = applications.join("Piplo.next.app");
    let retired = applications.join("Piplo.previous.app");

    checked(Command::new("/usr/bin/ditto").arg(bundle).arg(&installed))?;
    bundle_probe(&installed)?;
    println!("PASS clean install and first headless bundle launch");

    let database = state.join("spend.sqlite3");
    checked(Command::new("/usr/bin/sqlite3").arg(&database).arg(
        "CREATE TABLE spend_lease (id INTEGER PRIMARY KEY, day INTEGER NOT NULL, unit INTEGER NOT NULL, amount INTEGER NOT NULL CHECK(amount >= 0), status INTEGER NOT NULL CHECK(status BETWEEN 0 AND 2)) STRICT;
         INSERT INTO spend_lease VALUES (1, 17, 0, 42, 1);"
    ))?;
    let teach_path = state.join("teach.sqlite3");
    let workflow = Workflow::new(vec![Step::LatestTwo, Step::Table, Step::PreviewDraft])?;
    Store::open(&teach_path)?.save("local workflow", &workflow)?;

    checked(Command::new("/usr/bin/ditto").arg(bundle).arg(&replacement))?;
    fs::rename(&installed, &retired)?;
    fs::rename(&replacement, &installed)?;
    bundle_probe(&installed)?;
    let ledger = Ledger::open(&database).map_err(|e| io::Error::other(format!("{e:?}")))?;
    ledger
        .verified(17, Unit::NanoUsd)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let spend = ledger
        .day(17, Unit::NanoUsd)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    require(
        spend.provider == 42 && spend.verified_completions == 1,
        "migration lost existing spend or could not record verification",
    )?;
    require(
        Store::open(&teach_path)?.load("local workflow")? == Some((1, workflow)),
        "bundle replacement lost saved workflow",
    )?;
    println!("PASS same-build bundle replacement and additive synthetic state migration");

    let source = root.join("model-fixture");
    let model_root = state.join("model");
    fs::create_dir(&source)?;
    fs::write(source.join("fixture.weights"), b"synthetic-model")?;
    let model = Model::new(
        &model_root,
        Manifest {
            source: "synthetic test fixture",
            revision: "1",
            license: "test fixture",
            runtime: "none",
            files: &[Artifact {
                name: "fixture.weights",
                bytes: 15,
                sha256: "6bd8f29788b203c2c450e1f34c8de0bd01b55eb7f05d55d24672b070251e1d64",
            }],
        },
    );
    let generation = model.import(&source, |_, _, _| {})?;
    require(
        model.active()? == generation,
        "synthetic model was not activated",
    )?;
    model.remove()?;
    require(
        !model_root.join("active").exists() && !generation.exists(),
        "removed model is still on disk",
    )?;
    bundle_probe(&installed)?;
    println!("PASS verified synthetic model removal with the bundle still usable");

    fs::remove_dir_all(&installed)?;
    fs::remove_dir_all(&retired)?;
    require(
        fs::read_dir(&applications)?.next().is_none() && database.is_file() && teach_path.is_file(),
        "uninstall did not remove only the app copies",
    )?;
    println!("PASS uninstall preserved user data");
    Ok(())
}
