// Markdown Viewer desktop app: a thin Tauri shell around index.html.
//
// The frontend is the same single page the `mdview` CLI serves. Each document gets
// its own window (macOS can show those as tabs); the page reads its document through
// the `mdv://` protocol below (so relative images and links resolve exactly like they
// do over HTTP), gets change notifications from a notify watcher, and receives files
// opened from Finder or Explorer, the command line, the Open Recent menu or the last session.
//
// macOS hands files to the running app through `RunEvent::Opened`. Windows starts a new
// process per file instead, so there the single-instance plugin passes its arguments on.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    },
};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use tauri::{
    http::{Request, Response},
    menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window,
};

const MAX_RECENT: usize = 10;

#[derive(Default)]
struct AppState {
    /// Window label -> document shown in it. Windows without a document are not listed.
    docs: Mutex<HashMap<String, String>>,
    /// Window label -> file handed to it before its page was ready to receive events.
    pending: Mutex<HashMap<String, String>>,
    /// Window label -> watcher for its document; replaced whenever the document changes.
    watchers: Mutex<HashMap<String, RecommendedWatcher>>,
    /// Most recently opened first.
    recent: Mutex<Vec<String>>,
    /// View › Open Documents in Tabs.
    tabs: AtomicBool,
    /// Set once the app is quitting, so closing windows stop rewriting the session.
    quitting: AtomicBool,
    counter: AtomicUsize,
}

// ---------- small JSON files in the app data directory ----------

fn data_file(app: &AppHandle, name: &str) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

fn read_json<T: serde::de::DeserializeOwned + Default>(app: &AppHandle, name: &str) -> T {
    data_file(app, name)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_json<T: serde::Serialize>(app: &AppHandle, name: &str, value: &T) {
    if let Some(p) = data_file(app, name) {
        if let Err(e) = std::fs::write(&p, serde_json::to_vec_pretty(value).unwrap_or_default()) {
            log::warn!("could not write {}: {e}", p.display());
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Settings {
    tabs: bool,
}

fn save_session(app: &AppHandle) {
    // Windows builds each window on its own thread, so several can get here at once; without
    // the lock two writers could interleave and leave a file that no longer parses.
    static WRITING: Mutex<()> = Mutex::new(());
    let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let state = app.state::<AppState>();
    if state.quitting.load(Ordering::Relaxed) {
        return;
    }
    let mut paths: Vec<String> = state.docs.lock().unwrap().values().cloned().collect();
    paths.sort();
    write_json(app, "session.json", &paths);
}

fn add_recent(app: &AppHandle, path: &str) {
    let state = app.state::<AppState>();
    {
        let mut recent = state.recent.lock().unwrap();
        recent.retain(|p| p != path);
        recent.insert(0, path.to_string());
        recent.truncate(MAX_RECENT);
        write_json(app, "recent.json", &*recent);
    }
    if let Err(e) = build_menu(app) {
        log::warn!("menu rebuild failed: {e}");
    }
}

// ---------- windows ----------

#[cfg(target_os = "macos")]
fn apply_tabbing(window: &WebviewWindow, tabs: bool) {
    use objc2_app_kit::{NSWindow, NSWindowTabbingMode};
    if let Ok(ptr) = window.ns_window() {
        let ns: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
        ns.setTabbingMode(if tabs { NSWindowTabbingMode::Preferred } else { NSWindowTabbingMode::Automatic });
    }
}

/// Create a document window. With `path`, the page picks the file up as soon as it is ready.
fn new_window(app: &AppHandle, path: Option<String>) {
    let state = app.state::<AppState>();
    let n = state.counter.fetch_add(1, Ordering::Relaxed);
    let label = format!("doc-{n}");
    if let Some(p) = &path {
        state.pending.lock().unwrap().insert(label.clone(), p.clone());
        state.docs.lock().unwrap().insert(label.clone(), p.clone());
    }
    let app = app.clone();
    let build = move || {
        let state = app.state::<AppState>();
        let offset = 40.0 + 28.0 * ((n % 8) as f64);
        let builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
            .title("Markdown Viewer")
            .inner_size(1100.0, 800.0)
            .min_inner_size(480.0, 320.0)
            .position(offset, offset)
            .visible(false);
        #[cfg(target_os = "macos")]
        let builder = builder.tabbing_identifier("com.thornley.markdownviewer.document");
        match builder.build() {
            Ok(window) => {
                let tabs = state.tabs.load(Ordering::Relaxed);
                let w = window.clone();
                // Tabbing mode must be set before the window is first shown for AppKit to group it.
                let _ = window.run_on_main_thread(move || {
                    #[cfg(target_os = "macos")]
                    apply_tabbing(&w, tabs);
                    #[cfg(not(target_os = "macos"))]
                    let _ = tabs;
                    let _ = w.show();
                    let _ = w.set_focus();
                });
                log::info!("window {label}: {}", path.as_deref().unwrap_or("(empty)"));
                if path.is_some() {
                    save_session(&app);
                }
            }
            Err(e) => {
                log::error!("could not create window: {e}");
                // Forget the reservation, or the file would count as open in a window that never came.
                state.docs.lock().unwrap().remove(&label);
                state.pending.lock().unwrap().remove(&label);
                save_session(&app);
            }
        }
    };
    // On Windows, building a window on the main thread from an event handler (a menu click, say)
    // deadlocks: WebView2 needs the event loop running to finish creating it.
    #[cfg(windows)]
    std::thread::spawn(build);
    #[cfg(not(windows))]
    build();
}

fn set_tabs(app: &AppHandle, tabs: bool) {
    let state = app.state::<AppState>();
    state.tabs.store(tabs, Ordering::Relaxed);
    write_json(app, "settings.json", &Settings { tabs });
    #[cfg(target_os = "macos")]
    for window in app.webview_windows().values() {
        apply_tabbing(window, tabs);
    }
}

/// Show `path`: focus the window already showing it, reuse an empty window, or open a new one.
fn open_document(app: &AppHandle, path: PathBuf) {
    let path = local_path(dunce::canonicalize(&path).unwrap_or(path));
    if !path.is_file() {
        log::warn!("not a file: {}", path.display());
        return;
    }
    let path = path.to_string_lossy().into_owned();
    let state = app.state::<AppState>();
    let windows = app.webview_windows();
    let (existing, empties) = {
        let docs = state.docs.lock().unwrap();
        let existing = docs.iter().find(|(_, p)| **p == path).map(|(l, _)| l.clone());
        let empties: Vec<String> = windows.keys().filter(|l| !docs.contains_key(*l)).cloned().collect();
        (existing, empties)
    };
    if let Some(label) = existing {
        // No window yet means it is still being created (see `new_window`); it will show the file.
        if let Some(w) = windows.get(&label) {
            bring_forward(w);
        }
        return;
    }
    // The focused empty window if there is one. Asked outside the `docs` lock: off the main
    // thread `is_focused` waits for it, and the main thread may be waiting for `docs`.
    let empty = empties.iter().find(|l| windows[*l].is_focused().unwrap_or(false)).or(empties.first()).cloned();
    // Claim the window now, so the next file of a batch does not pick it as well; if another
    // thread claimed it since the lock was let go, this file gets a window of its own.
    let empty = empty.filter(|label| {
        let mut docs = state.docs.lock().unwrap();
        let free = !docs.contains_key(label);
        if free {
            docs.insert(label.clone(), path.clone());
        }
        free
    });
    match empty {
        Some(label) => {
            log::info!("open {path} in empty window {label}");
            state.pending.lock().unwrap().insert(label.clone(), path.clone());
            bring_forward(&windows[&label]);
            let _ = app.emit_to(&label, "open-file", &path);
        }
        None => new_window(app, Some(path)),
    }
}

/// `\\?\UNC\server\share\…` (what canonicalize returns for a network path, and dunce leaves
/// alone) as the plain `\\server\share\…`, which is what URLs and menus can carry.
fn local_path(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\UNC\")) {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => path,
    }
}

fn bring_forward(window: &WebviewWindow) {
    // Windows leaves a minimized window on the taskbar when it is only given focus.
    #[cfg(not(target_os = "macos"))]
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// A second launch (double-click in Explorer, `mdview`, Open with) while the app is running:
/// open its files here, or with none just come to the front.
#[cfg(windows)]
fn on_second_instance(app: &AppHandle, args: Vec<String>, cwd: String) {
    let files: Vec<PathBuf> = args.iter().skip(1)
        .map(|a| Path::new(&cwd).join(a)) // join keeps an absolute argument as it is
        .filter(|p| p.is_file())
        .collect();
    log::info!("second instance: {files:?}");
    if files.is_empty() {
        match focused_window(app).or_else(|| app.webview_windows().into_values().next()) {
            Some(w) => bring_forward(&w),
            None => new_window(app, None),
        }
    }
    for p in files {
        open_document(app, p);
    }
}

/// The window whose menu shortcut or menu click this is.
fn focused_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.webview_windows().into_values().find(|w| w.is_focused().unwrap_or(false))
}

// ---------- commands ----------

/// The file this window's page should show: one handed to it before the page was ready, else
/// the document the window already had, so that a page that reloads gets its document back.
#[tauri::command]
fn take_pending_file(window: Window, state: State<'_, AppState>) -> Option<String> {
    let pending = state.pending.lock().unwrap().remove(window.label());
    pending.or_else(|| state.docs.lock().unwrap().get(window.label()).cloned())
}

/// The menu items the page's keydown handler (index.html) may trigger.
const SHORTCUT_IDS: [&str; 17] = [
    "new", "open", "reload", "print", "close", "quit", "back", "forward", "toc", "theme", "fit-tables",
    "review", "comment", "zoom-in", "zoom-out", "zoom-reset", "fullscreen",
];

/// A menu shortcut the page caught: act as if the item had been clicked. The Mac's native
/// shortcuts work, so there the page never asks.
#[tauri::command]
fn menu_command(app: AppHandle, id: String) {
    if cfg!(target_os = "macos") || !SHORTCUT_IDS.contains(&id.as_str()) {
        return;
    }
    // On the main thread, like a real menu event.
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || on_menu(&handle, &id));
}

/// Watch `path` (via its parent directory, so editors that save by rename are seen too)
/// and emit `file-changed` to this window on every event touching it. The page debounces.
/// Called whenever a window starts showing a document, so this also records it.
#[tauri::command]
fn watch_file(app: AppHandle, window: Window, state: State<'_, AppState>, path: String) -> Result<(), String> {
    #[cfg(windows)]
    if !is_document_path(&path) {
        return Err(format!("not a file path: {path}"));
    }
    let target = PathBuf::from(&path);
    let dir = target.parent().ok_or("file has no parent directory")?.to_path_buf();
    let name = target.file_name().ok_or("path has no file name")?.to_os_string();
    let label = window.label().to_string();
    // Record the document before watching it: where change notifications do not work (some
    // network file systems) the window still shows this file, and may read beside it.
    state.watchers.lock().unwrap().remove(&label);
    state.docs.lock().unwrap().insert(label.clone(), path.clone());
    save_session(&app);
    add_recent(&app, &path);
    let (emit_app, emit_label, emit_path) = (app.clone(), label.clone(), path.clone());
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            if ev.paths.iter().any(|p| p.file_name() == Some(name.as_os_str())) {
                log::debug!("changed: {emit_path} ({:?})", ev.kind);
                let _ = emit_app.emit_to(&emit_label, "file-changed", &emit_path);
            }
        }
    })
    .map_err(|e| e.to_string())?;
    watcher.watch(&dir, RecursiveMode::NonRecursive).map_err(|e| e.to_string())?;
    log::info!("{label} watching {}", target.display());
    state.watchers.lock().unwrap().insert(label, watcher);
    Ok(())
}

