use super::ax::{TextPreview, window_text};
use crate::desktop_intent::{Intent, resolve_app};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
    NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use url::Url;

pub(super) struct App {
    name: String,
    bundle: String,
    path: PathBuf,
}

pub(super) enum Action {
    Open(App),
    Switch(Retained<NSRunningApplication>),
    Quit(Retained<NSRunningApplication>),
    Web {
        url: Url,
        handler: PathBuf,
    },
    Folder(PathBuf),
    Text {
        app: Retained<NSRunningApplication>,
        preview: TextPreview,
    },
}

pub(super) enum Resolved {
    Read(String),
    Preview { action: Action, label: String },
}

pub(super) enum Dispatched {
    Verified(&'static str),
    AwaitingReadback(Pending),
}

pub(super) struct Pending {
    target: Verify,
    deadline: Instant,
    success: String,
    unverified: &'static str,
}

enum Verify {
    App { bundle: String, path: PathBuf },
    Foreground(Retained<NSRunningApplication>),
    Exited(Retained<NSRunningApplication>),
    Web { url: Url, handler: PathBuf },
    Folder(PathBuf),
}

pub(super) fn resolve_blank_textedit(insert: String) -> Result<Resolved, &'static str> {
    let resolved = resolve(Intent::Type(insert))?;
    match &resolved {
        Resolved::Preview {
            action: Action::Text { preview, .. },
            ..
        } if preview.is_blank_document() => Ok(resolved),
        _ => Err("The focused TextEdit document is not blank."),
    }
}

pub(super) fn resolve(intent: Intent) -> Result<Resolved, &'static str> {
    let workspace = NSWorkspace::sharedWorkspace();
    let (action, label) = match intent {
        Intent::OpenApp(query) => {
            let mut apps = installed(&workspace);
            let index = resolve_app(&query, apps.iter().map(|app| app.name.as_str()))
                .ok_or("No unique installed app matched. Say the full app name.")?;
            let app = apps.swap_remove(index);
            let label = format!("Open {}?", app.name);
            (Action::Open(app), label)
        }
        Intent::SwitchApp(ref query) | Intent::QuitApp(ref query) => {
            let apps: Vec<_> = workspace
                .runningApplications()
                .iter()
                .filter(|app| {
                    app.processIdentifier() != std::process::id() as i32
                        && app.activationPolicy() == NSApplicationActivationPolicy::Regular
                })
                .filter_map(|app| Some((app.localizedName()?.to_string(), app)))
                .collect();
            let (name, app) = &apps[resolve_app(query, apps.iter().map(|(name, _)| name.as_str()))
                .ok_or("No unique running app matched. Say the full app name.")?];
            if matches!(intent, Intent::QuitApp(_)) {
                (
                    Action::Quit(app.clone()),
                    format!("Quit {name}? Unsaved work may prompt you."),
                )
            } else {
                (Action::Switch(app.clone()), format!("Switch to {name}?"))
            }
        }
        Intent::Browse(url) | Intent::Search(url) => {
            let ns_url = web_url(&url)?;
            let handler = workspace
                .URLForApplicationToOpenURL(&ns_url)
                .and_then(file_path)
                .ok_or("No default browser is available.")?;
            let label = if let Some((_, query)) = url.query_pairs().find(|(key, _)| key == "q")
                && url.host_str() == Some("www.google.com")
                && url.path() == "/search"
            {
                format!("Send {query:?} to Google Search?")
            } else {
                format!("Open {url} in your default browser?")
            };
            (Action::Web { url, handler }, label)
        }
        Intent::Folder(name) => {
            let folder = folder(&name).ok_or("No unique folder in your Home folder matched.")?;
            (
                Action::Folder(folder.clone()),
                format!("Show {} in Finder?", folder.display()),
            )
        }
        Intent::Describe { window } => {
            let app = foreground(&workspace).ok_or("Focus another app, then ask again.")?;
            let name = app
                .localizedName()
                .map_or_else(|| "Unknown app".into(), |name| name.to_string());
            let reply = if window {
                match window_text(app.processIdentifier(), "AXTitle") {
                    Some(title) => format!("{name}. Focused window: {title}"),
                    None => format!(
                        "{name} is frontmost. The window title is unavailable; check Accessibility permission."
                    ),
                }
            } else {
                format!("{name} is frontmost.")
            };
            return Ok(Resolved::Read(reply));
        }
        Intent::Type(insert) => {
            let app = foreground(&workspace).ok_or("Focus an editable TextEdit document first.")?;
            if app
                .bundleIdentifier()
                .is_none_or(|id| id.to_string() != "com.apple.TextEdit")
            {
                return Err("For safety, voice typing is limited to focused TextEdit documents.");
            }
            let label = format!("Insert {insert:?} at the current TextEdit selection?");
            let preview = TextPreview::observe(app.processIdentifier(), insert)
                .ok_or("No writable TextEdit selection. Focus the document and check Accessibility permission.")?;
            (Action::Text { app, preview }, label)
        }
        Intent::Refuse => return Err("Unsupported or unsafe address or command."),
    };
    Ok(Resolved::Preview { action, label })
}

