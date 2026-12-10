//! Typst Preview: the pages of a Typst document beside its editor, rendered by
//! the installed `typst` into the plugin's private folder.

use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, LogLevel, Plugin, host, register_plugin,
};
use serde_json::{Value, json};

const VIEW: &str = "preview";

#[derive(Default)]
pub struct Main;

impl Plugin for Main {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        host::subscribe(EventKind::FileSaved)
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let path = ctx
            .editor()
            .map(|e| e.path())
            .filter(|p| p.ends_with(".typ"))
            .ok_or("open a .typ file first")?;
        let mut mains = mains()?;
        let message = match id {
            "set-main" => {
                mains.retain(|main| folder(main) != folder(&path));
                mains.push(path.clone());
                format!("{} is now the main file of its folder", file_name(&path))
            }
            "clear-main" => {
                let current = main_for(&mains, &path)
                    .ok_or("no main file is set for this file")?
                    .to_owned();
                mains.retain(|main| *main != current);
                format!("{} is no longer a main file", file_name(&current))
            }
            _ => return Err(format!("unknown command {id}").into()),
        };
        host::fs::write_file(&mains_file()?, &mains.join("\n"))?;
        refresh_previews()?;
        Ok(Some(message))
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        if events
            .iter()
            .any(|event| matches!(event, Event::FileSaved(_)))
            && let Err(error) = refresh_previews()
        {
            host::log(
                LogLevel::Warn,
                &format!("could not refresh the previews: {error}"),
            );
        }
    }
}

impl Views for Main {
    // The custom editor is a web page; nothing is drawn from here.
    fn render(
        &mut self,
        _view: &str,
        _viewport: Option<Viewport>,
        _ctx: &Invocation,
    ) -> Result<View, Error> {
        Ok(View::message("Typst Preview"))
    }

    fn handle(&mut self, _view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        let ViewEvent::Message(message) = event else {
            return Ok(());
        };
        let request: Value = serde_json::from_str(&message).map_err(|e| e.to_string())?;
        let mut reply = match request["op"].as_str() {
            Some("render") => {
                render(ctx).unwrap_or_else(|e| json!({"op": "error", "message": e.to_string()}))
            }
            Some("page") => page(&request)?,
            Some("scroll") => return remember_scroll(&request),
            _ => return Err("unknown message from the preview".into()),
        };
        // Every preview gets the message; `to` tells which one asked.
        reply["to"] = request["from"].clone();
        // shortcut: a page over 8 MiB (the host's message limit) fails; split it if reports get there.
        host::post_view_message(VIEW, &reply.to_string())
    }
}

register_plugin!(Main, views);

/// Compiles the document of the asking preview (or its main file) to one SVG per page.
fn render(ctx: &Invocation) -> Result<Value, Error> {
    let path = ctx.editor().ok_or("the preview has no document")?.path();
    let mains = mains()?;
    let main = main_for(&mains, &path);
    let target = main.unwrap_or(&path);
    let key = format!("{:016x}", fnv1a(target));
    // Render beside the current pages, so a failed compile leaves them readable.
    let slot = 1 - current_slot(&key)?;
    let prefix = format!("{}/{key}-{slot}-", host::fs::plugin_dir()?);

    // Blank the last render's pages: typst leaves the extra ones when a document got shorter.
    for n in 1.. {
        let file = format!("{prefix}{n}.svg");
        if size(&file)?.is_none() {
            break;
        }
        host::fs::write_file(&file, "")?;
    }

    let project = ctx.project().ok_or("the preview needs a project")?;
    let output = format!("{prefix}{{p}}.svg");
    let args = ["compile", "--root", ".", "--format", "svg", target, &output].map(str::to_owned);
    let run = project.run_process("typst", &args, None)?;
    if run.status != Some(0) {
        return Ok(json!({"op": "error", "message": run.stderr}));
    }

    let mut pages = 0;
    while size(&format!("{prefix}{}.svg", pages + 1))?.is_some_and(|bytes| bytes > 0) {
        pages += 1;
    }
    host::fs::write_file(&slot_file(&key)?, &slot.to_string())?;
    let at = read_if_exists(&scroll_file(&key)?)?.and_then(|at| at.parse::<f64>().ok());
    Ok(json!({
        "op": "rendered",
        "key": key,
        "pages": pages,
        "at": at.unwrap_or(0.0),
        "main": main.map(file_name),
        "warnings": run.stderr,
    }))
}

/// One rendered page. The request comes from a web page, so its parts are checked.
fn page(request: &Value) -> Result<Value, Error> {
    let key = key_of(request)?;
    let n = request["n"].as_u64().ok_or("bad page request")?;
    let slot = current_slot(key)?;
    let svg = host::fs::read_file(&format!("{}/{key}-{slot}-{n}.svg", host::fs::plugin_dir()?))?;
    Ok(json!({"op": "page", "key": key, "n": n, "svg": svg}))
}