/// Native open dialog; the chosen file goes to this window if it is empty, else to a new one.
#[tauri::command]
async fn open_dialog(app: AppHandle) {
    use tauri_plugin_dialog::DialogExt;
    let picked = app
        .dialog()
        .file()
        .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "txt"])
        .blocking_pick_files();
    for file in picked.unwrap_or_default() {
        if let Ok(p) = file.into_path() {
            open_document(&app, p);
        }
    }
}

/// Called with the new version before an update is installed, and with `None` if that fails.
/// The Windows installer restarts the app with the arguments it was first launched with, which
/// would reopen just that file; the marker makes the first launch of the new version restore
/// the session instead.
#[tauri::command]
fn note_update(app: AppHandle, version: Option<String>) {
    if let Some(marker) = data_file(&app, "update-pending") {
        let _ = match version {
            Some(v) => std::fs::write(&marker, v),
            None => std::fs::remove_file(&marker),
        };
    }
}

// ---------- review comments ----------
// Comments made in review mode live in `<document>.review.json` beside the document. A window may
// only read and write the file of the document it is showing (recorded by `watch_file`).

fn review_path(window: &Window, state: &AppState, path: &str) -> Result<PathBuf, String> {
    match state.docs.lock().unwrap().get(window.label()) {
        Some(doc) if doc == path => Ok(PathBuf::from(format!("{path}.review.json"))),
        _ => Err("not the document shown in this window".into()),
    }
}