impl Action {
    pub(super) fn dispatch(self, fresh: impl Fn() -> bool) -> Result<Dispatched, &'static str> {
        let workspace = NSWorkspace::sharedWorkspace();
        let (target, success, unverified) = match self {
            Self::Open(app) => {
                if bundle_id(&app.path).as_deref() != Some(&app.bundle) || !fresh() {
                    return Err("The approved application changed. No action taken.");
                }
                let configuration = NSWorkspaceOpenConfiguration::configuration();
                configuration.setActivates(true);
                let url = file_url(&app.path)?;
                workspace.openApplicationAtURL_configuration_completionHandler(
                    &url,
                    &configuration,
                    None,
                );
                (
                    Verify::App {
                        bundle: app.bundle,
                        path: app.path,
                    },
                    format!("Opened {}.", app.name),
                    "Requested the app, but it did not become frontmost.",
                )
            }
            Self::Switch(app) => {
                if app.isTerminated()
                    || !fresh()
                    || !app.activateWithOptions(NSApplicationActivationOptions::empty())
                {
                    return Err("The app is no longer available or did not accept activation.");
                }
                let name = app
                    .localizedName()
                    .map_or_else(|| "app".into(), |name| name.to_string());
                (
                    Verify::Foreground(app),
                    format!("Switched to {name}."),
                    "Requested activation, but the app did not become frontmost.",
                )
            }
            Self::Quit(app) => {
                if app.isTerminated() || !fresh() || !app.terminate() {
                    return Err("The app is no longer available or did not accept Quit.");
                }
                let name = app
                    .localizedName()
                    .map_or_else(|| "app".into(), |name| name.to_string());
                (
                    Verify::Exited(app),
                    format!("Quit {name}."),
                    "Quit was requested, but the app is still running. Check for a save prompt.",
                )
            }
            Self::Web { url, handler } => {
                let address = web_url(&url)?;
                if workspace
                    .URLForApplicationToOpenURL(&address)
                    .and_then(file_path)
                    .as_ref()
                    != Some(&handler)
                    || !fresh()
                    || !workspace.openURL(&address)
                {
                    return Err("The default browser changed or did not accept the address.");
                }
                (
                    Verify::Web { url, handler },
                    "Opened the address in your browser.".into(),
                    "The browser accepted the address, but Piplo could not verify the page.",
                )
            }
            Self::Folder(folder) => {
                let finder = workspace
                    .URLForApplicationWithBundleIdentifier(&NSString::from_str("com.apple.finder"))
                    .ok_or("Finder is unavailable.")?;
                let url = file_url(&folder)?;
                let configuration = NSWorkspaceOpenConfiguration::configuration();
                configuration.setActivates(true);
                if folder.canonicalize().ok().as_ref() != Some(&folder)
                    || !folder.is_dir()
                    || !fresh()
                {
                    return Err("The folder changed. No action taken.");
                }
                workspace.openURLs_withApplicationAtURL_configuration_completionHandler(
                    &NSArray::from_retained_slice(&[url]),
                    &finder,
                    &configuration,
                    None,
                );
                (
                    Verify::Folder(folder),
                    "Opened the folder in Finder.".into(),
                    "Requested the folder, but Piplo could not verify the Finder window.",
                )
            }
            Self::Text { app, preview } => {
                let verify = || fresh() && is_front(&workspace, &app);
                if !verify() {
                    return Err("The approved TextEdit window is no longer frontmost.");
                }
                preview.insert(app.processIdentifier(), verify)?;
                return Ok(Dispatched::Verified(
                    "Inserted text and verified it in TextEdit.",
                ));
            }
        };
        Ok(Dispatched::AwaitingReadback(Pending {
            target,
            deadline: Instant::now() + Duration::from_secs(5),
            success,
            unverified,
        }))
    }
}