/// A document's key as the page sends it back: it becomes part of a file name.
fn key_of(request: &Value) -> Result<&str, Error> {
    let key = request["key"]
        .as_str()
        .filter(|key| key.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok(key.ok_or("bad document key")?)
}

/// The IDE rebuilds a preview on every tab switch, so the scroll position (a
/// fraction of the document) is kept here, shared by all files showing it.
fn remember_scroll(request: &Value) -> Result<(), Error> {
    let at = request["at"].as_f64().ok_or("bad scroll position")?;
    host::fs::write_file(&scroll_file(key_of(request)?)?, &at.to_string())
}

fn scroll_file(key: &str) -> Result<String, Error> {
    Ok(format!("{}/{key}.scroll", host::fs::plugin_dir()?))
}

fn slot_file(key: &str) -> Result<String, Error> {
    Ok(format!("{}/{key}.slot", host::fs::plugin_dir()?))
}

/// Which of a document's two page sets holds its last good render. Previews
/// that share a document must not each keep their own idea of it.
fn current_slot(key: &str) -> Result<u8, Error> {
    Ok(read_if_exists(&slot_file(key)?)?.map_or(1, |slot| u8::from(slot == "1")))
}

fn refresh_previews() -> Result<(), Error> {
    host::post_view_message(VIEW, r#"{"op":"changed"}"#)
}

/// The main files the user chose, one absolute path per line in the private folder.
fn mains_file() -> Result<String, Error> {
    Ok(format!("{}/main-files.txt", host::fs::plugin_dir()?))
}

fn mains() -> Result<Vec<String>, Error> {
    let text = read_if_exists(&mains_file()?)?.unwrap_or_default();
    Ok(text.lines().map(str::to_owned).collect())
}

/// The main file whose folder contains `path`; the deepest one wins.
fn main_for<'a>(mains: &'a [String], path: &str) -> Option<&'a str> {
    mains
        .iter()
        .filter(|main| path.starts_with(folder(main)))
        .max_by_key(|main| folder(main).len())
        .map(String::as_str)
}

/// `path` up to and including its last separator.
fn folder(path: &str) -> &str {
    path.rfind(['/', '\\']).map_or("", |i| &path[..=i])
}

fn file_name(path: &str) -> &str {
    &path[folder(path).len()..]
}