#[tauri::command]
fn load_review(window: Window, state: State<'_, AppState>, path: String) -> Result<Option<String>, String> {
    let target = review_path(&window, &state, &path)?;
    match std::fs::read_to_string(&target) {
        Ok(json) => Ok(Some(json)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", target.display())),
    }
}

/// Writes the review file, or removes it when `json` is `None` (the last comment was deleted).
#[tauri::command]
fn save_review(window: Window, state: State<'_, AppState>, path: String, json: Option<String>) -> Result<(), String> {
    let target = review_path(&window, &state, &path)?;
    let shown = |e: std::io::Error| format!("{}: {e}", target.display());
    match json {
        None => match std::fs::remove_file(&target) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(shown(e)),
            _ => Ok(()),
        },
        Some(json) => {
            let tmp = target.with_extension("json.tmp");
            std::fs::write(&tmp, json).map_err(shown)?;
            std::fs::rename(&tmp, &target).map_err(shown)
        }
    }
}

// ---------- mdv:// protocol ----------

fn mime_for(path: &str) -> &'static str {
    match Path::new(path).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("md") | Some("markdown") | Some("mdown") | Some("mkd") => "text/markdown; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("pdf") => "application/pdf",
        Some("css") => "text/css",
        Some("js") | Some("mjs") => "text/javascript",
        Some("json") => "application/json",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// `mdv://localhost/<absolute path>` serves any local file, so the page can fetch the