impl Pending {
    pub(super) fn result(&self) -> Option<&str> {
        let workspace = NSWorkspace::sharedWorkspace();
        let front = workspace.frontmostApplication();
        let verified = match &self.target {
            Verify::App { bundle, path } => front.is_some_and(|app| {
                app.bundleIdentifier()
                    .is_some_and(|id| id.to_string() == *bundle)
                    && app.bundleURL().and_then(file_path).as_ref() == Some(path)
            }),
            Verify::Foreground(app) => is_front(&workspace, app),
            Verify::Exited(app) => app.isTerminated(),
            Verify::Web { url, handler } => front.is_some_and(|app| {
                app.bundleURL().and_then(file_path).as_ref() == Some(handler)
                    && document(&app).as_ref() == Some(url)
            }),
            Verify::Folder(path) => front.is_some_and(|app| {
                app.bundleIdentifier()
                    .is_some_and(|id| id.to_string() == "com.apple.finder")
                    && document(&app)
                        .and_then(|url| url.to_file_path().ok())
                        .as_ref()
                        == Some(path)
            }),
        };
        if verified {
            Some(&self.success)
        } else if Instant::now() >= self.deadline {
            Some(self.unverified)
        } else {
            None
        }
    }
}

fn document(app: &NSRunningApplication) -> Option<Url> {
    Url::parse(&window_text(app.processIdentifier(), "AXDocument")?).ok()
}

fn foreground(workspace: &NSWorkspace) -> Option<Retained<NSRunningApplication>> {
    workspace
        .frontmostApplication()
        .filter(|app| app.processIdentifier() != std::process::id() as i32)
}

fn is_front(workspace: &NSWorkspace, target: &NSRunningApplication) -> bool {
    !target.isTerminated()
        && workspace
            .frontmostApplication()
            .is_some_and(|front| front.processIdentifier() == target.processIdentifier())
}

fn web_url(url: &Url) -> Result<Retained<NSURL>, &'static str> {
    NSURL::URLWithString(&NSString::from_str(url.as_str())).ok_or("Invalid browser address.")
}

fn file_url(path: &Path) -> Result<Retained<NSURL>, &'static str> {
    Ok(NSURL::fileURLWithPath(&NSString::from_str(
        path.to_str().ok_or("Unsupported path.")?,
    )))
}

fn file_path(url: Retained<NSURL>) -> Option<PathBuf> {
    PathBuf::from(url.path()?.to_string()).canonicalize().ok()
}

fn bundle_id(path: &Path) -> Option<String> {
    let bundle = NSBundle::bundleWithPath(&NSString::from_str(path.to_str()?))?;
    Some(bundle.bundleIdentifier()?.to_string())
}

fn installed(workspace: &NSWorkspace) -> Vec<App> {
    let mut roots: Vec<_> = [
        "/Applications",
        "/Applications/Utilities",
        "/System/Applications",
        "/System/Applications/Utilities",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    let mut apps = Vec::new();
    let mut add = |path: PathBuf, name: String| {
        if let Some(bundle) = bundle_id(&path)
            && !apps.iter().any(|app: &App| app.path == path)
        {
            apps.push(App { name, bundle, path });
        }
    };
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.take(512).flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("app"))
            {
                continue;
            }
            if let Some(name) = path.file_stem().and_then(|name| name.to_str())
                && let Ok(target) = path.canonicalize()
            {
                add(target, name.into());
            }
        }
    }
    if let Some(path) = workspace
        .URLForApplicationWithBundleIdentifier(&NSString::from_str("com.apple.Safari"))
        .and_then(file_path)
    {
        add(path, "Safari".into());
    }
    apps
}

fn folder(name: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?)
        .canonicalize()
        .ok()?;
    if name.eq_ignore_ascii_case("home") {
        return Some(home);
    }
    let mut matches = std::fs::read_dir(&home)
        .ok()?
        .take(1024)
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|folder| !folder.starts_with('.') && folder.eq_ignore_ascii_case(name))
        });
    let path = matches.next()?.path().canonicalize().ok()?;
    (matches.next().is_none() && path.starts_with(&home) && path.is_dir()).then_some(path)
}