fn size(path: &str) -> Result<Option<u64>, Error> {
    match host::fs::stat(path) {
        Ok(stat) => Ok(Some(stat.size)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_if_exists(path: &str) -> Result<Option<String>, Error> {
    match host::fs::read_file(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// For a missing file in `host::fs` the IDE answers `Invalid("<path>: no such file")`,
/// though its SDK and mock host say `NotFound`.
fn is_missing(error: &Error) -> bool {
    match error {
        Error::NotFound(_) => true,
        Error::Invalid(message) => message.ends_with(": no such file"),
        _ => false,
    }
}

/// A stable file name for a document's pages (FNV-1a).
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::ProcessOutput;
    use openidea_plugin::mock::MockHost;

    fn preview(path: &str) -> MockHost {
        let mock = MockHost::install().with_capabilities(&["process:typst", "events"]);
        mock.set_project_root(Some("/project"));
        mock.open_editor(path, "typst", "", &[]);
        mock
    }

    fn typst(mock: &MockHost, status: i32, stderr: &'static str) {
        mock.on_process("typst", move |_, _| {
            Ok(ProcessOutput {
                status: Some(status),
                stdout: String::new(),
                stderr: stderr.into(),
            })
        });
    }

    fn send(mock: &MockHost, message: Value) -> Result<Value, Error> {
        Main.handle(
            VIEW,
            ViewEvent::Message(message.to_string()),
            &mock.invocation(),
        )?;
        let (_, reply) = mock.view_messages().pop().expect("a reply");
        Ok(serde_json::from_str(&reply).unwrap())
    }

    #[test]
    fn main_file_covers_its_folder_and_below() {
        let mains = [
            "/p/main.typ".to_owned(),
            "/p/lab/report.typ".to_owned(),
            r"C:\db\main.typ".to_owned(),
        ];
        assert_eq!(main_for(&mains, "/p/chapters/one.typ"), Some("/p/main.typ"));
        assert_eq!(
            main_for(&mains, "/p/lab/part.typ"),
            Some("/p/lab/report.typ")
        );
        assert_eq!(
            main_for(&mains, r"C:\db\ch\one.typ"),
            Some(r"C:\db\main.typ")
        );
        assert_eq!(main_for(&mains, "/pp/one.typ"), None);
        assert_eq!(main_for(&[], "/p/one.typ"), None);
    }

    #[test]
    fn sets_and_clears_the_main_file() {
        let mock = preview("/project/main.typ");
        Main.run_command("set-main", &mock.invocation(), None)
            .unwrap();
        assert_eq!(mains().unwrap(), ["/project/main.typ"]);
        mock.open_editor("/project/chapters/one.typ", "typst", "", &[]);
        Main.run_command("clear-main", &mock.invocation(), None)
            .unwrap();
        assert!(mains().unwrap().is_empty());
        assert!(
            Main.run_command("clear-main", &mock.invocation(), None)
                .is_err()
        );
    }

    fn render_once(mock: &MockHost) -> (Value, String) {
        let reply = send(mock, json!({"op": "render", "from": "a"})).unwrap();
        let output = mock.process_runs().pop().unwrap().args.pop().unwrap();
        (reply, output)
    }

    #[test]
    fn compiles_the_main_file_beside_the_last_good_render() {
        let mock = preview("/project/main.typ");
        Main.run_command("set-main", &mock.invocation(), None)
            .unwrap();
        mock.open_editor("/project/chapters/one.typ", "typst", "", &[]);
        typst(&mock, 0, "");
        let (reply, output) = render_once(&mock);
        assert_eq!(
            (&reply["op"], &reply["to"]),
            (&json!("rendered"), &json!("a"))
        );
        assert_eq!(reply["main"], "main.typ");
        let args = mock.process_runs().pop().unwrap().args;
        assert_eq!(
            args[..6],
            [
                "compile",
                "--root",
                ".",
                "--format",
                "svg",
                "/project/main.typ"
            ]
        );
        assert!(output.ends_with("-0-{p}.svg"), "{output}");
        assert!(render_once(&mock).1.ends_with("-1-{p}.svg"));
        assert!(render_once(&mock).1.ends_with("-0-{p}.svg"));
    }

    #[test]
    fn reports_the_compiler_error_and_keeps_the_last_pages() {
        let mock = preview("/project/main.typ");
        let key = format!("{:016x}", fnv1a("/project/main.typ"));
        let good = format!("{}/{key}-0-1.svg", host::fs::plugin_dir().unwrap());
        host::fs::write_file(&good, "<svg/>").unwrap();
        host::fs::write_file(&slot_file(&key).unwrap(), "0").unwrap();
        typst(&mock, 1, "error: unclosed delimiter");
        for _ in 0..2 {
            let (reply, output) = render_once(&mock);
            assert_eq!(reply["op"], "error");
            assert_eq!(reply["message"], "error: unclosed delimiter");
            assert!(output.ends_with("-1-{p}.svg"), "{output}");
        }
        let page = send(
            &mock,
            json!({"op": "page", "from": "a", "key": key, "n": 1}),
        )
        .unwrap();
        assert_eq!(page["svg"], "<svg/>");
    }

    #[test]
    fn a_shorter_document_loses_its_old_pages() {
        let mock = preview("/project/main.typ");
        typst(&mock, 0, "");
        let key = format!("{:016x}", fnv1a("/project/main.typ"));
        let stale = format!("{}/{key}-0-1.svg", host::fs::plugin_dir().unwrap());
        host::fs::write_file(&stale, "<svg/>").unwrap();
        render_once(&mock);
        assert_eq!(host::fs::read_file(&stale).unwrap(), "");
    }

    #[test]
    fn a_missing_file_is_missing_however_the_ide_says_it() {
        assert!(is_missing(&Error::NotFound("/p/x".into())));
        assert!(is_missing(&Error::Invalid("/p/x: no such file".into())));
        assert!(!is_missing(&Error::Invalid("/p/x: not a file".into())));
        assert!(!is_missing(&Error::Denied("fs.read:/p/x".into())));
    }

    #[test]
    fn another_chapter_starts_where_the_document_was_scrolled_to() {
        let mock = preview("/project/main.typ");
        Main.run_command("set-main", &mock.invocation(), None)
            .unwrap();
        typst(&mock, 0, "");
        mock.open_editor("/project/chapters/one.typ", "typst", "", &[]);
        let (reply, _) = render_once(&mock);
        assert_eq!(reply["at"], 0.0);
        let scroll = json!({"op": "scroll", "from": "a", "key": reply["key"], "at": 0.25});
        Main.handle(
            VIEW,
            ViewEvent::Message(scroll.to_string()),
            &mock.invocation(),
        )
        .unwrap();
        mock.open_editor("/project/chapters/two.typ", "typst", "", &[]);
        assert_eq!(render_once(&mock).0["at"], 0.25);
    }

    #[test]
    fn serves_a_page_and_refuses_a_forged_key() {
        let mock = preview("/project/main.typ");
        let file = format!("{}/ab-0-2.svg", host::fs::plugin_dir().unwrap());
        host::fs::write_file(&file, "<svg/>").unwrap();
        host::fs::write_file(&slot_file("ab").unwrap(), "0").unwrap();
        let reply = send(
            &mock,
            json!({"op": "page", "from": "a", "key": "ab", "n": 2}),
        )
        .unwrap();
        assert_eq!(reply["svg"], "<svg/>");
        assert!(
            send(
                &mock,
                json!({"op": "page", "from": "a", "key": "../x", "n": 2})
            )
            .is_err()
        );
    }
}