/// document and resolve relative images and links against it with ordinary URL logic.
/// For a Windows network or device path (`\\server\share\…`, `//server/share/…`, `\\?\UNC\server\share\…`,
/// `\\.\…`), its `\\server\share\` prefix in lower case; `None` for anything else.
#[cfg(any(windows, test))]
fn unc_share(path: &str) -> Option<String> {
    let path = path.replace('/', "\\");
    let rest = path.strip_prefix(r"\\")?;
    // The verbatim spelling of a network path names the same share.
    let rest = match rest.get(..6) {
        Some(head) if head.eq_ignore_ascii_case(r"?\UNC\") => &rest[6..],
        _ => rest,
    };
    let mut parts = rest.split('\\');
    let (server, share) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    Some(format!(r"\\{server}\{share}\").to_lowercase())
}

/// `C:\…` or `C:/…`: the only kind of Windows path that is certain to stay on this machine's
/// own drive letters. Everything else (network, device and NT-namespace paths such as
/// `\??\UNC\server\…`) can make Windows sign in to a server.
#[cfg(any(windows, test))]
fn is_drive_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

/// A path a window may be asked to show: drive-letter, `\\server\share\…` or its verbatim
/// spelling `\\?\UNC\server\share\…`. Not device or other verbatim paths (`\\.\…`,
/// `\\?\GLOBALROOT\…`), which can also lead to a network server.
#[cfg(any(windows, test))]
fn is_document_path(path: &str) -> bool {
    if is_drive_path(path) {
        return true;
    }
    let path = path.replace('/', "\\");
    match path.strip_prefix(r"\\") {
        Some(rest) if rest.starts_with('?') => rest.get(..6).is_some_and(|head| head.eq_ignore_ascii_case(r"?\UNC\")),
        Some(rest) => !rest.starts_with(['.', '\\']) && !rest.is_empty(),
        None => false,
    }
}

/// Whether a window showing `doc` may read `path`: any drive-letter path, and otherwise only
/// a network path on the share the document itself is on.
#[cfg(any(windows, test))]
fn may_read(path: &str, doc: Option<&str>) -> bool {
    is_drive_path(path) || matches!((unc_share(path), doc.and_then(unc_share)), (Some(a), Some(b)) if a == b)
}

fn serve_local_file(app: &AppHandle, label: &str, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let path = percent_encoding::percent_decode_str(request.uri().path())
        .decode_utf8_lossy()
        .into_owned();
    // /C:/Users/… -> C:/Users/…; only the one slash, so //server/share paths stay intact.
    #[cfg(windows)]
    let path = path.strip_prefix('/').unwrap_or(&path).to_string();
    // Only the viewer's own webview origin may read these responses.
    #[cfg(not(windows))]
    let origin = "tauri://localhost";
    #[cfg(windows)]
    let origin = "http://tauri.localhost";
    let builder = Response::builder().header("Access-Control-Allow-Origin", origin);
    // Reading a network path makes Windows sign in to that server, so a document could leak the
    // user's credentials by naming a server of its own (`![](http://mdv.localhost///evil/x/a.png)`).
    // Such paths are therefore served only from the share the window's own document is on.
    #[cfg(windows)]
    {
        let doc = app.state::<AppState>().docs.lock().unwrap().get(label).cloned();
        if !may_read(&path, doc.as_deref()) {
            log::warn!("mdv:// refused {path}");
            return builder.status(403).header("Content-Type", "text/plain; charset=utf-8").body(b"path refused".to_vec()).unwrap();
        }
    }
    #[cfg(not(windows))]
    let _ = (app, label);
    let result = std::fs::read(&path);
    log::debug!("mdv:// {} -> {}", path, if result.is_ok() { "200" } else { "404" });
    match result {
        Ok(bytes) => builder
            .status(200)
            .header("Content-Type", mime_for(&path))
            .header("Cache-Control", "no-store")
            .body(bytes)
            .unwrap(),
        Err(e) => builder
            .status(404)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(format!("{path}: {e}").into_bytes())
            .unwrap(),
    }
}

// ---------- default app for Markdown (macOS) ----------

/// Ask Launch Services to make this app the default for Markdown files: the same as
/// Finder's Get Info › Open with › Change All. macOS shows its own confirmation prompt per
/// type, so types are set one after another; `done` gets the outcome once all are through.
#[cfg(target_os = "macos")]
const PRIMARY_TYPE: &str = "net.daringfireball.markdown";

#[cfg(target_os = "macos")]
fn make_default_app(app: &AppHandle, done: impl Fn(Result<String, String>) + Send + Sync + 'static) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    use objc2_uniform_type_identifiers::UTType;
    use std::sync::{Arc, Mutex};

    // Extensions we try to claim, and every extension a type may list and still count as a
    // pure Markdown type. An editor's own type (Ulysses, iA Writer, MindNode…) often maps
    // .mdown to a type that also claims .txt, .text or .note; taking that over would make us
    // the default for plain text files too, so such types are left alone.
    const EXTENSIONS: [&str; 4] = ["md", "markdown", "mdown", "mkd"];
    const MARKDOWN_EXTENSIONS: [&str; 10] = ["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "mdtxt", "mdtext", "mmd", "multimarkdown"];
    // Markdown Viewer.app/Contents/MacOS/markdown-viewer -> Markdown Viewer.app
    let Some(bundle) = std::env::current_exe().ok().and_then(|p| p.ancestors().nth(3).map(Path::to_path_buf)) else {
        return done(Err("could not locate the app bundle".into()));
    };
    // The public Markdown type first, then the type each extension resolves to on this Mac.
    let mut types: Vec<String> = vec![PRIMARY_TYPE.into()];
    for ext in EXTENSIONS {
        let Some(t) = UTType::typeWithFilenameExtension(&NSString::from_str(ext)) else { continue };
        let id = t.identifier().to_string();
        if id.starts_with("dyn.") || types.contains(&id) {
            continue;
        }
        let exts: Vec<String> = t.tags()
            .objectForKey(&NSString::from_str("public.filename-extension"))
            .map(|a| a.iter().map(|e| e.to_string().to_lowercase()).collect())
            .unwrap_or_default();
        if let Some(other) = exts.iter().find(|e| !MARKDOWN_EXTENSIONS.contains(&e.as_str())) {
            log::info!("skipping type {id} for .{ext}: it also claims .{other} ({exts:?})");
            continue;
        }
        types.push(id);
    }
    log::info!("setting default app for {types:?} to {}", bundle.display());

    struct Job { bundle: PathBuf, types: Vec<String>, failures: Mutex<Vec<String>>, done: Box<dyn Fn(Result<String, String>) + Send + Sync> }
    fn step(job: Arc<Job>, index: usize) {
        if index >= job.types.len() {
            let failures = job.failures.lock().unwrap();
            let hint = if job.bundle.starts_with("/Applications") { "" } else { "\n\nMove Markdown Viewer to the Applications folder and try again." };
            // The public type is what matters; an editor's private type that refuses the
            // change (or that the user declined) only affects files tagged with that type.
            let primary_failed = failures.iter().any(|f| f.starts_with(PRIMARY_TYPE));
            return (job.done)(if primary_failed {
                Err(format!("Not changed for:\n{}{hint}", failures.iter().map(|f| format!("• {f}")).collect::<Vec<_>>().join("\n")))
            } else if failures.is_empty() {
                Ok("Markdown Viewer is now the default app for Markdown files. Double-clicking a .md file in Finder opens it here.".into())
            } else {
                Ok(format!("Markdown Viewer is now the default app for Markdown files. Double-clicking a .md file in Finder opens it here.\n\nNot changed for the following editor-specific types, which only affect files another app has tagged with them:\n{}", failures.iter().map(|f| format!("• {f}")).collect::<Vec<_>>().join("\n")))
            });
        }
        let Some(uti) = UTType::typeWithIdentifier(&NSString::from_str(&job.types[index])) else {
            return step(job, index + 1);
        };
        let url = NSURL::fileURLWithPath(&NSString::from_str(&job.bundle.to_string_lossy()));
        let next = job.clone();
        let handler = block2::RcBlock::new(move |err: *mut objc2_foundation::NSError| {
            if !err.is_null() {
                let msg = unsafe { (*err).localizedDescription() }.to_string();
                log::warn!("default app for {}: {msg}", next.types[index]);
                next.failures.lock().unwrap().push(format!("{} — {msg}", next.types[index]));
            }
            step(next.clone(), index + 1);
        });
        NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenContentType_completionHandler(&url, &uti, Some(&handler));
    }
    let _ = app;
    step(Arc::new(Job { bundle, types, failures: Mutex::new(Vec::new()), done: Box::new(done) }), 0);
}

// ---------- command line tool (macOS) ----------

/// The `mdview` shell script the app installs; it opens files here through `open -b`.
#[cfg(target_os = "macos")]
const CLI_SCRIPT: &str = include_str!("../cli/mdview");

/// Where `mdview` may go, in order of preference: the conventional `/usr/local/bin` first
/// (usually needs an administrator), then Homebrew's directory when Homebrew is installed,
/// then the per-user directories.
#[cfg(target_os = "macos")]
const CLI_DIRS: [&str; 4] = ["/usr/local/bin", "/opt/homebrew/bin", "~/.local/bin", "~/bin"];

/// Set while an install is running, so a second menu click during the password prompt is ignored.
#[cfg(target_os = "macos")]
static CLI_INSTALLING: AtomicBool = AtomicBool::new(false);

/// Single-quote `s` for `/bin/sh`.
#[cfg(target_os = "macos")]
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Run `cmd` and return its stdout, or None when it fails or has not finished within `timeout`.
#[cfg(target_os = "macos")]
fn output_within(mut cmd: std::process::Command, timeout: std::time::Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).stdin(std::process::Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || { let mut v = Vec::new(); let _ = stdout.read_to_end(&mut v); v });
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return if status.success() { reader.join().ok() } else { None },
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => { let _ = child.kill(); let _ = child.wait(); return None; }
        }
    }
}

/// PATH as the user's login shell sees it; a GUI app's own PATH is much shorter. Falls back
/// to the system's /etc/paths plus our own PATH when the shell fails or takes too long.
#[cfg(target_os = "macos")]
fn login_shell_path() -> Vec<PathBuf> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    // fish keeps $PATH as a list and has no POSIX quoting; everything else is sh-compatible.
    let print = if shell.ends_with("fish") { "string join : $PATH" } else { "printf '%s' \"$PATH\"" };
    let mut cmd = std::process::Command::new(&shell);
    cmd.args(["-l", "-c", print]);
    let path = match output_within(cmd, std::time::Duration::from_secs(5)) {
        Some(out) if !out.is_empty() => String::from_utf8_lossy(&out).into_owned(),
        _ => {
            log::warn!("could not read PATH from {shell}; using /etc/paths");
            let mut cmd = std::process::Command::new("/usr/libexec/path_helper");
            cmd.arg("-c");
            let system = output_within(cmd, std::time::Duration::from_secs(5))
                .map(|o| String::from_utf8_lossy(&o).trim().trim_start_matches("setenv PATH \"").trim_end_matches("\";").to_string())
                .unwrap_or_default();
            format!("{system}:{}", std::env::var("PATH").unwrap_or_default())
        }
    };
    path.split(':').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
}

/// Whether this process can create files in `dir`: a real probe, since mode bits and ACLs lie.
#[cfg(target_os = "macos")]
fn user_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".mdview-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => { let _ = std::fs::remove_file(&probe); true }
        Err(_) => false,
    }
}

/// Quote `s` as an AppleScript string literal.
#[cfg(target_os = "macos")]
fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// AppleScript that runs `cmd` through `/bin/sh` after macOS asks for an administrator password.
#[cfg(target_os = "macos")]
fn admin_script(cmd: &str, dir: &Path) -> String {
    let prompt = format!("Markdown Viewer wants to install the mdview command in {}.", dir.display());
    format!("do shell script {} with administrator privileges with prompt {}", applescript_string(cmd), applescript_string(&prompt))
}

/// Write `mdview` into the first standard bin directory on the user's PATH, asking for an
/// administrator password through macOS when that directory is not writable by the user.
#[cfg(target_os = "macos")]
fn install_cli() -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let home = std::env::var("HOME").map_err(|_| "HOME is not set")?;
    let candidates: Vec<PathBuf> = CLI_DIRS.iter()
        .map(|d| PathBuf::from(d.replacen('~', &home, 1)))
        .filter(|d| d != Path::new("/opt/homebrew/bin") || d.join("brew").exists())
        .collect();
    let on_path = login_shell_path();
    let is_on_path = |d: &PathBuf| on_path.iter().any(|p| p == d);
    // The first candidate on PATH; /usr/local/bin is created if missing, since the system
    // puts it on PATH through /etc/paths regardless.
    let dir = candidates.iter().find(|d| is_on_path(d) && (d.is_dir() || d == &Path::new("/usr/local/bin")))
        .cloned()
        .unwrap_or_else(|| PathBuf::from("/usr/local/bin"));
    let target = dir.join("mdview");

    // Stage the script somewhere we can always write, then copy it into place. Replace rather
    // than overwrite: an existing `mdview` may be a symlink (npm link) and copying through it
    // would clobber whatever it points at.
    let staged = std::env::temp_dir().join(format!("mdview-{}-{}", std::process::id(), std::time::SystemTime::UNIX_EPOCH.elapsed().map(|d| d.as_nanos()).unwrap_or(0)));
    std::fs::write(&staged, CLI_SCRIPT).map_err(|e| format!("could not write {}: {e}", staged.display()))?;
    let result = if dir.is_dir() && user_writable(&dir) {
        let _ = std::fs::remove_file(&target);
        std::fs::copy(&staged, &target)
            .and_then(|_| std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)))
            .map_err(|e| format!("could not write {}: {e}", target.display()))
    } else {
        let cmd = format!("/bin/mkdir -p {d} && /bin/rm -f {t} && /bin/cp {s} {t} && /bin/chmod 755 {t}",
            d = sh_quote(&dir.to_string_lossy()), s = sh_quote(&staged.to_string_lossy()), t = sh_quote(&target.to_string_lossy()));
        let script = admin_script(&cmd, &dir);
        std::process::Command::new("/usr/bin/osascript").args(["-e", &script]).output()
            .map_err(|e| format!("could not run osascript: {e}"))
            .and_then(|out| {
                if out.status.success() { return Ok(()); }
                let err = String::from_utf8_lossy(&out.stderr);
                // osascript reports a dismissed password sheet as "User canceled. (-128)".
                Err(if err.contains("(-128)") { "Cancelled.".into() } else { err.trim().to_string() })
            })
    };
    let _ = std::fs::remove_file(&staged);
    result?;
    log::info!("installed {}", target.display());

    let mut msg = format!("The mdview command is installed in {}.\n\nIn a new terminal window, mdview README.md opens the file here, and mdview --help lists the options.", dir.display());
    if !is_on_path(&dir) {
        msg.push_str(&format!("\n\n{} is not on your shell's PATH yet; add it to your shell profile to use mdview by name.", dir.display()));
    } else if let Some(other) = on_path.iter().map(|p| p.join("mdview")).find(|p| p.is_file()).filter(|p| p != &target) {
        // Something earlier on PATH (an npm link, say) will still win.
        msg.push_str(&format!("\n\nNote: {} comes first on your PATH and will be used instead; remove it to use this one.", other.display()));
    }
    Ok(msg)
}

// ---------- default app for Markdown (Windows) ----------

/// Windows does not let an app make itself the default (the per-user choice is protected),
/// so explain where the setting is and open it. The installer has already registered the app
/// for the Markdown extensions, which is what makes it appear in that list and in Open with.
#[cfg(windows)]
fn prompt_default_app(app: &AppHandle) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    use tauri_plugin_opener::OpenerExt;
    let handle = app.clone();
    app.dialog()
        .message("Windows asks you to choose default apps yourself.\n\nIn Settings, under Default apps, type .md into \"Set a default for a file type or link type\" and choose Markdown Viewer. Do the same for .markdown if you use it.\n\nOr right-click any .md file in Explorer, choose Open with \u{203a} Choose another app, pick Markdown Viewer and then Always.")
        .title("Default Markdown Viewer")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom("Open Settings".into(), "Cancel".into()))
        .show(move |open| {
            if open {
                if let Err(e) = handle.opener().open_url("ms-settings:defaultapps", None::<&str>) {
                    log::warn!("could not open Settings: {e}");
                }
            }
        });
}

// ---------- command line tool (Windows) ----------

/// The `mdview.cmd` batch file the app installs; `__EXE__` becomes the path of this executable.
#[cfg(any(windows, test))]
const CMD_TEMPLATE: &str = include_str!("../cli/mdview.cmd");

/// The batch file for an app installed at `exe`, with the CRLF line endings cmd.exe expects.
/// `local` is `%LOCALAPPDATA%`: an app under it (the installer's default) is named through that
/// variable, which keeps the file ASCII. cmd.exe reads batch files in the console's code page,
/// so a user name with other characters written out literally would not survive.
#[cfg(any(windows, test))]
fn cmd_script(exe: &str, local: &str) -> String {
    // A percent sign in the path would otherwise start a variable reference.
    let literal = |s: &str| s.replace('%', "%%");
    let app = match exe.get(..local.len()).zip(exe.get(local.len()..)) {
        Some((head, tail)) if !local.is_empty() && head.eq_ignore_ascii_case(local) && tail.starts_with('\\') => format!("%LOCALAPPDATA%{}", literal(tail)),
        _ => literal(exe),
    };
    CMD_TEMPLATE.replace("\r\n", "\n").replace("__EXE__", &app).replace('\n', "\r\n")
}

#[cfg(windows)]
static CLI_INSTALLING: AtomicBool = AtomicBool::new(false);

/// Write `mdview.cmd` into `%LOCALAPPDATA%\Microsoft\WindowsApps`: Windows 10 and later put
/// that directory on every user's PATH and the user can write to it, so no elevation is needed.
#[cfg(windows)]
fn install_cli() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("could not locate the app: {e}"))?;
    let exe = dunce::simplified(&exe).to_string_lossy().into_owned();
    if exe.contains('"') || exe.contains('\n') {
        return Err(format!("the app's path cannot be written into a batch file: {exe}"));
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).ok_or("LOCALAPPDATA is not set")?;
    let windows_apps = local.join("Microsoft").join("WindowsApps");
    let dir = if windows_apps.is_dir() { windows_apps } else { local.join("Programs").join("mdview") };
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let target = dir.join("mdview.cmd");
    std::fs::write(&target, cmd_script(&exe, &local.to_string_lossy())).map_err(|e| format!("could not write {}: {e}", target.display()))?;
    log::info!("installed {}", target.display());

    // Windows compares paths without regard to case or a trailing separator.
    let key = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    let on_path: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    let mut msg = format!("The mdview command is installed in {}.\n\nIn a new terminal window, mdview README.md opens the file here, and mdview --help lists the options.", dir.display());
    if !on_path.iter().any(|p| key(p) == key(&dir)) {
        msg.push_str(&format!("\n\n{} is not on your PATH yet; add it under Settings \u{203a} System \u{203a} About \u{203a} Advanced system settings \u{203a} Environment Variables to use mdview by name.", dir.display()));
    } else if let Some(other) = on_path.iter()
        .take_while(|p| key(p) != key(&dir))
        .flat_map(|p| ["mdview.com", "mdview.exe", "mdview.bat", "mdview.cmd", "mdview.ps1"].map(|n| p.join(n)))
        .find(|p| p.is_file())
    {
        // Something earlier on PATH (an npm link, say) will still win.
        msg.push_str(&format!("\n\nNote: {} comes first on your PATH and will be used instead; remove it to use this one.", other.display()));
    }
    Ok(msg)
}

// ---------- menu ----------

fn build_menu(app: &AppHandle) -> tauri::Result<()> {
    let state = app.state::<AppState>();
    let new_win = MenuItemBuilder::with_id("new", "New Window").accelerator("CmdOrCtrl+N").build(app)?;
    let open = MenuItemBuilder::with_id("open", "Open…").accelerator("CmdOrCtrl+O").build(app)?;
    let reload = MenuItemBuilder::with_id("reload", "Reload").accelerator("CmdOrCtrl+R").build(app)?;
    let print = MenuItemBuilder::with_id("print", "Print…").accelerator("CmdOrCtrl+P").build(app)?;
    let toc = MenuItemBuilder::with_id("toc", "Toggle Table of Contents").accelerator("CmdOrCtrl+Shift+T").build(app)?;
    let theme = MenuItemBuilder::with_id("theme", "Toggle Dark Mode").accelerator("CmdOrCtrl+Shift+D").build(app)?;
    let fit_tables = MenuItemBuilder::with_id("fit-tables", "Toggle Fit Wide Tables").accelerator("CmdOrCtrl+Shift+W").build(app)?;
    let find = MenuItemBuilder::with_id("find", "Find…").accelerator("CmdOrCtrl+F").build(app)?;
    let find_next = MenuItemBuilder::with_id("find-next", "Find Next").accelerator("CmdOrCtrl+G").build(app)?;
    let find_prev = MenuItemBuilder::with_id("find-prev", "Find Previous").accelerator("CmdOrCtrl+Shift+G").build(app)?;
    let review = MenuItemBuilder::with_id("review", "Review Mode").accelerator("CmdOrCtrl+Shift+R").build(app)?;
    let comment = MenuItemBuilder::with_id("comment", "Comment on Selection").accelerator("CmdOrCtrl+Shift+M").build(app)?;
    let update = MenuItemBuilder::with_id("update", "Check for Updates…").build(app)?;
    #[cfg(target_os = "macos")]
    let default_app = MenuItemBuilder::with_id("default-app", "Make Default Markdown Viewer").build(app)?;
    #[cfg(windows)]
    let default_app = MenuItemBuilder::with_id("default-app", "Make Default Markdown Viewer…").build(app)?;
    #[cfg(any(target_os = "macos", windows))]
    let install_cli_item = MenuItemBuilder::with_id("install-cli", "Install Command Line Tool…").build(app)?;
    let back = MenuItemBuilder::with_id("back", "Back").accelerator("CmdOrCtrl+[").build(app)?;
    let forward = MenuItemBuilder::with_id("forward", "Forward").accelerator("CmdOrCtrl+]").build(app)?;
    let zoom_in = MenuItemBuilder::with_id("zoom-in", "Zoom In").accelerator("CmdOrCtrl+=").build(app)?;
    let zoom_out = MenuItemBuilder::with_id("zoom-out", "Zoom Out").accelerator("CmdOrCtrl+-").build(app)?;
    let zoom_reset = MenuItemBuilder::with_id("zoom-reset", "Actual Size").accelerator("CmdOrCtrl+0").build(app)?;
    // Window tabs are an AppKit feature; elsewhere every document has its own window.
    #[cfg(target_os = "macos")]
    let tabs = tauri::menu::CheckMenuItemBuilder::with_id("tabs", "Open Documents in Tabs")
        .checked(state.tabs.load(Ordering::Relaxed))
        .build(app)?;

    let mut recent_menu = SubmenuBuilder::new(app, "Open Recent");
    let recent = state.recent.lock().unwrap().clone();
    for path in &recent {
        let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
        recent_menu = recent_menu.item(&MenuItemBuilder::with_id(format!("recent:{path}"), name).build(app)?);
    }
    if !recent.is_empty() {
        recent_menu = recent_menu.separator();
    }
    let clear = MenuItemBuilder::with_id("recent-clear", "Clear Menu").enabled(!recent.is_empty()).build(app)?;
    let recent_menu = recent_menu.item(&clear).build()?;

    let file = SubmenuBuilder::new(app, "File")
        .item(&new_win).item(&open).item(&recent_menu).item(&reload).separator().item(&print).separator().close_window();
    // The Mac has Quit in the application menu; a custom item here so that it goes through
    // `AppHandle::exit` and the open documents are remembered (see `ExitRequested` below).
    #[cfg(not(target_os = "macos"))]
    let file = file.item(&MenuItemBuilder::with_id("quit", "Exit").accelerator("CmdOrCtrl+Q").build(app)?);
    let file = file.build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo().redo().separator().cut().copy().paste().select_all().separator().item(&find).item(&find_next).item(&find_prev)
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(&back).item(&forward).separator().item(&toc).item(&theme).item(&fit_tables).separator().item(&review).item(&comment).separator().item(&zoom_in).item(&zoom_out).item(&zoom_reset).separator();
    #[cfg(target_os = "macos")]
    let view = view.item(&tabs).separator().fullscreen();
    #[cfg(not(target_os = "macos"))]
    let view = view.item(&MenuItemBuilder::with_id("fullscreen", "Full Screen").accelerator("F11").build(app)?);
    let view = view.build()?;
    #[cfg(target_os = "macos")]
    let window = SubmenuBuilder::new(app, "Window").minimize().maximize().separator().build()?;
    #[cfg(not(target_os = "macos"))]
    let window = SubmenuBuilder::new(app, "Window").minimize().maximize().build()?;
    #[cfg(target_os = "macos")]
    window.set_as_windows_menu_for_nsapp()?; // AppKit adds the window list and tab commands here
    // What the Mac keeps in its application menu goes under Help elsewhere.
    #[cfg(not(target_os = "macos"))]
    let help = {
        let about = tauri::menu::AboutMetadataBuilder::new()
            .name(Some("Markdown Viewer"))
            .version(Some(app.package_info().version.to_string()))
            .comments(Some(app.package_info().description))
            .build();
        let help = SubmenuBuilder::new(app, "Help").item(&update);
        #[cfg(windows)]
        let help = help.item(&default_app).item(&install_cli_item);
        help.separator().about(Some(about)).build()?
    };

    let menu = MenuBuilder::new(app);
    #[cfg(target_os = "macos")]
    let menu = menu.item(
        &SubmenuBuilder::new(app, "Markdown Viewer")
            .about(None).item(&update).item(&default_app).item(&install_cli_item).separator().services().separator().hide().hide_others().show_all().separator().quit()
            .build()?,
    );
    let menu = menu.item(&file).item(&edit).item(&view).item(&window);
    #[cfg(not(target_os = "macos"))]
    let menu = menu.item(&help);
    let menu = menu.build()?;
    app.set_menu(menu)?;
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "new" => new_window(app, None),
        "open" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { open_dialog(app).await });
        }
        #[cfg(target_os = "macos")]
        "default-app" => {
            use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
            let app = app.clone();
            make_default_app(&app.clone(), move |result| {
                let (text, kind) = match result {
                    Ok(msg) => (msg, MessageDialogKind::Info),
                    Err(e) => (format!("The default app was not changed.\n\n{e}"), MessageDialogKind::Error),
                };
                log::info!("default app result: {text}");
                app.dialog().message(text).title("Default Markdown Viewer").kind(kind).show(|_| {});
            });
        }
        #[cfg(windows)]
        "default-app" => prompt_default_app(app),
        #[cfg(not(target_os = "macos"))]
        "quit" => app.exit(0),
        // Ctrl+W; the native Close item is Alt+F4 here.
        #[cfg(not(target_os = "macos"))]
        "close" => {
            if let Some(w) = focused_window(app) {
                let _ = w.close();
            }
        }
        #[cfg(not(target_os = "macos"))]
        "fullscreen" => {
            if let Some(w) = focused_window(app) {
                let _ = w.set_fullscreen(!w.is_fullscreen().unwrap_or(false));
            }
        }
        #[cfg(any(target_os = "macos", windows))]
        "install-cli" => {
            use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
            if CLI_INSTALLING.swap(true, Ordering::SeqCst) {
                return; // already running, probably waiting at the password prompt
            }
            let app = app.clone();
            // The login shell and the password prompt can take a moment; keep the UI free.
            std::thread::spawn(move || {
                let result = install_cli();
                CLI_INSTALLING.store(false, Ordering::SeqCst);
                let (text, kind) = match result {
                    Ok(msg) => (msg, MessageDialogKind::Info),
                    Err(e) => (format!("The mdview command was not installed.\n\n{e}"), MessageDialogKind::Error),
                };
                log::info!("install cli result: {text}");
                app.dialog().message(text).title("Command Line Tool").kind(kind).show(|_| {});
            });
        }
        "recent-clear" => {
            app.state::<AppState>().recent.lock().unwrap().clear();
            write_json(app, "recent.json", &Vec::<String>::new());
            let _ = build_menu(app);
        }
        "tabs" => {
            let tabs = !app.state::<AppState>().tabs.load(Ordering::Relaxed);
            set_tabs(app, tabs);
            let _ = build_menu(app);
        }
        _ if id.starts_with("recent:") => open_document(app, PathBuf::from(&id["recent:".len()..])),
        // Everything else acts on the document in the front window.
        _ => {
            if let Some(w) = focused_window(app) {
                let _ = app.emit_to(w.label(), "menu", id);
            }
        }
    }
}

// ---------- app ----------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // Must be the first plugin: a second launch exits here, before anything else starts.
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| on_second_instance(app, args, cwd)));
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(AppState::default())
        .register_uri_scheme_protocol("mdv", |ctx, request| serve_local_file(ctx.app_handle(), ctx.webview_label(), request))
        .invoke_handler(tauri::generate_handler![take_pending_file, menu_command, note_update, watch_file, open_dialog, load_review, save_review])
        .on_window_event(|window, event| {
            let app = window.app_handle();
            let state = app.state::<AppState>();
            match event {
                // The user closed this window: forget its document (the session must not reopen it).
                tauri::WindowEvent::CloseRequested { .. } => {
                    log::info!("{} closed", window.label());
                    // Off the Mac, closing the last window quits the app, so its document is
                    // what the next launch should bring back.
                    #[cfg(not(target_os = "macos"))]
                    if app.webview_windows().len() <= 1 {
                        save_session(app);
                        state.quitting.store(true, Ordering::Relaxed);
                        return;
                    }
                    state.docs.lock().unwrap().remove(window.label());
                    save_session(app);
                }
                tauri::WindowEvent::Destroyed => {
                    state.docs.lock().unwrap().remove(window.label());
                    state.watchers.lock().unwrap().remove(window.label());
                    state.pending.lock().unwrap().remove(window.label());
                }
                _ => {}
            }
        })
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Debug)
                        .level_for("tao", log::LevelFilter::Warn)
                        .level_for("wry", log::LevelFilter::Warn)
                        .targets([
                            tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                            tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview),
                        ])
                        .build(),
                )?;
            }
            let handle = app.handle().clone();
            {
                let state = app.state::<AppState>();
                *state.recent.lock().unwrap() = read_json::<Vec<String>>(&handle, "recent.json");
                state.tabs.store(read_json::<Settings>(&handle, "settings.json").tabs, Ordering::Relaxed);
            }
            build_menu(&handle)?;
            handle.on_menu_event(|app, ev| on_menu(app, &ev.id().0));

            // Files named on the command line; otherwise the documents open when the app last
            // quit. The first launch after an update (see `note_update`) also uses the session:
            // its arguments are only a replay of an earlier launch. A marker for any other
            // version is left over from an update that did not happen.
            let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).filter(|p| p.is_file()).collect();
            let session = || -> Vec<PathBuf> { read_json::<Vec<String>>(&handle, "session.json").into_iter().map(PathBuf::from).filter(|p| p.is_file()).collect() };
            let after_update = data_file(&handle, "update-pending").is_some_and(|marker| {
                let version = std::fs::read_to_string(&marker).unwrap_or_default();
                let _ = std::fs::remove_file(&marker);
                version.trim() == app.package_info().version.to_string()
            });
            let paths = match (args.is_empty(), after_update) {
                (true, _) => session(),
                (false, false) => args,
                (false, true) => Some(session()).filter(|s| !s.is_empty()).unwrap_or(args),
            };
            if paths.is_empty() {
                new_window(&handle, None);
            } else {
                for p in paths {
                    open_document(&handle, p);
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app, event| match event {
        // Finder double-click, drag onto the Dock icon, `open -a` on macOS.
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        tauri::RunEvent::Opened { urls } => {
            for path in urls.iter().filter_map(|u| u.to_file_path().ok()) {
                open_document(app, path);
            }
        }
        // Dock icon clicked with no windows left.
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { has_visible_windows, .. } => {
            if !has_visible_windows {
                new_window(app, None);
            }
        }
        tauri::RunEvent::ExitRequested { code, api, .. } => {
            if code.is_none() {
                // Last window closed: stay running like other Mac document apps; Dock click reopens.
                #[cfg(target_os = "macos")]
                api.prevent_exit();
                #[cfg(not(target_os = "macos"))]
                let _ = api;
            } else {
                // Quitting: the open documents come back next launch.
                save_session(app);
                app.state::<AppState>().quitting.store(true, Ordering::Relaxed);
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod windows_cli_tests {
    use super::*;

    #[test]
    fn cmd_script_names_the_app_and_uses_crlf() {
        let script = cmd_script(r"D:\Apps\50% off\Markdown Viewer\markdown-viewer.exe", r"C:\Users\me\AppData\Local");
        assert!(script.contains("set \"APP=D:\\Apps\\50%% off\\Markdown Viewer\\markdown-viewer.exe\"\r\n"), "{script}");
        assert!(!script.contains("__EXE__"));
        assert!(script.starts_with("@echo off\r\n"));
        assert!(!script.replace("\r\n", "").contains(['\r', '\n']), "mixed line endings");
        for label in [":check", ":run", ":usage"] {
            assert!(script.contains(&format!("\r\n{label}\r\n")), "{label}");
        }
    }

    #[test]
    fn cmd_script_stays_ascii_under_local_app_data() {
        let script = cmd_script(r"c:\users\Zoë\AppData\Local\Markdown Viewer\markdown-viewer.exe", r"C:\Users\Zoë\AppData\Local");
        assert!(script.contains("set \"APP=%LOCALAPPDATA%\\Markdown Viewer\\markdown-viewer.exe\"\r\n"), "{script}");
        assert!(script.is_ascii());
        // A sibling directory that merely starts with the same text is not under it.
        assert!(!cmd_script(r"C:\Local2\app.exe", r"C:\Local").contains("%LOCALAPPDATA%"));
    }

    #[test]
    fn unc_share_finds_network_and_device_paths() {
        assert_eq!(unc_share("C:/Users/me/a.md"), None);
        assert_eq!(unc_share(r"\??\UNC\evil\s\a.png"), None);
        assert_eq!(unc_share("//Evil.example/s/a.png").as_deref(), Some(r"\\evil.example\s\"));
        assert_eq!(unc_share(r"\\Mac\Home\notes\a.md").as_deref(), Some(r"\\mac\home\"));
        assert_eq!(unc_share(r"\\mac\home\img\b.png"), unc_share("//Mac/Home/a.md"));
        assert_eq!(unc_share(r"\\?\unc\Mac\Home\a.md"), unc_share(r"\\Mac\Home\a.md"));
        assert!(unc_share(r"\\.\pipe\x").is_some());
    }

    #[test]
    fn is_document_path_takes_drive_and_share_paths_only() {
        for ok in ["C:/a.md", r"c:\a.md", r"\\Mac\Home\a.md", "//Mac/Home/a.md", r"\\?\UNC\Mac\Home\a.md", r"\\?\unc\Mac\Home\a.md"] {
            assert!(is_document_path(ok), "{ok}");
        }
        for bad in [r"\\?\GLOBALROOT\Device\Mup\evil\s\a.md", r"\\?\C:\a.md", r"\\.\pipe\x", r"\??\UNC\evil\s\a.md", r"\a.md", "a.md", r"\\", r"\\\evil\s", ""] {
            assert!(!is_document_path(bad), "{bad}");
        }
    }

    #[test]
    fn may_read_keeps_a_document_to_its_own_share() {
        let local = Some(r"C:\Users\me\notes\a.md");
        let shared = Some(r"\\Mac\Home\notes\a.md");
        for doc in [None, local, shared] {
            assert!(may_read("C:/Users/me/img/b.png", doc));
            assert!(may_read(r"d:\x.png", doc));
            // Another server, however it is spelled.
            assert!(!may_read("//evil.example/s/a.png", doc));
            assert!(!may_read(r"\\evil\s\a.png", doc));
            assert!(!may_read(r"\\?\UNC\evil\s\a.png", doc));
            assert!(!may_read(r"\??\UNC\evil\s\a.png", doc));
            assert!(!may_read("/??/UNC/evil/s/a.png", doc));
            assert!(!may_read(r"\\.\pipe\x", doc));
            assert!(!may_read(r"\Windows\win.ini", doc));
            assert!(!may_read("C:", doc));
            assert!(!may_read("", doc));
        }
        assert!(may_read("//mac/home/img/b.png", shared));
        assert!(may_read(r"\\?\UNC\Mac\Home\img\b.png", shared));
        assert!(!may_read("//mac/other/b.png", shared));
        assert!(!may_read("//mac/home/img/b.png", local));
    }

    #[test]
    fn local_path_drops_the_verbatim_unc_prefix() {
        assert_eq!(local_path(PathBuf::from(r"\\?\UNC\Mac\Home\a.md")), PathBuf::from(r"\\Mac\Home\a.md"));
        assert_eq!(local_path(PathBuf::from("/Users/me/a.md")), PathBuf::from("/Users/me/a.md"));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting_survives_spaces_and_quotes() {
        let q = sh_quote("/Users/o'brien/my bin");
        let out = std::process::Command::new("/bin/sh").args(["-c", &format!("printf '%s' {q}")]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "/Users/o'brien/my bin");
    }

    #[test]
    fn admin_script_is_valid_applescript() {
        let cmd = format!("/bin/echo {}", sh_quote("a \"b\" c"));
        let script = admin_script(&cmd, Path::new("/Users/o\"brien/my bin"));
        // Compile only; running it would prompt for a password.
        let out = std::process::Command::new("/usr/bin/osacompile").args(["-o", "/dev/null", "-e", &script]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(script.contains("with administrator privileges"));
    }

    #[test]
    fn user_writable_probes_for_real() {
        assert!(user_writable(&std::env::temp_dir()));
        assert!(!user_writable(Path::new("/System")));
        assert!(!user_writable(Path::new("/nonexistent-dir")));
    }

    #[test]
    fn login_shell_path_has_system_dirs() {
        let path = login_shell_path();
        assert!(path.iter().any(|p| p == Path::new("/usr/bin")), "{path:?}");
    }

    #[test]
    fn bundled_script_parses_and_names_the_bundle_id() {
        assert!(CLI_SCRIPT.contains("com.thornley.markdownviewer"));
        let out = std::process::Command::new("/bin/sh").args(["-n", concat!(env!("CARGO_MANIFEST_DIR"), "/cli/mdview")]).output().unwrap();
        assert!(out.status.success());
    }
}
